//! Kebijakan endpoint modul `catalog` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1; default deny).

use authz::{AdminSubRole, Policy, PublicReason};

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

/// Pencarian klinik dan lab untuk aplikasi pasien (US-401): akun pasien realm `pasien` (data rekanan dan harga bayar
/// tanpa harga rekanan atau margin, tanpa data pribadi; tanpa relasi objek).
pub(super) fn patient_catalog() -> Policy {
    Policy::patient()
}

/// Informasi biaya MCU dan pemeriksaan lab (US-601 AC1 "termasuk yang belum masuk"): tanpa login, alasan konten publik
/// (UP-21, ADR-012 butir 3) dengan batas laju konten publik per alamat IP. Isinya data rekanan dan layanan yang memang
/// tampil ke pasien (sama dengan US-401) dan harga bayar satu angka (AB-13), tanpa data pribadi, margin, atau harga
/// rekanan.
pub(super) fn patient_price_info() -> Policy {
    Policy::Public(PublicReason::PublicContent)
}

/// Katalog paket korporat: HR perusahaan **Aktif** (realm `korporat`); perusahaan Menunggu verifikasi, Ditolak,
/// atau Nonaktif ditolak middleware (US-1905 AC4).
pub(super) fn hr_catalog() -> Policy {
    Policy::corporate_hr()
}

/// Membaca pengaturan keuangan rekanan (rekening settlement tanpa nomor lengkap, penanda perjanjian korporat, profil
/// pajak dengan NPWP 4 digit) dan membuka dokumen kepemilikan rekening: Keuangan (pemasuk) atau Verifikator
/// (pemutus) (US-1923, US-1926; CR-057 Paket 1). Sub-peran lain `403`, tercatat middleware.
pub(super) fn partner_finance_read() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance, AdminSubRole::Verifier])
}

/// Memasukkan rekening settlement klinik dan dokumen kepemilikannya, menandai perjanjian korporat, dan mengisi profil
/// pajak klinik: hanya Keuangan (US-1923 AC1 KEPUTUSAN-1641, US-1926 AC1/AC5). Sub-peran lain `403`.
pub(super) fn partner_finance_write() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Memutuskan rekening settlement (setuju/tolak): hanya Verifikator (US-1923 AC2/AC3); pemasuk yang juga Verifikator
/// ditolak use case `3154`. Sub-peran lain `403`, tercatat middleware.
pub(super) fn settlement_decision() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Verifier])
}

/// Membaca dan mengubah pengaturan pajak Ruang Sehat (profil pajak, perlakuan PPN jenis biaya): hanya Keuangan
/// (US-1926 AC1, AC5). Sub-peran lain `403`.
pub(super) fn tax_settings() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Pendaftaran rekanan (daftar, detail, mendaftarkan dengan dokumen izin usaha, slot unggah dan URL unduh dokumen izin,
/// hapus lunak pendaftaran, pemeriksaan dokumen izin dan keputusan verifikasi US-205 AC2): hanya Verifikator (US-205
/// AC1 "Sebagai Verifikator"; TD-90: pendaftaran dan verifikasi rekanan tetap Verifikator, master dan harga Super Admin
/// KEPUTUSAN-578). Sub-peran lain, termasuk Super Admin, `403` dan tercatat di security log oleh middleware.
pub(super) fn partner_onboarding() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Verifier])
}

/// Daftar klinik penaung di layar pendaftaran aplikasi tenaga kesehatan (`GET /practitioner/v1/clinics`, US-202 AC4):
/// tanpa login karena calon tenaga kesehatan belum punya akun. Isinya data rekanan yang memang dapat dipilih publik
/// (ID, nama tampilan, kota klinik aktif), sehingga memakai alasan konten publik (UP-21, ADR-012 butir 3) dengan batas
/// laju konten publik per alamat IP.
pub(super) fn clinic_directory() -> Policy {
    Policy::Public(PublicReason::PublicContent)
}
