//! Kontrak keluar gateway integrasi (US-1403; ADR-014 butir 2-5, AB-15, KEPUTUSAN-62): port keluar ke rekanan, tanda
//! tangan HMAC, pencegahan SSRF untuk URL endpoint rekanan, dan bentuk pesan.
//!
//! **Tanda tangan** (ADR-014 butir 3, `[SRC-46]`): HMAC-SHA256 dengan rahasia per rekanan (`integration_client`,
//! DD A18.1) atas stempel waktu dan isi pesan. Bentuk header (USULAN, menunggu penetapan; ADR-014 hanya menetapkan
//! algoritma, bahan yang ditandatangani, dan jendela 5 menit):
//! - `X-RS-Timestamp`: detik Unix (UTC) saat pesan ditandatangani;
//! - `X-RS-Signature`: `v1=` diikuti 64 heksadesimal kecil HMAC-SHA256(rahasia, `<X-RS-Timestamp>` + `.` + badan);
//! - `Idempotency-Key`: `event_id` pesan (sama di setiap percobaan, US-1403 AC2), juga ada di badan;
//! - `X-Correlation-Id`: ID korelasi (coding-standards §4.2).
//!
//! Rekanan menolak pesan yang stempelnya lebih tua dari 5 menit ([`SIGNATURE_MAX_AGE`]); [`verify_signature`] adalah
//! pemeriksa rujukan untuk penerima (termasuk RME minimalis) dan test.
//!
//! **SSRF** (ADR-014 butir 3, threat model INT-09/M-19, `[SRC-81]`): URL wajib `https://` tanpa info pengguna/fragmen;
//! semua alamat hasil resolve wajib publik ([`is_public_ip`]: menolak seluruh blok IANA Special-Purpose yang tidak
//! "Globally Reachable", multicast, dan IPv6 di luar 2000::/3; termasuk loopback, privat, link-local, dan alamat
//! metadata cloud 169.254.169.254); koneksi dibuka ke alamat yang sudah divalidasi (tanpa resolve ulang); redirect
//! tidak diikuti (3xx = ditolak).

use super::domain::valid_external_id;
use crypto::HmacSha256Key;
use envelope::{ApiError, ResponseCode, codes};
use foundation::{CorrelationId, Sensitive, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Header stempel waktu tanda tangan.
pub const HEADER_TIMESTAMP: &str = "x-rs-timestamp";
/// Header tanda tangan.
pub const HEADER_SIGNATURE: &str = "x-rs-signature";
/// Header kunci idempotensi (= `event_id`).
pub const HEADER_IDEMPOTENCY_KEY: &str = "idempotency-key";
/// Header ID korelasi.
pub const HEADER_CORRELATION_ID: &str = "x-correlation-id";
/// Awalan versi skema tanda tangan.
pub const SIGNATURE_VERSION_PREFIX: &str = "v1=";
/// Jendela kesegaran pesan di penerima (ADR-014 butir 3: lebih tua dari 5 menit ditolak).
pub const SIGNATURE_MAX_AGE: time::Duration = time::Duration::minutes(5);
/// Batas waktu panggilan sinkron sebelum bayar, tanpa percobaan ulang (ADR-014 butir 5).
pub const SYNC_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Batas waktu satu percobaan webhook. Dokumen tidak menetapkan angka untuk webhook `[TIDAK DIKETAHUI]`; angka 5 detik
/// ADR-014 butir 5 dipakai juga di sini (percobaan ulang lewat outbox).
pub const WEBHOOK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Batas byte respons rekanan yang dibaca (pengaman).
pub const MAX_PARTNER_RESPONSE_BYTES: usize = 64 * 1024;
/// Batas panjang URL endpoint (sama dengan CHECK DD A18.2).
pub const MAX_ENDPOINT_URL_LEN: usize = 2048;
/// Batas jumlah butir satu pemeriksaan ketersediaan (pengaman ukuran pesan, bukan aturan bisnis).
pub const MAX_CHECK_ITEMS: usize = 100;

// ------------------------------------------------------------------------------------------------ galat

/// Galat keluar. Tidak pernah memuat URL, isi pesan, rahasia, atau tanda tangan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundError {
    /// Rekanan belum punya URL endpoint aktif atau klien integrasi aktif, atau proses tidak punya klien keluar/keyring.
    /// Pemanggil menjawab KU-08 tanpa menulis apa pun.
    NotConfigured,
    /// URL tidak sah atau alamat hasil resolve bukan publik (SSRF, ADR-014 butir 3). Tidak ada koneksi dibuka.
    EgressRefused,
    /// DNS, TCP, atau TLS gagal. Tidak ada data terkirim.
    Unreachable,
    /// Batas waktu habis; `transmitted` = permintaan mungkin sudah terkirim (koneksi TLS sudah terbentuk).
    Timeout {
        /// Permintaan mungkin sudah sampai di rekanan.
        transmitted: bool,
    },
    /// Rekanan menjawab selain 2xx (termasuk 3xx: redirect tidak diikuti).
    Rejected {
        /// Status HTTP rekanan.
        status: u16,
    },
    /// Respons rekanan tidak sesuai kontrak (badan rusak, isian salah, penahanan lebih pendek dari yang diminta).
    InvalidResponse {
        /// Status HTTP rekanan bila ada.
        status: Option<u16>,
    },
    /// Penahanan milik rekanan lain dipakai untuk pesan rekanan ini (galat pemanggil; tidak ada yang ditulis).
    HoldPartnerMismatch,
    /// Permintaan dari pemanggil tidak sah (butir kosong, ID rekanan tidak sah).
    InvalidRequest,
    /// Database, kunci data, atau galat internal lain.
    Internal,
}

