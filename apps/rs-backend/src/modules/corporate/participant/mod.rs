//! Submodul peserta perusahaan (CR-051 US-1918, menu Peserta HR): tabel `corporate_participant` (M, migrasi
//! `20261207100000`), daftar/tambah/detail/ubah/hapus lunak untuk HR (`/v1/corporate/participants*`). Aturan field
//! dipakai bersama unggahan US-1907 (crate `participant-import`). Grup peserta (CR-051 P3, US-1919): tabel
//! `corporate_participant_group` dan `corporate_participant_group_member` (M, migrasi `20261207300000`), endpoint
//! `/v1/corporate/participant-groups*`. Pemakaian peserta di pesanan (P4) menyusul. Hanya [`router`] yang terlihat di
//! luar submodul.

pub(super) mod domain;
mod dto;
mod group_dto;
mod group_http;
mod group_repo;
mod group_service;
mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR peserta perusahaan dan grup peserta.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router().merge(group_http::router())
}
