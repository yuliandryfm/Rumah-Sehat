//! Submodul pesanan korporat (CR-047 Paket 2, D4 KEPUTUSAN-1161): tabel `corporate_order` (T),
//! `corporate_order_status_event` (R), `corporate_order_state` (P); status UP-80 lewat `status_flow`; daftar dan detail
//! untuk HR (`/v1/corporate/orders*`). Paket 3: ringkasan (`POST /v1/corporate/order-quotes`) dan konfirmasi
//! (`POST /v1/corporate/orders`) dengan harga terkunci `corporate_order_price_lock` (`confirm.rs`, `quote.rs`); invoice
//! milik Paket 5. CR-051 P4: pratinjau peserta pilihan grup dan snapshot peserta saat konfirmasi (`participants.rs`,
//! `selection.rs`, `participant_repo.rs`). CR-051 P6 (US-1920): pembatalan pesanan oleh HR sebelum dibayar
//! (`cancel.rs`, bersama `billing::order_cancel`). US-1911: penetapan jadwal setelah lunas oleh admin Ruang Sehat
//! (`schedule.rs`) dan perubahan jadwal oleh Layanan Pelanggan setelah Terjadwal (`schedule_change.rs`, KEPUTUSAN-1791), daftar dan detail backoffice dengan penanda klinik tanpa integrasi aktif (`backoffice.rs`, TD-740(f)), dan layanan korporat peserta di aplikasi pasien (`patient_services.rs`), rute di `schedule_http.rs`. US-1912/US-1917 AC4: kehadiran peserta (`attendance.rs`, rute HR dan backoffice di
//! `attendance_http.rs`; pesan rekanan lewat `corporate::api::record_partner_attendance`). US-1914: ringkasan hasil peserta dengan persetujuan (`result_summary.rs`, rute di
//! `result_summary_http.rs`; Back Office hanya menulis). US-1915: penautan dan rilis hasil lab lengkap peserta ke akun pasien
//! tertaut (`participant_result.rs`, dibaca modul `lab_result` lewat `corporate::api`). US-1916 AC1 (TD-643): pesanan
//! satu perusahaan untuk panel Daftar perusahaan Verifikator (`backoffice::list_for_company`, rute `company_http.rs`). Hanya [`router`] dan item yang diekspor ulang `corporate::api` yang terlihat di
//! luar submodul.

pub(super) mod attendance;
mod attendance_http;
mod backoffice;
mod cancel;
mod company_http;
mod confirm;
pub(super) mod domain;
pub(super) mod dto;
mod http;
mod participant_repo;
pub(super) mod participant_result;
mod participants;
pub(super) mod partner_message;
mod patient_services;
mod quote;
pub(super) mod repo;
mod result_summary;
mod result_summary_http;
pub(super) mod schedule;
mod schedule_change;
mod schedule_http;
pub(super) mod schedule_notice;
mod selection;
pub(super) mod service;
mod snapshot_cursor;

pub(super) use confirm::ORDER_POLICY;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR pesanan korporat.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
        .merge(attendance_http::hr_router())
        .merge(result_summary_http::hr_router())
}

/// Rute backoffice pesanan korporat (daftar, detail, penetapan jadwal US-1911, perubahan jadwal KEPUTUSAN-1791, dan
/// pesanan satu perusahaan untuk Verifikator US-1916 AC1).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .merge(schedule_http::backoffice_router())
        .merge(attendance_http::backoffice_router())
        .merge(result_summary_http::backoffice_router())
        .merge(company_http::backoffice_router())
}

/// Rute aplikasi pasien pesanan korporat (layanan korporat peserta dan jadwalnya, US-1911 AC3).
pub(super) fn patient_router() -> PolicyRouter<AppState> {
    schedule_http::patient_router()
}
