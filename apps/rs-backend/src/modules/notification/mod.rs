//! Modul `notification` (kode modul 10, "Notifikasi" docs/04-arsitektur.md §3; ADR-016 butir 5). Hanya `api` yang
//! terlihat dari luar modul (coding-standards §1.3).
//!
//! US-1001 slice 2: email notifikasi pasien. `api::enqueue` menulis job di transaksi pemanggil (muatan: kode
//! kejadian dan ID akun saja), dan pekerja `jobs` di `rs-backend worker` membaca alamat penerima saat kirim,
//! merender templat `email-template`, lalu menyerahkan ke SES. Kotak notifikasi di dalam aplikasi (AC4) dan
//! pemasangan kejadian di modul bisnis menyusul di slice berikutnya.

pub mod api;
mod domain;
mod jobs;
mod mail;
mod recipient;
mod service;
