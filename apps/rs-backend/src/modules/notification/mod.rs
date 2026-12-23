//! Modul `notification` (kode modul 10, "Notifikasi" docs/04-arsitektur.md §3; ADR-016 butir 5). Hanya `api` yang
//! terlihat dari luar modul (coding-standards §1.3).
//!
//! US-1001 slice 2: email notifikasi pasien. `api::enqueue` menulis job di transaksi pemanggil (muatan: kode
//! kejadian dan ID akun saja), dan pekerja `jobs` di `rs-backend worker` membaca alamat penerima saat kirim,
//! merender templat `email-template`, lalu menyerahkan ke SES.
//!
//! US-1001 slice 3: kanal di dalam aplikasi dan kotak notifikasi (AC1, AC4; CR-007). `api::notify_patient` menulis
//! setiap kanal matriks EP-10 kejadian itu di transaksi pemanggil (email lewat antrean, notifikasi di dalam aplikasi
//! langsung ke tabel A15.1). Endpoint pasien `/patient/v1/notifications` (berkas `http`, `inbox`, `repo`): daftar
//! urut terbaru dengan tanda dibaca, jumlah belum dibaca, tandai satu dan tandai semua dibaca (A15.2). Kejadian yang
//! terpasang: keputusan verifikasi identitas (US-201 AC2/AC3/AC7), balasan tiket keluhan (US-1103 AC2), dan tanggapan
//! permintaan hak subjek data (US-1603 AC3; Selesai juga berarti salinan data pribadi US-1604 siap).
//!
//! TD-750 butir a / TD-749 butir h: kejadian "Pembayaran berhasil dan bukti bayar" (US-804 AC1). Email memuat bukti
//! pembayaran lengkap yang dibaca saat kirim lewat [`api::PaymentReceiptSource`] (KEPUTUSAN-1806); payload job hanya
//! membawa ID pesanan tambahan (berkas `receipt`).
//!
//! CR-047 Paket 4: email aplikasi ke HR korporat. `api::enqueue_corporate` menulis satu job per HR aktif perusahaan
//! di transaksi pemanggil (muatan: kode kejadian, ID akun, ID perusahaan), antrean `notification_corporate_email`
//! terpisah, dan `CorporateNotificationJobs` memeriksa ulang keanggotaan dan status perusahaan saat kirim. Tautan
//! email ke member area web korporat (`NOTICE_CORPORATE_APP_LINK`). Kejadian pertama: invoice terbit (US-1909 AC7),
//! dipasang di transaksi penerbitan invoice (Paket 5a/5b).
//!
//! US-1911 AC1 (`[USER]` KEPUTUSAN-1809): penetapan jadwal pertama pesanan korporat memberi tahu HR (email) dan peserta
//! tertaut (email + di dalam aplikasi). Email memuat tanggal dan jam dalam zona waktu lokasi (nama layanan hanya untuk
//! HR, preseden US-1908) yang dibaca saat kirim dari `corporate::api` (berkas `schedule`); payload job hanya membawa ID pesanan tambahan.
//!
//! US-404 (`[USER]` KEPUTUSAN-1831): pendaftaran klinik/lab menjadi Check-in, Selesai, atau Pasien tidak hadir memberi
//! tahu pemilik akun pesanan di dalam aplikasi saja (tanpa email), dipasang modul `ordering` di transaksi transisinya.
//!
//! US-1003 bagian admin (US-208 AC8, UP-76 d-2, KEPUTUSAN-220): email ke admin Ruang Sehat. `api::enqueue_admin` menulis
//! satu job per penerima (Super Admin dan Auditor aktif yang ditetapkan modul `identity` di bawah kunci sensus admin) di
//! transaksi pemberian sub-peran sensitif, antrean `notification_admin_email` terpisah, dan `AdminNotificationJobs`
//! memeriksa ulang penerima serta membaca rincian pemberian (pemberi, penerima, sub-peran, waktu WIB) saat kirim. Tautan
//! email ke Back Office (`NOTICE_BACKOFFICE_APP_LINK`).
//!
//! US-1003 bagian tenaga kesehatan (TD-1003): `api::notify_practitioner` menulis email (antrean
//! `notification_practitioner_email`, tautan `NOTICE_PRACTITIONER_APP_LINK`) dan notifikasi di dalam aplikasi di
//! transaksi pemanggil, hanya untuk akun tenaga kesehatan (berkas `practitioner`). Endpoint
//! `/practitioner/v1/notifications` (berkas `http`) memakai use case kotak notifikasi yang sama dengan pasien, dibatasi
//! akun pemanggil. Kejadian
//! terpasang: keputusan verifikasi tenaga kesehatan (US-203 AC1/AC3); sesi konsultasi baru (US-304 AC2) siap dipanggil
//! modul `ordering`.

mod admin;
pub mod api;
mod domain;
mod error;
mod http;
mod inbox;
mod jobs;
mod mail;
mod policy;
mod practitioner;
mod receipt;
mod recipient;
mod repo;
mod schedule;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute API pasien modul ini (`openapi/pasien.json`), masing-masing dengan kebijakannya (KEPUTUSAN-127).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
}

/// Rute API aplikasi tenaga kesehatan modul ini (`openapi/nakes.json`, `/practitioner/v1`): kotak notifikasi tenaga
/// kesehatan (US-1003, TD-1003), hanya akun tenaga kesehatan.
pub(crate) fn practitioner_router() -> PolicyRouter<AppState> {
    http::practitioner_router()
}
