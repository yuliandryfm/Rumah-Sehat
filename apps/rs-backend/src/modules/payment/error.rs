//! Galat modul `payment` (coding-standards §3.2). Pemetaan ke `ResponseCode` (docs/05-response-codes.md modul `08`)
//! ada di rute notifikasi (`http.rs`, CR-057 Paket 2A): penolakan `2009`, konflik isi `3006`, database `9003`.

use super::gateway::NotificationRejection;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case pembayaran.
#[derive(Debug)]
pub enum PaymentError {
    /// Notifikasi ditolak verifikasi (tidak disimpan). Alasan tanpa isi header/badan.
    NotificationRejected(NotificationRejection),
    /// `gateway_event_id` sudah tersimpan dengan isi berbeda: tidak diproses, dicatat sebagai anomali.
    /// Dengan tanda tangan sah ini hanya mungkin bila penyedia memakai ulang ID kejadian atau Secret Key bocor.
    NotificationConflict,
    /// Basis data tidak tersedia atau galat lain di sisi server (503/500 di endpoint).
    Database,
}

impl fmt::Display for PaymentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotificationRejected(r) => write!(f, "notification_rejected: {r}"),
            Self::NotificationConflict => f.write_str("notification_conflict"),
            Self::Database => f.write_str("database_unavailable"),
        }
    }
}

impl std::error::Error for PaymentError {}

impl From<sqlx::Error> for PaymentError {
    fn from(_: sqlx::Error) -> Self {
        // Teks galat sqlx dapat memuat nilai parameter; tidak diteruskan.
        Self::Database
    }
}

