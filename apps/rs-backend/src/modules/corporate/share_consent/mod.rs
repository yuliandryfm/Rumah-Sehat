//! Submodul persetujuan berbagi ringkasan hasil oleh peserta korporat tertaut (US-1913; ADR-028 butir 3,
//! KEPUTUSAN-257). Modul kritis T1 (persetujuan dan hak subjek data EP-16; persetujuan berbagi ringkasan hasil peserta,
//! AB-87).
//!
//! Tabel (migrasi `20261217600000`): `corporate_share_consent_record` (L, append-only), bukti per penautan (jawaban
//! undangan `accepted`, US-1908) dengan versi teks `consent_text_version` jenis `corporate_result_sharing` (dibaca lewat
//! `privacy::api`).
//! - `service.rs`: keadaan dan keputusan (beri/tarik) peserta, E-13;
//! - `http.rs`, `dto.rs`: `GET`/`PUT /patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent`;
//! - `repo.rs`: SQL.
//!
//! Pembaca persetujuan aktif untuk HR (US-1914) ada di `order/result_summary.rs` (`shared_rows`). Memberi persetujuan
//! dan pembacaan HR sama-sama digerbang identitas akun tertaut yang cocok dengan snapshot peserta (temuan keamanan k33
//! lanjutan, AB-87; lihat `service.rs` langkah 1).

mod dto;
mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute peserta di realm `pasien`.
pub(super) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
}
