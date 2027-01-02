//! Pemetaan endpoint backoffice ke aplikasi Back Office (CR-063, keputusan pemilik Telegram 2026-12-19 opsi A
//! `[USER]`, KEPUTUSAN-1850). Admin Ruang Sehat lolos endpoint backoffice hanya bila memegang sub-peran kebijakan
//! rutenya **dan** akses aplikasi endpoint itu (`authz::AdminAppScope`, ditegakkan middleware `authz`).
//!
//! Satu tabel pusat, dipasang [`crate::app::backoffice_router`] lewat `PolicyRouter::scope_admin_apps`. Endpoint yang
//! tidak cocok dengan baris mana pun tetap tanpa cakupan, sehingga proses gagal start (`MissingAdminApp`): endpoint
//! backoffice baru wajib ditambahkan di sini dan di test pemetaan `app.rs`.
//!
//! Pengelompokan menu disetujui pemilik:
//! 1. Aplikasi Pasien: akun pasien, verifikasi identitas, keluhan, hak subjek data.
//! 2. Aplikasi Tenaga Kesehatan: verifikasi tenaga kesehatan.
//! 3. Web Korporat: verifikasi perusahaan, daftar perusahaan, perubahan data perusahaan, pesanan korporat, pemulihan
//!    akses HR, invoice korporat.
//! 4. Portal Rekanan: pendaftaran rekanan, layanan dan harga rekanan, keuangan rekanan.
//! 5. Situs Ruang Sehat: konten.
//! 6. Umum: mutasi bank, rekonsiliasi pembayaran, pengaturan pajak, biaya pembayaran, persetujuan Keuangan,
//!    penutupan pesanan, penyelesaian kasus, refund pasien manual (TD-1205), tindak lanjut refund dan kewajiban rekanan
//!    (TD-1942), keputusan klaim refund pasien (US-807 bagian 2, wireframe C03; KEPUTUSAN-4029), master
//!    jenis layanan, parameter bisnis, audit log, kelola admin.
//!
//! Pengecualian (dicatat di KEPUTUSAN-1850):
//! - Tanpa syarat aplikasi (`Session`): profil sesi `GET /me` (menentukan aplikasi dan menu) dan dua ringkasan Beranda
//!   (`work-queue-summary`, `me/decision-summary`) yang menyaring sendiri antrean dan keputusan menurut aplikasi
//!   pemanggil (modul `identity::admin_home`). US-110 bagian Back Office: perangkat dan sesi aktif akun pemanggil
//!   sendiri (`me/session-lists`, `me/sessions/*`), karena yang dikelola hanya sesi akunnya, bukan data aplikasi mana
//!   pun.
//! - Dua bacaan bersama (`AnyOf`): daftar jenis layanan (`GET /service-types`, dibaca layar Master jenis layanan dan
//!   Layanan dan harga rekanan) dan detail invoice korporat (`GET /corporate-invoices/{id}`, dibaca layar Invoice
//!   korporat dan Mutasi bank).

use authz::{AdminApp, AdminAppScope};

/// Awalan pola path backoffice.
const PREFIX: &str = "/backoffice/v1/";

/// Baris tabel: awalan pola path (setelah `/backoffice/v1/`) → aplikasi. Urutan penting: baris yang lebih spesifik
/// lebih dulu.
const BY_PREFIX: &[(&str, AdminApp)] = &[
    // Aplikasi Pasien
    ("patient-account", AdminApp::PatientApp),
    ("identity-verification", AdminApp::PatientApp),
    ("complaints", AdminApp::PatientApp),
    ("data-subject-request", AdminApp::PatientApp),
    // Aplikasi Tenaga Kesehatan
    ("health-worker-", AdminApp::PractitionerApp),
    // Web Korporat
    ("corporate-verification", AdminApp::CorporateWeb),
    ("corporate-client", AdminApp::CorporateWeb),
    ("corporate-legal-change-requests", AdminApp::CorporateWeb),
    ("corporate-super-admin-", AdminApp::CorporateWeb),
    ("corporate-orders", AdminApp::CorporateWeb),
    ("corporate-access-recovery-requests", AdminApp::CorporateWeb),
    ("corporate-invoices", AdminApp::CorporateWeb),
    ("overdue-invoice-summary", AdminApp::CorporateWeb),
    // Portal Rekanan
    ("partner-onboarding", AdminApp::PartnerPortal),
    ("partner-license-document", AdminApp::PartnerPortal),
    ("partner-finance", AdminApp::PartnerPortal),
    ("partner-integrations", AdminApp::PartnerPortal),
    ("partners", AdminApp::PartnerPortal),
    ("settlement-account", AdminApp::PartnerPortal),
    // Situs Ruang Sehat
    ("contents", AdminApp::PublicSite),
    ("content-images", AdminApp::PublicSite),
    // Umum (lintas aplikasi)
    ("bank-", AdminApp::General),
    ("payment-allocations", AdminApp::General),
    ("allocatable-invoices", AdminApp::General),
    ("finance-approvals", AdminApp::General),
    ("corporate-payment-reconciliations", AdminApp::General),
    ("corporate-order-manual-closures", AdminApp::General),
    ("manual-settlement-", AdminApp::General),
    ("corporate-fee-tax-treatments", AdminApp::General),
    ("corporate-payment-method-fees", AdminApp::General),
    ("patient-payment-method-fees", AdminApp::General),
    ("patient-refund-queue", AdminApp::General),
    // TD-1942: tindak lanjut refund pasien dan kewajiban rekanan oleh Keuangan (US-808 AC2, AC5), satu menu dengan
    // antrean refund manual TD-1205.
    ("refunds", AdminApp::General),
    // US-807 bagian 2: keputusan klaim refund pasien, satu layar dengan antrean Keuangan (wireframe C03).
    ("refund-claim", AdminApp::General),
    ("partner-obligations", AdminApp::General),
    ("partner-obligation-reversal-requests", AdminApp::General),
    ("patient-transactions", AdminApp::General),
    ("tax-settings", AdminApp::General),
    ("tax-rates", AdminApp::General),
    ("platform-tax-profiles", AdminApp::General),
    ("service-types", AdminApp::General),
    ("business-parameters", AdminApp::General),
    ("audit-", AdminApp::General),
    ("admin-accounts", AdminApp::General),
];

