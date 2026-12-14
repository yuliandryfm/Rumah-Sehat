//! Modul `practitioner` (kode modul 03 "Tenaga kesehatan", docs/04-arsitektur.md §3; DD A4). Hanya `api` yang
//! terlihat dari luar modul (coding-standards §1.3).
//!
//! US-202 bagian B1 (KEPUTUSAN-1742): profil tenaga kesehatan (`health_worker`, A4.1) dan nomor izinnya
//! (`health_worker_license`, A4.2) yang dibuat saat pendaftaran mandiri di transaksi milik modul `identity`
//! (pola pendaftaran pasien yang memanggil `profile::api`). Berkas STR/SIP/surat penugasan diunggah setelah login
//! pertama (bagian B2), sehingga baris izin saat pendaftaran belum berberkas. Endpoint modul ini menyusul di B2.

pub mod api;
mod domain;
mod repo;
