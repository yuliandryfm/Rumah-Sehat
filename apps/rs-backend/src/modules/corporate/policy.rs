//! Kebijakan endpoint modul `corporate` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{AccountType, AdminSubRole, Policy, Principal, PublicReason};

/// Sub-peran per kebijakan backoffice: satu sumber untuk kebijakan rute dan visibilitas angka di Beranda staf
/// ([`holds_any`], CR-055), sehingga angka antrean/keputusan tidak pernah terlihat oleh sub-peran yang tidak lolos
/// kebijakan rute antrean atau keputusannya.
pub(super) const VERIFIER_ROLES: &[AdminSubRole] = &[AdminSubRole::Verifier];
/// Pemulihan akses HR, baca antrean (`[USER]` Q-02 A).
pub(super) const RECOVERY_STAFF_ROLES: &[AdminSubRole] =
    &[AdminSubRole::CustomerService, AdminSubRole::Verifier];
/// Keputusan orang kedua Keuangan dan antreannya (US-1910 AC6, KEPUTUSAN-1543).
pub(super) const FINANCE_APPROVER_ROLES: &[AdminSubRole] =
    &[AdminSubRole::Finance, AdminSubRole::SuperAdmin];
/// Ringkasan invoice lewat jatuh tempo di Beranda staf (CR-055, keputusan pemilik "B" 2026-12-08): Keuangan dan
/// Super Admin.
pub(super) const OVERDUE_SUMMARY_ROLES: &[AdminSubRole] =
    &[AdminSubRole::Finance, AdminSubRole::SuperAdmin];

/// Penetapan jadwal pesanan korporat setelah lunas (US-1911 AC1). Pihak yang menetapkan jadwal `[TIDAK DIKETAHUI]`
/// (PT-63); usulan teknis menunggu jawaban pemilik: Layanan Pelanggan, karena brief web korporat KR-37 mengarahkan
/// perubahan jadwal lewat Layanan Pelanggan dan PRD §2.3 memberi Layanan Pelanggan akses baca data peserta.
pub(super) const ORDER_SCHEDULER_ROLES: &[AdminSubRole] = &[AdminSubRole::CustomerService];

/// Pencatatan kehadiran peserta pesanan korporat dari laporan klinik tanpa integrasi (US-1912, KEPUTUSAN-1788 "tim
/// Ruang Sehat mencatat manual di Back Office"): PRD tidak menyebut sub-peran, jadi mengikuti Layanan Pelanggan
/// (KEPUTUSAN-1781/1782, penangan pesanan klinik belum terintegrasi).
pub(super) const ATTENDANCE_RECORDER_ROLES: &[AdminSubRole] = &[AdminSubRole::CustomerService];

/// Pemanggil admin Ruang Sehat yang memegang salah satu `roles` (pemeriksaan yang sama dengan middleware kebijakan).
pub(super) fn holds_any(principal: &Principal, roles: &[AdminSubRole]) -> bool {
    principal.account_type() == AccountType::RsAdmin
        && roles.iter().any(|r| principal.has_sub_role(*r))
}

/// Pendaftaran perusahaan mandiri dan teks persetujuannya (`/v1/public/corporate-registrations`): tanpa login
/// karena calon HR belum punya akun (US-1901, ADR-012 butir 3 diamandemen KEPUTUSAN-323). Pengamannya: batas laju,
/// jawaban seragam (anti-enumerasi), penyamaan waktu respons, persetujuan wajib, teks draf ditolak di production.
pub(super) fn registration() -> Policy {
    Policy::Public(PublicReason::CorporateRegistration)
}

/// Endpoint verifikasi perusahaan (`/backoffice/v1`, realm `admin`): hanya admin Ruang Sehat bersub-peran
/// Verifikator (US-1902, `[USER] C21-P4` 4a). Sub-peran lain termasuk Super Admin dijawab `403` dan token
/// realm lain (termasuk HR realm `korporat`) `401` oleh middleware kebijakan, keduanya tercatat di security
/// log (US-1902 AC5).
pub(super) fn verifier() -> Policy {
    Policy::rs_admin(VERIFIER_ROLES)
}

/// Dokumen perusahaan oleh HR (`/v1/corporate/documents*`, F1-T102): HR perusahaan Menunggu verifikasi, Ditolak,
/// atau Aktif lolos middleware (perusahaan Nonaktif `401`, bukan HR `401`); use case membatasi lagi ke
/// Menunggu verifikasi dan Ditolak (`409` `3112` untuk Aktif), sehingga dokumen terverifikasi tidak diubah.
pub(super) fn hr_documents() -> Policy {
    Policy::corporate_hr_any_verification_state()
}

/// Pemulihan akses HR tanpa login (`/v1/public/corporate-access-recovery-*`, A32-T13, ADR-032 butir 7.3): HR yang
/// kehilangan faktor kedua tidak dapat masuk. Pengamannya: jawaban seragam, penyamaan waktu respons, batas laju,
/// token pembatalan sekali pakai (KEPUTUSAN-915).
pub(super) fn access_recovery() -> Policy {
    Policy::Public(PublicReason::CorporateAccessRecovery)
}