impl OutboundError {
    /// Permintaan mungkin sudah sampai di rekanan (dasar pencatatan E-17 per percobaan).
    pub fn transmitted(&self) -> bool {
        match self {
            Self::Timeout { transmitted } => *transmitted,
            Self::Rejected { .. } | Self::InvalidResponse { .. } => true,
            _ => false,
        }
    }

    /// Status HTTP rekanan bila ada.
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Self::Rejected { status } => Some(*status),
            Self::InvalidResponse { status } => *status,
            _ => None,
        }
    }

    /// Hasil percobaan untuk `outbound_delivery_attempt.outcome` (DD A18.5).
    pub fn attempt_outcome(&self) -> &'static str {
        match self {
            Self::Timeout { .. } => "timeout",
            Self::Rejected { .. } => "rejected",
            _ => "error",
        }
    }
}

impl fmt::Display for OutboundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured => f.write_str("integrasi keluar rekanan belum dikonfigurasi"),
            Self::EgressRefused => f.write_str("alamat endpoint rekanan ditolak"),
            Self::Unreachable => f.write_str("endpoint rekanan tidak dapat dihubungi"),
            Self::Timeout { .. } => f.write_str("rekanan melewati batas waktu"),
            Self::Rejected { status } => write!(f, "rekanan menolak dengan status {status}"),
            Self::InvalidResponse { .. } => f.write_str("respons rekanan tidak sesuai kontrak"),
            Self::HoldPartnerMismatch => f.write_str("penahanan milik rekanan lain"),
            Self::InvalidRequest => f.write_str("permintaan keluar tidak sah"),
            Self::Internal => f.write_str("galat internal integrasi keluar"),
        }
    }
}

impl std::error::Error for OutboundError {}

/// KU-08 (ADR-014 butir 5): habis waktu `4001` (504); rekanan menjawab salah, tidak dapat dihubungi, atau alamatnya
/// ditolak `4002` (502); belum dikonfigurasi `9003` (503); galat pemanggil/internal `9001` (500). Kode umum terdaftar
/// (docs/05-response-codes.md §3), tanpa kode modul baru.
impl ApiError for OutboundError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Timeout { .. } => codes::UPSTREAM_TIMEOUT,
            Self::Rejected { .. }
            | Self::InvalidResponse { .. }
            | Self::Unreachable
            | Self::EgressRefused => codes::UPSTREAM_BAD_GATEWAY,
            Self::NotConfigured => codes::UNAVAILABLE,
            Self::HoldPartnerMismatch | Self::InvalidRequest | Self::Internal => codes::INTERNAL,
        }
    }
}

// ------------------------------------------------------------------------------------------------ tanda tangan

/// Bahan yang ditandatangani: `<detik Unix>` + `.` + badan.
fn signing_input(timestamp: i64, body: &[u8]) -> Vec<u8> {
    let ts = timestamp.to_string();
    let mut buf = Vec::with_capacity(ts.len() + 1 + body.len());
    buf.extend_from_slice(ts.as_bytes());
    buf.push(b'.');
    buf.extend_from_slice(body);
    buf
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(
            DIGITS.get(usize::from(b >> 4)).copied().unwrap_or(b'0'),
        ));
        s.push(char::from(
            DIGITS.get(usize::from(b & 0x0f)).copied().unwrap_or(b'0'),
        ));
    }
    s
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    s.as_bytes()
        .chunks(2)
        .map(|p| match p {
            [h, l] => Some((digit(*h)? << 4) | digit(*l)?),
            _ => None,
        })
        .collect()
}

/// Nilai header `X-RS-Signature` untuk badan `body` yang ditandatangani pada `timestamp` (detik Unix).
pub fn signature_header(key: &HmacSha256Key, timestamp: i64, body: &[u8]) -> String {
    format!(
        "{SIGNATURE_VERSION_PREFIX}{}",
        hex(&key.sign(&signing_input(timestamp, body)))
    )
}

/// Alasan penolakan tanda tangan di penerima.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureRejection {
    /// Header stempel waktu bukan bilangan.
    MalformedTimestamp,
    /// Stempel waktu lebih tua dari 5 menit atau terlalu jauh di masa depan.
    Stale,
    /// Header tanda tangan tidak sah atau tanda tangan salah.
    BadSignature,
}

