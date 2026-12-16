//! Modul `corporate` (modul Korporat, ADR-028; tabel A20 di `module-tables.toml`). Hanya `api` yang terlihat
//! dari luar modul (coding-standards §1.3).
//!
//! F1-T100: pembaca keanggotaan aktif HR untuk cakupan tenant perusahaan (`authz::CorporateScope`,
//! ADR-028 butir 1). Endpoint `/v1/corporate/*` dibuat task masing-masing (F1-T101 dst.); setiap endpoint
//! baru wajib terdaftar di harness isolasi `apps/rs-backend/tests/corporate_isolation.rs` (H-18).
//! F1-T104: verifikasi perusahaan oleh Verifikator (US-1902) di `/backoffice/v1`
//! (`openapi/backoffice.json`): antrean, detail, URL dokumen, setujui/tolak, daftar alasan penolakan.
//! F1-T105: perusahaan dibuatkan Verifikator (US-1903, `admin_create.rs`): langsung Aktif + undangan HR pertama.
//! F1-T101: pendaftaran perusahaan mandiri oleh calon HR tanpa login (US-1901, `registration.rs`): perusahaan
//! Menunggu verifikasi + akun HR `pending_provisioning` + bukti persetujuan; jawaban seragam.
//! F1-T102: dokumen NIB, NPWP, dan bukti kewenangan diunggah HR setelah aktivasi akun (`documents.rs`,
//! `/v1/corporate/documents`); antrean Verifikator hanya memuat pengajuan yang dokumennya lengkap.
//! A32-T13a: pemulihan akses HR lewat tiket (`recovery_*`, ADR-032 butir 12): pengajuan publik dan pembatalan dengan token.
//! A32-T13b: member area HR (`recovery_corporate*`, `/v1/corporate/access-recovery-requests`): daftar, jawaban rekan
//! dengan autentikasi ulang, pembatalan lewat sesi. Bagian 3: backoffice (`recovery_staff*`,
//! `/backoffice/v1/corporate-access-recovery-requests`): antrean, detail, catat, ambil, verifikasi J1/J3, bukti
//! kewenangan, setujui, tolak, tutup penyalahgunaan, batal.
//! CR-047 Paket 2 (D4, KEPUTUSAN-1161): submodul `order/` pesanan korporat (`/v1/corporate/orders*`, status UP-80 lewat
//! `status_flow`); submodul `billing/` (invoice B2B) dibuat Paket 5a: terbit di transaksi konfirmasi, pembatalan +
//! pengganti oleh Keuangan (`/backoffice/v1/corporate-invoices/*`).
//! CR-051 P1 (US-1918): submodul `participant/` peserta perusahaan (`/v1/corporate/participants*`); CR-051 P3
//! (US-1919): grup peserta di submodul yang sama (`/v1/corporate/participant-groups*`).
//! Paket 2 Web Korporat (TD-500, KEPUTUSAN-1439): submodul `home/` kerangka member area HR (`/v1/corporate/me`) dan
//! ringkasan Beranda (`/v1/corporate/home-summary`).
//! CR-055 (Beranda staf backoffice): angka antrean dan keputusan per sub-peran (`staff_home.rs`, dipanggil modul
//! `identity` lewat `api`) dan ringkasan invoice lewat jatuh tempo (`/backoffice/v1/overdue-invoice-summary`, `billing/`).
//! CR-054 paket 1: submodul `company_profile/` Profil perusahaan hanya baca (`/v1/corporate/company-profile`).
//! CR-054 paket 2 Bagian B: submodul `legal_change/` pengajuan perubahan data legal dan penetapan Super Admin HR.
//! US-1908: submodul `invitation/` undangan peserta pesanan, kirim ulang HR, jawaban peserta (realm `pasien`), pekerja email.
//! US-1916 K1 (TD-39): submodul `directory/` daftar perusahaan untuk Verifikator (`/backoffice/v1/corporate-client-summaries`).
//! US-1913: submodul `share_consent/` persetujuan berbagi ringkasan hasil oleh peserta tertaut (realm `pasien`).

mod admin_create;
mod admin_create_http;
pub mod api;
mod billing;
mod company_profile;
mod correction;
mod directory;
mod documents;
mod documents_http;
mod domain;
mod dto;
mod error;
mod home;
mod http;
mod invitation;
mod legal_change;
mod manual_settlement;
mod order;
mod participant;
mod policy;
mod recovery_corporate;
mod recovery_corporate_http;
mod recovery_domain;
mod recovery_http;
mod recovery_notice;
mod recovery_notice_repo;
mod recovery_reauth;
mod recovery_repo;
mod recovery_service;
mod recovery_staff;
mod recovery_staff_http;
mod recovery_staff_repo;
mod recovery_worker;
mod recovery_worker_repo;
mod registration;
mod registration_http;
mod repo;
mod share_consent;
mod staff_home;
mod status_change;
mod verification;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute publik pendaftaran perusahaan mandiri (`/v1/public/corporate-registrations`, `openapi/public.json`,
/// F1-T101): tanpa login, jawaban seragam, batas laju.
pub(crate) fn public_router() -> PolicyRouter<AppState> {
    registration_http::router().merge(recovery_http::router())
}

/// Rute API korporat dokumen perusahaan oleh HR (`/v1/corporate/documents`, `openapi/korporat.json`, F1-T102):
/// realm `korporat`, perusahaan dari keanggotaan sesi.
pub(crate) fn corporate_router() -> PolicyRouter<AppState> {
    documents_http::router()
        .merge(recovery_corporate_http::router())
        .merge(order::router())
        .merge(participant::router())
        .merge(billing::corporate_router())
        .merge(home::router())
        .merge(company_profile::router())
        .merge(legal_change::corporate_router())
        .merge(invitation::router())
}

/// Rute aplikasi pasien (`openapi/pasien.json`): jawaban peserta atas undangan perusahaan sesudah login di realm
/// `pasien` (`/patient/v1/corporate-invitation-*`, US-1908) dan layanan korporat peserta tertaut beserta jadwalnya
/// (`/patient/v1/corporate-services`, US-1911 AC3), serta persetujuan berbagi ringkasan hasil oleh peserta tertaut
/// (`/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent`, US-1913).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .merge(invitation::patient_router())
        .merge(order::patient_router())
        .merge(share_consent::patient_router())
}

/// Rute backoffice verifikasi perusahaan (`/backoffice/v1`, realm `admin`, sub-peran Verifikator).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
        .merge(admin_create_http::router())
        .merge(recovery_staff_http::router())
        .merge(billing::backoffice_router())
        .merge(order::backoffice_router())
        .merge(manual_settlement::backoffice_router())
        .merge(legal_change::backoffice_router())
        .merge(directory::backoffice_router())
        .merge(status_change::backoffice_router())
}
