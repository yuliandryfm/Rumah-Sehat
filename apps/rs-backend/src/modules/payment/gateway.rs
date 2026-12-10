//! Port adaptor payment gateway (ADR-015 butir 2): modul pembayaran berbicara ke penyedia hanya lewat
//! antarmuka di sini, sehingga penyedia dapat diganti (DOKU utama, Xendit cadangan; `[USER] T5-Q3`) tanpa
//! mengubah use case.
//!
//! Dua trait:
//! - [`NotificationVerifier`]: verifikasi keaslian notifikasi HTTP penyedia dan normalisasi isinya (NFR-INT-04,
//!   US-802 AC2). Murni (tanpa I/O), menerima waktu dari pemanggil (`Clock`, coding-standards §5.7).
//! - [`PaymentGateway`]: buat pembayaran, batalkan instruksi, dan tanya status (US-802 AC1, AC4). Refund
//!   (US-806) dan laporan pembagian/penyelesaian (US-803, US-811) ditambahkan di task masing-masing.
//!
//! Slice 1 US-802 membangun kontrak dan verifikasi notifikasi DOKU. CR-057 Paket 2 (TD-127) menambah satu
//! metode terpilih, masa berlaku dalam menit, dan pembagian dana `FIX` di [`CreatePayment`], jawaban cek status
//! yang tervalidasi ([`GatewayStatusReport`]), dan implementasi DOKU Checkout (`doku_checkout.rs`). Test memakai
//! tiruan yang mengimplementasikan trait ini.

use super::reference::GatewayOrderRef;
use foundation::{Idr, Sensitive, Uuid};
use serde_json::{Map, Value as Json};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use time::OffsetDateTime;

/// Future boxed supaya trait dapat dipakai sebagai `dyn` (pola `crypto::DataKeyFuture`).
pub type GatewayFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, GatewayError>> + Send + 'a>>;

/// Header notifikasi yang dibutuhkan verifikasi. Nilai diambil handler apa adanya dari permintaan HTTP.
/// `signature` tidak pernah tampil di `Debug`.
#[derive(Clone, Default)]
pub struct NotificationHeaders {
    /// `Client-Id`.
    pub client_id: Option<String>,
    /// `Request-Id` (ID kejadian penyedia).
    pub request_id: Option<String>,
    /// `Request-Timestamp`.
    pub request_timestamp: Option<String>,
    /// `Signature`.
    pub signature: Option<Sensitive<String>>,
}

impl fmt::Debug for NotificationHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NotificationHeaders")
            .field("client_id", &self.client_id)
            .field("request_id", &self.request_id)
            .field("request_timestamp", &self.request_timestamp)
            .field("signature", &self.signature.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Notifikasi mentah yang diterima endpoint: header dan badan **byte persis seperti diterima** (digest
/// dihitung atas byte ini, bukan atas JSON yang diserialisasi ulang).
#[derive(Debug, Clone, Copy)]
pub struct NotificationRequest<'a> {
    /// Header yang relevan.
    pub headers: &'a NotificationHeaders,
    /// Badan permintaan.
    pub body: &'a [u8],
}

/// Jenis notifikasi setelah dinormalisasi (`payment_gateway_notification.event_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    /// Pembayaran berhasil (dana diterima).
    PaymentSucceeded,
    /// Pembayaran gagal.
    PaymentFailed,
    /// Asli dari penyedia, tetapi jenis/statusnya tidak dikenali adaptor (misalnya void, refund, capture, atau
    /// status baru). Disimpan sebagai bukti, tidak pernah mengonfirmasi pesanan (gagal-tertutup, KEPUTUSAN-692).
    Unrecognized,
}

impl NotificationKind {
    /// Kode di database (CHECK `ck_payment_gateway_notification_event_type`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PaymentSucceeded => "payment_succeeded",
            Self::PaymentFailed => "payment_failed",
            Self::Unrecognized => "unrecognized",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (galat data).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "payment_succeeded" => Some(Self::PaymentSucceeded),
            "payment_failed" => Some(Self::PaymentFailed),
            "unrecognized" => Some(Self::Unrecognized),
            _ => None,
        }
    }
}