/// Pemeriksa rujukan di sisi penerima (ADR-014 butir 3): stempel tidak lebih tua dari 5 menit (dan tidak lebih dari 5
/// menit di masa depan), lalu tanda tangan dibandingkan dalam waktu konstan (`crypto`, coding-standards §5.6).
pub fn verify_signature(
    key: &HmacSha256Key,
    timestamp_header: &str,
    signature_header: &str,
    body: &[u8],
    now: OffsetDateTime,
) -> Result<(), SignatureRejection> {
    if timestamp_header.is_empty()
        || timestamp_header.len() > 12
        || !timestamp_header.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(SignatureRejection::MalformedTimestamp);
    }
    let ts: i64 = timestamp_header
        .parse()
        .map_err(|_| SignatureRejection::MalformedTimestamp)?;
    let age = now.unix_timestamp() - ts;
    if age > SIGNATURE_MAX_AGE.whole_seconds() || -age > SIGNATURE_MAX_AGE.whole_seconds() {
        return Err(SignatureRejection::Stale);
    }
    let tag = signature_header
        .strip_prefix(SIGNATURE_VERSION_PREFIX)
        .and_then(unhex)
        .filter(|t| t.len() == crypto::SHA256_LEN)
        .ok_or(SignatureRejection::BadSignature)?;
    // Perbandingan waktu-konstan crate `crypto` (coding-standards §5.6); metode `.verify(` dicadangkan aturan
    // arsitektur `router-bypass` untuk validasi token.
    if crypto::constant_time_eq(&key.sign(&signing_input(ts, body)), &tag) {
        Ok(())
    } else {
        Err(SignatureRejection::BadSignature)
    }
}

// ------------------------------------------------------------------------------------------------ SSRF

/// URL endpoint rekanan yang lolos pemeriksaan sintaks (belum resolve).
#[derive(Clone, PartialEq, Eq)]
pub struct EndpointUrl {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) authority: String,
    pub(super) path_and_query: String,
}

impl fmt::Debug for EndpointUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Path dan query dapat memuat token rekanan: tidak dicetak.
        f.debug_struct("EndpointUrl")
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// Memeriksa sintaks URL endpoint (dipanggil saat disimpan dan sebelum setiap panggilan): `https://`, panjang
/// maksimum, karakter ASCII terlihat, tanpa info pengguna (`@`) dan fragmen (`#`), host nama DNS atau IP literal.
pub fn parse_endpoint_url(raw: &str) -> Result<EndpointUrl, OutboundError> {
    if raw.len() > MAX_ENDPOINT_URL_LEN
        || !raw.starts_with("https://")
        || !raw.bytes().all(|b| (0x21..=0x7e).contains(&b))
        || raw.contains('@')
        || raw.contains('#')
        || raw.contains('\\')
    {
        return Err(OutboundError::EgressRefused);
    }
    let uri: http::Uri = raw.parse().map_err(|_| OutboundError::EgressRefused)?;
    if uri.scheme_str() != Some("https") {
        return Err(OutboundError::EgressRefused);
    }
    let authority = uri.authority().ok_or(OutboundError::EgressRefused)?;
    let host = authority.host();
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let valid_host = if host.starts_with('[') {
        bare.parse::<Ipv6Addr>().is_ok()
    } else {
        !bare.is_empty()
            && bare.len() <= 253
            && bare
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    let port = authority.port_u16().unwrap_or(443);
    if !valid_host || port == 0 {
        return Err(OutboundError::EgressRefused);
    }
    let path_and_query = uri
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .filter(|p| p.starts_with('/'))
        .unwrap_or_else(|| "/".to_string());
    Ok(EndpointUrl {
        host: bare.to_ascii_lowercase(),
        port,
        authority: authority.as_str().to_ascii_lowercase(),
        path_and_query,
    })
}

fn v4_in(ip: Ipv4Addr, net: [u8; 4], prefix: u32) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(net)) & mask)
}

fn v6_in(ip: Ipv6Addr, net: [u16; 8], prefix: u32) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    };
    (u128::from(ip) & mask) == (u128::from(Ipv6Addr::from(net)) & mask)
}

