//! Modul `consultation` (kode modul 07 "Konsultasi", docs/04-arsitektur.md §3 "Konsultasi → A9"; label database
//! `module:konsultasi`). Modul kritis T1 (enkripsi ADR-013: keluhan awal pasien adalah data kesehatan).
//!
//! US-304 paket 1 (ADR-038): detail sesi konsultasi per pesanan (`consultation_session`, DD A9.1) yang dibuat modul
//! `ordering` di transaksi pemesanan, beserta keluhan awal terenkripsi DEK wadah `consultation_chat` sesi itu dan acuan
//! retensi kedua wadah DEK sesi (butir 5). Pesanan, status, penahanan slot, dan pembayaran tetap milik `ordering` dan
//! `payment`; slot dan tarif milik `practitioner`.
//!
//! Belum di sini (story lain): kehadiran (US-305/US-306), ruang chat dan video, catatan dan resep (US-308/US-309),
//! riwayat (US-310), dan daftar sesi tenaga kesehatan (US-311).

pub mod api;
mod repo;
