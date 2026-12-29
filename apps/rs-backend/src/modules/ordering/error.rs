//! Galat domain modul `ordering` (coding-standards §3.2) dan pemetaannya ke kode respons ADR-034.

use crate::modules::integration_gateway::api::OutboundError;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat pemesanan. Tidak pernah memuat isi permintaan, data penerima layanan, atau harga.
#[derive(Debug)]
pub enum OrderingError {
    /// Header `Idempotency-Key` tidak ada atau bukan UUID, atau badan bukan JSON yang dapat dibaca (400 `1003`).
    BadRequest,
    /// Badan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Badan melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Isian tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Pesanan, penerima layanan, atau pilihan layanan tidak ada **atau** tidak boleh diakses (404 `3001`, KU-03).
    NotFound,
    /// Kunci idempotensi sama dengan isian berbeda (409 `3006`, KU-05).
    IdempotencyKeyReused,
    /// Identitas penerima layanan belum "Disetujui" (409 `3207`, US-107 AC1).
    IdentityNotApproved,
    /// Versi teks persetujuan berlaku belum disetujui pasien (409 `3220`, US-104 AC4, AC5).
    ConsentNotAccepted,
    /// Akun berstatus "Persetujuan ditarik" (409 `3221`, US-1601 AC2).
    ConsentWithdrawn,
    /// Akun berstatus "Pemrosesan dibatasi" (409 `3222`, US-1603 AC6).
    ProcessingRestricted,
    /// Slot tidak lagi tersedia (409 `3208`, KU-09).
    SlotUnavailable,
    /// Harga bayar berbeda dari yang ditampilkan (409 `3209`, AB-15).
    PriceChanged,
    /// Layanan belum dapat dipesan: harga bayar tidak tersedia atau perlakuan PPN belum "Bebas PPN" (409 `3213`,
    /// KEPUTUSAN-2062/2063); ditolak sebelum slot ditahan.
    NotBookable,
    /// Status pesanan tidak mengizinkan aksi ini, atau berubah bersamaan (409 `3005`, AB-36).
    StatusConflict,
    /// Pembatalan pasien saat instruksi pembayaran pesanan masih berlaku (409 `3227`, KEPUTUSAN-2240).
    PaymentInProgress,
    /// Nominal refund yang dikonfirmasi pasien berbeda dari perhitungan server (409 `3230`, US-805 AC1/AC3).
    RefundAmountChanged,
    /// Pembatalan pesanan yang sudah dibayar setelah jadwal dimulai (409 `3231`, US-805).
    ScheduleStarted,
    /// Ruang sesi konsultasi dibuka sebelum waktu mulai (409 `3239`, US-305 AC1, US-306 AC1, PRD §3.5).
    RoomNotOpen,
    /// Ruang sesi konsultasi dibuka sesudah durasi sesi habis (409 `3240`, US-305 AC4, US-306 AC3).
    SessionEnded,
    /// Harga bayar atau parameter PB-07 belum tersedia (503 `9003`, KU-08 / gagal-tertutup).
    Unavailable,
    /// Batas laju atau masa jeda pemesanan konsultasi (429 `1006`, ADR-038 butir 13).
    RateLimited,
    /// Batas pesanan konsultasi menunggu pembayaran dengan penahanan aktif (409 `3226`, ADR-038 butir 13).
    ConsultationUnpaidLimit,
    /// Pemeriksaan sinkron ke rekanan gagal (KU-08: `9003`, `4001`, `4002`, atau `9001`).
    Partner(OutboundError),
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for OrderingError {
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
            Self::IdentityNotApproved => f.write_str("identitas penerima layanan belum disetujui"),
            Self::ConsentNotAccepted => f.write_str("persetujuan versi berlaku belum diberikan"),
            Self::ConsentWithdrawn => f.write_str("persetujuan ditarik"),
            Self::ProcessingRestricted => f.write_str("pemrosesan dibatasi"),
            Self::SlotUnavailable => f.write_str("slot tidak tersedia"),
            Self::PriceChanged => f.write_str("harga berubah"),
            Self::NotBookable => f.write_str("layanan belum dapat dipesan"),
            Self::StatusConflict => f.write_str("konflik status"),
            Self::PaymentInProgress => f.write_str("instruksi pembayaran masih berlaku"),
            Self::RefundAmountChanged => f.write_str("nominal refund berubah"),
            Self::ScheduleStarted => f.write_str("jadwal sudah dimulai"),
            Self::RoomNotOpen => f.write_str("ruang sesi belum dibuka"),
            Self::SessionEnded => f.write_str("sesi sudah berakhir"),
            Self::Unavailable => f.write_str("harga atau parameter belum tersedia"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::ConsultationUnpaidLimit => f.write_str("batas pesanan konsultasi menunggu bayar"),
            Self::Partner(e) => write!(f, "rekanan: {e}"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for OrderingError {}

impl ApiError for OrderingError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::IdempotencyKeyReused => codes::IDEMPOTENCY_KEY_REUSED,
            Self::IdentityNotApproved => codes::SERVICE_IDENTITY_NOT_APPROVED,
            Self::ConsentNotAccepted => codes::BOOKING_CONSENT_NOT_ACCEPTED,
            Self::ConsentWithdrawn => codes::BOOKING_CONSENT_WITHDRAWN,
            Self::ProcessingRestricted => codes::BOOKING_PROCESSING_RESTRICTED,
            Self::SlotUnavailable => codes::ORDER_SLOT_UNAVAILABLE,
            Self::PriceChanged => codes::ORDER_PRICE_CHANGED,
            Self::NotBookable => codes::ORDER_PAYMENT_NOT_READY,
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::PaymentInProgress => codes::ORDER_PAYMENT_IN_PROGRESS,
            Self::RefundAmountChanged => codes::ORDER_REFUND_AMOUNT_CHANGED,
            Self::ScheduleStarted => codes::ORDER_SCHEDULE_STARTED,
            Self::RoomNotOpen => codes::CONSULTATION_ROOM_NOT_OPEN,
            Self::SessionEnded => codes::CONSULTATION_SESSION_ENDED,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::ConsultationUnpaidLimit => codes::CONSULTATION_UNPAID_LIMIT,
            Self::Unavailable | Self::Database => codes::UNAVAILABLE,
            Self::Partner(e) => e.response_code(),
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

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-402 (KU-05 3006, US-107 3207, KU-09 3208, AB-15 3209, KEPUTUSAN-2062 3213, KU-08 9003/4001/4002),
    // US-104 AC5 3220,
    // US-1601 AC2 3221, US-1603 AC6 3222; pembatalan pasien sebelum bayar 3005/3227 (KEPUTUSAN-2240)
    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (OrderingError::IdempotencyKeyReused, "3006", 409),
            (OrderingError::IdentityNotApproved, "3207", 409),
            (OrderingError::ConsentNotAccepted, "3220", 409),
            (OrderingError::ConsentWithdrawn, "3221", 409),
            (OrderingError::ProcessingRestricted, "3222", 409),
            (OrderingError::SlotUnavailable, "3208", 409),
            (OrderingError::PriceChanged, "3209", 409),
            (OrderingError::NotBookable, "3213", 409),
            (OrderingError::StatusConflict, "3005", 409),
            (OrderingError::PaymentInProgress, "3227", 409),
            // US-805: pembatalan sesudah bayar
            (OrderingError::RefundAmountChanged, "3230", 409),
            (OrderingError::ScheduleStarted, "3231", 409),
            // US-305 AC1/AC4, US-306 AC1/AC3: ruang sesi di luar jendela waktunya
            (OrderingError::RoomNotOpen, "3239", 409),
            (OrderingError::SessionEnded, "3240", 409),
            // ADR-038 butir 13 (batas laju/jeda 1006, batas pesanan menunggu bayar 3226)
            (OrderingError::RateLimited, "1006", 429),
            (OrderingError::ConsultationUnpaidLimit, "3226", 409),
            (OrderingError::NotFound, "3001", 404),
            (OrderingError::Unavailable, "9003", 503),
            (
                OrderingError::Partner(OutboundError::NotConfigured),
                "9003",
                503,
            ),
            (
                OrderingError::Partner(OutboundError::Timeout { transmitted: true }),
                "4001",
                504,
            ),
            (
                OrderingError::Partner(OutboundError::Rejected { status: 500 }),
                "4002",
                502,
            ),
        ];
        for (e, rc, http) in cases {
            assert_eq!(e.response_code().as_str(), rc, "{e}");
            assert_eq!(e.http_status().as_u16(), http, "{e}");
        }
    }
}
