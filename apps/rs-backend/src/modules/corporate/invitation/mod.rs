//! Submodul undangan peserta korporat dan penautan akun pasien (US-1908; ADR-028 butir 2; KEPUTUSAN-267, -1415,
//! -1416). Modul kritis T1 (undangan peserta, isolasi tenant).
//!
//! Tabel (migrasi `20261209400000`): `corporate_invitation` (T), `corporate_invitation_token` (T, hash saja),
//! `corporate_invitation_status_event` (R), `corporate_invitation_state` (P), `corporate_invitation_response` (T).
//! - `domain.rs`: status, tabel transisi, status HR, pengaturan, URL tautan, badan email;
//! - `service.rs`: status untuk HR (dibaca bersama peserta beku pesanan) dan kirim ulang;
//! - `patient.rs`: pratinjau, terima, tolak oleh peserta (realm `pasien`);
//! - `worker.rs`: dispatcher dan pengirim email (proses `worker`);
//! - `audit.rs`: event E-10, E-13, E-18.

mod audit;
pub(super) mod domain;
pub(super) mod dto;
mod http;
mod patient;
mod patient_http;
mod repo;
pub(super) mod service;
pub(super) mod worker;

pub use patient::{CorporateInvitations, INVITATION_ANSWER_BUDGET};

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR (kirim ulang undangan).
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
}

/// Rute peserta di realm `pasien`.
pub(super) fn patient_router() -> PolicyRouter<AppState> {
    patient_http::router()
}