/// Alamat boleh dihubungi (publik). Ditolak: semua blok IANA IPv4/IPv6 Special-Purpose Address Registry (versi
/// 2026-12-08 dan 2025-10-09), termasuk yang "Globally Reachable" karena bukan tujuan sah endpoint rekanan, serta
/// multicast; IPv6 hanya di 2000::/3 (unicast global). Alamat IPv4-mapped/NAT64 ditolak, bukan diterjemahkan.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            const DENY: &[([u8; 4], u32)] = &[
                ([0, 0, 0, 0], 8),       // this network
                ([10, 0, 0, 0], 8),      // private-use
                ([100, 64, 0, 0], 10),   // shared address space (CGNAT; metadata beberapa cloud)
                ([127, 0, 0, 0], 8),     // loopback
                ([169, 254, 0, 0], 16),  // link local (metadata cloud 169.254.169.254)
                ([172, 16, 0, 0], 12),   // private-use
                ([192, 0, 0, 0], 24),    // IETF protocol assignments
                ([192, 0, 2, 0], 24),    // TEST-NET-1
                ([192, 31, 196, 0], 24), // AS112-v4
                ([192, 52, 193, 0], 24), // AMT
                ([192, 88, 99, 0], 24),  // 6to4 relay anycast (deprecated)
                ([192, 168, 0, 0], 16),  // private-use
                ([192, 175, 48, 0], 24), // AS112 direct delegation
                ([198, 18, 0, 0], 15),   // benchmarking
                ([198, 51, 100, 0], 24), // TEST-NET-2
                ([203, 0, 113, 0], 24),  // TEST-NET-3
                ([224, 0, 0, 0], 4),     // multicast
                ([240, 0, 0, 0], 4),     // reserved + limited broadcast
            ];
            !DENY.iter().any(|(net, p)| v4_in(v4, *net, *p))
        }
        IpAddr::V6(v6) => {
            const DENY: &[([u16; 8], u32)] = &[
                ([0x2001, 0, 0, 0, 0, 0, 0, 0], 23), // IETF protocol assignments (termasuk TEREDO)
                ([0x2001, 0x0db8, 0, 0, 0, 0, 0, 0], 32), // documentation
                ([0x2002, 0, 0, 0, 0, 0, 0, 0], 16), // 6to4
                ([0x2620, 0x004f, 0x8000, 0, 0, 0, 0, 0], 48), // AS112 direct delegation
                ([0x3fff, 0, 0, 0, 0, 0, 0, 0], 20), // documentation
            ];
            v6_in(v6, [0x2000, 0, 0, 0, 0, 0, 0, 0], 3)
                && !DENY.iter().any(|(net, p)| v6_in(v6, *net, *p))
        }
    }
}

// ------------------------------------------------------------------------------------------------ pesan

/// Jenis pesan webhook keluar (ADR-014 butir 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundMessageType {
    /// Pesanan terbayar beserta status lunas dan data penerima minimal (US-1403 AC1).
    OrderPaid,
    /// Pembatalan oleh pasien atau sistem; rekanan melepas slot/stok (US-1403 AC3).
    OrderCancelled,
    /// Pesanan terjadwal beserta jadwal dan data peserta minimal untuk rekanan pelaksana (US-1917 AC1, pesanan
    /// korporat). Dikirim lewat [`PartnerOutboundPort::send_order`].
    OrderScheduled,
    /// Jadwal pesanan korporat Terjadwal diubah Layanan Pelanggan (KEPUTUSAN-1791): isi sama dengan
    /// [`Self::OrderScheduled`] untuk jadwal berlaku ditambah nomor revisi jadwal, sehingga satu pesan cukup bagi klinik
    /// walau pesan sebelumnya tidak sampai. Dikirim lewat [`PartnerOutboundPort::send_order`].
    OrderRescheduled,
}

impl OutboundMessageType {
    /// Nilai `message_type` di outbox dan badan pesan.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OrderPaid => "order_paid",
            Self::OrderCancelled => "order_cancelled",
            Self::OrderScheduled => "order_scheduled",
            Self::OrderRescheduled => "order_rescheduled",
        }
    }

    /// Mengurai nilai tersimpan.
    pub fn parse(raw: &str) -> Option<Self> {
        [
            Self::OrderPaid,
            Self::OrderCancelled,
            Self::OrderScheduled,
            Self::OrderRescheduled,
        ]
        .into_iter()
        .find(|t| t.as_str() == raw)
    }
}

/// Satu butir pemeriksaan ketersediaan dan harga sebelum bayar (AB-15). ID memakai ID di sistem rekanan
/// (`service_external_id`, tidak memutuskan TD-90).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckItem {
    /// Slot layanan terjadwal (klinik, lab, MCU, home visit).
    Slot {
        /// ID layanan di sistem rekanan.
        service_external_id: String,
        /// ID slot di sistem rekanan.
        slot_external_id: String,
    },
    /// Produk outlet.
    Product {
        /// ID produk di sistem rekanan.
        product_external_id: String,
        /// Jumlah (minimal 1).
        quantity: u32,
    },
}

/// Permintaan pemeriksaan ketersediaan dan penahanan (ADR-014 butir 2 dan 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailabilityRequest {
    /// ID permintaan dari pemanggil, dikirim sebagai `Idempotency-Key` (permintaan ulang = penahanan yang sama).
    pub request_id: Uuid,
    /// Penahanan diminta berlaku sampai (minimal PB-07, ADR-014 butir 2).
    pub hold_until: OffsetDateTime,
    /// Butir yang diperiksa (1..=[`MAX_CHECK_ITEMS`]).
    pub items: Vec<CheckItem>,
}

impl AvailabilityRequest {
    pub(super) fn validate(&self) -> Result<(), OutboundError> {
        let ok = !self.items.is_empty()
            && self.items.len() <= MAX_CHECK_ITEMS
            && self.items.iter().all(|i| match i {
                CheckItem::Slot {
                    service_external_id,
                    slot_external_id,
                } => valid_external_id(service_external_id) && valid_external_id(slot_external_id),
                CheckItem::Product {
                    product_external_id,
                    quantity,
                } => valid_external_id(product_external_id) && *quantity >= 1,
            });
        if ok {
            Ok(())
        } else {
            Err(OutboundError::InvalidRequest)
        }
    }
}