/// Pemulihan akses HR di member area HR (`/v1/corporate/access-recovery-requests*`, A32-T13b, rancangan §3.4): HR
/// perusahaan Aktif. Objek perusahaan lain `404` (tercatat); jawaban rekan menuntut autentikasi ulang di use case.
pub(super) fn hr_recovery() -> Policy {
    Policy::corporate_hr()
}

/// Pemulihan akses HR di backoffice, baca dan batal (`/backoffice/v1/corporate-access-recovery-requests*`, A32-T13b
/// bagian 3): Layanan Pelanggan atau Verifikator (`[USER]` Q-02 A). Sub-peran lain termasuk Super Admin `403`.
pub(super) fn recovery_staff() -> Policy {
    Policy::rs_admin(RECOVERY_STAFF_ROLES)
}

/// Pemulihan akses HR di backoffice, catat/ambil/verifikasi: hanya Layanan Pelanggan (`[USER]` Q-02 A).
pub(super) fn recovery_customer_service() -> Policy {
    Policy::rs_admin(&[AdminSubRole::CustomerService])
}

/// Pesanan korporat HR (`/v1/corporate/orders*`, CR-047 Paket 2): HR perusahaan **Aktif** (perusahaan Menunggu
/// verifikasi atau Ditolak `403`, Nonaktif `401`); pesanan perusahaan lain `404` (tercatat).
pub(super) fn hr_orders() -> Policy {
    Policy::corporate_hr()
}

/// Peserta perusahaan HR (`/v1/corporate/participants*`, CR-051 US-1918 AC12): HR perusahaan **Aktif** (perusahaan
/// Menunggu verifikasi atau Ditolak `403`, Nonaktif `401`); peserta perusahaan lain `404` (tercatat).
pub(super) fn hr_participants() -> Policy {
    Policy::corporate_hr()
}

/// Grup peserta perusahaan HR (`/v1/corporate/participant-groups*`, CR-051 US-1919 AC11): HR perusahaan **Aktif**
/// (perusahaan Menunggu verifikasi atau Ditolak `403`, Nonaktif `401`); grup atau peserta perusahaan lain `404`
/// (tercatat).
pub(super) fn hr_participant_groups() -> Policy {
    Policy::corporate_hr()
}

/// Kerangka member area HR (`GET /v1/corporate/me`, TD-500): nama dan status perusahaan sendiri serta nama HR, juga
/// untuk perusahaan Menunggu verifikasi atau Ditolak (US-1901 AC6: profil perusahaan sendiri). Nonaktif `401`.
pub(super) fn hr_shell() -> Policy {
    Policy::corporate_hr_any_verification_state()
}

/// Profil perusahaan hanya baca (`GET /v1/corporate/company-profile`, CR-054 paket 1): HR perusahaan Aktif, Menunggu
/// verifikasi, atau Ditolak (profil perusahaan sendiri, US-1901 AC6). Nonaktif `401`.
pub(super) fn hr_company_profile() -> Policy {
    Policy::corporate_hr_any_verification_state()
}

/// Ubah alamat/telepon kantor (`PATCH /v1/corporate/company-profile/contact`, CR-054 paket 2, Q4): Super Admin HR
/// perusahaan **Aktif** (HR biasa dan perusahaan belum Aktif `403`, Nonaktif `401`).
pub(super) fn hr_company_contact() -> Policy {
    Policy::corporate_super_admin()
}

/// Pengajuan perubahan nama badan usaha, NIB, dan NPWP beserta slot unggah dokumennya
/// (`/v1/corporate/company-profile/legal-change-*`, CR-054 paket 2 Bagian B, Q4): Super Admin HR perusahaan **Aktif**
/// (HR biasa dan perusahaan belum Aktif `403`, Nonaktif `401`).
pub(super) fn hr_legal_change() -> Policy {
    Policy::corporate_super_admin()
}

/// Ringkasan Beranda (`GET /v1/corporate/home-summary`, KEPUTUSAN-1439): HR perusahaan **Aktif** (perusahaan Menunggu
/// verifikasi atau Ditolak `403`, Nonaktif `401`).
pub(super) fn hr_home() -> Policy {
    Policy::corporate_hr()
}

/// Kirim ulang undangan peserta (`POST /v1/corporate/orders/{id}/participants/{id}/invitation-resends`, US-1908 AC1b):
/// HR perusahaan **Aktif** (perusahaan Menunggu verifikasi atau Ditolak `403`, Nonaktif `401`); pesanan perusahaan
/// lain `404` (tercatat).
pub(super) fn hr_invitations() -> Policy {
    Policy::corporate_hr()
}

/// Jawaban peserta atas undangan (`/patient/v1/corporate-invitation-*`, US-1908 AC2-AC6): hanya akun berjenis pasien
/// (realm `pasien`). Token undangan diperiksa per permintaan di service; tanpa token sah tidak ada data perusahaan.
pub(super) fn patient_invitations() -> Policy {
    Policy::patient()
}