/// Cakupan aplikasi endpoint backoffice `method` `path` (pola path OpenAPI); `None` = belum dipetakan (start gagal).
pub(crate) fn backoffice_app_scope(method: &str, path: &str) -> Option<AdminAppScope> {
    let rest = path.strip_prefix(PREFIX)?;
    match (method, rest) {
        ("GET", "me" | "me/decision-summary" | "work-queue-summary")
        | ("POST", "me/session-lists" | "me/sessions/end-others")
        | ("GET", "me/session-lists/{session_list_id}")
        | ("DELETE", "me/sessions/{session_id}") => {
            return Some(AdminAppScope::Session);
        }
        ("GET", "service-types") => {
            return Some(AdminAppScope::any_of(&[
                AdminApp::General,
                AdminApp::PartnerPortal,
            ]));
        }
        ("GET", "corporate-invoices/{b2b_invoice_id}") => {
            return Some(AdminAppScope::any_of(&[
                AdminApp::CorporateWeb,
                AdminApp::General,
            ]));
        }
        _ => {}
    }
    BY_PREFIX
        .iter()
        .find(|(p, _)| rest.starts_with(p))
        .map(|(_, app)| AdminAppScope::app(*app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_foreign_paths_are_unmapped() {
        assert_eq!(backoffice_app_scope("GET", "/backoffice/v1/unknown"), None);
        assert_eq!(backoffice_app_scope("GET", "/patient/v1/me"), None);
        assert_eq!(backoffice_app_scope("POST", "/backoffice/v1/me"), None);
        // US-110: hanya metode yang benar-benar ada pada rute sesi aktif yang tanpa syarat aplikasi.
        assert_eq!(
            backoffice_app_scope(
                "DELETE",
                "/backoffice/v1/me/session-lists/{session_list_id}"
            ),
            None
        );
        assert_eq!(
            backoffice_app_scope("GET", "/backoffice/v1/me/sessions/{session_id}"),
            None
        );
    }

    #[test]
    fn more_specific_prefixes_win() {
        assert_eq!(
            backoffice_app_scope("GET", "/backoffice/v1/corporate-payment-reconciliations"),
            Some(AdminAppScope::app(AdminApp::General))
        );
        assert_eq!(
            backoffice_app_scope("POST", "/backoffice/v1/corporate-order-manual-closures"),
            Some(AdminAppScope::app(AdminApp::General))
        );
        assert_eq!(
            backoffice_app_scope("GET", "/backoffice/v1/patient-refund-queue"),
            Some(AdminAppScope::app(AdminApp::General))
        );
        assert_eq!(
            backoffice_app_scope("GET", "/backoffice/v1/patient-transactions/summary"),
            Some(AdminAppScope::app(AdminApp::General))
        );
        assert_eq!(
            backoffice_app_scope("GET", "/backoffice/v1/corporate-orders"),
            Some(AdminAppScope::app(AdminApp::CorporateWeb))
        );
        assert_eq!(
            backoffice_app_scope(
                "POST",
                "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement"
            ),
            Some(AdminAppScope::app(AdminApp::CorporateWeb))
        );
        assert_eq!(
            backoffice_app_scope("PUT", "/backoffice/v1/service-types/{service_type_id}"),
            Some(AdminAppScope::app(AdminApp::General))
        );
    }
}