/// Penahanan slot/stok di sistem rekanan (KEPUTUSAN-62: Ruang Sehat hanya menyimpan ID penahanan). Terikat ke rekanan
/// yang menerbitkannya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerHold {
    partner_id: Uuid,
    hold_id: String,
    expires_at: OffsetDateTime,
}

impl PartnerHold {
    /// Penahanan tersimpan milik pemanggil (misalnya baris pesanan yang menyimpan rekanan dan ID penahanan bersama).
    /// `None` bila ID penahanan tidak sah.
    pub fn restore(partner_id: Uuid, hold_id: &str, expires_at: OffsetDateTime) -> Option<Self> {
        valid_external_id(hold_id).then(|| Self {
            partner_id,
            hold_id: hold_id.to_string(),
            expires_at,
        })
    }

    /// Rekanan penerbit.
    pub fn partner_id(&self) -> Uuid {
        self.partner_id
    }

    /// ID penahanan di sistem rekanan.
    pub fn hold_id(&self) -> &str {
        &self.hold_id
    }

    /// Masa berlaku penahanan.
    pub fn expires_at(&self) -> OffsetDateTime {
        self.expires_at
    }
}

/// Jawaban rekanan per butir, urutan sama dengan permintaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemQuote {
    /// Butir tersedia.
    pub available: bool,
    /// Harga rekanan terbaru per unit (rupiah, bilangan bulat); wajib bila tersedia.
    pub unit_price_idr: Option<i64>,
}

/// Hasil pemeriksaan sebelum bayar. Perbandingan dengan nilai yang ditampilkan (AB-15) dilakukan pemanggil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvailabilityOutcome {
    /// Semua butir tersedia dan ditahan rekanan.
    Held {
        /// Penahanan.
        hold: PartnerHold,
        /// Harga terbaru per butir.
        quotes: Vec<ItemQuote>,
    },
    /// Sebagian atau semua butir tidak tersedia; tidak ada penahanan (KU-09).
    Unavailable {
        /// Jawaban per butir.
        quotes: Vec<ItemQuote>,
    },
}

/// Badan permintaan pemeriksaan (kontrak keluar v1).
#[derive(Serialize)]
pub(super) struct CheckBody<'a> {
    /// UUID teks.
    pub(super) event_id: String,
    pub(super) message_type: &'static str,
    /// RFC 3339.
    pub(super) sent_at: String,
    pub(super) data: CheckData<'a>,
}

#[derive(Serialize)]
pub(super) struct CheckData<'a> {
    /// RFC 3339.
    pub(super) hold_until: String,
    pub(super) items: Vec<CheckItemBody<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "item_type", rename_all = "snake_case")]
pub(super) enum CheckItemBody<'a> {
    Slot {
        service_external_id: &'a str,
        slot_external_id: &'a str,
        quantity: u32,
    },
    Product {
        product_external_id: &'a str,
        quantity: u32,
    },
}

impl<'a> From<&'a CheckItem> for CheckItemBody<'a> {
    fn from(i: &'a CheckItem) -> Self {
        match i {
            CheckItem::Slot {
                service_external_id,
                slot_external_id,
            } => Self::Slot {
                service_external_id,
                slot_external_id,
                quantity: 1,
            },
            CheckItem::Product {
                product_external_id,
                quantity,
            } => Self::Product {
                product_external_id,
                quantity: *quantity,
            },
        }
    }
}

#[derive(Deserialize)]
struct CheckReply {
    available: bool,
    hold_id: Option<String>,
    hold_expires_at: Option<String>,
    items: Vec<CheckReplyItem>,
}

#[derive(Deserialize)]
struct CheckReplyItem {
    available: bool,
    unit_price_idr: Option<i64>,
}

/// Waktu RFC 3339 untuk badan pesan; galat format = galat internal.
pub(super) fn rfc3339(t: OffsetDateTime) -> Result<String, OutboundError> {
    t.format(&Rfc3339).map_err(|_| OutboundError::Internal)
}

/// Batas atas harga per unit yang diterima (pengaman luapan, bukan aturan bisnis): 10^12 rupiah.
const MAX_UNIT_PRICE_IDR: i64 = 1_000_000_000_000;

