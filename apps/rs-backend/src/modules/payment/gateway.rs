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
//! Slice 1 US-802 hanya membangun kontrak dan verifikasi notifikasi DOKU; implementasi [`PaymentGateway`]
//! untuk DOKU Checkout dibangun di slice 3 (TD-126). Test memakai tiruan yang mengimplementasikan trait ini.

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

/// Permintaan pembuatan pembayaran (ADR-015 butir 2). Instruksi pembagian dana (US-803) ditambahkan di task
/// US-803.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePayment {
    /// ID percobaan pembayaran (`payment_attempt.id`).
    pub attempt_id: Uuid,
    /// Kunci idempotensi yang sudah tercatat **sebelum** penyedia dipanggil (ADR-015 butir 5).
    pub idempotency_key: Uuid,
    /// Referensi pembayaran yang dikirim ke penyedia dan kembali di notifikasi.
    pub payment_ref: String,
    /// Nominal = total ringkasan harga terkunci (US-802 AC1).
    pub amount: Idr,
    /// Kode metode pembayaran terpilih (`payment_method_fee.method_code`).
    pub method_code: String,
    /// Batas PB-07 terkunci.
    pub expires_at: OffsetDateTime,
}

/// Arah ke pasien setelah pembayaran dibuat (US-802 AC1).
#[derive(Clone)]
pub enum PaymentInstruction {
    /// Halaman pembayaran penyedia.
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
    /// Referensi penyedia (`payment_attempt_gateway_ref.gateway_payment_ref`).
    pub gateway_payment_ref: String,
    /// Instruksi untuk pasien.
    pub instruction: PaymentInstruction,
}

/// Status pembayaran menurut penyedia (tanya status; rekonsiliasi US-811).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayPaymentStatus {
    /// Belum dibayar.
    Pending,
    /// Dibayar.
    Paid(Idr),
    /// Gagal.
    Failed,
    /// Kedaluwarsa di penyedia.
    Expired,
    /// Dibatalkan.
    Cancelled,
    /// Tidak dikenali adaptor (gagal-tertutup: tidak pernah dianggap dibayar).
    Unknown,
}

/// Galat panggilan ke penyedia. Teks statis; tidak membawa isi respons penyedia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayError {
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

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Timeout => "gateway_timeout",
            Self::Unavailable => "gateway_unavailable",
            Self::Rejected => "gateway_rejected",
            Self::InvalidResponse => "gateway_invalid_response",
            Self::Unsupported => "gateway_unsupported",
        })
    }
}

/// Adaptor penyedia lengkap (ADR-015 butir 2). Setiap panggilan wajib berbatas waktu eksplisit
/// (coding-standards §5.6) dan tidak boleh dipanggil saat transaksi database terbuka (KEPUTUSAN-125).
pub trait PaymentGateway: NotificationVerifier {
    /// Membuat pembayaran. Pemanggilan ulang dengan `idempotency_key` yang sama tidak membuat instruksi
    /// kedua di penyedia.
    fn create_payment<'a>(
        &'a self,
        request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment>;

    /// Membatalkan instruksi pembayaran (US-802 AC4); [`GatewayError::Unsupported`] bila penyedia tidak
    /// mendukung.
    fn cancel_payment<'a>(&'a self, gateway_payment_ref: &'a str) -> GatewayFuture<'a, ()>;

    /// Menanyakan status pembayaran.
    fn payment_status<'a>(
        &'a self,
        gateway_payment_ref: &'a str,
    ) -> GatewayFuture<'a, GatewayPaymentStatus>;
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
