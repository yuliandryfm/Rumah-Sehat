//! Antarmuka publik modul `privacy` untuk modul lain.
//!
//! - F1-T49: tipe dan pengurai isi versi teks persetujuan (US-104 AC1).
//! - F1-T50: pendaftaran pasien membaca versi berlaku ([`active_consent_text`]), memeriksa pilihan butir
//!   ([`check_selection`], US-101 AC4), lalu menulis bukti persetujuan di transaksi teraudit pemanggil
//!   ([`record_registration_consent`], US-104 AC2) dan menyertakan event E-13 yang dikembalikannya.
//! - Gate production (KEPUTUSAN-289): [`ConsentTextReadiness`] membuat proses `api` dengan `DEPLOY_ENV=production`
//!   tidak siap selama versi teks yang berlaku masih draf (atau belum ada versi berlaku).

pub use super::domain::{
    ConsentContact, ConsentContent, ConsentItem, ConsentSection, ContentProblem, REQUIRED_SECTIONS,
    SelectionCheck, check_selection, parse_content,
};
pub use super::error::PrivacyError;
pub use super::service::{ActiveConsentText, active_consent_text, record_registration_consent};
pub use super::service::{ConsentTextReadiness, is_final_text};
