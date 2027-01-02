//! Modul `payment` (kode modul 08 "Pembayaran", docs/04-arsitektur.md §3; coding-standards §1.3). T1
//! (ADR-015; verifikasi notifikasi penyedia ADR-014/NFR-INT-04).
//!
//! US-802 slice 1 (CR-047 gelombang 1): port adaptor payment gateway, aturan status percobaan pembayaran dan
//! penilaian dana masuk, verifikasi notifikasi HTTP DOKU non-SNAP, dan penyimpanan notifikasi terverifikasi
//! yang idempoten (`payment_gateway_notification`, DD A12.4).
//!
//! CR-057 Paket 2 "saluran DOKU bersama" (ADR-033, ADR-036 butir 6–7; TD-126, TD-127): rute notifikasi
//! `POST /webhook/doku/payment-notifications` (`http.rs`), adaptor DOKU Checkout pembuatan pembayaran dan cek status
//! (`doku_checkout.rs`), dan job pemroses notifikasi dengan pemilahan pasien/korporat dan cek status wajib
//! (`notification_job.rs`). Tabel percobaan pembayaran (A12 pasien, `b2b_payment_*` korporat) menyusul di paket
//! masing-masing. Submodul privat; hanya `api` yang terlihat dari luar.
//!
//! CR-057 Paket 1C (US-1927, ADR-036 butir 5): tarif biaya layanan pembayaran per segmen dan metode
//! (`payment_method_fee`, DD A6.4), diatur Keuangan di Back Office, dan perhitungan biaya metode untuk invoice
//! korporat (`fee`).
//!
//! US-802 slice 2 (KEPUTUSAN-1797): pembayaran pesanan pendaftaran klinik/lab oleh pasien (`patient_payment*`, DD
//! A12.1-A12.6): ringkasan pembayaran dengan biaya metode segmen pasien (AB-12), percobaan dengan harga terkunci
//! (`ordering::api`, DD A8.6), penerima kanal pasien pemroses notifikasi, dan halaman bayar simulasi. Job kedaluwarsa
//! PB-07 (`patient_payment_expiry`, TD-749 butir d) dan bukti pembayaran (`patient_payment_receipt`, US-804).
//!
//! US-805/US-806/US-808 (KEPUTUSAN-2681 dst.): mesin refund pasien RF-01 (`refund*`, DD A14): refund dibuat di transaksi
//! pembatalan pasien sesudah bayar, kewajiban rekanan "Terbuka", eksekusi lewat port `RefundGateway` (penyedia tiruan;
//! DOKU asli belum tersedia), status Diproses/Berhasil/Gagal/Perlu dicek (PB-19).
//!
//! TD-1205 (TD-749(c) bagian manual, KEPUTUSAN-2029): antrean Keuangan dana pasien yang perlu dikembalikan secara manual
//! (`refund_queue*`, RF-12/RF-13/RF-14), hanya membaca, sampai mesin refund ada.
//!
//! TD-1942 (sisa TD-1602, TD-1400): tindak lanjut Keuangan di Back Office (`refund_finance*`): antrean refund Gagal
//! dan Perlu dicek, proses ulang, pencatatan transfer manual dengan rujukan bukti, dan penandaan kewajiban rekanan
//! Selesai (US-808 AC2, AC4, AC5).
//!
//! TD-2740 (sisa TD-1800, TD-2780; keputusan owner P1/P2 2026-12-28): koreksi kewajiban rekanan
//! (`obligation_correction*`): pembalikan langsung kewajiban Terbuka, pengajuan pembalikan kewajiban Selesai oleh
//! Keuangan yang diputuskan Super Admin lain, dan satu kewajiban pengganti per kewajiban yang dibalik.
//! US-807 bagian 1 (`claim*`, DD A14.6-A14.8): pasien mengajukan klaim refund RF-07 untuk pendaftaran klinik/lab yang
//! sudah dibayar dalam batas PB-15 setelah jadwal berakhir, satu klaim per pesanan, alasan terenkripsi DEK wadah `claim`,
//! E-08; daftar dan detail klaim beserta batas keputusan PB-05 hari kerja dari kalender hari kerja.
//! US-807 bagian 2 (`claim_decision`, `claim_admin_http`, DD A14.1 `claim_id`, A14.10): antrean, detail (E-05), dan
//! keputusan klaim oleh Layanan Pelanggan atau Super Admin (klaim tereskalasi); setuju = refund RF-07 penyebab platform
//! dan kewajiban rekanan di transaksi yang sama, tolak = kode alasan dan keterangan terenkripsi; eskalasi PB-05 oleh
//! pekerja refund (AB-33).
//!
//! US-811 AC1 dan AC3 (bagian pasien): laporan transaksi pasien Keuangan, ringkasan, dan ekspor CSV beraudit E-12
//! (`transaction_report*`); hanya membaca, memakai `ordering::api` untuk pesanan dan harga terkunci.

use crate::app::AppState;
use authz::PolicyRouter;

pub mod api;
mod claim;
mod claim_admin_http;
mod claim_decision;
mod claim_domain;
mod claim_dto;
mod claim_evidence;
mod claim_http;
mod claim_repo;
mod doku;
mod doku_checkout;
mod doku_simulation;
mod domain;
mod error;
mod fee;
mod fee_http;
mod fee_repo;
mod fee_service;
mod gateway;
mod http;
mod json_text;
mod notification_job;
mod obligation_correction;
mod obligation_correction_http;
mod obligation_correction_repo;
mod patient_payment;
mod patient_payment_config;
mod patient_payment_expiry;
mod patient_payment_export;
mod patient_payment_export_repo;
mod patient_payment_http;
mod patient_payment_receipt;
mod patient_payment_repo;
mod patient_payment_sink;
mod policy;
mod reference;
mod refund;
mod refund_domain;
mod refund_finance;
mod refund_finance_http;
mod refund_finance_repo;
mod refund_gateway;
mod refund_notification;
mod refund_queue;
mod refund_queue_http;
mod refund_queue_repo;
mod refund_repo;
mod refund_unconfirmed;
mod repo;
mod service;
mod transaction_export_limit;
mod transaction_report;
mod transaction_report_http;
mod transaction_report_repo;

/// Rute notifikasi payment gateway (`openapi/webhook.json`, namespace `/webhook/<penyedia>`, KEPUTUSAN-120).
pub(crate) fn webhook_router() -> PolicyRouter<AppState> {
    http::router()
}

/// Rute Back Office tarif biaya layanan pembayaran dan antrean dana pasien yang perlu dikembalikan
/// (`openapi/backoffice.json`).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    fee_http::router()
        .merge(refund_queue_http::router())
        .merge(refund_finance_http::router())
        .merge(obligation_correction_http::router())
        .merge(transaction_report_http::router())
        .merge(claim_admin_http::router())
}

/// Rute aplikasi pasien pembayaran pesanan (`openapi/pasien.json`, US-802 slice 2) dan klaim refund (US-807).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    patient_payment_http::router().merge(claim_http::router())
}
