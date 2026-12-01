//! Galat modul `payment` (coding-standards §3.2). Slice 1 US-802 belum punya endpoint, sehingga belum ada
//! kode respons modul `08`; pemetaan ke `ResponseCode` (docs/05-response-codes.md) ditambahkan bersama
//! endpoint notifikasi (slice 2, TD-126).

use super::gateway::NotificationRejection;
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
