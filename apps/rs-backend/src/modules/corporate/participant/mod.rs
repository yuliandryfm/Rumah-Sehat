//! Submodul peserta perusahaan (CR-051 US-1918, menu Peserta HR): tabel `corporate_participant` (M, migrasi
//! `20261207100000`), daftar/tambah/detail/ubah/hapus lunak untuk HR (`/v1/corporate/participants*`). Aturan field
//! dipakai bersama unggahan US-1907 (crate `participant-import`). Grup peserta (P3) dan pemakaian peserta di pesanan
//! (P4) menyusul. Hanya [`router`] yang terlihat di luar submodul.

mod domain;
mod dto;
mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR peserta perusahaan.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
}
