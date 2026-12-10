//! Adaptor DOKU, bagian verifikasi notifikasi HTTP non-SNAP (US-802 slice 1; DOKU = kandidat utama payment
//! gateway, `[USER] T5-Q3`, final menunggu PT-36). Pembuatan pembayaran DOKU Checkout menyusul di slice 3.
//!
//! Mekanisme menurut dokumentasi resmi DOKU (dibuka 2026-12-01):
//! - Header notifikasi `Client-Id`, `Request-Id` (string acak unik maks. 128 karakter dari DOKU "to make sure
//!   no duplicate notification"), `Request-Timestamp` (UTC ISO 8601), `Signature` `[SRC-1121]`.
//! - Komponen tanda tangan, satu per baris dipisah `\n` tanpa `\n` di akhir: `Client-Id:…`, `Request-Id:…`,
//!   `Request-Timestamp:…`, `Request-Target:<path Notification URL merchant>`, `Digest:<base64(SHA-256(badan
//!   JSON))>`; `Signature` = `HMACSHA256=` + base64(HMAC-SHA256(Secret Key, komponen)) `[SRC-1120]`
//!   `[SRC-1122]`.
//! - `transaction.status` bernilai `SUCCESS` atau `FAILED`; integrasi Checkout wajib mengabaikan `FAILED`
//!   (pasien dapat berganti metode). Notifikasi dapat diterima lebih dari sekali, sehingga pemrosesan wajib
//!   idempoten. Badan diurai tidak ketat (field baru dapat muncul) `[SRC-1120]`.
//! - Field kartu: `transaction.type` (`SALE`, `INSTALLMENT`, `AUTHORIZE`, `MOTO`; sampel juga `CAPTURE`),
//!   notifikasi void/refund memakai status `VOIDED`/`REFUNDED` `[SRC-1121]`.
//! - Percobaan ulang DOKU: 3 kali, 30 menit, 6 jam, dan 12 jam dari percobaan awal `[SRC-1123]`.
//!
//! `[TIDAK DIKETAHUI]` (TD-125): apakah percobaan ulang DOKU memakai `Request-Id` dan `Request-Timestamp` yang
//! sama dengan kiriman awal. Karena itu jendela kesegaran default mencakup jadwal percobaan ulang 12 jam
//! (KEPUTUSAN-696, [`FreshnessWindow`]), dan perlindungan replay utama adalah keunikan
//! `gateway_event_id` + idempotensi penerimaan dana, bukan stempel waktu.

use super::gateway::{
    NotificationKind, NotificationRejection, NotificationRequest, NotificationVerifier,
    VerifiedNotification,
};
use super::json_text::object_members;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::{HmacSha256Key, constant_time_eq, sha256};
use foundation::{Idr, Sensitive};
use serde_json::{Map, Value as Json};
use std::fmt;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

/// Kode penyedia (awalan `gateway_event_id`, KEPUTUSAN-694).
pub const PROVIDER: &str = "doku";

/// Batas ukuran badan notifikasi (KEPUTUSAN-693): sampel terbesar di dokumentasi DOKU (kartu dengan
/// `line_items`) di bawah 4 KiB; 64 KiB memberi ruang `line_items` panjang tanpa membuka penguraian JSON
/// besar dari pengirim yang belum terverifikasi (digest dihitung sebelum penguraian).
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// Panjang maksimum `Request-Id` menurut DOKU `[SRC-1121]`.
const MAX_REQUEST_ID_CHARS: usize = 128;
/// Panjang maksimum header lain yang dipakai komponen tanda tangan (pertahanan; nilai DOKU jauh lebih pendek).
const MAX_HEADER_CHARS: usize = 256;
/// Panjang maksimum teks field daftar izin (`order.invoice_number` DOKU maks. 64, `[SRC-1124]`).
const MAX_FIELD_CHARS: usize = 128;
/// Awalan algoritma di header `Signature` `[SRC-1122]`.
const SIGNATURE_PREFIX: &str = "HMACSHA256=";

/// Jendela kesegaran `Request-Timestamp` (KEPUTUSAN-696, lihat dokumentasi modul): stempel waktu lebih tua
/// dari `max_age` atau lebih jauh di depan jam server dari `max_future_skew` ditolak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreshnessWindow {
    /// Umur maksimum.
    pub max_age: Duration,
    /// Selisih jam maksimum ke depan.
    pub max_future_skew: Duration,
}

impl Default for FreshnessWindow {
    /// 13 jam ke belakang (jadwal percobaan ulang DOKU sampai 12 jam dari kiriman awal `[SRC-1123]` + 1 jam
    /// kelonggaran, karena TD-125 belum terjawab) dan 5 menit ke depan untuk selisih jam (KEPUTUSAN-696).
    fn default() -> Self {
        Self {
            max_age: Duration::hours(13),
            max_future_skew: Duration::minutes(5),
        }
    }
}

/// Konfigurasi verifikasi notifikasi DOKU. Rahasia hanya dari OpenBao/variabel lingkungan (coding-standards
/// §6); perakitan dari konfigurasi proses menyusul bersama endpoint (slice 2, TD-126).
pub struct DokuNotificationConfig {
    /// `Client-Id` merchant Ruang Sehat di DOKU.
    pub client_id: String,
    /// Secret Key dari DOKU Back Office.
    pub secret_key: Sensitive<String>,
    /// Path `Notification URL` yang didaftarkan di DOKU (komponen `Request-Target`), misalnya
    /// `/v1/payment-gateway/doku/notifications`. Diambil dari konfigurasi, bukan dari permintaan.
    pub notification_path: String,
    /// Jendela kesegaran.
    pub freshness: FreshnessWindow,
}