/// Menafsirkan badan jawaban 200 rekanan. Penahanan wajib berlaku minimal sampai `hold_until` yang diminta (ADR-014
/// butir 2); jawaban yang menyimpang ditolak seluruhnya (gagal-tertutup → KU-08).
pub(super) fn parse_check_reply(
    partner_id: Uuid,
    request: &AvailabilityRequest,
    body: &[u8],
    now: OffsetDateTime,
) -> Result<AvailabilityOutcome, OutboundError> {
    let invalid = OutboundError::InvalidResponse { status: Some(200) };
    let reply: CheckReply = serde_json::from_slice(body).map_err(|_| invalid)?;
    if reply.items.len() != request.items.len() {
        return Err(invalid);
    }
    let mut quotes = Vec::with_capacity(reply.items.len());
    for item in &reply.items {
        if let Some(p) = item.unit_price_idr
            && !(0..=MAX_UNIT_PRICE_IDR).contains(&p)
        {
            return Err(invalid);
        }
        if item.available && item.unit_price_idr.is_none() {
            return Err(invalid);
        }
        quotes.push(ItemQuote {
            available: item.available,
            unit_price_idr: item.unit_price_idr,
        });
    }
    let all_available = quotes.iter().all(|q| q.available);
    if !reply.available {
        if reply.hold_id.is_some() || reply.hold_expires_at.is_some() {
            return Err(invalid);
        }
        return Ok(AvailabilityOutcome::Unavailable { quotes });
    }
    if !all_available {
        return Err(invalid);
    }
    let expires_at = reply
        .hold_expires_at
        .as_deref()
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .ok_or(invalid)?;
    if expires_at < request.hold_until || expires_at <= now {
        return Err(invalid);
    }
    let hold = reply
        .hold_id
        .as_deref()
        .and_then(|id| PartnerHold::restore(partner_id, id, expires_at))
        .ok_or(invalid)?;
    Ok(AvailabilityOutcome::Held { hold, quotes })
}

/// Satu pengiriman webhook (dibangun pekerja dari baris outbox dan isi yang disusun saat pengiriman).
pub struct Delivery {
    /// ID pesan (sama di setiap percobaan).
    pub event_id: Uuid,
    /// Rekanan tujuan.
    pub partner_id: Uuid,
    /// Jenis pesan.
    pub message_type: OutboundMessageType,
    /// Waktu kejadian.
    pub occurred_at: OffsetDateTime,
    /// Nomor percobaan (dimulai 1).
    pub attempt_no: i16,
    /// ID korelasi.
    pub correlation_id: CorrelationId,
    /// Isi `data` (dapat memuat data pribadi minimal; tidak pernah dicetak).
    pub data: Sensitive<Value>,
}

impl fmt::Debug for Delivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Delivery")
            .field("event_id", &self.event_id)
            .field("partner_id", &self.partner_id)
            .field("message_type", &self.message_type)
            .field("attempt_no", &self.attempt_no)
            .finish_non_exhaustive()
    }
}

/// Badan webhook (kontrak keluar v1): `data` per jenis pesan ditetapkan story pemakainya (L-08 untuk data penerima).
#[derive(Serialize)]
pub(super) struct WebhookBody<'a> {
    /// UUID teks.
    pub(super) event_id: String,
    pub(super) message_type: &'static str,
    /// RFC 3339.
    pub(super) occurred_at: String,
    pub(super) data: &'a Value,
}

/// Badan setiap webhook partner-v1 (bagian `webhooks` `openapi/partner-v1.json`, TD-1321). Hanya untuk dokumentasi
/// skema: badan yang dikirim dibangun [`WebhookBody`]; test `webhook_envelope_schema_matches_the_sent_body` menjaga
/// field keduanya sama.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PartnerWebhookEnvelope {
    /// ID pesan (UUID). Sama di setiap percobaan ulang dan sama dengan header `idempotency-key`; penerima tidak
    /// memproses ulang `event_id` yang sudah diterima.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub event_id: String,
    /// Jenis pesan: `order_paid`, `order_scheduled`, `order_rescheduled`, atau `order_cancelled`.
    #[schema(example = "order_paid")]
    pub message_type: String,
    /// Waktu pesan dibuat di Ruang Sehat (RFC 3339); sama di setiap percobaan ulang.
    #[schema(format = DateTime, example = "2027-02-27T03:00:00Z")]
    pub occurred_at: String,
    /// Isi per jenis pesan (lihat setiap webhook).
    #[schema(value_type = Object)]
    pub data: Value,
}

/// Bukti rekanan menerima webhook (2xx).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryReceipt {
    /// Status HTTP rekanan.
    pub http_status: u16,
}

/// Future hasil port keluar.
pub type OutboundFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, OutboundError>> + Send + 'a>>;

/// Port keluar ke sistem rekanan (ADR-014 butir 2). Adaptor produksi: HTTPS bertanda tangan ke endpoint terdaftar
/// rekanan (`api::HttpsPartnerOutbound`). Adaptor palsu hanya ada di test.
pub trait PartnerOutboundPort: Send + Sync {
    /// Pemeriksaan harga dan ketersediaan sekaligus penahanan, sinkron, batas 5 detik tanpa percobaan ulang (ADR-014
    /// butir 5). Gagal apa pun = KU-08 di pemanggil, tanpa pembayaran.
    fn check_availability<'a>(
        &'a self,
        partner_id: Uuid,
        request: &'a AvailabilityRequest,
        correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, AvailabilityOutcome>;

    /// Mengirim pesanan terbayar (US-1403 AC1). Dipanggil pekerja outbox.
    fn send_order<'a>(&'a self, delivery: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt>;

