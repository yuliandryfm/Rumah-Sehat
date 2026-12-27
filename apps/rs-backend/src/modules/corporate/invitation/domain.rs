//! Aturan murni undangan peserta korporat (US-1908; ADR-028 butir 2; KEPUTUSAN-267): status dan tabel transisi,
//! status yang dilihat HR, pengaturan dari konfigurasi (nilai bisnis yang belum diputuskan pemilik TIDAK punya nilai
//! bawaan), URL dasar tautan App Links/Universal Links, bentuk token, dan badan email undangan. Tanpa I/O.

use status_flow::TransitionRules;
use std::fmt;
use time::{OffsetDateTime, UtcOffset};

/// Status undangan yang tersimpan (sama dengan CHECK `ck_corp_inv_state_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum InvitationStatus {
    /// Menunggu dikirim pekerja email.
    Queued,
    /// Email diserahkan ke penyedia.
    Sent,
    /// Pengiriman gagal setelah percobaan habis atau ditolak permanen (AC7).
    SendFailed,
    /// Diterima peserta: akun pasien tertaut (AC3).
    Accepted,
    /// Ditolak peserta (AC6).
    Declined,
    /// Dibatalkan: digantikan kirim ulang HR, atau pesanan tidak lagi memenuhi syarat.
    Cancelled,
}

impl InvitationStatus {
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::SendFailed => "send_failed",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
        }
    }

    pub(in crate::modules::corporate) fn parse(s: &str) -> Option<Self> {
        [
            Self::Queued,
            Self::Sent,
            Self::SendFailed,
            Self::Accepted,
            Self::Declined,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
    }

    /// Masih dapat dijawab peserta atau dibatalkan (bukan status final).
    pub(super) const fn is_open(self) -> bool {
        matches!(self, Self::Queued | Self::Sent | Self::SendFailed)
    }
}

/// Jenis pelaku transisi (sama dengan CHECK `ck_corp_inv_status_event_actor_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActorKind {
    /// Dispatcher dan pekerja email.
    System,
    /// HR perusahaan (kirim ulang).
    CorporateAdmin,
    /// Peserta yang masuk di realm `pasien` (menerima atau menolak).
    Patient,
}

impl ActorKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::CorporateAdmin => "corporate_admin",
            Self::Patient => "patient",
        }
    }
}

/// Tabel transisi undangan per pelaku (gagal-tertutup; yang tidak disebut ditolak):
/// - lahir `queued` oleh sistem (pengiriman awal) atau HR (kirim ulang);
/// - `queued` → `sent` / `send_failed` hanya oleh sistem (pekerja email);
/// - status terbuka → `cancelled` oleh sistem (pesanan tidak lagi memenuhi syarat) atau HR (digantikan kirim ulang);
/// - status terbuka → `accepted` / `declined` hanya oleh peserta. `send_failed` tetap dapat dijawab karena email dapat
///   sudah tersampaikan walaupun penyedia melaporkan gagal sementara (token hanya diketahui penerima email);
/// - `accepted`, `declined`, `cancelled` final.
#[derive(Debug, Clone, Copy)]
pub(super) struct InvitationRules {
    pub(super) actor: ActorKind,
}

impl TransitionRules<InvitationStatus> for InvitationRules {
    fn allows(&self, from: Option<InvitationStatus>, to: InvitationStatus) -> bool {
        use ActorKind as A;
        use InvitationStatus as S;
        match (from, to) {
            (None, S::Queued) => matches!(self.actor, A::System | A::CorporateAdmin),
            (Some(S::Queued), S::Sent | S::SendFailed) => self.actor == A::System,
            (Some(f), S::Cancelled) if f.is_open() => {
                matches!(self.actor, A::System | A::CorporateAdmin)
            }
            (Some(f), S::Accepted | S::Declined) if f.is_open() => self.actor == A::Patient,
            _ => false,
        }
    }
}