impl fmt::Debug for DokuNotificationConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DokuNotificationConfig")
            .field("client_id", &self.client_id)
            .field("secret_key", &"[REDACTED]")
            .field("notification_path", &self.notification_path)
            .field("freshness", &self.freshness)
            .finish()
    }
}

/// Konfigurasi DOKU tidak valid (pesan statis, tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DokuConfigError {
    /// `client_id` kosong atau memuat karakter kendali.
    ClientId,
    /// Secret Key kosong.
    SecretKey,
    /// Path notifikasi bukan path absolut tanpa query/karakter kendali.
    NotificationPath,
    /// Jendela kesegaran negatif.
    Freshness,
}

impl fmt::Display for DokuConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ClientId => "client_id DOKU tidak valid",
            Self::SecretKey => "secret key DOKU kosong",
            Self::NotificationPath => "path notifikasi DOKU tidak valid",
            Self::Freshness => "jendela kesegaran notifikasi DOKU tidak valid",
        })
    }
}

/// Verifikator notifikasi HTTP DOKU non-SNAP.
pub struct DokuNotificationVerifier {
    client_id: String,
    key: HmacSha256Key,
    notification_path: String,
    freshness: FreshnessWindow,
}

impl fmt::Debug for DokuNotificationVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DokuNotificationVerifier")
            .field("client_id", &self.client_id)
            .field("notification_path", &self.notification_path)
            .finish_non_exhaustive()
    }
}

impl DokuNotificationVerifier {
    /// Membuat verifikator; gagal cepat bila konfigurasi tidak valid.
    pub fn new(config: DokuNotificationConfig) -> Result<Self, DokuConfigError> {
        if !header_value_ok(&config.client_id, MAX_HEADER_CHARS) {
            return Err(DokuConfigError::ClientId);
        }
        let key = HmacSha256Key::for_external_secret(config.secret_key.expose().as_bytes())
            .map_err(|_| DokuConfigError::SecretKey)?;
        let path = &config.notification_path;
        if !path.starts_with('/')
            || path.contains('?')
            || path.contains('#')
            || !header_value_ok(path, MAX_HEADER_CHARS)
        {
            return Err(DokuConfigError::NotificationPath);
        }
        if config.freshness.max_age.is_negative() || config.freshness.max_future_skew.is_negative()
        {
            return Err(DokuConfigError::Freshness);
        }
        Ok(Self {
            client_id: config.client_id,
            key,
            notification_path: config.notification_path,
            freshness: config.freshness,
        })
    }

    /// Komponen tanda tangan `[SRC-1122]`.
    fn component(&self, request_id: &str, timestamp: &str, body: &[u8]) -> String {
        let digest = STANDARD.encode(sha256(body));
        format!(
            "Client-Id:{}\nRequest-Id:{}\nRequest-Timestamp:{}\nRequest-Target:{}\nDigest:{}",
            self.client_id, request_id, timestamp, self.notification_path, digest
        )
    }
}

/// Nilai header yang boleh masuk komponen tanda tangan: tidak kosong, tidak terlalu panjang, ASCII tampak
/// atau spasi saja (tanpa CR/LF yang dapat menggeser baris komponen).
pub(super) fn header_value_ok(value: &str, max_chars: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_chars
        && value.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
}

fn required_header(value: Option<&str>, max_chars: usize) -> Result<&str, NotificationRejection> {
    value
        .filter(|v| header_value_ok(v, max_chars))
        .ok_or(NotificationRejection::MissingOrInvalidHeader)
}

impl NotificationVerifier for DokuNotificationVerifier {
    fn provider(&self) -> &'static str {
        PROVIDER
    }

    fn authenticate(
        &self,
        request: NotificationRequest<'_>,
        now: OffsetDateTime,
    ) -> Result<VerifiedNotification, NotificationRejection> {
        if request.body.len() > MAX_BODY_BYTES {
            return Err(NotificationRejection::BodyTooLarge);
        }
        let h = request.headers;
        let client_id = required_header(h.client_id.as_deref(), MAX_HEADER_CHARS)?;
        let request_id = required_header(h.request_id.as_deref(), MAX_REQUEST_ID_CHARS)?;
        let timestamp = required_header(h.request_timestamp.as_deref(), MAX_HEADER_CHARS)?;
        let signature = required_header(
            h.signature.as_ref().map(|s| s.expose().as_str()),
            MAX_HEADER_CHARS,
        )?;
        if client_id != self.client_id {
            return Err(NotificationRejection::UnknownClient);
        }
        let tag = signature
            .strip_prefix(SIGNATURE_PREFIX)
            .and_then(|b64| STANDARD.decode(b64).ok())
            .ok_or(NotificationRejection::MalformedSignature)?;
        let component = self.component(request_id, timestamp, request.body);
        // Perbandingan waktu-konstan dari crate crypto (coding-standards §5.6); panjang tag bukan rahasia.
        let expected = self.key.sign(component.as_bytes());
        if !constant_time_eq(&expected, &tag) {
            return Err(NotificationRejection::InvalidSignature);
        }

        // Stempel waktu dinilai setelah tanda tangan: nilainya ikut ditandatangani, sehingga pengirim tanpa
        // Secret Key tidak dapat menyegarkannya.
        let sent_at = OffsetDateTime::parse(timestamp, &Rfc3339)
            .map_err(|_| NotificationRejection::MalformedTimestamp)?;
        let age = now - sent_at;
        if age > self.freshness.max_age || -age > self.freshness.max_future_skew {
            return Err(NotificationRejection::StaleTimestamp);
        }

        Ok(normalize(request_id, request.body))
    }
}