    /// Mengirim pembatalan (US-1403 AC3). Dipanggil pekerja outbox.
    fn send_cancellation<'a>(
        &'a self,
        delivery: &'a Delivery,
    ) -> OutboundFuture<'a, DeliveryReceipt>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn key() -> HmacSha256Key {
        let mut k = [0u8; 32];
        crypto::fill_random(&mut k).unwrap();
        HmacSha256Key::new(&k).unwrap()
    }

    // trace: TD-1321 (skema badan webhook di partner-v1 = badan yang dikirim)
    #[test]
    fn webhook_envelope_schema_matches_the_sent_body() {
        let data = serde_json::json!({});
        let sent = serde_json::to_value(WebhookBody {
            event_id: "e".into(),
            message_type: OutboundMessageType::OrderPaid.as_str(),
            occurred_at: "t".into(),
            data: &data,
        })
        .unwrap();
        let documented = serde_json::to_value(PartnerWebhookEnvelope {
            event_id: "e".into(),
            message_type: OutboundMessageType::OrderPaid.as_str().into(),
            occurred_at: "t".into(),
            data: data.clone(),
        })
        .unwrap();
        assert_eq!(sent, documented);
    }

    #[test]
    fn signature_round_trips_and_rejects_tampering_staleness_and_other_keys() {
        let k = key();
        let now = datetime!(2027-03-01 08:00:00 UTC);
        let ts = now.unix_timestamp();
        let body = br#"{"event_id":"x"}"#;
        let sig = signature_header(&k, ts, body);
        assert!(sig.starts_with("v1=") && sig.len() == 3 + 64);
        let t = ts.to_string();
        assert_eq!(verify_signature(&k, &t, &sig, body, now), Ok(()));
        // Masih segar di batas 5 menit, basi setelahnya.
        assert_eq!(
            verify_signature(&k, &t, &sig, body, now + time::Duration::minutes(5)),
            Ok(())
        );
        assert_eq!(
            verify_signature(&k, &t, &sig, body, now + time::Duration::seconds(301)),
            Err(SignatureRejection::Stale)
        );
        assert_eq!(
            verify_signature(&k, &t, &sig, body, now - time::Duration::seconds(301)),
            Err(SignatureRejection::Stale)
        );
        // Badan diubah, stempel diubah, kunci lain, header rusak.
        assert_eq!(
            verify_signature(&k, &t, &sig, br#"{"event_id":"y"}"#, now),
            Err(SignatureRejection::BadSignature)
        );
        assert_eq!(
            verify_signature(&k, &(ts - 1).to_string(), &sig, body, now),
            Err(SignatureRejection::BadSignature)
        );
        assert_eq!(
            verify_signature(&key(), &t, &sig, body, now),
            Err(SignatureRejection::BadSignature)
        );
        for bad in ["", "v1=", "v2=00", &sig[3..], &sig.to_uppercase()] {
            assert_eq!(
                verify_signature(&k, &t, bad, body, now),
                Err(SignatureRejection::BadSignature),
                "{bad}"
            );
        }
        for bad in ["", "-1", "1.5", "abc", "9999999999999"] {
            assert_eq!(
                verify_signature(&k, bad, &sig, body, now),
                Err(SignatureRejection::MalformedTimestamp)
            );
        }
    }

    #[test]
    fn signature_matches_independent_hmac_vector() {
        // RFC 4231 test case 2 sebagai pemeriksa HMAC-SHA256 dasar lewat kunci eksternal (bahan = "<ts>.<badan>").
        let k = HmacSha256Key::for_external_secret(b"Jefe").unwrap();
        assert_eq!(
            hex(&k.sign(b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            signing_input(1_700_000_000, b"{}"),
            b"1700000000.{}".to_vec()
        );
    }

    #[test]
    fn endpoint_urls_require_https_and_reject_ambiguous_forms() {
        let u = parse_endpoint_url("https://API.Rekanan.example:8443/rs/webhook?v=1").unwrap();
        assert_eq!(u.host, "api.rekanan.example");
        assert_eq!(u.port, 8443);
        assert_eq!(u.path_and_query, "/rs/webhook?v=1");
        let d = parse_endpoint_url("https://rekanan.example").unwrap();
        assert_eq!((d.port, d.path_and_query.as_str()), (443, "/"));
        let v6 = parse_endpoint_url("https://[2400:cb00::1]/x").unwrap();
        assert_eq!(v6.host, "2400:cb00::1");
        for bad in [
            "http://rekanan.example/x",
            "HTTPS://rekanan.example/x",
            "ftp://rekanan.example",
            "https://user:pw@rekanan.example/",
            "https://rekanan.example/#frag",
            "https://rekanan.example/a b",
            "https://rekanan.example:0/",
            "https:///x",
            "https://reka_nan.example/",
            "https://[::1/",
            "https://rekanan.example\\@evil.example/",
            "https://rekanan.example/\u{0}",
            "//rekanan.example/",
        ] {
            assert_eq!(
                parse_endpoint_url(bad),
                Err(OutboundError::EgressRefused),
                "{bad}"
            );
        }
        assert!(parse_endpoint_url(&format!("https://r.example/{}", "a".repeat(2048))).is_err());
    }

    #[test]
    fn only_public_addresses_are_allowed() {
        for ip in [
            "127.0.0.1",
            "127.255.255.254",
            "0.0.0.0",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.100.200",
            "100.64.0.1",
            "192.0.0.10",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "239.1.1.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "64:ff9b::a9fe:a9fe",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "2001::1",
            "2002:a9fe:a9fe::1",
            "3fff::1",
            "100::1",
        ] {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip} harus ditolak");
        }
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "103.10.20.30",
            "172.32.0.1",
            "2400:cb00::1",
            "2a00:1450::1",
        ] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip} harus publik");
        }
    }

    fn request(items: Vec<CheckItem>) -> AvailabilityRequest {
        AvailabilityRequest {
            request_id: foundation::new_id(),
            hold_until: datetime!(2027-03-01 08:30:00 UTC),
            items,
        }
    }

    fn slot() -> CheckItem {
        CheckItem::Slot {
            service_external_id: "svc-1".into(),
            slot_external_id: "slot-1".into(),
        }
    }

    #[test]
    fn check_requests_are_validated() {
        assert_eq!(request(vec![slot()]).validate(), Ok(()));
        assert_eq!(
            request(vec![]).validate(),
            Err(OutboundError::InvalidRequest)
        );
        let bad = CheckItem::Product {
            product_external_id: "p/1".into(),
            quantity: 1,
        };
        assert_eq!(
            request(vec![bad]).validate(),
            Err(OutboundError::InvalidRequest)
        );
        let zero = CheckItem::Product {
            product_external_id: "p-1".into(),
            quantity: 0,
        };
        assert_eq!(
            request(vec![zero]).validate(),
            Err(OutboundError::InvalidRequest)
        );
        assert_eq!(
            request(vec![slot(); MAX_CHECK_ITEMS + 1]).validate(),
            Err(OutboundError::InvalidRequest)
        );
    }

    #[test]
    fn check_replies_follow_the_contract_or_are_rejected_whole() {
        let partner = foundation::new_id();
        let now = datetime!(2027-03-01 08:00:00 UTC);
        let req = request(vec![slot()]);
        let held = parse_check_reply(
            partner,
            &req,
            br#"{"available":true,"hold_id":"H-1","hold_expires_at":"2027-03-01T15:30:00+07:00","items":[{"available":true,"unit_price_idr":150000}]}"#,
            now,
        )
        .unwrap();
        let AvailabilityOutcome::Held { hold, quotes } = held else {
            panic!("harus ditahan");
        };
        assert_eq!((hold.partner_id(), hold.hold_id()), (partner, "H-1"));
        assert_eq!(quotes[0].unit_price_idr, Some(150_000));
        assert_eq!(
            parse_check_reply(
                partner,
                &req,
                br#"{"available":false,"items":[{"available":false}]}"#,
                now
            ),
            Ok(AvailabilityOutcome::Unavailable {
                quotes: vec![ItemQuote {
                    available: false,
                    unit_price_idr: None
                }]
            })
        );
        let invalid = Err(OutboundError::InvalidResponse { status: Some(200) });
        for bad in [
            &b"bukan json"[..],
            br#"{"available":true,"hold_id":"H-1","hold_expires_at":"2027-03-01T08:29:59Z","items":[{"available":true,"unit_price_idr":1}]}"#,
            br#"{"available":true,"hold_expires_at":"2027-03-01T09:00:00Z","items":[{"available":true,"unit_price_idr":1}]}"#,
            br#"{"available":true,"hold_id":"H/1","hold_expires_at":"2027-03-01T09:00:00Z","items":[{"available":true,"unit_price_idr":1}]}"#,
            br#"{"available":true,"hold_id":"H-1","hold_expires_at":"2027-03-01T09:00:00Z","items":[{"available":true}]}"#,
            br#"{"available":true,"hold_id":"H-1","hold_expires_at":"2027-03-01T09:00:00Z","items":[{"available":true,"unit_price_idr":-1}]}"#,
            br#"{"available":true,"hold_id":"H-1","hold_expires_at":"2027-03-01T09:00:00Z","items":[]}"#,
            br#"{"available":true,"hold_id":"H-1","hold_expires_at":"2027-03-01T09:00:00Z","items":[{"available":false,"unit_price_idr":1}]}"#,
            br#"{"available":false,"hold_id":"H-1","items":[{"available":false}]}"#,
        ] {
            assert_eq!(parse_check_reply(partner, &req, bad, now), invalid);
        }
    }

    #[test]
    fn errors_map_to_ku08_codes_without_new_module_codes() {
        assert_eq!(
            OutboundError::Timeout { transmitted: true }
                .response_code()
                .as_str(),
            "4001"
        );
        assert_eq!(
            OutboundError::Rejected { status: 500 }
                .response_code()
                .as_str(),
            "4002"
        );
        assert_eq!(
            OutboundError::EgressRefused.response_code().as_str(),
            "4002"
        );
        assert_eq!(
            OutboundError::NotConfigured.response_code().as_str(),
            "9003"
        );
        assert!(!OutboundError::EgressRefused.transmitted());
        assert!(!OutboundError::Unreachable.transmitted());
        assert!(OutboundError::Rejected { status: 400 }.transmitted());
    }
}