/// Notifikasi yang lolos verifikasi keaslian, sudah dinormalisasi dan disaring daftar izin.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedNotification {
    /// ID kejadian unik lintas penyedia: `<penyedia>:<ID kejadian penyedia>` (KEPUTUSAN-694).
    pub gateway_event_id: String,
    /// Jenis notifikasi.
    pub kind: NotificationKind,
    /// Referensi pembayaran yang dikirim saat pembuatan (untuk DOKU: `order.invoice_number`).
    pub gateway_payment_ref: Option<String>,
    /// Nominal menurut penyedia (Rupiah utuh, `>= 0`).
    pub amount: Option<Idr>,
    /// Waktu transaksi menurut penyedia.
    pub occurred_at: Option<OffsetDateTime>,
    /// Field dari daftar izin saja (tanpa data pembayar, nomor kartu/rekening, atau rahasia; KEPUTUSAN-42,
    /// KEPUTUSAN-693).
    pub payload_sanitized: Map<String, Json>,
    /// Bagian badan yang tidak terbaca (nama tetap, tanpa nilai): tidak disalin dan memicu peringatan. Kosong
    /// untuk notifikasi normal.
    pub defects: Vec<&'static str>,
}

/// Alasan notifikasi ditolak. Teks statis, tidak pernah memuat isi header atau badan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationRejection {
    /// Header wajib tidak ada, kosong, terlalu panjang, atau memuat karakter kendali.
    MissingOrInvalidHeader,
    /// `Client-Id` bukan milik Ruang Sehat.
    UnknownClient,
    /// Bentuk `Signature` tidak sah (awalan algoritma atau base64).
    MalformedSignature,
    /// Tanda tangan tidak cocok (isi diubah, rahasia lain, atau komponen lain).
    InvalidSignature,
    /// `Request-Timestamp` bukan ISO 8601/RFC 3339.
    MalformedTimestamp,
    /// `Request-Timestamp` di luar jendela kesegaran (terlalu lama atau terlalu jauh di depan; replay).
    StaleTimestamp,
    /// Badan melebihi batas ukuran.
    BodyTooLarge,
}

impl NotificationRejection {
    /// Kode alasan untuk log (tanpa nilai).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingOrInvalidHeader => "missing_or_invalid_header",
            Self::UnknownClient => "unknown_client",
            Self::MalformedSignature => "malformed_signature",
            Self::InvalidSignature => "invalid_signature",
            Self::MalformedTimestamp => "malformed_timestamp",
            Self::StaleTimestamp => "stale_timestamp",
            Self::BodyTooLarge => "body_too_large",
        }
    }

    /// Apakah penolakan ini menyangkut keaslian pengirim (dicatat di security log sebagai tanda tangan
    /// webhook tidak valid, ADR-010). Stempel waktu usang atau rusak dinilai setelah tanda tangan sah, sehingga
    /// dicatat sebagai anomali tersendiri (review C-3).
    pub const fn is_authenticity_failure(self) -> bool {
        !matches!(
            self,
            Self::BodyTooLarge | Self::MalformedTimestamp | Self::StaleTimestamp
        )
    }
}

impl fmt::Display for NotificationRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Verifikasi keaslian dan normalisasi notifikasi satu penyedia.
pub trait NotificationVerifier: Send + Sync {
    /// Kode penyedia (awalan `gateway_event_id`), misalnya `doku`.
    fn provider(&self) -> &'static str;

    /// Memverifikasi notifikasi pada instan `now` (jam server). Tanpa I/O.
    fn authenticate(
        &self,
        request: NotificationRequest<'_>,
        now: OffsetDateTime,
    ) -> Result<VerifiedNotification, NotificationRejection>;
}

/// Kode metode pembayaran penyedia (`payment_method_fee.method_code`, DD A6.4 "kode metode dari penyedia"),
/// dikirim sebagai satu-satunya isi `payment.payment_method_types` DOKU `[SRC-1947]` (ADR-036 butir 6). Bentuk
/// `[A-Z0-9_]{1,64}` (contoh resmi `QRIS`, `CREDIT_CARD`, `VIRTUAL_ACCOUNT_BCA` `[SRC-1947]`); daftar kode yang
/// aktif untuk merchant Ruang Sehat `[TIDAK DIKETAHUI]` (PT-36), jadi tidak dikunci ke daftar tetap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentMethodCode(String);