/// Field daftar izin (KEPUTUSAN-693): jalur di badan DOKU → kunci di `payload_sanitized`. Data pembayar
/// (`customer.*`), nomor kartu tersamar, nomor VA, ID e-wallet, dan field lain **tidak** disimpan.
const ALLOWED_TEXT_FIELDS: &[(&str, &str, &str)] = &[
    ("order", "invoice_number", "order_invoice_number"),
    ("transaction", "type", "transaction_type"),
    ("transaction", "status", "transaction_status"),
    ("transaction", "date", "transaction_date"),
    (
        "transaction",
        "original_request_id",
        "transaction_original_request_id",
    ),
    ("service", "id", "service_id"),
    ("acquirer", "id", "acquirer_id"),
    ("channel", "id", "channel_id"),
];

/// Panjang maksimum `order.invoice_number` `[SRC-1124]`.
const MAX_INVOICE_CHARS: usize = 64;

/// Field penentu pencocokan dan jenis: cacat di salah satunya membuat notifikasi `unrecognized`.
const DECISIVE: &[&str] = &[
    "order_invoice_number",
    "order_amount",
    "transaction_type",
    "transaction_status",
];

pub(super) type Members<'a> = Vec<(String, &'a str)>;

/// Nilai mentah satu kunci; kunci ganda = cacat (`Err`), karena pembaca berbeda dapat memilih nilai berbeda.
fn unique<'a>(members: &Members<'a>, key: &str) -> Result<Option<&'a str>, ()> {
    let mut found = members.iter().filter(|(k, _)| k == key).map(|(_, v)| *v);
    let first = found.next();
    if found.next().is_some() {
        return Err(());
    }
    Ok(first)
}

/// Nilai mentah `parent.child`. Induk yang ada tetapi bukan objek = cacat; induk `null` = tidak ada.
pub(super) fn raw_field<'a>(
    root: &Members<'a>,
    parent: &str,
    child: &str,
) -> Result<Option<&'a str>, ()> {
    match unique(root, parent)? {
        None | Some("null") => Ok(None),
        Some(raw) => unique(&object_members(raw).ok_or(())?, child),
    }
}

/// Teks yang aman disimpan: tidak kosong, terbatas, tanpa karakter kendali (NUL ditolak PostgreSQL), dan bukan
/// deret angka berbentuk nomor kartu (13-19 angka tanpa huruf).
pub(super) fn safe_text(raw: &str) -> Result<String, ()> {
    let text = serde_json::from_str::<String>(raw).map_err(|_| ())?;
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let card_like = (13..=19).contains(&digits) && !text.chars().any(char::is_alphabetic);
    if text.is_empty()
        || text.chars().count() > MAX_FIELD_CHARS
        || text.chars().any(char::is_control)
        || card_like
    {
        return Err(());
    }
    Ok(text)
}

/// Pola nomor invoice: `[A-Za-z0-9._-]`, maks. 64 (nomor ini dibuat Ruang Sehat).
fn invoice_ok(text: &str) -> bool {
    text.len() <= MAX_INVOICE_CHARS
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Nominal Rupiah dari **teks angka asli** (tidak lewat `f64`): bilangan bulat, atau desimal yang pecahannya
/// persis nol (sampel QRIS `20000.00` `[SRC-1121]`). Negatif, eksponen, teks, dan di luar `i64` ditolak.
pub(super) fn parse_amount(raw: &str) -> Result<Idr, ()> {
    let (whole, fraction) = match raw.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (raw, None),
    };
    let digits_only = !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit());
    let zero_fraction = fraction.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b == b'0'));
    if !digits_only || !zero_fraction {
        return Err(());
    }
    whole.parse::<i64>().map(Idr::new).map_err(|_| ())
}

/// Jenis notifikasi (KEPUTUSAN-692, gagal-tertutup): `SUCCESS` hanya dianggap pembayaran berhasil bila
/// `transaction.type` tidak ada atau `SALE`. Capture/authorize/cicilan/MOTO, void, refund, kedaluwarsa, dan
/// status lain menjadi `unrecognized` (disimpan, tidak pernah mengonfirmasi pesanan).
fn kind_of(status: Option<&str>, tx_type: Option<&str>) -> NotificationKind {
    let sale = matches!(tx_type, None | Some("SALE"));
    match (status, sale) {
        (Some("SUCCESS"), true) => NotificationKind::PaymentSucceeded,
        (Some("FAILED"), true) => NotificationKind::PaymentFailed,
        _ => NotificationKind::Unrecognized,
    }
}