/// Pembatalan invoice B2B dan invoice pengganti (`/backoffice/v1/corporate-invoices/*`, CR-047 Paket 5a): hanya
/// Keuangan (`[USER]` 2026-12-06, KEPUTUSAN-1327). Sub-peran lain termasuk Super Admin `403`.
pub(super) fn finance_invoices() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Mutasi bank dan alokasi pembayaran (`/backoffice/v1/bank-*`, `/allocatable-invoices`, `/payment-allocations/*/reversal`,
/// detail invoice Keuangan; US-1910): mencatat, mengalokasikan, meminta pembalik, membaca, dan membuka bukti transfer
/// hanya Keuangan (AC7, AC8). Sub-peran lain termasuk Super Admin `403`.
pub(super) fn finance_payments() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Keputusan orang kedua atas mutasi, alokasi, dan pembalik, serta antrean persetujuannya (US-1910 AC6): Keuangan lain
/// atau Super Admin (KEPUTUSAN-1543). Sub-peran lain `403`.
pub(super) fn finance_payment_approvals() -> Policy {
    Policy::rs_admin(FINANCE_APPROVER_ROLES)
}

/// Catatan penyelesaian kasus khusus dan penutupan manual pesanan (`/backoffice/v1/manual-settlement-*`,
/// `/backoffice/v1/corporate-order-manual-closures*`, `/backoffice/v1/corporate-orders/{id}/manual-closures`; US-1925):
/// mencatat, mengajukan, memutuskan, membaca, dan membuka bukti hanya Keuangan (AC2, AC3, AC7 "akun tanpa sub-peran
/// Keuangan ditolak 403"). Berbeda dari keputusan mutasi (KEPUTUSAN-1543), Super Admin tidak memutuskan: AC6 menyebut
/// "Keuangan lain yang bukan pengaju". Sub-peran lain termasuk Super Admin `403`.
pub(super) fn finance_manual_settlement() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Ringkasan invoice B2B lewat jatuh tempo lintas perusahaan untuk Beranda staf
/// (`GET /backoffice/v1/overdue-invoice-summary`, CR-055): Keuangan atau Super Admin (keputusan pemilik "B"
/// 2026-12-08). Daftar dan detail invoice tetap hanya Keuangan ([`finance_invoices`], [`finance_payments`]).
pub(super) fn overdue_invoice_summary() -> Policy {
    Policy::rs_admin(OVERDUE_SUMMARY_ROLES)
}

/// Penetapan jadwal pesanan korporat (`PUT /backoffice/v1/corporate-orders/{corporate_order_id}/schedule`, US-1911):
/// admin Ruang Sehat bersub-peran [`ORDER_SCHEDULER_ROLES`]. Sub-peran lain termasuk Super Admin `403`, realm lain `401`.
pub(super) fn order_scheduler() -> Policy {
    Policy::rs_admin(ORDER_SCHEDULER_ROLES)
}

/// Daftar dan detail pesanan korporat lintas perusahaan di backoffice (`GET /backoffice/v1/corporate-orders*`, layar
/// penjadwalan US-1911 AC1, TD-738): sub-peran yang sama dengan penetap jadwal ([`ORDER_SCHEDULER_ROLES`]), supaya yang
/// membaca antrean adalah yang menjadwalkan. Sub-peran lain termasuk Super Admin `403`, realm lain `401`.
pub(super) fn order_desk() -> Policy {
    Policy::rs_admin(ORDER_SCHEDULER_ROLES)
}

/// Daftar dan pencatatan kehadiran peserta di backoffice (`/backoffice/v1/corporate-orders/{corporate_order_id}/attendance`,
/// US-1912, KEPUTUSAN-1788): admin Ruang Sehat bersub-peran [`ATTENDANCE_RECORDER_ROLES`]. Sub-peran lain termasuk Super
/// Admin `403`, realm lain `401`.
pub(super) fn attendance_recorder() -> Policy {
    Policy::rs_admin(ATTENDANCE_RECORDER_ROLES)
}

/// Layanan korporat peserta di aplikasi pasien (`GET /patient/v1/corporate-services`, US-1911 AC3): hanya akun
/// berjenis pasien (realm `pasien`); data dibatasi ke pesanan yang ditautkan akun pemanggil sendiri.
pub(super) fn patient_corporate_services() -> Policy {
    Policy::patient()
}

/// Persetujuan berbagi ringkasan hasil oleh peserta tertaut (`GET`/`PUT /patient/v1/corporate-services/
/// {corporate_order_id}/result-sharing-consent`, US-1913; ADR-028 butir 3): hanya akun berjenis pasien (realm `pasien`).
/// Hak atas pesanan tertentu (hanya akun yang menautkan peserta pesanan itu) diperiksa di service; HR, admin, dan akun
/// pasien lain tidak dapat memberi atau menarik (AC3).
pub(super) fn patient_share_consent() -> Policy {
    Policy::patient()
}