impl PaymentMethodCode {
    /// Memvalidasi kode metode.
    pub fn parse(raw: &str) -> Result<Self, InvalidPaymentRequest> {
        let ok = !raw.is_empty()
            && raw.len() <= 64
            && raw
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if ok {
            Ok(Self(raw.to_owned()))
        } else {
            Err(InvalidPaymentRequest::MethodCode)
        }
    }

    /// Teks kode.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Masa berlaku instruksi dalam menit (`payment.payment_due_date`, bawaan DOKU 60 menit, isian maks. 6 digit
/// `[SRC-1947]`). Batas maksimum per metode `[TIDAK DIKETAHUI]` (PT-36, PB-26): adaptor membatasinya lagi dengan
/// nilai konfigurasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DueMinutes(u32);

/// Batas isian `payment_due_date` (6 digit) `[SRC-1947]`.
pub const MAX_DUE_MINUTES_FIELD: u32 = 999_999;

impl DueMinutes {
    /// 1..=999999 menit.
    pub fn new(minutes: u32) -> Result<Self, InvalidPaymentRequest> {
        if (1..=MAX_DUE_MINUTES_FIELD).contains(&minutes) {
            Ok(Self(minutes))
        } else {
            Err(InvalidPaymentRequest::DueMinutes)
        }
    }

    /// Nilai menit.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Satu baris pembagian dana bertipe `FIX` (`additional_info.settlement[]`, `[SRC-1946]`; ADR-036 butir 1:
/// satu baris bagian klinik). `PERCENTAGE` tidak dipakai Ruang Sehat (KEPUTUSAN-1625).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementInstruction {
    /// `bank_account_settlement_id` dari DOKU Back Office (rekening Verified, `[SRC-1946]`). Bentuk resmi
    /// `[TIDAK DIKETAHUI]`; sampel `SBA-0001-123123123`, jadi divalidasi longgar `[A-Za-z0-9_-]{1,64}`.
    bank_account_settlement_id: String,
    /// Nominal tetap Rupiah (> 0).
    value: Idr,
}

impl SettlementInstruction {
    /// Memvalidasi satu baris.
    pub fn fix(
        bank_account_settlement_id: &str,
        value: Idr,
    ) -> Result<Self, InvalidPaymentRequest> {
        let id_ok = !bank_account_settlement_id.is_empty()
            && bank_account_settlement_id.len() <= 64
            && bank_account_settlement_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !id_ok {
            return Err(InvalidPaymentRequest::SettlementAccount);
        }
        if value.get() <= 0 {
            return Err(InvalidPaymentRequest::SettlementValue);
        }
        Ok(Self {
            bank_account_settlement_id: bank_account_settlement_id.to_owned(),
            value,
        })
    }

    /// ID rekening settlement DOKU.
    pub fn bank_account_settlement_id(&self) -> &str {
        &self.bank_account_settlement_id
    }

    /// Nominal tetap.
    pub const fn value(&self) -> Idr {
        self.value
    }
}

/// Permintaan pembayaran tidak sah sebelum penyedia dipanggil (tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidPaymentRequest {
    /// Nominal ≤ 0 atau lebih dari 12 digit (`order.amount` maks. 12 `[SRC-1124]`).
    Amount,
    /// Kode metode tidak sah.
    MethodCode,
    /// Masa berlaku di luar batas.
    DueMinutes,
    /// ID rekening settlement tidak sah.
    SettlementAccount,
    /// Nominal baris pembagian ≤ 0.
    SettlementValue,
    /// Jumlah baris pembagian melebihi batas, atau total pembagian tidak lebih kecil dari nominal pembayaran
    /// (pembagian yang tidak muat tidak dijalankan DOKU dan seluruh dana jatuh ke rekening utama `[SRC-1946]`).
    SettlementExceeds,
}

impl InvalidPaymentRequest {
    /// Kode untuk log.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Amount => "amount",
            Self::MethodCode => "method_code",
            Self::DueMinutes => "due_minutes",
            Self::SettlementAccount => "settlement_account",
            Self::SettlementValue => "settlement_value",
            Self::SettlementExceeds => "settlement_exceeds",
        }
    }
}