/// Menormalkan badan ber-HMAC sah. Tidak pernah gagal: bagian yang tidak terbaca tidak disalin, dicatat di
/// `defects`, dan buktinya tetap tersimpan (KEPUTUSAN-692, KEPUTUSAN-693). Cacat di field penentu tidak pernah
/// menghasilkan pembayaran berhasil.
fn normalize(request_id: &str, body: &[u8]) -> VerifiedNotification {
    let mut n = VerifiedNotification {
        gateway_event_id: format!("{PROVIDER}:{request_id}"),
        kind: NotificationKind::Unrecognized,
        gateway_payment_ref: None,
        amount: None,
        occurred_at: None,
        payload_sanitized: Map::new(),
        defects: Vec::new(),
    };
    let root = std::str::from_utf8(body)
        .ok()
        .filter(|t| serde_json::from_str::<Json>(t).is_ok())
        .and_then(object_members);
    let Some(root) = root else {
        n.defects.push("body");
        return n;
    };

    for (parent, child, key) in ALLOWED_TEXT_FIELDS.iter().copied() {
        let decisive = DECISIVE.contains(&key);
        let value = match raw_field(&root, parent, child) {
            // `null` pada field penentu bukan "tidak ada": jenis yang rusak tidak boleh dianggap SALE.
            Ok(Some("null")) if !decisive => Ok(None),
            Ok(Some(raw)) => safe_text(raw).map(Some),
            Ok(None) => Ok(None),
            Err(()) => Err(()),
        };
        match value {
            Ok(Some(v)) if key != "order_invoice_number" || invoice_ok(&v) => {
                n.payload_sanitized.insert(key.to_owned(), Json::String(v));
            }
            Ok(None) => {}
            Ok(Some(_)) | Err(()) => n.defects.push(key),
        }
    }
    match raw_field(&root, "order", "amount") {
        Ok(None) => {}
        Ok(Some(raw)) if parse_amount(raw).is_ok() => n.amount = parse_amount(raw).ok(),
        Ok(Some(_)) | Err(()) => n.defects.push("order_amount"),
    }
    if let Some(a) = n.amount {
        n.payload_sanitized
            .insert("order_amount".to_owned(), Json::from(a.get()));
    }

    let text = |key: &str| n.payload_sanitized.get(key).and_then(Json::as_str);
    n.gateway_payment_ref = text("order_invoice_number").map(str::to_owned);
    // Tanggal tanpa zona waktu (sampel Direct Debit `[SRC-1121]`) tidak ditebak; teksnya tetap di payload.
    n.occurred_at = text("transaction_date").and_then(|d| OffsetDateTime::parse(d, &Rfc3339).ok());
    let kind = kind_of(text("transaction_status"), text("transaction_type"));

    if n.defects.iter().any(|d| DECISIVE.contains(d)) {
        return n;
    }
    // Pembayaran berhasil tanpa referensi atau nominal tidak dapat dicocokkan ke percobaan mana pun.
    if kind == NotificationKind::PaymentSucceeded
        && (n.gateway_payment_ref.is_none() || n.amount.is_none())
    {
        n.defects.push("incomplete_success");
        return n;
    }
    n.kind = kind;
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::payment::gateway::NotificationHeaders;
    use time::macros::datetime;

    const CLIENT: &str = "MCH-0001-10791114622547";
    const SECRET: &str = "SK-sintetis-uji-bukan-rahasia-asli";
    const PATH: &str = "/payments/notifications";
    const NOW: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);
    const TS: &str = "2027-01-10T02:59:30Z";

    fn verifier() -> DokuNotificationVerifier {
        DokuNotificationVerifier::new(DokuNotificationConfig {
            client_id: CLIENT.into(),
            secret_key: Sensitive::new(SECRET.into()),
            notification_path: PATH.into(),
            freshness: FreshnessWindow::default(),
        })
        .unwrap()
    }

    /// Tanda tangan dihitung terpisah dari kode yang diuji: komponen ditulis ulang di sini mengikuti
    /// dokumentasi, HMAC dari crate crypto.
    fn sign(
        secret: &str,
        client: &str,
        request_id: &str,
        ts: &str,
        path: &str,
        body: &[u8],
    ) -> String {
        let digest = STANDARD.encode(sha256(body));
        let component = [
            format!("Client-Id:{client}"),
            format!("Request-Id:{request_id}"),
            format!("Request-Timestamp:{ts}"),
            format!("Request-Target:{path}"),
            format!("Digest:{digest}"),
        ]
        .join("\n");
        let key = HmacSha256Key::for_external_secret(secret.as_bytes()).unwrap();
        format!(
            "HMACSHA256={}",
            STANDARD.encode(key.sign(component.as_bytes()))
        )
    }

    fn headers(request_id: &str, ts: &str, signature: String) -> NotificationHeaders {
        NotificationHeaders {
            client_id: Some(CLIENT.into()),
            request_id: Some(request_id.into()),
            request_timestamp: Some(ts.into()),
            signature: Some(Sensitive::new(signature)),
        }
    }

    fn signed(body: &[u8]) -> NotificationHeaders {
        headers("req-1", TS, sign(SECRET, CLIENT, "req-1", TS, PATH, body))
    }

    fn check(
        h: &NotificationHeaders,
        body: &[u8],
    ) -> Result<VerifiedNotification, NotificationRejection> {
        verifier().authenticate(NotificationRequest { headers: h, body }, NOW)
    }

    /// Badan sampel kartu dari dokumentasi DOKU `[SRC-1121]` (data pembayar sintetis dari sampel).
    const CARD_SUCCESS: &str = r#"{
      "order": {"invoice_number": "INV-1781838439", "amount": 102},
      "customer": {"name": "Pembayar Sintetis", "email": "pembayar.sintetis@example.test"},
      "transaction": {"type": "SALE", "status": "SUCCESS", "date": "2026-06-19T03:15:26Z",
                      "original_request_id": "a0a0a00a-a000-0000-0a00-000000a009aa"},
      "service": {"id": "CREDIT_CARD"}, "acquirer": {"id": "BANK_CIMB"},
      "channel": {"id": "CREDIT_CARD", "name": "Credit Card"},
      "card_payment": {"masked_card_number": "000000******0000", "approval_code": "000015",
                       "cardholder_name": "Pembayar Sintetis"},
      "virtual_account_info": {"virtual_account_number": "0000000000000005"}
    }"#;

    // trace: US-802 AC2
    #[test]
    fn valid_notification_is_verified_and_normalized() {
        let body = CARD_SUCCESS.as_bytes();
        let n = check(&signed(body), body).unwrap();
        assert_eq!(n.gateway_event_id, "doku:req-1");
        assert_eq!(n.kind, NotificationKind::PaymentSucceeded);
        assert_eq!(n.gateway_payment_ref.as_deref(), Some("INV-1781838439"));
        assert_eq!(n.amount, Some(Idr::new(102)));
        assert_eq!(n.occurred_at, Some(datetime!(2026-06-19 03:15:26 UTC)));
    }

    #[test]
    fn payer_card_and_account_data_never_reach_the_sanitized_payload() {
        let body = CARD_SUCCESS.as_bytes();
        let n = check(&signed(body), body).unwrap();
        let stored = serde_json::to_string(&n.payload_sanitized).unwrap();
        for forbidden in [
            "Pembayar Sintetis",
            "pembayar.sintetis@example.test",
            "000000******",
            "******0000",
            "000015",
            "0000000000000005",
            "customer",
            "card",
            "virtual_account",
        ] {
            assert!(!stored.contains(forbidden), "{forbidden} bocor: {stored}");
        }
        let keys: Vec<&str> = n.payload_sanitized.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "acquirer_id",
                "channel_id",
                "order_amount",
                "order_invoice_number",
                "service_id",
                "transaction_date",
                "transaction_original_request_id",
                "transaction_status",
                "transaction_type",
            ]
        );
    }

    #[test]
    fn tampered_body_is_rejected() {
        let body = CARD_SUCCESS.as_bytes();
        let h = signed(body);
        let tampered = CARD_SUCCESS.replace("\"amount\": 102", "\"amount\": 1");
        assert_eq!(
            check(&h, tampered.as_bytes()),
            Err(NotificationRejection::InvalidSignature)
        );
        // Spasi tambahan pun mengubah digest: badan diverifikasi byte demi byte.
        let reformatted = format!("{CARD_SUCCESS} ");
        assert_eq!(
            check(&h, reformatted.as_bytes()),
            Err(NotificationRejection::InvalidSignature)
        );
    }

    #[test]
    fn signature_with_other_secret_path_or_request_id_is_rejected() {
        let body = CARD_SUCCESS.as_bytes();
        let cases = [
            sign("SK-rahasia-lain", CLIENT, "req-1", TS, PATH, body),
            sign(SECRET, CLIENT, "req-1", TS, "/lain", body),
            sign(SECRET, CLIENT, "req-2", TS, PATH, body),
            sign(SECRET, CLIENT, "req-1", "2027-01-10T02:59:31Z", PATH, body),
        ];
        for s in cases {
            assert_eq!(
                check(&headers("req-1", TS, s), body),
                Err(NotificationRejection::InvalidSignature)
            );
        }
    }

    #[test]
    fn malformed_signature_header_is_rejected() {
        let body = CARD_SUCCESS.as_bytes();
        let good = sign(SECRET, CLIENT, "req-1", TS, PATH, body);
        let without_prefix = good.trim_start_matches(SIGNATURE_PREFIX).to_owned();
        let other_alg = good.replace("HMACSHA256=", "HMACSHA512=");
        for s in [
            without_prefix,
            other_alg,
            "HMACSHA256=bukan base64!".to_owned(),
        ] {
            assert_eq!(
                check(&headers("req-1", TS, s), body),
                Err(NotificationRejection::MalformedSignature)
            );
        }
        // Base64 sah tetapi panjang tag salah = tanda tangan tidak cocok.
        assert_eq!(
            check(&headers("req-1", TS, "HMACSHA256=AAAA".into()), body),
            Err(NotificationRejection::InvalidSignature)
        );
    }

    #[test]
    fn missing_or_injected_headers_are_rejected() {
        let body = CARD_SUCCESS.as_bytes();
        let good = signed(body);
        let mut cases = Vec::new();
        for i in 0..4 {
            let mut h = good.clone();
            match i {
                0 => h.client_id = None,
                1 => h.request_id = None,
                2 => h.request_timestamp = None,
                _ => h.signature = None,
            }
            cases.push(h);
        }
        let mut injected = good.clone();
        injected.request_id = Some("req-1\nRequest-Target:/lain".into());
        cases.push(injected);
        let mut too_long = good.clone();
        too_long.request_id = Some("r".repeat(129));
        cases.push(too_long);
        let mut empty = good;
        empty.request_timestamp = Some(String::new());
        cases.push(empty);
        for h in cases {
            assert_eq!(
                check(&h, body),
                Err(NotificationRejection::MissingOrInvalidHeader),
                "{h:?}"
            );
        }
    }

    #[test]
    fn unknown_client_is_rejected_before_signature_work() {
        let body = CARD_SUCCESS.as_bytes();
        let mut h = signed(body);
        h.client_id = Some("MCH-LAIN".into());
        assert_eq!(check(&h, body), Err(NotificationRejection::UnknownClient));
    }

    // Replay dengan stempel waktu lama (di luar jendela) ditolak walau tanda tangannya sah.
    #[test]
    fn stale_or_future_timestamp_is_rejected() {
        let body = CARD_SUCCESS.as_bytes();
        for (ts, ok) in [
            ("2027-01-09T14:00:00Z", true),  // tepat 13 jam
            ("2027-01-09T13:59:59Z", false), // 13 jam + 1 detik
            ("2027-01-10T03:05:00Z", true),  // tepat 5 menit ke depan
            ("2027-01-10T03:05:01Z", false),
            ("2020-08-11T08:45:42Z", false), // stempel waktu sampel dokumentasi
            ("2027-01-10T10:00:00+07:00", true), // offset WIB = instan yang sama
        ] {
            let h = headers("req-1", ts, sign(SECRET, CLIENT, "req-1", ts, PATH, body));
            let r = check(&h, body);
            if ok {
                assert!(r.is_ok(), "{ts}: {r:?}");
            } else {
                assert_eq!(r, Err(NotificationRejection::StaleTimestamp), "{ts}");
            }
        }
    }

    #[test]
    fn malformed_timestamp_is_rejected() {
        let body = CARD_SUCCESS.as_bytes();
        for ts in ["2027-01-10 02:59:30", "kemarin", "2027-01-10T02:59:30"] {
            let h = headers("req-1", ts, sign(SECRET, CLIENT, "req-1", ts, PATH, body));
            assert_eq!(
                check(&h, body),
                Err(NotificationRejection::MalformedTimestamp),
                "{ts}"
            );
        }
    }

    #[test]
    fn oversized_body_is_rejected_before_anything_else() {
        let body = vec![b' '; MAX_BODY_BYTES + 1];
        let h = NotificationHeaders::default();
        assert_eq!(check(&h, &body), Err(NotificationRejection::BodyTooLarge));
    }

    fn signed_check(body: &str) -> Result<VerifiedNotification, NotificationRejection> {
        check(&signed(body.as_bytes()), body.as_bytes())
    }

    #[test]
    fn non_sale_and_unknown_statuses_are_unrecognized_never_success() {
        for (tx_type, status) in [
            (Some("CAPTURE"), "SUCCESS"),
            (Some("AUTHORIZE"), "SUCCESS"),
            (Some("INSTALLMENT"), "SUCCESS"),
            (None, "VOIDED"),
            (None, "REFUNDED"),
            (None, "EXPIRED"),
            (None, "PENDING"),
            (None, "success"),
            (Some("SALE"), "STATUS_BARU"),
        ] {
            let type_part = tx_type
                .map(|t| format!(r#""type": "{t}","#))
                .unwrap_or_default();
            let body = format!(
                r#"{{"order": {{"invoice_number": "INV-1", "amount": 1000}},
                   "transaction": {{{type_part} "status": "{status}", "date": "2027-01-10T02:59:00Z"}}}}"#
            );
            let n = signed_check(&body).unwrap();
            assert_eq!(
                n.kind,
                NotificationKind::Unrecognized,
                "{tx_type:?} {status}"
            );
        }
    }

    #[test]
    fn missing_status_is_unrecognized_and_failed_is_failed() {
        let n = signed_check(r#"{"order": {"invoice_number": "INV-1", "amount": 1000}}"#).unwrap();
        assert_eq!(n.kind, NotificationKind::Unrecognized);
        let n = signed_check(
            r#"{"order": {"invoice_number": "INV-1", "amount": 1000}, "transaction": {"status": "FAILED"}}"#,
        )
        .unwrap();
        assert_eq!(n.kind, NotificationKind::PaymentFailed);
    }

    /// Notifikasi sukses dengan `amount` mentah tertentu.
    fn success_with_amount(raw: &str) -> VerifiedNotification {
        signed_check(&format!(
            r#"{{"order": {{"invoice_number": "INV-1", "amount": {raw}}}, "transaction": {{"status": "SUCCESS"}}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn success_without_reference_or_amount_is_stored_as_unrecognized() {
        for body in [
            r#"{"order": {"amount": 1000}, "transaction": {"status": "SUCCESS"}}"#,
            r#"{"order": {"invoice_number": "INV-1"}, "transaction": {"status": "SUCCESS"}}"#,
            r#"{"transaction": {"status": "SUCCESS"}}"#,
        ] {
            let n = signed_check(body).unwrap();
            assert_eq!(n.kind, NotificationKind::Unrecognized, "{body}");
            assert_eq!(n.defects, ["incomplete_success"], "{body}");
        }
    }

    // Review B-1: sampel QRIS resmi memuat `20000.00`.
    #[test]
    fn whole_rupiah_amounts_are_read_from_the_original_text() {
        for (raw, want) in [
            ("20000", 20_000),
            ("20000.0", 20_000),
            ("20000.00", 20_000),
            ("0", 0),
            ("9223372036854775807", i64::MAX),
            ("9223372036854775807.00", i64::MAX),
        ] {
            let n = success_with_amount(raw);
            assert_eq!(n.amount, Some(Idr::new(want)), "{raw}");
            assert_eq!(n.kind, NotificationKind::PaymentSucceeded, "{raw}");
            assert_eq!(n.payload_sanitized["order_amount"], want, "{raw}");
        }
    }

    #[test]
    fn inexact_negative_or_out_of_range_amounts_never_count_as_paid() {
        for raw in [
            "20000.01",
            "1000.5",
            "20000.0000000000001", // f64 membulatkannya menjadi 20000
            "2e4",
            "2E4",
            "20000.0e0",
            "-1",
            "-0",
            "-20000.00",
            "9223372036854775808",
            "9223372036854775808.00",
            "99999999999999999999",
            "\"20000\"",
            "null",
            "true",
            "[20000]",
        ] {
            let n = success_with_amount(raw);
            assert_eq!(n.kind, NotificationKind::Unrecognized, "{raw}");
            assert_eq!(n.amount, None, "{raw}");
            assert!(n.defects.contains(&"order_amount"), "{raw}");
            assert!(!n.payload_sanitized.contains_key("order_amount"), "{raw}");
        }
    }

    #[test]
    fn malformed_transaction_type_never_counts_as_paid() {
        for raw in ["null", "7", "\"\"", "[]", "{}", "true", "\"SALE\\u0000\""] {
            let n = signed_check(&format!(
                r#"{{"order": {{"invoice_number": "INV-1", "amount": 1}}, "transaction": {{"type": {raw}, "status": "SUCCESS"}}}}"#
            ))
            .unwrap();
            assert_eq!(n.kind, NotificationKind::Unrecognized, "{raw}");
            assert!(n.defects.contains(&"transaction_type"), "{raw}");
        }
    }

    #[test]
    fn duplicate_decisive_keys_never_count_as_paid() {
        for body in [
            r#"{"order": {"invoice_number": "INV-1", "amount": 1, "amount": 2}, "transaction": {"status": "SUCCESS"}}"#,
            r#"{"order": {"invoice_number": "INV-1", "amount": 1, "\u0061mount": 2}, "transaction": {"status": "SUCCESS"}}"#,
            r#"{"order": {"invoice_number": "INV-1", "amount": 1}, "transaction": {"status": "FAILED", "status": "SUCCESS"}}"#,
            r#"{"order": {"invoice_number": "INV-1", "amount": 1}, "transaction": {"status": "SUCCESS", "type": "CAPTURE", "type": "SALE"}}"#,
            r#"{"order": {"invoice_number": "INV-1", "amount": 1}, "order": {"invoice_number": "INV-2", "amount": 1}, "transaction": {"status": "SUCCESS"}}"#,
        ] {
            let n = signed_check(body).unwrap();
            assert_eq!(n.kind, NotificationKind::Unrecognized, "{body}");
            assert!(!n.defects.is_empty(), "{body}");
        }
    }

    // Review B-2: field yang tidak menentukan keaslian atau pencocokan tidak boleh menghilangkan notifikasi.
    #[test]
    fn defects_in_non_decisive_fields_do_not_drop_a_payment() {
        for (extra, defect) in [
            (r#""acquirer": {"id": 7}"#, "acquirer_id"),
            (r#""channel": "X""#, "channel_id"),
            (r#""service": {"id": ["a"]}"#, "service_id"),
            (r#""service": {"id": "A\u0000B"}"#, "service_id"),
            (r#""acquirer": {"id": "4000000000000002"}"#, "acquirer_id"),
        ] {
            let n = signed_check(&format!(
                r#"{{"order": {{"invoice_number": "INV-1", "amount": 1000}}, "transaction": {{"status": "SUCCESS"}}, {extra}}}"#
            ))
            .unwrap();
            assert_eq!(n.kind, NotificationKind::PaymentSucceeded, "{extra}");
            assert_eq!(n.defects, [defect], "{extra}");
            assert!(!n.payload_sanitized.contains_key(defect), "{extra}");
        }
    }

    #[test]
    fn unparsable_date_gives_no_time_and_keeps_the_text() {
        for date in ["kemarin", "2021-02-17T16:33:26.362464", "2021-02-17"] {
            let n = signed_check(&format!(
                r#"{{"order": {{"invoice_number": "INV-1", "amount": 1000}}, "transaction": {{"status": "SUCCESS", "date": "{date}"}}}}"#
            ))
            .unwrap();
            assert_eq!(n.kind, NotificationKind::PaymentSucceeded, "{date}");
            assert_eq!(n.occurred_at, None, "{date}");
            assert_eq!(n.payload_sanitized["transaction_date"], date);
        }
    }

    #[test]
    fn unsafe_invoice_numbers_are_not_copied_and_never_count_as_paid() {
        let too_long = format!("\"{}\"", "A".repeat(MAX_INVOICE_CHARS + 1));
        for raw in [
            "7",
            "\"INV\\u0000\"",
            "\"INV 1\"",
            "\"INV\\n1\"",
            "\"4000000000000002\"",
            "\"4000-0000-0000-0002\"",
            "\"\"",
            too_long.as_str(),
        ] {
            let n = signed_check(&format!(
                r#"{{"order": {{"invoice_number": {raw}, "amount": 1}}, "transaction": {{"status": "SUCCESS"}}}}"#
            ))
            .unwrap();
            assert_eq!(n.kind, NotificationKind::Unrecognized, "{raw}");
            assert_eq!(n.gateway_payment_ref, None, "{raw}");
            assert!(
                !n.payload_sanitized.contains_key("order_invoice_number"),
                "{raw}"
            );
        }
    }

    #[test]
    fn unreadable_body_with_valid_signature_is_kept_as_evidence_without_content() {
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        for body in [
            &b"bukan json"[..],
            b"[1, 2]",
            b"",
            b"null",
            b"{\"a\": \"\xff\"}",
            deep.as_bytes(),
        ] {
            let n = check(&signed(body), body).unwrap();
            assert_eq!(n.kind, NotificationKind::Unrecognized);
            assert_eq!(n.defects, ["body"]);
            assert!(n.payload_sanitized.is_empty());
        }
    }

    // Tanpa tanda tangan sah, badan rusak tetap ditolak dan tidak menjadi bukti.
    #[test]
    fn unreadable_body_without_valid_signature_is_rejected() {
        let h = signed(CARD_SUCCESS.as_bytes());
        assert_eq!(
            check(&h, b"bukan json"),
            Err(NotificationRejection::InvalidSignature)
        );
    }

    macro_rules! sample {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!("../../../tests/fixtures/doku/", $name, ".json")),
            )
        };
    }

    /// Semua sampel badan di halaman resmi `[SRC-1121]`, diambil 2026-12-01. Diubah:
    /// semua email, telepon, `ovo_id`, dan nama orang sintetis, ID akun QRIS disamarkan, dan nilai mirip token
    /// di 10 dan 18 disamarkan (rincian: SRC-1121). Field itu tidak dibaca adaptor.
    #[test]
    fn every_official_sample_is_kept_with_the_expected_kind() {
        use NotificationKind::{PaymentSucceeded as Paid, Unrecognized as Other};
        for ((name, body), kind, amount) in [
            (sample!("01_virtual_account_bca_va"), Paid, Some(150_000)),
            (
                sample!("02_virtual_account_mandiri_va"),
                Paid,
                Some(150_000),
            ),
            (sample!("03_virtual_account_bsi_va"), Paid, Some(150_000)),
            (sample!("04_virtual_account_bri_va"), Paid, Some(150_000)),
            (sample!("05_virtual_account_bni_va"), Paid, Some(20_000)),
            (sample!("06_virtual_account_doku_va"), Paid, Some(150_000)),
            (sample!("07_virtual_account_cimb_va"), Paid, Some(150_000)),
            (
                sample!("08_virtual_account_permata_va"),
                Paid,
                Some(150_000),
            ),
            (sample!("09_virtual_account_danamon_va"), Paid, Some(20_000)),
            (sample!("10_credit_card_transaction"), Paid, Some(102)),
            (sample!("11_credit_card_void"), Other, Some(5_000)),
            (sample!("12_credit_card_refund"), Other, Some(1_001)),
            // Tiga sampel berikut bukan JSON sah di halaman resminya.
            (sample!("13_credit_card_capture"), Other, None),
            (
                sample!("14_convenience_store_alfa_group"),
                Paid,
                Some(150_000),
            ),
            (
                sample!("15_convenience_store_alfa_group_for_insurance"),
                Paid,
                Some(150_000),
            ),
            (
                sample!("16_convenience_store_indomaret"),
                Paid,
                Some(150_000),
            ),
            (sample!("17_e_wallet_shopeepay"), Paid, Some(150_000)),
            (sample!("18_binding"), Other, None),
            (sample!("19_payment"), Other, None),
            (sample!("20_refund"), Other, None),
            (sample!("21_direct_debit"), Paid, Some(90_000)),
            (sample!("22_paylater"), Paid, Some(90_000)),
            (sample!("23_qris"), Paid, Some(20_000)),
        ] {
            let n = signed_check(body).unwrap();
            assert_eq!(n.kind, kind, "{name}: {:?}", n.defects);
            assert_eq!(n.amount, amount.map(Idr::new), "{name}");
        }
        let (_, direct_debit) = sample!("21_direct_debit");
        let n = signed_check(direct_debit).unwrap();
        assert_eq!(n.occurred_at, None);
        assert_eq!(
            n.payload_sanitized["transaction_date"],
            "2021-02-17T16:33:26.362464"
        );
        for broken in [
            sample!("13_credit_card_capture").1,
            sample!("19_payment").1,
            sample!("20_refund").1,
        ] {
            assert_eq!(signed_check(broken).unwrap().defects, ["body"]);
        }
    }

    #[test]
    fn unknown_fields_are_tolerated() {
        let n = signed_check(
            r#"{"order": {"invoice_number": "INV-1", "amount": 1000, "baru": {"x": 1}},
               "transaction": {"status": "SUCCESS"}, "field_baru": [1, 2, 3]}"#,
        )
        .unwrap();
        assert_eq!(n.kind, NotificationKind::PaymentSucceeded);
        assert!(
            !serde_json::to_string(&n.payload_sanitized)
                .unwrap()
                .contains("baru")
        );
    }

    #[test]
    fn invalid_config_fails_fast() {
        let base = || DokuNotificationConfig {
            client_id: CLIENT.into(),
            secret_key: Sensitive::new(SECRET.into()),
            notification_path: PATH.into(),
            freshness: FreshnessWindow::default(),
        };
        let mut c = base();
        c.client_id = String::new();
        assert_eq!(
            DokuNotificationVerifier::new(c).err(),
            Some(DokuConfigError::ClientId)
        );
        let mut c = base();
        c.secret_key = Sensitive::new(String::new());
        assert_eq!(
            DokuNotificationVerifier::new(c).err(),
            Some(DokuConfigError::SecretKey)
        );
        for p in ["payments", "/p?x=1", "/p\nx", ""] {
            let mut c = base();
            c.notification_path = p.into();
            assert_eq!(
                DokuNotificationVerifier::new(c).err(),
                Some(DokuConfigError::NotificationPath),
                "{p:?}"
            );
        }
        let mut c = base();
        c.freshness.max_age = Duration::seconds(-1);
        assert_eq!(
            DokuNotificationVerifier::new(c).err(),
            Some(DokuConfigError::Freshness)
        );
    }

    #[test]
    fn debug_output_never_contains_the_secret() {
        let c = DokuNotificationConfig {
            client_id: CLIENT.into(),
            secret_key: Sensitive::new(SECRET.into()),
            notification_path: PATH.into(),
            freshness: FreshnessWindow::default(),
        };
        let out = format!("{c:?}");
        assert!(!out.contains(SECRET));
        let v = DokuNotificationVerifier::new(c).unwrap();
        assert!(!format!("{v:?}").contains(SECRET));
    }
}