/// Status yang dilihat HR per peserta pesanan (US-1908 AC6-AC8). Tanpa data akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum HrInvitationStatus {
    /// Belum ada undangan (pesanan belum memenuhi syarat pengiriman, atau dispatcher belum berjalan).
    NotSent,
    /// Peserta tanpa email di snapshot: undangan email tidak dapat dikirim.
    NoEmail,
    /// Menunggu dikirim.
    Queued,
    /// Terkirim.
    Sent,
    /// Terkirim tetapi lewat batas berlaku tanpa jawaban.
    Expired,
    /// Gagal kirim (AC7).
    SendFailed,
    /// Diterima (AC3).
    Accepted,
    /// Ditolak, tanpa alasan (AC6).
    Declined,
    /// Dibatalkan karena pesanan tidak lagi memenuhi syarat.
    Cancelled,
}

impl HrInvitationStatus {
    /// Status HR dari undangan terbaru peserta. `latest` = status tersimpan dan batas berlaku undangan terbaru. Padanan
    /// SQL-nya satu-satunya ada di `hr_status_query!` (`order/participant_repo.rs`, TD-1440); kesamaan keduanya diuji
    /// di `tests/corporate_order_participant_status.rs`.
    pub(in crate::modules::corporate) fn derive(
        has_email: bool,
        latest: Option<(InvitationStatus, OffsetDateTime)>,
        now: OffsetDateTime,
    ) -> Self {
        match latest {
            None if !has_email => Self::NoEmail,
            None => Self::NotSent,
            Some((s, expires_at)) => match s {
                InvitationStatus::Queued | InvitationStatus::Sent if expires_at <= now => {
                    Self::Expired
                }
                InvitationStatus::Queued => Self::Queued,
                InvitationStatus::Sent => Self::Sent,
                InvitationStatus::SendFailed => Self::SendFailed,
                InvitationStatus::Accepted => Self::Accepted,
                InvitationStatus::Declined => Self::Declined,
                InvitationStatus::Cancelled => Self::Cancelled,
            },
        }
    }

    /// Kirim ulang tersedia (sebelum batas laju dan syarat pesanan): peserta beremail, belum diterima, dan tidak sedang
    /// menunggu dikirim (undangan yang masih antre tidak digandakan).
    pub(in crate::modules::corporate) const fn resendable(self) -> bool {
        matches!(
            self,
            Self::NotSent
                | Self::Sent
                | Self::Expired
                | Self::SendFailed
                | Self::Declined
                | Self::Cancelled
        )
    }

    /// Semua status HR, urutan tetap (ringkasan jumlah tab Peserta, TD-1360).
    pub(in crate::modules::corporate) const ALL: [Self; 9] = [
        Self::NotSent,
        Self::NoEmail,
        Self::Queued,
        Self::Sent,
        Self::Expired,
        Self::SendFailed,
        Self::Accepted,
        Self::Declined,
        Self::Cancelled,
    ];

    /// Kode status HR, sama dengan nilai JSON `CorporateInvitationStatusDto` dan keluaran SQL penurunan status di
    /// `order/participant_repo.rs` (TD-1360).
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::NotSent => "not_sent",
            Self::NoEmail => "no_email",
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::Expired => "expired",
            Self::SendFailed => "send_failed",
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
        }
    }

    pub(in crate::modules::corporate) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// "Perlu tindakan" HR (TD-1360): undangan gagal kirim atau kedaluwarsa tanpa jawaban, keduanya dapat dikirim ulang.
    pub(in crate::modules::corporate) const fn needs_action(self) -> bool {
        matches!(self, Self::SendFailed | Self::Expired)
    }
}

/// Saringan daftar peserta pesanan menurut status undangan HR (TD-1360).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum HrInvitationFilter {
    /// Satu status HR.
    Status(HrInvitationStatus),
    /// Semua status yang [`HrInvitationStatus::needs_action`].
    NeedsAction,
}

impl HrInvitationFilter {
    /// Status HR yang lolos saringan.
    pub(in crate::modules::corporate) fn statuses(self) -> Vec<HrInvitationStatus> {
        match self {
            Self::Status(s) => vec![s],
            Self::NeedsAction => HrInvitationStatus::ALL
                .into_iter()
                .filter(|s| s.needs_action())
                .collect(),
        }
    }
}