impl fmt::Display for InvalidPaymentRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Nominal maksimum `order.amount` (12 digit, `[SRC-1124]`).
pub const MAX_ORDER_AMOUNT_IDR: i64 = 999_999_999_999;

/// Permintaan pembuatan pembayaran (ADR-015 butir 2, ADR-036 butir 6). Nominal, metode, dan pembagian dana
/// dibentuk server dari data terkunci; pemanggil (Paket 3) menyimpan percobaan bersama `idempotency_key`
/// **sebelum** penyedia dipanggil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePayment {
    /// ID percobaan pembayaran.
    pub attempt_id: Uuid,
    /// Kunci idempotensi yang sudah tercatat; dikirim sebagai `Request-Id` `[SRC-1125]`.
    pub idempotency_key: Uuid,
    /// Referensi pembayaran (`order.invoice_number`), juga kunci cek status.
    pub payment_ref: GatewayOrderRef,
    /// Nominal yang dibayar (> 0, maks. 12 digit).
    pub amount: Idr,
    /// Satu metode terpilih (`payment_method_types`).
    pub method: PaymentMethodCode,
    /// Masa berlaku instruksi dalam menit.
    pub due_minutes: DueMinutes,
    /// Pembagian dana `FIX`; kosong = tanpa `additional_info.settlement` (pembayaran pasien sebelum US-803).
    pub settlement: Vec<SettlementInstruction>,
}

/// Arah ke pembayar setelah pembayaran dibuat (US-802 AC1, US-1921).
#[derive(Clone)]
pub enum PaymentInstruction {
    /// Halaman pembayaran penyedia (`response.payment.url` DOKU). Tidak pernah masuk log (ADR-036 butir 12).
    RedirectUrl(Sensitive<String>),
}

impl fmt::Debug for PaymentInstruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RedirectUrl(_) => f.write_str("RedirectUrl([REDACTED])"),
        }
    }
}

/// Hasil pembuatan pembayaran di penyedia.
#[derive(Debug, Clone)]
pub struct CreatedPayment {
    /// Referensi sesi dari penyedia (DOKU: `response.payment.token_id`), untuk
    /// `b2b_payment_attempt_gateway_ref.gateway_session_ref`.
    pub gateway_session_ref: String,
    /// Instruksi untuk pembayar.
    pub instruction: PaymentInstruction,
    /// Batas halaman pembayaran menurut penyedia (DOKU: `response.payment.expired_date`), bila terbaca.
    pub expires_at: Option<OffsetDateTime>,
    /// `true` bila penyedia menjawab permintaan ulang dengan `Request-Id` yang sama (DOKU: 409 dengan respons
    /// yang sama `[SRC-1125]`): bukan instruksi kedua.
    pub replayed: bool,
}

/// Status pembayaran menurut penyedia (cek status ADR-033 butir 10; rekonsiliasi US-811, US-1924).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayPaymentStatus {
    /// Belum dibayar.
    Pending,
    /// Dibayar.
    Paid,
    /// Gagal.
    Failed,
    /// Kedaluwarsa di penyedia.
    Expired,
    /// Dibatalkan.
    Cancelled,
    /// Dana dikembalikan (TD-127 G1: varian sendiri, tidak pernah dianggap dibayar).
    Refunded,
    /// Tidak dikenali adaptor (gagal-tertutup: tidak pernah dianggap dibayar dan tidak final).
    Unknown,
}

impl GatewayPaymentStatus {
    /// Kode untuk log.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Paid => "paid",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Refunded => "refunded",
            Self::Unknown => "unknown",
        }
    }
}

/// Jawaban cek status penyedia yang sudah divalidasi adaptor: referensinya sama dengan yang ditanyakan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayStatusReport {
    /// Referensi yang ditanyakan (sudah dipastikan sama dengan `order.invoice_number` jawaban).
    pub payment_ref: GatewayOrderRef,
    /// Status.
    pub status: GatewayPaymentStatus,
    /// Nominal menurut penyedia, bila ada dan terbaca utuh.
    pub amount: Option<Idr>,
    /// Kandidat ID transaksi penyedia (DOKU: `transaction.original_request_id`). Field DOKU yang unik per
    /// transaksi `[TIDAK DIKETAHUI]` (TD-125d): tidak dipakai sebagai kunci keunikan dana sampai dikonfirmasi.
    pub transaction_ref: Option<String>,
}

