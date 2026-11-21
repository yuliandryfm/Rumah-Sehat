//! Antarmuka publik modul `privacy` untuk modul lain.
//!
//! - F1-T49: tipe dan pengurai isi versi teks persetujuan (US-104 AC1).
//! - F1-T50: pendaftaran pasien membaca versi berlaku ([`active_consent_text`]), memeriksa pilihan butir
//!   ([`check_selection`], US-101 AC4), lalu menulis bukti persetujuan di transaksi teraudit pemanggil
//!   ([`record_registration_consent`], US-104 AC2) dan menyertakan event E-13 yang dikembalikannya.

pub use super::domain::{
    ConsentContact, ConsentContent, ConsentItem, ConsentSection, ContentProblem, REQUIRED_SECTIONS,
    SelectionCheck, check_selection, parse_content,
};
pub use super::error::PrivacyError;
pub use super::service::{ActiveConsentText, active_consent_text, record_registration_consent};