/// Kapan undangan dikirim (PT-63 belum dijawab pemilik). Bawaan gagal-tertutup = sesudah lunas (usulan keamanan PRD
/// US-1908 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAfter {
    /// Pesanan Lunas (menunggu jadwal, terjadwal, atau selesai).
    Paid,
    /// Pesanan dikonfirmasi dan belum dibatalkan.
    Confirmed,
}

impl SendAfter {
    /// Nilai `CORPORATE_INVITATION_SEND_AFTER`: `paid` atau `confirmed`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "paid" => Some(Self::Paid),
            "confirmed" => Some(Self::Confirmed),
            _ => None,
        }
    }

    /// Status pesanan yang memenuhi syarat undangan.
    pub(in crate::modules::corporate) const fn statuses(self) -> &'static [&'static str] {
        match self {
            Self::Paid => &["paid_awaiting_schedule", "scheduled", "completed"],
            Self::Confirmed => &[
                "awaiting_payment",
                "paid_awaiting_schedule",
                "scheduled",
                "completed",
            ],
        }
    }

    /// Pesanan berstatus `order_status` memenuhi syarat undangan (dikirim, dikirim ulang, dijawab). Status tak dikenal
    /// = tidak memenuhi (gagal-tertutup).
    pub(in crate::modules::corporate) fn eligible(self, order_status: &str) -> bool {
        self.statuses().contains(&order_status)
    }
}

/// Batas atas teknis masa berlaku (jam) dan batas laju dari konfigurasi; bukan nilai bisnis.
const MAX_VALIDITY_HOURS: u32 = 24 * 365;
const MAX_RESEND_PER_PARTICIPANT: u32 = 100;
const MAX_RESEND_PER_COMPANY: u32 = 1_000_000;

/// Pengaturan undangan dari konfigurasi. Masa berlaku tautan (PB-24) dan batas laju kirim ulang belum diputuskan
/// pemilik, jadi tanpa nilai bawaan: tidak diisi = fitur yang membutuhkannya tidak aktif (gagal-tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvitationSettings {
    send_after: SendAfter,
    validity: Option<time::Duration>,
    resend_per_participant: Option<u32>,
    resend_per_company: Option<u32>,
}

/// Nilai konfigurasi undangan tidak sah (nama variabel saja).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvitationConfigError {
    /// `CORPORATE_INVITATION_VALIDITY_HOURS` di luar 1..=8760.
    Validity,
    /// `CORPORATE_INVITATION_RESEND_PER_PARTICIPANT_PER_DAY` di luar 1..=100.
    PerParticipant,
    /// `CORPORATE_INVITATION_RESEND_PER_COMPANY_PER_DAY` di luar 1..=1000000.
    PerCompany,
}

impl InvitationSettings {
    /// Tidak aktif: dikirim sesudah lunas, tanpa masa berlaku dan batas laju (pengiriman dan kirim ulang mati).
    pub const fn inactive() -> Self {
        Self {
            send_after: SendAfter::Paid,
            validity: None,
            resend_per_participant: None,
            resend_per_company: None,
        }
    }

    /// Pengaturan bervalidasi. `None` = tidak diisi.
    pub fn new(
        send_after: SendAfter,
        validity_hours: Option<u32>,
        resend_per_participant: Option<u32>,
        resend_per_company: Option<u32>,
    ) -> Result<Self, InvitationConfigError> {
        if validity_hours.is_some_and(|h| !(1..=MAX_VALIDITY_HOURS).contains(&h)) {
            return Err(InvitationConfigError::Validity);
        }
        if resend_per_participant.is_some_and(|n| !(1..=MAX_RESEND_PER_PARTICIPANT).contains(&n)) {
            return Err(InvitationConfigError::PerParticipant);
        }
        if resend_per_company.is_some_and(|n| !(1..=MAX_RESEND_PER_COMPANY).contains(&n)) {
            return Err(InvitationConfigError::PerCompany);
        }
        Ok(Self {
            send_after,
            validity: validity_hours.map(|h| time::Duration::hours(i64::from(h))),
            resend_per_participant,
            resend_per_company,
        })
    }

    /// Kapan undangan dikirim.
    pub const fn send_after(&self) -> SendAfter {
        self.send_after
    }