/// Galat panggilan ke penyedia. Teks statis; tidak membawa isi respons penyedia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayError {
    /// Permintaan tidak sah sebelum dikirim (penyedia tidak dipanggil).
    InvalidRequest(InvalidPaymentRequest),
    /// Batas waktu habis (KU-08).
    Timeout,
    /// Penyedia tidak dapat dihubungi atau menjawab 5xx.
    Unavailable,
    /// Penyedia menolak permintaan (4xx).
    Rejected,
    /// Respons penyedia tidak dapat dibaca atau tidak lolos verifikasi.
    InvalidResponse,
    /// Penyedia tidak mendukung aksi ini (misalnya pembatalan instruksi, US-802 AC4 "bila penyedia
    /// mendukungnya").
    Unsupported,
}

impl GatewayError {
    /// Kode untuk log dan `job.last_error` (snake_case, tanpa nilai).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "gateway_invalid_request",
            Self::Timeout => "gateway_timeout",
            Self::Unavailable => "gateway_unavailable",
            Self::Rejected => "gateway_rejected",
            Self::InvalidResponse => "gateway_invalid_response",
            Self::Unsupported => "gateway_unsupported",
        }
    }
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Adaptor pembayaran penyedia (ADR-015 butir 2). Setiap panggilan wajib berbatas waktu eksplisit
/// (coding-standards §5.6) dan tidak boleh dipanggil saat transaksi database terbuka (KEPUTUSAN-125).
/// Verifikasi notifikasi terpisah ([`NotificationVerifier`]) karena rute notifikasi dan job memakai bagian
/// yang berbeda (CR-057 Paket 2).
pub trait PaymentGateway: Send + Sync {
    /// Kode penyedia, misalnya `doku`.
    fn provider(&self) -> &'static str;

    /// Membuat pembayaran. Pemanggilan ulang dengan `idempotency_key` yang sama tidak membuat instruksi
    /// kedua di penyedia.
    fn create_payment<'a>(
        &'a self,
        request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment>;

    /// Membatalkan instruksi pembayaran (US-802 AC4); [`GatewayError::Unsupported`] bila penyedia tidak
    /// mendukung.
    fn cancel_payment<'a>(&'a self, payment_ref: &'a GatewayOrderRef) -> GatewayFuture<'a, ()>;

    /// Menanyakan status pembayaran (ADR-033 butir 10).
    fn payment_status<'a>(
        &'a self,
        payment_ref: &'a GatewayOrderRef,
    ) -> GatewayFuture<'a, GatewayStatusReport>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_codes_round_trip_and_unknown_code_is_rejected() {
        for k in [
            NotificationKind::PaymentSucceeded,
            NotificationKind::PaymentFailed,
            NotificationKind::Unrecognized,
        ] {
            assert_eq!(NotificationKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(NotificationKind::parse("SUCCESS"), None);
        assert_eq!(NotificationKind::parse(""), None);
    }

    #[test]
    fn headers_debug_hides_signature() {
        let h = NotificationHeaders {
            client_id: Some("MCH-1".into()),
            request_id: Some("r-1".into()),
            request_timestamp: Some("2027-01-10T03:00:00Z".into()),
            signature: Some(Sensitive::new("HMACSHA256=rahasia".into())),
        };
        let out = format!("{h:?}");
        assert!(out.contains("REDACTED"));
        assert!(!out.contains("rahasia"));
    }

    #[test]
    fn instruction_debug_hides_url() {
        let i = PaymentInstruction::RedirectUrl(Sensitive::new(
            "https://pay.example/token-rahasia".into(),
        ));
        assert!(!format!("{i:?}").contains("token-rahasia"));
    }

    #[test]
    fn only_size_and_signed_timestamp_problems_are_not_authenticity_failures() {
        assert!(NotificationRejection::InvalidSignature.is_authenticity_failure());
        assert!(!NotificationRejection::StaleTimestamp.is_authenticity_failure());
        assert!(NotificationRejection::UnknownClient.is_authenticity_failure());
        assert!(!NotificationRejection::MalformedTimestamp.is_authenticity_failure());
        assert!(!NotificationRejection::BodyTooLarge.is_authenticity_failure());
    }
}
