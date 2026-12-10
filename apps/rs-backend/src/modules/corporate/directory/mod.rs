//! Submodul daftar perusahaan untuk Verifikator (US-1916 bagian K1, TD-39; wireframe C13 bagian 3): `GET
//! /backoffice/v1/corporate-client-summaries` menampilkan semua perusahaan hidup dengan status verifikasi, asal, dan jumlah
//! keanggotaan HR, dapat disaring status dan dicari nama badan usaha (atau NIB persis). Hanya baca, tanpa tabel baru.
//!
//! Anggota HR satu perusahaan dibaca lewat endpoint yang sudah ada `GET
//! /backoffice/v1/corporate-clients/{corporate_client_id}/hr-members` (CR-054 P2 Bagian B, `legal_change/assign.rs`),
//! yang mencatat E-05 sebelum data pribadi HR dikembalikan. Daftar di sini hanya memuat data badan usaha (nama, NIB
//! tersamar, status, asal, waktu, jumlah keanggotaan): tanpa NPWP, alamat, telepon, email, nama HR, pesanan, invoice,
//! ringkasan, maupun hasil peserta (US-1916 AC1), sehingga tidak dicatat E-05 (pola pencarian NIB CR-054 dan
//! KEPUTUSAN-1585: bukan data Sensitif PRD §2). Pesanan dan invoice per perusahaan (AC1 "setelah pemesanan tersedia")
//! belum termasuk.
//!
//! Hanya [`backoffice_router`] yang terlihat di luar submodul.

mod dto;
mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice daftar perusahaan (Verifikator).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
}
