//! Galat posting jurnal. Tanpa kode respons: belum ada endpoint; pemanggil memetakannya (coding-standards §3).
//! Pesan tidak memuat nominal, kunci, atau keterangan, sehingga aman masuk log.

use ledger::JournalError;
use std::fmt;

/// Galat posting; pemanggil wajib membatalkan transaksinya.
#[derive(Debug)]
pub enum PostError {
    /// Aturan jurnal dilanggar (crate `ledger`).
    Rule(JournalError),
    /// Draf pembalik hanya boleh lewat `reverse_entry`.
    ReversalNotAllowedHere,
    /// Gerbang posting tertutup di build non-uji: pemetaan rujukan (KEPUTUSAN-707) dan bagan akun serta pola
    /// debit/kredit (TD-130) belum ditetapkan.
    PostingGateClosed,
    /// Belum ada akun aktif untuk tujuan itu (gagal-tertutup, TD-130).
    AccountNotConfigured,
    /// Baris jurnal asal merujuk akun terhapus lunak atau tidak dikenal.
    AccountInactive,
    /// Kunci idempotensi sudah dipakai jurnal dengan isi lain (KEPUTUSAN-706).
    IdempotencyConflict,
    /// Jurnal asal tidak ditemukan.
    OriginalNotFound,
    /// Jurnal asal sudah punya pembalik lain.
    AlreadyReversed,
    /// Event audit tidak dapat disusun.
    Audit,
    /// Isi tersimpan tidak dapat dibaca.
    Corrupt,
    /// Galat database; hanya SQLSTATE yang dibawa (TD-03).
    Database {
        /// SQLSTATE bila ada.
        sqlstate: Option<String>,
    },
}

impl fmt::Display for PostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rule(e) => write!(f, "{e}"),
            Self::ReversalNotAllowedHere => f.write_str("draf pembalik ditolak di post_entry"),
            Self::PostingGateClosed => f.write_str("posting jurnal belum dibuka"),
            Self::AccountNotConfigured => f.write_str("akun jurnal belum ditetapkan"),
            Self::AccountInactive => f.write_str("akun jurnal tidak aktif"),
            Self::IdempotencyConflict => {
                f.write_str("kunci idempotensi dipakai jurnal dengan isi lain")
            }
            Self::OriginalNotFound => f.write_str("jurnal asal tidak ditemukan"),
            Self::AlreadyReversed => f.write_str("jurnal asal sudah dibalik"),
            Self::Audit => f.write_str("event audit jurnal tidak sah"),
            Self::Corrupt => f.write_str("isi jurnal tersimpan tidak sah"),
            Self::Database { sqlstate } => write!(
                f,
                "database jurnal gagal (SQLSTATE {})",
                sqlstate.as_deref().unwrap_or("-")
            ),
        }
    }
}

impl std::error::Error for PostError {}

impl From<sqlx::Error> for PostError {
    fn from(e: sqlx::Error) -> Self {
        Self::Database {
            sqlstate: e
                .as_database_error()
                .and_then(|d| d.code().map(|c| c.into_owned())),
        }
    }
}
