//! Submodul Profil perusahaan member area HR (CR-054 paket 1, hanya baca): `GET /v1/corporate/company-profile`.
//! CR-054 paket 2: `PATCH /v1/corporate/company-profile/contact` ubah alamat/telepon kantor oleh Super Admin HR
//! (`contact.rs`, tabel `corporate_client_contact_change`).
//! Tanpa tabel baru; membaca `corporate_client`, keputusan verifikasi putaran berjalan, dan dokumen aktif perusahaan
//! sesi, serta status akun HR lewat `identity::api`. Ubah data master dan peran Super Admin HR (KEPUTUSAN-1473) belum
//! termasuk: menunggu jawaban pemilik atas rancangan paket 2. Hanya [`router`] yang terlihat di luar submodul.

mod contact;
mod dto;
mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR Profil perusahaan.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
}
