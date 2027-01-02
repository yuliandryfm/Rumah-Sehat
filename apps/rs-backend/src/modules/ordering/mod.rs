//! Modul `ordering` (kode modul 06 "Pemesanan", docs/04-arsitektur.md §3; label database `module:pemesanan`).
//! US-402: pasien memesan pendaftaran klinik atau lab (`POST /patient/v1/clinic-lab-registrations`): slot ditahan
//! di sistem rekanan selama PB-07 lewat pemeriksaan sinkron (ADR-014 butir 2), pesanan "Menunggu pembayaran" dengan
//! salinan harga tanpa PPN, dan event E-09. Detail dan riwayat pesanan pasien (dasar US-403 dan US-406). Pembayaran
//! (US-802, PT-36), pengiriman pesanan ke rekanan (US-1403), dan kedaluwarsa penahanan menyusul di task masing-masing.
//! Pengingat jadwal PB-08 untuk pesanan "Terkonfirmasi" (US-1002; klinik/lab dan konsultasi, TD-743(a)) lewat pekerja
//! `run_appointment_reminders`.
//! Kedatangan (US-404, US-1404): status check-in/selesai dari sistem rekanan lewat gateway integrasi, dan pekerja
//! `run_registration_attendance` (Selesai di akhir hari kalender rekanan, Pasien tidak hadir).
//! Pembatalan oleh pasien sebelum membayar (PRD §3.6, KEPUTUSAN-2240): `POST .../{order_id}/cancel`. Pembatalan sesudah
//! membayar dengan refund RF-01/RF-02 (US-805, US-806): `GET .../{order_id}/cancellation-terms` dan `POST
//! .../{order_id}/cancel-paid` (`cancel_paid`).
//! US-304: pasien memesan sesi konsultasi (`POST /patient/v1/consultation-bookings`, ADR-038): slot milik Ruang Sehat
//! ditahan sampai batas bayar, sesi dan dua DEK wadahnya ditulis lewat `consultation::api`, harga dari tarif tenaga
//! kesehatan + margin klinik; pembayaran lewat jalur pasien yang sama.
//! Isi pesan "pesanan terbayar" ke rekanan (`PatientOrderComposer`, TD-749 butir a; tanpa data pribadi, KEPUTUSAN-2031).
//! Acuan retensi `consultation_unpaid` untuk pesanan konsultasi kedaluwarsa tanpa bayar sesudah sesi berakhir lewat
//! pekerja `run_consultation_unpaid_anchors` (ADR-038 butir 5, TD-1301).
//! Jumlah unit slot rekanan yang ditahan pesanan belum dibayar (`active_slot_holds`, TD-1080 butir 1), dibaca katalog
//! untuk daftar jadwal pasien.
//! US-310 AC1/AC3: riwayat konsultasi pasien (`GET /patient/v1/consultation-bookings`, TD-1306).
//! TD-1604: pembatalan sesi konsultasi sesudah bayar (`GET .../consultation-bookings/{order_id}/cancellation-terms`,
//! `POST .../cancel-paid`; `consultation_cancel_paid`): slot sesi dilepas, refund RF-01/RF-02 seperti klinik/lab.
//! US-305 AC1 / US-306 AC1 bagian pasien: membuka ruang sesi konsultasi (`POST .../consultation-bookings/{order_id}/
//! room-entries`; `consultation_room`): waktu bergabung dicatat server, pihak pertama memulai sesi ("Berlangsung").
//! US-307 AC1–AC3: ketidakhadiran sesi konsultasi ditangani otomatis lewat pekerja `run_consultation_no_shows`
//! (`consultation_no_show`): "Tenaga kesehatan tidak hadir" + refund RF-04, atau "Pasien tidak hadir" tanpa refund.
//! US-305 AC4 / US-306 AC3: pekerja yang sama menjadikan sesi "Selesai" saat durasinya habis dan kedua pihak pernah
//! bergabung.
//! US-1604 AC1 (TD-1420): pesanan pendaftaran dan konsultasi pasien untuk salinan data pribadi (`data_export`), dibaca
//! modul `privacy`.
//! Modul kritis T1 (harga dan penahanan rekanan). Submodul privat (coding-standards §1.3); hanya `api` terlihat.

pub mod api;
mod attendance;
mod attendance_repo;
mod cancel;
mod cancel_paid;
mod consultation_cancel;
mod consultation_cancel_paid;
mod consultation_domain;
mod consultation_history;
mod consultation_http;
mod consultation_limits;
mod consultation_no_show;
mod consultation_payment;
mod consultation_repo;
mod consultation_retention;
mod consultation_room;
mod consultation_service;
mod consultation_visibility;
mod data_export;
mod data_export_repo;
mod domain;
mod dto;
mod error;
mod finance_report;
mod finance_report_repo;
mod foreign_order;
mod http;
mod lab_link;
mod order_ref;
mod order_ref_repo;
mod partner_message;
mod payment_link;
mod payment_repo;
mod policy;
mod reminder;
mod repo;
mod service;
mod slot_holds;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute aplikasi pasien modul ini (`/patient/v1`, `openapi/pasien.json`).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::patient_router()
}

/// Rute pemesanan sesi konsultasi aplikasi pasien (`/patient/v1/consultation-bookings`, US-304, ADR-038).
pub(crate) fn consultation_patient_router() -> PolicyRouter<AppState> {
    consultation_http::patient_router()
}