    /// Masa berlaku tautan (PB-24); `None` = pengiriman undangan tidak aktif.
    pub const fn validity(&self) -> Option<time::Duration> {
        self.validity
    }

    /// Batas kirim ulang `(per peserta pesanan, per perusahaan)` per 24 jam; `None` bila salah satu atau masa berlaku
    /// tidak diisi (kirim ulang tidak aktif).
    pub(in crate::modules::corporate) fn resend_limits(&self) -> Option<(u32, u32)> {
        self.validity?;
        Some((self.resend_per_participant?, self.resend_per_company?))
    }
}

/// Jendela batas laju kirim ulang: 24 jam bergulir (US-1908 AC1b "per hari"; tafsir teknis, bukan hari kalender).
pub(in crate::modules::corporate) const RESEND_WINDOW: time::Duration = time::Duration::hours(24);

/// URL dasar tautan undangan `CORPORATE_INVITATION_LINK_URL`: halaman App Links/Universal Links domain resmi (KEPUTUSAN-267;
/// domain dan berkas verifikasi platform `[TIDAK DIKETAHUI]`, TD-549). Tautan = URL dasar + `#t=<token>`: token hanya di
/// fragmen sehingga tidak masuk log server web. `https://` wajib di luar `local`.
#[derive(Clone, PartialEq, Eq)]
pub struct InvitationLinkUrl(String);

/// URL dasar tautan undangan tidak sah (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidInvitationLinkUrl;

impl InvitationLinkUrl {
    /// Panjang maksimal.
    pub const MAX_LEN: usize = 200;

    /// Memvalidasi URL dasar: `https://` (`http://` hanya bila `allow_http`), host tidak kosong tanpa `@`, ASCII
    /// tercetak tanpa query, fragmen, kutip, atau karakter yang dapat memecah teks email.
    pub fn parse(url: &str, allow_http: bool) -> Result<Self, InvalidInvitationLinkUrl> {
        let rest = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => r,
            (None, Some(r)) if allow_http => r,
            _ => return Err(InvalidInvitationLinkUrl),
        };
        let host = rest.split('/').next().unwrap_or("");
        let ok = url.len() <= Self::MAX_LEN
            && !host.is_empty()
            && !host.contains('@')
            && url.bytes().all(|b| {
                b.is_ascii_graphic()
                    && !matches!(
                        b,
                        b'"' | b'\'' | b'<' | b'>' | b'\\' | b'`' | b'?' | b'#' | b';' | b'%'
                    )
            });
        if ok {
            Ok(Self(url.to_owned()))
        } else {
            Err(InvalidInvitationLinkUrl)
        }
    }

    pub(super) fn link(&self, token: &str) -> String {
        format!("{}#t={token}", self.0)
    }
}

impl fmt::Debug for InvitationLinkUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InvitationLinkUrl(..)")
    }
}

/// Kontak Layanan Pelanggan di pemberitahuan pemrosesan data (`NOTICE_SUPPORT_CONTACT`), ASCII tercetak 1-120 karakter
/// (email teks biasa 7bit).
#[derive(Clone, PartialEq, Eq)]
pub struct InvitationSupportContact(String);

impl InvitationSupportContact {
    /// `None` bila kosong, lebih dari 120 karakter, atau bukan ASCII tercetak.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let ok =
            !t.is_empty() && t.len() <= 120 && t.bytes().all(|b| b == b' ' || b.is_ascii_graphic());
        ok.then(|| Self(t.to_owned()))
    }
}

impl fmt::Debug for InvitationSupportContact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InvitationSupportContact(..)")
    }
}

/// Panjang token tautan: 32 byte acak, base64url tanpa padding = 43 karakter.
pub(super) const TOKEN_BYTES: usize = 32;
pub(super) const TOKEN_CHARS: usize = 43;

