//! Modul `content_support` (kode modul 11, "Konten dan layanan pelanggan", docs/04-arsitektur.md §3).
//! F1-T92: CMS backoffice (US-1101 AC1-AC4, US-1802 AC1-AC5) atas tabel `cms_content` (A15.4): draf,
//! pratinjau, jadwal, arsip, soft delete dan pulihkan (E-16), kebijakan sub-peran Konten.
//! F1-T111: aturan render aman isi Markdown divalidasi saat simpan (`markdown`, M-40).
//! F1-T94: konten situs yang sedang tayang tanpa login (`/v1/public/content`), dengan batas laju.
//! F1-T93: gambar konten lewat upload slot (modul platform), teks alternatif wajib, dan gambar tayang
//! disajikan backend (bukan bucket publik).
//! US-1103 (backend) dan US-1104 (CR-047): tiket keluhan (DD A16): pasien mengajukan dan membalas
//! (`/patient/v1/complaints`), Layanan Pelanggan mengelola antrean, status, balasan, penerusan ke rekanan,
//! dan pencatatan tanggapan rekanan (`/backoffice/v1/complaints`). Berkas `complaint_*`.
//! US-1102: konten kanal aplikasi yang sedang tayang untuk aplikasi pasien tanpa login (`/patient/v1/contents`),
//! berkas `app_content_http`; gambar lewat endpoint gambar publik yang sama dengan situs.
//! Submodul privat (coding-standards §1.3); hanya `api` (perakitan aplikasi) yang terlihat dari luar.

pub mod api;
mod app_content_http;
mod complaint_attachment;
mod complaint_domain;
mod complaint_dto;
mod complaint_http;
mod complaint_repo;
mod complaint_service;
mod domain;
mod dto;
mod error;
mod http;
mod markdown;
mod policy;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice modul ini beserta metadata OpenAPI-nya (`openapi/backoffice.json`), masing-masing dengan
/// kebijakannya (KEPUTUSAN-127): CMS (sub-peran Konten) dan tiket keluhan (sub-peran Layanan Pelanggan).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router().merge(complaint_http::staff_router())
}

/// Rute aplikasi pasien modul ini (`/patient/v1`, `openapi/pasien.json`): konten aplikasi (US-1102) dan tiket keluhan
/// (US-1103).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    app_content_http::router().merge(complaint_http::patient_router())
}

/// Rute konten publik tanpa login (`openapi/public.json`, F1-T94): hanya konten Tayang kanal situs.
pub(crate) fn public_router() -> PolicyRouter<AppState> {
    http::public_router()
}
