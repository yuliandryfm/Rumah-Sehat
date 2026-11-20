//! Antarmuka publik modul `privacy` untuk modul lain.
//!
//! F1-T49: tipe dan pengurai isi versi teks persetujuan (US-104 AC1).

pub use super::domain::{
    ConsentContact, ConsentContent, ConsentItem, ConsentSection, ContentProblem, REQUIRED_SECTIONS,
    parse_content,
};
pub use super::error::PrivacyError;
pub use super::service::ActiveConsentText;
