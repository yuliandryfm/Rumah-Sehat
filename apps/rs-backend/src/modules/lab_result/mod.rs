//! Modul `lab_result` (kode modul 09 "Hasil lab", docs/04-arsitektur.md §3 "Hasil lab → A10"; label database
//! `module:hasil_lab`). Modul kritis T1 (berkas klinis ADR-018, enkripsi ADR-013, gateway rekanan ADR-014).
//!
//! US-901: penerimaan hasil lab berupa PDF dan/atau nilai terstruktur `tests[]` (TD-1100) dari sistem lab rekanan
//! lewat Partner Integration API (pesan `POST /partner/v1/lab-results` milik gateway integrasi memanggil
//! [`api::plan_partner_result`], [`api::seal_partner_result`], dan [`api::record_partner_result_in_tx`]); koreksi =
//! versi baru beralasan (ADR-004). US-902: pasien melihat daftar hasil (dirinya dan anggota keluarganya), membuka nilai
//! per pemeriksaan satu versi, dan meminta URL unduh PDF per versi (`/patient/v1`).
//!
//! US-1915: hasil peserta pesanan korporat diterima lewat alur US-901 yang sama (sasaran `participant_ref`, pesan
//! `POST /partner/v1/corporate-lab-results`) dan disimpan di wadah yang sama; pasien peserta melihat daftarnya di
//! `GET /patient/v1/corporate-lab-results` dan membuka nilai/PDF lewat rute versi US-902. Pemilik dan rilis (akun tertaut,
//! kehadiran Hadir dengan konfirmasi identitas UP-87) dibaca dari `corporate::api` setiap permintaan. HR, akun
//! perusahaan, dan admin Ruang Sehat tidak punya jalur baca hasil lengkap (ADR-028 butir 3).
//!
//! Hasil peserta yang ditahan saat diterima diberitahukan ke akun tertaut saat kehadiran Hadir + identitas
//! dikonfirmasi dicatat kemudian (`release.rs`, TD-2701), tepat satu kali per hasil.
//!
//! Belum di sini (task lain): tampilan hasil di Back Office dan portal rekanan, dan pemusnahan PDF oleh pekerja privasi.

pub mod api;
mod domain;
mod dto;
mod error;
mod http;
mod policy;
mod receive;
mod release;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute aplikasi pasien modul ini (`/patient/v1`, `openapi/pasien.json`).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
}