/// Bentuk token dari klien sah (base64url 43 karakter). Bentuk lain ditolak tanpa menyentuh database.
pub(super) fn token_shape_ok(raw: &str) -> bool {
    raw.len() == TOKEN_CHARS
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Subjek email undangan (konstanta; tanpa nama perusahaan, peserta, atau pesanan).
pub(super) const INVITATION_SUBJECT: &str = "Undangan layanan kesehatan dari perusahaan Anda";

const MONTHS: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

/// Batas berlaku dalam WIB untuk badan email, mis. `9 Desember 2026 pukul 14.30 WIB` (ADR-017: tampilan WIB).
pub(super) fn expiry_text(expires_at: OffsetDateTime) -> String {
    let wib = UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC);
    let t = expires_at.to_offset(wib);
    let month = MONTHS
        .get(usize::from(u8::from(t.month())).saturating_sub(1))
        .copied()
        .unwrap_or("");
    format!(
        "{} {} {} pukul {:02}.{:02} WIB",
        t.day(),
        month,
        t.year(),
        t.hour(),
        t.minute()
    )
}

/// Badan email undangan (US-1908 AC1, AC1b): teks biasa ASCII tanpa teks bebas HR, tanpa nama peserta, perusahaan,
/// atau pesanan, tanpa data kesehatan, dengan pemberitahuan pemrosesan data. Teks DRAF netral: pemberitahuan menunggu
/// L-17 dan PT-76, wajib diganti teks yang disetujui sebelum production (TD usulan). Tautan hanya di memori.
pub(super) fn invitation_body(
    link: &str,
    expires_at: OffsetDateTime,
    support: &InvitationSupportContact,
) -> String {
    let until = format!(
        "Tautan berlaku sampai {} dan hanya dapat dipakai sekali.",
        expiry_text(expires_at)
    );
    let contact = format!("  Layanan Pelanggan Ruang Sehat: {}", support.0);
    [
        "Halo,",
        "",
        "Perusahaan tempat Anda bekerja mendaftarkan Anda sebagai peserta layanan kesehatan yang",
        "dipesan perusahaan melalui Ruang Sehat. Untuk menerima atau menolak undangan ini, buka tautan",
        "berikut di ponsel yang terpasang aplikasi Ruang Sehat, lalu masuk atau daftar dengan alamat",
        "email ini:",
        "",
        link,
        "",
        until.as_str(),
        "Keikutsertaan Anda tidak akan tertaut ke akun Ruang Sehat tanpa persetujuan Anda.",
        "",
        "Pemberitahuan pemrosesan data:",
        "- Pengirim data: perusahaan Anda mengirimkan nama, kontak (email dan/atau nomor HP), tanggal",
        "  lahir, dan nomor induk karyawan (bila ada) kepada Ruang Sehat.",
        "- Tujuan: mengatur keikutsertaan Anda dalam layanan kesehatan yang dipesan perusahaan dan,",
        "  bila Anda menerima undangan, menautkannya ke akun Ruang Sehat Anda.",
        "- Hak Anda atas data pribadi (akses, perbaikan, penghapusan, keberatan) dapat diajukan melalui",
        contact.as_str(),
        "",
        "Bila Anda tidak mengenali undangan ini, abaikan email ini.",
        "",
        "Ruang Sehat",
    ]
    .join("\n")
}

