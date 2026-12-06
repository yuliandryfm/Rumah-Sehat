//! Kebijakan endpoint modul `catalog` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1; default deny).

use authz::{AdminSubRole, Policy};

/// Memilih layanan, mengisi harga rekanan beserta peserta minimum dan maksimum, serta membaca daftar rekanan dan
/// layanannya untuk keperluan itu: hanya Super Admin (`[KEPUTUSAN-578]`, keputusan user 2026-11-30 "satu pintu,
/// rekanan ikut aturan Ruang Sehat"; menggantikan KEPUTUSAN-550 Verifikator). Sub-peran lain, termasuk Verifikator,
/// ditolak `403` dan tercatat di security log oleh middleware kebijakan.
pub(super) fn partner_services() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin])
}

/// Penulisan master jenis layanan (tambah, ubah, hapus): hanya Super Admin (`[KEPUTUSAN-577]`, keputusan user
/// 2026-11-30, menutup TD-91). Sub-peran lain ditolak `403` dan tercatat di security log oleh middleware.
pub(super) fn service_master_write() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin])
}

/// Menandai jenis layanan kena atau bebas PPN: hanya sub-peran Keuangan (`[KEPUTUSAN-674]` "diatur Keuangan",
/// `[KEPUTUSAN-1141]`). Super Admin tanpa Keuangan dan sub-peran lain ditolak `403` dan tercatat di security log.
pub(super) fn service_tax_treatment_write() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Membaca master jenis layanan (data acuan tanpa data pribadi atau harga): admin Ruang Sehat bersub-peran apa
/// pun, supaya setiap admin dapat melihat daftarnya.
pub(super) fn service_master_read() -> Policy {
    Policy::rs_admin(&AdminSubRole::ALL)
}

/// Katalog paket korporat: HR perusahaan **Aktif** (realm `korporat`); perusahaan Menunggu verifikasi, Ditolak,
/// atau Nonaktif ditolak middleware (US-1905 AC4).
pub(super) fn hr_catalog() -> Policy {
    Policy::corporate_hr()
}