/// Galat use case tarif biaya layanan pembayaran di Back Office (CR-057 Paket 1C, US-1927). Pemetaan ke kode terdaftar
/// (docs/05-response-codes.md); tidak ada kode baru: validasi `1001`, bentrok waktu berlaku `3005`.
#[derive(Debug)]
pub enum FeeSettingError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Bukan Keuangan walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Isian tidak valid (422 `1001`), termasuk QRIS dibebankan ke pembayar (US-1927 AC2).
    Validation(Vec<FieldError>),
    /// Tarif lain untuk metode yang sama pada waktu berlaku yang sama (409 `3005`).
    Conflict,
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for FeeSettingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Conflict => f.write_str("waktu berlaku bentrok"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for FeeSettingError {}

impl ApiError for FeeSettingError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Forbidden => codes::FORBIDDEN,
            Self::Validation(_) => codes::INVALID,
            Self::Conflict => codes::STATUS_CONFLICT,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

/// Galat antrean Keuangan dana pasien yang perlu dikembalikan (TD-1205). Tidak ada kode baru: validasi `1001`.
#[derive(Debug)]
pub enum RefundQueueError {
    /// Bukan Keuangan walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Penerimaan dana tidak ada atau sudah menjadi pembayaran pesanan (404 `3001`).
    NotFound,
    /// Parameter kueri tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for RefundQueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for RefundQueueError {}

impl ApiError for RefundQueueError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Forbidden => codes::FORBIDDEN,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

impl From<sqlx::Error> for RefundQueueError {
    fn from(_: sqlx::Error) -> Self {
        // Teks galat sqlx dapat memuat nilai parameter; tidak diteruskan.
        Self::Database
    }
}

/// Galat tindak lanjut Keuangan atas refund dan kewajiban rekanan (TD-1942, US-808 AC2/AC4/AC5).
#[derive(Debug)]
pub enum RefundFinanceError {
    /// Badan permintaan tidak dapat dibaca (400 `1003`).
    BadRequest,
    /// Badan bukan `application/json` (415 `1004`).
    UnsupportedMediaType,
    /// Badan melebihi batas (413 `1005`).
    PayloadTooLarge,
    /// Bukan Keuangan walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Refund atau kewajiban tidak ada (404 `3001`).
    NotFound,
    /// Isian atau parameter tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Status saat ini tidak mengizinkan aksi (409 `3005`).
    StatusConflict,
    /// Refund pernah dikirim ke payment gateway sehingga tidak dapat dicatat sebagai transfer manual (409 `3232`).
    SentToProvider,
    /// Kewajiban Selesai dibalik langsung tanpa pengajuan yang disetujui (409 `3233`, TD-2740).
    ReversalNeedsApproval,
    /// Kewajiban masih punya pengajuan pembalikan yang menunggu keputusan (409 `3234`).
    ReversalPending,
    /// Super Admin memutuskan pengajuan yang ia ajukan sendiri (409 `3235`, pemisahan tugas).
    ReversalSelfDecision,
    /// Pengajuan pembalikan sudah diputuskan (409 `3204`).
    AlreadyDecided,
    /// Pengganti atas kewajiban yang belum dibalik, atas pengganti (hanya sekali), atau yang sudah punya pengganti lain
    /// (409 `3236`).
    ReissueNotAllowed,
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for RefundFinanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis isi tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::StatusConflict => f.write_str("konflik status"),
            Self::SentToProvider => f.write_str("refund sudah dikirim ke penyedia"),
            Self::ReversalNeedsApproval => {
                f.write_str("pembalikan kewajiban Selesai perlu persetujuan")
            }
            Self::ReversalPending => f.write_str("pengajuan pembalikan masih menunggu"),
            Self::ReversalSelfDecision => f.write_str("pengaju tidak dapat memutuskan"),
            Self::AlreadyDecided => f.write_str("pengajuan sudah diputuskan"),
            Self::ReissueNotAllowed => f.write_str("kewajiban pengganti tidak diizinkan"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for RefundFinanceError {}

impl ApiError for RefundFinanceError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Forbidden => codes::FORBIDDEN,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::SentToProvider => codes::REFUND_SENT_TO_PROVIDER,
            Self::ReversalNeedsApproval => codes::PARTNER_OBLIGATION_REVERSAL_NEEDS_APPROVAL,
            Self::ReversalPending => codes::PARTNER_OBLIGATION_REVERSAL_PENDING,
            Self::ReversalSelfDecision => codes::PARTNER_OBLIGATION_REVERSAL_SELF_DECISION,
            Self::AlreadyDecided => codes::ALREADY_DECIDED,
            Self::ReissueNotAllowed => codes::PARTNER_OBLIGATION_REISSUE_NOT_ALLOWED,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

impl From<sqlx::Error> for RefundFinanceError {
    fn from(_: sqlx::Error) -> Self {
        // Teks galat sqlx dapat memuat nilai parameter; tidak diteruskan.
        Self::Database
    }
}

/// Galat laporan transaksi pasien Keuangan (US-811). Tidak ada kode baru: validasi dan hasil terlalu besar `1001`.
#[derive(Debug)]
pub enum TransactionReportError {
    /// Sub-peran tidak berhak walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Parameter kueri tidak valid, atau hasil melebihi batas ringkasan/ekspor (422 `1001`).
    Validation(Vec<FieldError>),
    /// Ekspor melewati anggaran per akun atau slot ekspor bersamaan penuh (429 `1006`, TD-1622).
    RateLimited,
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga, termasuk data tidak konsisten dan event E-12 gagal ditulis (500 `9001`).
    Internal(&'static str),
}

impl fmt::Display for TransactionReportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::RateLimited => f.write_str("terlalu banyak permintaan"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for TransactionReportError {}

impl ApiError for TransactionReportError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Forbidden => codes::FORBIDDEN,
            Self::Validation(_) => codes::INVALID,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

impl From<sqlx::Error> for TransactionReportError {
    fn from(_: sqlx::Error) -> Self {
        // Teks galat sqlx dapat memuat nilai parameter; tidak diteruskan.
        Self::Database
    }
}

/// Galat pembayaran pesanan pasien (US-802 slice 2). Tidak pernah memuat nominal, referensi DOKU, atau URL.
#[derive(Debug)]
pub enum PatientPaymentError {
    /// Header `Idempotency-Key` tidak ada atau bukan UUID, atau badan tidak dapat dibaca (400 `1003`).
    BadRequest,
    /// Badan tanpa `Content-Type: application/json` (415 `1004`).
    UnsupportedMediaType,
    /// Badan melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Isian tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Pesanan atau percobaan tidak ada **atau** milik pasien lain (404 `3001`, KU-03).
    NotFound,
    /// Kunci idempotensi sama dengan isian berbeda (409 `3006`, KU-05).
    IdempotencyKeyReused,
    /// Status percobaan berubah bersamaan atau tidak mengizinkan aksi (409 `3005`).
    StatusConflict,
    /// Pesanan tidak dapat dibayar (409 `3210`).
    OrderNotPayable,
    /// Metode tidak ditawarkan (409 `3211`).
    MethodUnavailable,
    /// Total berubah sejak ditampilkan (409 `3212`).
    TotalChanged,
    /// Pembayaran belum dapat dibuat (409 `3213`).
    NotReady,
    /// Bukti pembayaran belum ada karena pesanan belum dibayar (409 `3214`, US-804).
    ReceiptUnavailable,
    /// Butir wajib versi teks persetujuan berlaku belum disetujui (409 `3220`, US-104 AC4/AC5; TD-739).
    ConsentNotAccepted,
    /// Akun "Persetujuan ditarik" (409 `3221`, US-1601 AC2; TD-739).
    ConsentWithdrawn,
    /// Akun "Pemrosesan dibatasi" (409 `3222`, US-1603 AC6; TD-739).
    ProcessingRestricted,
    /// Penyedia tidak menjawab dalam batas waktu (504 `4001`).
    UpstreamTimeout,
    /// Penyedia menjawab galat atau jawaban tidak sah (502 `4002`).
    UpstreamBadGateway,
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for PatientPaymentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::IdempotencyKeyReused => {
                f.write_str("kunci idempotensi dipakai dengan isi berbeda")
            }
            Self::StatusConflict => f.write_str("konflik status"),
            Self::OrderNotPayable => f.write_str("pesanan tidak dapat dibayar"),
            Self::MethodUnavailable => f.write_str("metode tidak tersedia"),
            Self::TotalChanged => f.write_str("total berubah"),
            Self::NotReady => f.write_str("pembayaran belum dapat dibuat"),
            Self::ReceiptUnavailable => f.write_str("bukti pembayaran belum tersedia"),
            Self::ConsentNotAccepted => f.write_str("persetujuan versi berlaku belum diberikan"),
            Self::ConsentWithdrawn => f.write_str("persetujuan ditarik"),
            Self::ProcessingRestricted => f.write_str("pemrosesan dibatasi"),
            Self::UpstreamTimeout => f.write_str("penyedia tidak menjawab"),
            Self::UpstreamBadGateway => f.write_str("penyedia menjawab galat"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for PatientPaymentError {}

impl ApiError for PatientPaymentError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::IdempotencyKeyReused => codes::IDEMPOTENCY_KEY_REUSED,
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::OrderNotPayable => codes::ORDER_NOT_PAYABLE,
            Self::MethodUnavailable => codes::ORDER_PAYMENT_METHOD_UNAVAILABLE,
            Self::TotalChanged => codes::ORDER_PAYMENT_TOTAL_CHANGED,
            Self::NotReady => codes::ORDER_PAYMENT_NOT_READY,
            Self::ReceiptUnavailable => codes::ORDER_PAYMENT_RECEIPT_UNAVAILABLE,
            Self::ConsentNotAccepted => codes::BOOKING_CONSENT_NOT_ACCEPTED,
            Self::ConsentWithdrawn => codes::BOOKING_CONSENT_WITHDRAWN,
            Self::ProcessingRestricted => codes::BOOKING_PROCESSING_RESTRICTED,
            Self::UpstreamTimeout => codes::UPSTREAM_TIMEOUT,
            Self::UpstreamBadGateway => codes::UPSTREAM_BAD_GATEWAY,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

/// Pelanggaran unik deret berlaku-mulai menjadi 409; pelanggaran trigger penjaga (42501) dan CHECK/FK (kelas 23)
/// berarti kode melanggar aturan yang seharusnya sudah dijaga aplikasi (500). Pesan galat database tidak diteruskan.
impl From<sqlx::Error> for FeeSettingError {
    fn from(e: sqlx::Error) -> Self {
        match e.as_database_error().and_then(|d| d.constraint()) {
            Some("uqp_payment_method_fee_segment_method_code_effective_from") => Self::Conflict,
            _ => match e.as_database_error().and_then(|d| d.code()) {
                Some(code) if code == "42501" || code.starts_with("23") => {
                    Self::Internal("database_rule_violation")
                }
                _ => Self::Database,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-1942 (kode umum + 3232 transfer manual atas refund yang sudah dikirim ke penyedia)
    #[test]
    fn refund_finance_errors_map_to_registered_codes() {
        let cases = [
            (RefundFinanceError::BadRequest, "1003", 400),
            (RefundFinanceError::UnsupportedMediaType, "1004", 415),
            (RefundFinanceError::PayloadTooLarge, "1005", 413),
            (RefundFinanceError::Forbidden, "2003", 403),
            (RefundFinanceError::NotFound, "3001", 404),
            (RefundFinanceError::Validation(vec![]), "1001", 422),
            (RefundFinanceError::StatusConflict, "3005", 409),
            (RefundFinanceError::SentToProvider, "3232", 409),
            (RefundFinanceError::Database, "9003", 503),
            (RefundFinanceError::Internal("x"), "9001", 500),
        ];
        for (e, code, status) in cases {
            assert_eq!(e.response_code().as_str(), code);
            assert_eq!(e.http_status().as_u16(), status);
        }
    }

    #[test]
    fn fee_setting_errors_map_to_registered_codes() {
        let cases = [
            (FeeSettingError::BadRequest, "1003"),
            (FeeSettingError::UnsupportedMediaType, "1004"),
            (FeeSettingError::PayloadTooLarge, "1005"),
            (FeeSettingError::Forbidden, "2003"),
            (FeeSettingError::Validation(vec![]), "1001"),
            (FeeSettingError::Conflict, "3005"),
            (FeeSettingError::Database, "9003"),
            (FeeSettingError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    // trace: US-802 AC4 (3210), US-801 AC1/AB-12 (3211), US-801 AC5 (3212), US-802 AC1 (3213), US-804 AC1 (3214), KU-03,
    // KU-05, TD-739 (US-104 AC5 3220, US-1601 AC2 3221, US-1603 AC6 3222)
    #[test]
    fn patient_payment_errors_map_to_registered_codes() {
        let cases = [
            (PatientPaymentError::NotFound, "3001", 404),
            (PatientPaymentError::IdempotencyKeyReused, "3006", 409),
            (PatientPaymentError::StatusConflict, "3005", 409),
            (PatientPaymentError::OrderNotPayable, "3210", 409),
            (PatientPaymentError::MethodUnavailable, "3211", 409),
            (PatientPaymentError::TotalChanged, "3212", 409),
            (PatientPaymentError::NotReady, "3213", 409),
            (PatientPaymentError::ReceiptUnavailable, "3214", 409),
            (PatientPaymentError::ConsentNotAccepted, "3220", 409),
            (PatientPaymentError::ConsentWithdrawn, "3221", 409),
            (PatientPaymentError::ProcessingRestricted, "3222", 409),
            (PatientPaymentError::UpstreamTimeout, "4001", 504),
            (PatientPaymentError::UpstreamBadGateway, "4002", 502),
            (PatientPaymentError::Database, "9003", 503),
            (PatientPaymentError::Internal("x"), "9001", 500),
        ];
        for (e, code, http) in cases {
            assert_eq!(e.response_code().as_str(), code, "{e}");
            assert_eq!(e.http_status().as_u16(), http, "{e}");
        }
    }
}

/// Galat klaim refund pasien (US-807 bagian 1: pengajuan, daftar, detail, penanda kelayakan).
#[derive(Debug)]
pub enum ClaimError {
    /// Badan permintaan tidak dapat dibaca (400 `1003`).
    BadRequest,
    /// Akun belum memiliki data pasien, pesanan atau klaim tidak ada atau milik pasien lain (404 `3001`, KU-03).
    NotFound,
    /// Badan permintaan terlalu besar (413 `1005`).
    PayloadTooLarge,
    /// Badan bukan JSON (415 `1004`).
    UnsupportedMediaType,
    /// Isian tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Pesanan tidak memenuhi syarat klaim atau di luar batas pengajuan (409 `3237`, US-807 AC1).
    NotAvailable,
    /// Pesanan sudah punya klaim (409 `3238`, US-807 AC2 KU-05).
    AlreadyClaimed,
    /// Klaim sudah diputuskan (409 `3204`; keputusan final, AB-36).
    AlreadyDecided,
    /// Pesanan klaim sudah punya refund lain sehingga klaim tidak dapat disetujui (409 `3241`, US-807 AC3, TD-2853).
    OrderRefunded,
    /// Pemutus di luar wewenangnya: klaim tereskalasi hanya Super Admin, selainnya Layanan Pelanggan (409 `3242`, AB-33).
    DeciderNotPermitted,
    /// Kuota slot unggah foto bukti per akun per jam tercapai (429 `1006`, TD-2892).
    RateLimited,
    /// Database, keyring, PB-15/PB-05 tanpa nilai berlaku, atau dependensi belum terpasang (503 `9003`).
    Unavailable,
    /// Galat tak terduga (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::PayloadTooLarge => f.write_str("badan terlalu besar"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::NotAvailable => f.write_str("klaim tidak tersedia untuk pesanan ini"),
            Self::AlreadyClaimed => f.write_str("pesanan sudah punya klaim"),
            Self::AlreadyDecided => f.write_str("klaim sudah diputuskan"),
            Self::OrderRefunded => f.write_str("pesanan sudah punya refund lain"),
            Self::DeciderNotPermitted => f.write_str("klaim di luar wewenang pemutus"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ClaimError {}

impl ApiError for ClaimError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::NotFound => codes::NOT_FOUND,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::Validation(_) => codes::INVALID,
            Self::NotAvailable => codes::REFUND_CLAIM_NOT_AVAILABLE,
            Self::AlreadyClaimed => codes::REFUND_CLAIM_EXISTS,
            Self::AlreadyDecided => codes::ALREADY_DECIDED,
            Self::OrderRefunded => codes::REFUND_CLAIM_ORDER_REFUNDED,
            Self::DeciderNotPermitted => codes::REFUND_CLAIM_DECIDER_NOT_PERMITTED,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}