/// Email undangan cocok dengan email akun pasien (UP-83): keduanya dipangkas dan dibandingkan tanpa beda huruf besar
/// ASCII (snapshot dan akun sudah dinormalisasi huruf kecil saat disimpan; perbandingan ini pertahanan berlapis).
pub(super) fn emails_match(invitation_email: &str, account_email: &str) -> bool {
    let a = invitation_email.trim();
    let b = account_email.trim();
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const ALL: [InvitationStatus; 6] = [
        InvitationStatus::Queued,
        InvitationStatus::Sent,
        InvitationStatus::SendFailed,
        InvitationStatus::Accepted,
        InvitationStatus::Declined,
        InvitationStatus::Cancelled,
    ];

    // trace: US-1908 AC3, AC6 (hanya peserta yang menjawab), AC1b (HR hanya membatalkan lewat kirim ulang)
    #[test]
    fn transition_table_is_closed_per_actor() {
        use ActorKind as A;
        use InvitationStatus as S;
        let sys = InvitationRules { actor: A::System };
        let hr = InvitationRules {
            actor: A::CorporateAdmin,
        };
        let pt = InvitationRules { actor: A::Patient };
        assert!(sys.allows(None, S::Queued));
        assert!(hr.allows(None, S::Queued));
        assert!(!pt.allows(None, S::Queued));
        for to in ALL {
            if to != S::Queued {
                assert!(!sys.allows(None, to) && !hr.allows(None, to) && !pt.allows(None, to));
            }
        }
        assert!(sys.allows(Some(S::Queued), S::Sent));
        assert!(sys.allows(Some(S::Queued), S::SendFailed));
        assert!(!hr.allows(Some(S::Queued), S::Sent));
        assert!(!pt.allows(Some(S::Queued), S::Sent));
        assert!(!sys.allows(Some(S::Sent), S::SendFailed));
        for from in [S::Queued, S::Sent, S::SendFailed] {
            assert!(pt.allows(Some(from), S::Accepted));
            assert!(pt.allows(Some(from), S::Declined));
            assert!(!sys.allows(Some(from), S::Accepted));
            assert!(!hr.allows(Some(from), S::Accepted));
            assert!(!hr.allows(Some(from), S::Declined));
            assert!(sys.allows(Some(from), S::Cancelled));
            assert!(hr.allows(Some(from), S::Cancelled));
            assert!(!pt.allows(Some(from), S::Cancelled));
        }
        // Status final tidak punya penerus untuk siapa pun (sekali pakai).
        for from in [S::Accepted, S::Declined, S::Cancelled] {
            for to in ALL {
                for r in [sys, hr, pt] {
                    assert!(!r.allows(Some(from), to), "{from:?} -> {to:?}");
                }
            }
        }
    }

    #[test]
    fn status_strings_round_trip() {
        for s in ALL {
            assert_eq!(InvitationStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(InvitationStatus::parse("expired"), None);
    }

    // trace: US-1908 AC6, AC7, AC8 (status HR), AC5 (kedaluwarsa diturunkan dari batas berlaku)
    #[test]
    fn hr_status_derivation() {
        let now = datetime!(2026-12-09 10:00 UTC);
        let later = now + time::Duration::hours(1);
        let d = |s| HrInvitationStatus::derive(true, Some((s, later)), now);
        assert_eq!(
            HrInvitationStatus::derive(false, None, now),
            HrInvitationStatus::NoEmail
        );
        assert_eq!(
            HrInvitationStatus::derive(true, None, now),
            HrInvitationStatus::NotSent
        );
        assert_eq!(d(InvitationStatus::Queued), HrInvitationStatus::Queued);
        assert_eq!(d(InvitationStatus::Sent), HrInvitationStatus::Sent);
        assert_eq!(
            d(InvitationStatus::SendFailed),
            HrInvitationStatus::SendFailed
        );
        assert_eq!(d(InvitationStatus::Accepted), HrInvitationStatus::Accepted);
        assert_eq!(d(InvitationStatus::Declined), HrInvitationStatus::Declined);
        assert_eq!(
            d(InvitationStatus::Cancelled),
            HrInvitationStatus::Cancelled
        );
        // Tepat di batas = kedaluwarsa (batas eksklusif, sama dengan penukaran token).
        for s in [InvitationStatus::Sent, InvitationStatus::Queued] {
            assert_eq!(
                HrInvitationStatus::derive(true, Some((s, now)), now),
                HrInvitationStatus::Expired
            );
        }
        // Jawaban dan gagal kirim tidak berubah menjadi kedaluwarsa.
        assert_eq!(
            HrInvitationStatus::derive(true, Some((InvitationStatus::Accepted, now)), now),
            HrInvitationStatus::Accepted
        );
        assert_eq!(
            HrInvitationStatus::derive(true, Some((InvitationStatus::SendFailed, now)), now),
            HrInvitationStatus::SendFailed
        );
    }

    // trace: US-1908 AC1b (kirim ulang tidak untuk yang sudah diterima, sedang antre, atau tanpa email)
    #[test]
    fn resend_is_not_offered_for_accepted_queued_or_no_email() {
        use HrInvitationStatus as H;
        for s in [H::Accepted, H::Queued, H::NoEmail] {
            assert!(!s.resendable(), "{s:?}");
        }
        for s in [
            H::NotSent,
            H::Sent,
            H::Expired,
            H::SendFailed,
            H::Declined,
            H::Cancelled,
        ] {
            assert!(s.resendable(), "{s:?}");
        }
    }

    #[test]
    fn hr_status_strings_round_trip_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for s in HrInvitationStatus::ALL {
            assert_eq!(HrInvitationStatus::parse(s.as_str()), Some(s));
            assert!(seen.insert(s.as_str()), "{s:?}");
        }
        assert_eq!(HrInvitationStatus::parse("needs_action"), None);
        assert_eq!(HrInvitationStatus::parse(""), None);
    }

    // trace: TD-1360 ("Perlu tindakan" = gagal kirim dan kedaluwarsa)
    #[test]
    fn needs_action_filter_is_send_failed_and_expired_only() {
        use HrInvitationStatus as H;
        assert_eq!(
            HrInvitationFilter::NeedsAction.statuses(),
            vec![H::Expired, H::SendFailed]
        );
        for s in H::ALL {
            assert_eq!(HrInvitationFilter::Status(s).statuses(), vec![s]);
            // Setiap status "perlu tindakan" dapat ditindaklanjuti dengan kirim ulang.
            if s.needs_action() {
                assert!(s.resendable(), "{s:?}");
            }
        }
    }

    // trace: US-1908 AC1 (PT-63: bawaan sesudah lunas, gagal-tertutup), US-1920 (pesanan dibatalkan tanpa undangan)
    #[test]
    fn send_after_eligibility_is_fail_closed() {
        let paid = SendAfter::Paid;
        assert!(!paid.eligible("awaiting_payment"));
        assert!(paid.eligible("paid_awaiting_schedule"));
        assert!(paid.eligible("scheduled"));
        assert!(paid.eligible("completed"));
        assert!(!paid.eligible("cancelled"));
        assert!(!paid.eligible("unknown"));
        let confirmed = SendAfter::Confirmed;
        assert!(confirmed.eligible("awaiting_payment"));
        assert!(!confirmed.eligible("cancelled"));
        assert!(!confirmed.eligible(""));
        assert_eq!(SendAfter::parse("paid"), Some(SendAfter::Paid));
        assert_eq!(SendAfter::parse("confirmed"), Some(SendAfter::Confirmed));
        assert_eq!(SendAfter::parse("Paid"), None);
        assert_eq!(InvitationSettings::inactive().send_after(), SendAfter::Paid);
    }

    // trace: US-1908 AC1 (PB-24) dan AC1b (batas laju) dari konfigurasi tanpa nilai bawaan
    #[test]
    fn settings_have_no_business_defaults_and_validate_bounds() {
        let off = InvitationSettings::inactive();
        assert_eq!(off.validity(), None);
        assert_eq!(off.resend_limits(), None);
        let only_validity =
            InvitationSettings::new(SendAfter::Paid, Some(72), None, Some(10)).unwrap();
        assert_eq!(only_validity.validity(), Some(time::Duration::hours(72)));
        assert_eq!(only_validity.resend_limits(), None);
        let no_validity =
            InvitationSettings::new(SendAfter::Paid, None, Some(3), Some(10)).unwrap();
        assert_eq!(no_validity.resend_limits(), None);
        let full = InvitationSettings::new(SendAfter::Paid, Some(1), Some(3), Some(10)).unwrap();
        assert_eq!(full.resend_limits(), Some((3, 10)));
        assert_eq!(
            InvitationSettings::new(SendAfter::Paid, Some(0), None, None),
            Err(InvitationConfigError::Validity)
        );
        assert_eq!(
            InvitationSettings::new(SendAfter::Paid, Some(8761), None, None),
            Err(InvitationConfigError::Validity)
        );
        assert_eq!(
            InvitationSettings::new(SendAfter::Paid, None, Some(0), None),
            Err(InvitationConfigError::PerParticipant)
        );
        assert_eq!(
            InvitationSettings::new(SendAfter::Paid, None, None, Some(0)),
            Err(InvitationConfigError::PerCompany)
        );
    }

    #[test]
    fn link_url_requires_https_outside_local_and_no_query_or_fragment() {
        let base = "https://ruangsehat.example/undangan";
        let u = InvitationLinkUrl::parse(base, false).unwrap();
        assert_eq!(u.link("TOKEN"), format!("{base}#t=TOKEN"));
        assert!(InvitationLinkUrl::parse("http://localhost:3000/undangan", true).is_ok());
        for bad in [
            "http://ruangsehat.example/undangan",
            "https://ruangsehat.example/undangan?x=1",
            "https://ruangsehat.example/undangan#t=a",
            "https://user@ruangsehat.example/undangan",
            "https:///undangan",
            "https://ruangsehat.example/und angan",
            "https://ruangsehat.example/\"undangan",
            "rs-pasien://undangan",
        ] {
            assert!(InvitationLinkUrl::parse(bad, false).is_err(), "{bad}");
        }
        assert!(format!("{u:?}").contains(".."));
    }

    #[test]
    fn token_shape_accepts_only_base64url_43() {
        assert!(token_shape_ok(&"a".repeat(43)));
        assert!(token_shape_ok(&format!("{}-_", "Z".repeat(41))));
        assert!(!token_shape_ok(&"a".repeat(42)));
        assert!(!token_shape_ok(&"a".repeat(44)));
        assert!(!token_shape_ok(&format!("{}=", "a".repeat(42))));
        assert!(!token_shape_ok(&format!("{}/", "a".repeat(42))));
        assert!(!token_shape_ok(""));
    }

    // trace: US-1908 AC1 (tanpa data kesehatan, pemberitahuan pemrosesan data), AC1b (tanpa teks bebas HR, nama peserta
    // tidak dipakai sehingga tidak dapat menyisipkan tautan)
    #[test]
    fn invitation_body_is_static_ascii_with_notice_and_link() {
        let support = InvitationSupportContact::parse("cs@ruangsehat.example / 021-000").unwrap();
        let link = "https://ruangsehat.example/undangan#t=TOKENUJI";
        let body = invitation_body(link, datetime!(2026-12-12 07:30 UTC), &support);
        assert!(body.is_ascii());
        assert!(!body.contains('\r'));
        assert!(body.contains(link));
        assert!(body.contains("12 Desember 2026 pukul 14.30 WIB"));
        assert!(body.contains("Pemberitahuan pemrosesan data"));
        assert!(body.contains("Pengirim data"));
        assert!(body.contains("Tujuan"));
        assert!(body.contains("cs@ruangsehat.example / 021-000"));
        // Hanya satu tautan di badan (tidak ada URL lain dari data).
        assert_eq!(body.matches("https://").count(), 1);
        for word in ["hasil", "diagnosis", "MCU", "vaksin", "lab "] {
            assert!(!body.contains(word), "{word}");
        }
        assert!(INVITATION_SUBJECT.is_ascii());
        assert!(InvitationSupportContact::parse("").is_none());
        assert!(InvitationSupportContact::parse("kontak\u{e9}").is_none());
        assert!(InvitationSupportContact::parse(&"x".repeat(121)).is_none());
    }

    #[test]
    fn expiry_text_uses_wib_in_both_indonesian_zones() {
        // 23.30 WIB = 00.30 WITA keesokan hari: teks email selalu WIB (ADR-017 butir 2).
        assert_eq!(
            expiry_text(datetime!(2026-12-31 16:30 UTC)),
            "31 Desember 2026 pukul 23.30 WIB"
        );
        assert_eq!(
            expiry_text(datetime!(2027-01-01 01:30 +08:00)),
            "1 Januari 2027 pukul 00.30 WIB"
        );
    }

    // trace: US-1908 AC4 (email terverifikasi akun = email undangan)
    #[test]
    fn emails_match_is_case_insensitive_and_rejects_empty() {
        assert!(emails_match("budi@contoh.co.id", "Budi@Contoh.co.id"));
        assert!(emails_match(" budi@contoh.co.id", "budi@contoh.co.id "));
        assert!(!emails_match("budi@contoh.co.id", "budi2@contoh.co.id"));
        assert!(!emails_match("", ""));
    }
}
