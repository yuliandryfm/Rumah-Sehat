//! Modul `consultation` (kode modul 07 "Konsultasi", docs/04-arsitektur.md §3 "Konsultasi → A9"; label database
//! `module:konsultasi`). Modul kritis T1 (enkripsi ADR-013: keluhan awal pasien adalah data kesehatan).
//!
//! US-304 paket 1 (ADR-038): detail sesi konsultasi per pesanan (`consultation_session`, DD A9.1) yang dibuat modul
//! `ordering` di transaksi pemesanan, beserta keluhan awal terenkripsi DEK wadah `consultation_chat` sesi itu dan acuan
//! retensi kedua wadah DEK sesi (butir 5). Pesanan, status, penahanan slot, dan pembayaran tetap milik `ordering` dan
//! `payment`; slot dan tarif milik `practitioner`.
//!
//! US-305 AC1 / US-306 AC1 bagian pasien: waktu bergabung pertama tiap peran (`consultation_attendance_event`, DD A9.2)
//! dicatat lewat [`api::record_first_join_in_tx`] oleh modul `ordering` yang memegang kunci dan status pesanan.
//!
//! Belum di sini (story lain): bergabung tenaga kesehatan dan keluar ruang, isi chat dan video (US-305/US-306, EN-19),
//! catatan dan resep (US-308/US-309), dan daftar sesi tenaga kesehatan (US-311).

pub mod api;
mod repo;
