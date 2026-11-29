//! Kebijakan endpoint modul `catalog` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1; default deny).

use authz::{AdminSubRole, Policy};

/// Memilih layanan dan mengisi harga rekanan, serta membaca master dan daftar rekanan untuk keperluan itu:
/// hanya Verifikator, pelaksana onboarding rekanan (US-205 AC1, `[KEPUTUSAN-550]`, konfirmasi user diminta).
/// Super Admin dan sub-peran lain tidak otomatis berhak (crate `authz`); ditolak `403` dan tercatat di security
/// log oleh middleware kebijakan.
pub(super) fn partner_services() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Verifier])
}

/// Penulisan master jenis layanan. Sub-peran pengelolanya `[TIDAK DIKETAHUI]` (CR-047 §18.3), jadi middleware
/// hanya memastikan pemanggil admin Ruang Sehat bersub-peran apa pun, dan use case menyempitkannya ke
/// konfigurasi `SERVICE_MASTER_SUB_ROLES` (bawaan kosong = semua ditolak `4030501`, KEPUTUSAN-551, TD-91).
pub(super) fn service_master_write() -> Policy {
    Policy::rs_admin(&AdminSubRole::ALL)
}

/// Membaca master jenis layanan (data acuan tanpa data pribadi atau harga): admin Ruang Sehat bersub-peran apa
/// pun, supaya pengelola master (sub-peran belum diputuskan) dan Verifikator sama-sama dapat melihat daftarnya.
pub(super) fn service_master_read() -> Policy {
    Policy::rs_admin(&AdminSubRole::ALL)
}

/// Katalog paket korporat: HR perusahaan **Aktif** (realm `korporat`); perusahaan Menunggu verifikasi, Ditolak,
/// atau Nonaktif ditolak middleware (US-1905 AC4).
pub(super) fn hr_catalog() -> Policy {
    Policy::corporate_hr()
}
