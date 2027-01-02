//! Perakitan aplikasi HTTP: router berkebijakan (KEPUTUSAN-127, crate `authz`), validasi token (`authn`)
//! dan resolver akun, middleware korelasi (KEPUTUSAN-123), dan penolakan berformat envelope.

use crate::http_support::{EnvelopeRenderer, FORWARDED_FOR_HEADER, TrustedProxies};
use crate::modules::audit_log;
use crate::modules::audit_log::api::AuditLogReader;
use crate::modules::catalog;
use crate::modules::content_support;
use crate::modules::content_support::api::ComplaintServices;
use crate::modules::corporate;
use crate::modules::corporate::api::CorporateDirectory;
use crate::modules::corporate::api::CorporateRecoveryServices;
use crate::modules::corporate::api::{CorporateBilling, CorporateInvitations, CorporatePayments};
use crate::modules::identity;
use crate::modules::identity::api::{
    AccountDirectory, AdminAccounts, CorporateHrAccounts, PatientRegistrationGuard, SessionLimits,
};
use crate::modules::integration_gateway;
use crate::modules::integration_gateway::api::{IntegrationClientDirectory, PartnerApiServices};
use crate::modules::lab_result;
use crate::modules::notification;
use crate::modules::ordering;
use crate::modules::ordering::api::{ConsultationBooking, RegistrationOutbound};
use crate::modules::payment;
use crate::modules::payment::api::{
    PatientPayments, PatientTransactionExportLimits, PaymentNotificationServices,
};
use crate::modules::platform;
use crate::modules::platform::api::{FileStorage, ReadinessCheck};
use crate::modules::practitioner;
use crate::modules::privacy;
use crate::modules::privacy::api::DraftPolicy;
use crate::modules::profile;
use crate::modules::profile::api::IdentityServices;
use crate::openapi::{
    BackofficeApiDoc, CorporateApiDoc, OpsApiDoc, PartnerApiDoc, PatientApiDoc, PractitionerApiDoc,
    PublicApiDoc, WebhookApiDoc,
};
use crate::rate_limit::{RateBudget, RateLimiter};
use crate::response_guard::response_guard;
use authn::AuthState;
use authz::{
    ClientIp, DenialSink, EndpointKey, EnforcedRouter, Enforcement, Policy, PolicyRouter,
    PolicySetupError, PrincipalResolver, SessionGuard, is_corporate_path,
};
use axum::extract::{ConnectInfo, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use foundation::{Clock, Uuid};
use observability::correlation_middleware;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use utoipa::OpenApi;

/// Dependensi bersama use case (pool database role `rs_app`, jam server, layanan berkas).
pub struct AppServices {
    /// Pool login `rs_api` (anggota `rs_app`).
    pub pool: PgPool,
    /// Jam server (KEPUTUSAN-131).
    pub clock: Arc<dyn Clock>,
    /// Layanan berkas (modul platform, F1-T29).
    pub files: Arc<FileStorage>,
    /// Use case identitas pasien (modul profile, F1-T60/F1-T61): DEK lewat Transit, blind index NIK,
    /// batas NIK berlapis di Valkey.
    pub identity: Arc<IdentityServices>,
    /// Batas laju endpoint konten publik (F1-T94), terpisah dari API lain (M-47).
    pub public_content_limit: Arc<RateLimiter>,
    /// Batas laju endpoint gambar konten publik (F1-T93).
    pub public_image_limit: Arc<RateLimiter>,
    /// Kelola anggota HR perusahaan (modul identity, F1-T107).
    pub corporate_hr: Arc<CorporateHrAccounts>,
    /// Batas laju endpoint teks persetujuan tanpa login (F1-T49), terpisah dari konten situs.
    pub consent_text_limit: Arc<RateLimiter>,
}

/// Batas laju dan penyamaan waktu respons pendaftaran perusahaan tanpa login (F1-T101, KEPUTUSAN-326).
#[derive(Debug)]
pub struct RegistrationGuard {
    /// Batas laju (anggaran terpisah dari konten publik dan teks persetujuan pasien, M-47).
    pub limiter: RateLimiter,
    /// Batas laju GET teks persetujuan, terpisah dari POST supaya banjir salah satunya tidak memblokir yang lain.
    pub consent_text_limiter: RateLimiter,
    /// Waktu respons minimum jawaban seragam pendaftaran (ADR-030 butir 7: ditahan sampai 900 ms), supaya
    /// jalur "NIB atau email sudah terdaftar" tidak lebih cepat dari pendaftaran baru.
    pub min_response: Duration,
}

impl RegistrationGuard {
    /// Anggaran bawaan: POST 20 per sumber dan 120 seluruh sumber per menit, GET teks persetujuan 60 dan 600 (anggaran terpisah); 900 ms. Angka teknis
    /// keputusan implementasi (KEPUTUSAN-326), bukan angka PRD (RT-45 `[TIDAK DIKETAHUI]`).
    pub fn standard() -> Self {
        Self {
            limiter: RateLimiter::new(RateBudget {
                per_source: 20,
                global: 120,
            }),
            consent_text_limiter: RateLimiter::new(RateBudget {
                per_source: 60,
                global: 600,
            }),
            min_response: Duration::from_millis(900),
        }
    }
}

/// Keadaan bersama handler. Murah di-clone.
#[derive(Clone)]
pub struct AppState {
    problem_type_base: Arc<str>,
    readiness: Arc<[Arc<dyn ReadinessCheck>]>,
    services: Arc<AppServices>,
    consent_drafts: DraftPolicy,
    registration: Arc<RegistrationGuard>,
    patient_registration: Arc<PatientRegistrationGuard>,
    corporate_resubmission_limit: Arc<RateLimiter<Uuid>>,
    participant_import_limit: Arc<RateLimiter<Uuid>>,
    patient_transaction_export: Arc<PatientTransactionExportLimits>,
    lab_result_values_limit: Arc<RateLimiter<Uuid>>,
    trusted_proxies: Arc<TrustedProxies>,
    complaints: Option<Arc<ComplaintServices>>,
    audit_log: Option<Arc<AuditLogReader>>,
    admin_accounts: Option<Arc<AdminAccounts>>,
    corporate_recovery: Option<Arc<CorporateRecoveryServices>>,
    corporate_billing: Arc<CorporateBilling>,
    corporate_invitations: Arc<CorporateInvitations>,
    partner_settlement_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    manual_settlement_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    obligation_correction_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    data_subject_request_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    lab_result_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    refund_claim_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    corporate_result_summary_keyring: Option<Arc<dyn crypto::DataKeyring>>,
    payment_notifications: Option<Arc<PaymentNotificationServices>>,
    corporate_payments: Option<Arc<CorporatePayments>>,
    patient_payments: Option<Arc<PatientPayments>>,
    partner_api: Option<Arc<PartnerApiServices>>,
    registration_outbound: Option<Arc<RegistrationOutbound>>,
    consultation_booking: Arc<ConsultationBooking>,
    session_revocations: Option<Arc<AccountDirectory>>,
    session_limits: Arc<SessionLimits>,
}

/// Anggaran batas laju pengajuan ulang verifikasi perusahaan per akun HR (F1-T109, KEPUTUSAN-389): 10 per akun dan
/// 300 seluruh akun per menit. Pengajuan ulang yang sah paling banyak sekali per keputusan Verifikator; anggaran
/// ini membatasi percobaan berulang (termasuk yang ditolak dan dicatat E-10 gagal) tanpa mengganggu klik ulang
/// wajar. Angka teknis keputusan implementasi, bukan angka PRD.
pub const CORPORATE_RESUBMISSION_BUDGET: RateBudget = RateBudget {
    per_source: 10,
    global: 300,
};

/// Anggaran batas laju pratinjau dan konfirmasi impor peserta per akun HR (US-1907, TD-589): 30 per akun dan 300
/// seluruh akun per menit, dihitung bersama karena keduanya mengurai berkas sampai 2 MiB. Alur wajar (pratinjau,
/// perbaiki berkas, pratinjau ulang, muat ulang otomatis sesudah `3132`, konfirmasi) jauh di bawahnya; penguraian
/// bersamaan tetap dibatasi 2 slot (KEPUTUSAN-1649). Angka teknis keputusan implementasi, bukan angka PRD.
pub const CORPORATE_PARTICIPANT_IMPORT_BUDGET: RateBudget = RateBudget {
    per_source: 30,
    global: 300,
};

/// Anggaran batas laju membuka nilai satu versi hasil lab per akun pasien (TD-1680): 30 per akun dan 600 seluruh akun
/// per menit. Setiap permintaan membuka DEK wadah `lab_result` (OpenBao bila tembolok kosong) dan, untuk anggota
/// keluarga, menulis E-05; anggaran ini membatasi pengambilan beruntun tanpa mengganggu pasien yang membuka beberapa
/// versi dan kembali. Diperiksa sebelum database dan DEK. Angka teknis keputusan implementasi, bukan angka PRD.
pub const LAB_RESULT_VALUES_BUDGET: RateBudget = RateBudget {
    per_source: 30,
    global: 600,
};

impl AppState {
    /// `problem_type_base` adalah awalan URI `type` respons galat; `readiness` pemeriksaan kesiapan.
    pub fn new(
        problem_type_base: &str,
        readiness: Vec<Arc<dyn ReadinessCheck>>,
        services: AppServices,
    ) -> Self {
        Self {
            problem_type_base: Arc::from(problem_type_base),
            readiness: Arc::from(readiness),
            services: Arc::new(services),
            consent_drafts: DraftPolicy::Allow,
            registration: Arc::new(RegistrationGuard::standard()),
            patient_registration: Arc::new(PatientRegistrationGuard::standard()),
            corporate_resubmission_limit: Arc::new(RateLimiter::new(CORPORATE_RESUBMISSION_BUDGET)),
            participant_import_limit: Arc::new(RateLimiter::new(
                CORPORATE_PARTICIPANT_IMPORT_BUDGET,
            )),
            patient_transaction_export: Arc::new(PatientTransactionExportLimits::standard()),
            lab_result_values_limit: Arc::new(RateLimiter::new(LAB_RESULT_VALUES_BUDGET)),
            trusted_proxies: Arc::new(TrustedProxies::none()),
            complaints: None,
            audit_log: None,
            admin_accounts: None,
            corporate_recovery: None,
            corporate_billing: Arc::new(CorporateBilling::inactive()),
            corporate_invitations: Arc::new(CorporateInvitations::inactive()),
            partner_settlement_keyring: None,
            manual_settlement_keyring: None,
            obligation_correction_keyring: None,
            data_subject_request_keyring: None,
            lab_result_keyring: None,
            refund_claim_keyring: None,
            corporate_result_summary_keyring: None,
            payment_notifications: None,
            corporate_payments: None,
            patient_payments: None,
            partner_api: None,
            registration_outbound: None,
            consultation_booking: Arc::new(ConsultationBooking::disabled()),
            session_revocations: None,
            session_limits: Arc::new(SessionLimits::default()),
        }
    }

    /// Memasang penjaga sesi proses `api` untuk pengakhiran sesi oleh pemiliknya (US-110): pencabutan disalin ke Valkey
    /// sesudah commit. Tanpa pemasangan, endpoint akhiri sesi menjawab `503` (gagal-tertutup).
    #[must_use]
    pub fn with_session_revocations(mut self, directory: Arc<AccountDirectory>) -> Self {
        self.session_revocations = Some(directory);
        self
    }

    pub(crate) fn session_revocations(&self) -> Option<&AccountDirectory> {
        self.session_revocations.as_deref()
    }

    /// Batas laju aksi sesi pasien per akun (US-110, TD-699).
    pub(crate) fn session_limits(&self) -> &SessionLimits {
        &self.session_limits
    }

    /// Memasang pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3, ADR-036). Tanpa pemasangan HR tidak
    /// ditawari metode dan pembuatan pembayaran menjawab `409` `3151` (gagal-tertutup).
    #[must_use]
    pub fn with_corporate_payments(mut self, payments: CorporatePayments) -> Self {
        self.corporate_payments = Some(Arc::new(payments));
        self
    }

    /// Memasang pembayaran pesanan pasien lewat payment gateway (US-802 slice 2). Tanpa pemasangan pasien tidak ditawari
    /// metode dan pembuatan pembayaran menjawab `409` `3213` (gagal-tertutup).
    #[must_use]
    pub fn with_patient_payments(mut self, payments: PatientPayments) -> Self {
        self.patient_payments = Some(Arc::new(payments));
        self
    }

    /// Memasang rute notifikasi payment gateway (CR-057 Paket 2A, ADR-033). Tanpa pemasangan (tanpa Secret Key) rute
    /// menjawab `404` `3001` seperti rute tidak dikenal; tidak ada mode lewati verifikasi.
    #[must_use]
    pub fn with_payment_notifications(mut self, services: PaymentNotificationServices) -> Self {
        self.payment_notifications = Some(Arc::new(services));
        self
    }

    /// Memasang Partner Integration API v1 (US-1401, ADR-014): rute `/partner/v1/` dan pembaca klien integrasi di
    /// penegak. Wajib disertai realm `integrasi` di validator token (start gagal bila tidak). Tanpa pemasangan semua rute
    /// `/partner/v1/` menjawab `404` `3001` seperti rute tidak dikenal.
    #[must_use]
    pub fn with_partner_api(mut self, services: PartnerApiServices) -> Self {
        self.partner_api = Some(Arc::new(services));
        self
    }

    pub(crate) fn partner_api(&self) -> Option<&PartnerApiServices> {
        self.partner_api.as_deref()
    }

    /// Memasang port keluar pemeriksaan sinkron ke rekanan untuk pemesanan pendaftaran klinik/lab (US-402, ADR-014
    /// butir 2). Tanpa pemasangan pemesanan dijawab KU-08 (`9003`) tanpa efek, sama dengan rekanan belum terhubung.
    #[must_use]
    pub fn with_registration_outbound(mut self, outbound: RegistrationOutbound) -> Self {
        self.registration_outbound = Some(Arc::new(outbound));
        self
    }

    pub(crate) fn registration_outbound(&self) -> Option<&RegistrationOutbound> {
        self.registration_outbound.as_deref()
    }

    /// Memasang pemesanan sesi konsultasi (US-304, ADR-038): sakelar, keyring DEK sesi, batas, dan pembatas laju. Tanpa
    /// pemasangan sakelar mati (pemesanan `3213` tanpa efek, KEPUTUSAN-2293).
    #[must_use]
    pub fn with_consultation_booking(mut self, booking: ConsultationBooking) -> Self {
        self.consultation_booking = Arc::new(booking);
        self
    }

    pub(crate) fn consultation_booking(&self) -> &ConsultationBooking {
        &self.consultation_booking
    }

    /// Memasang pemulihan akses HR (A32-T13); tanpa pemasangan endpointnya menjawab `503`.
    #[must_use]
    pub fn with_corporate_recovery(mut self, services: CorporateRecoveryServices) -> Self {
        self.corporate_recovery = Some(Arc::new(services));
        self
    }

    /// Memasang konfigurasi penagihan korporat (CR-047 Paket 5a): jangka jatuh tempo invoice dan rekening transfer manual
    /// US-1910. Tanpa pemasangan: jangka bawaan 14 hari dan pencatatan mutasi bank `409` `3124`.
    #[must_use]
    pub fn with_corporate_billing(mut self, billing: CorporateBilling) -> Self {
        self.corporate_billing = Arc::new(billing);
        self
    }

    /// Memasang pengaturan undangan peserta korporat (US-1908). Tanpa pemasangan kirim ulang HR menjawab `503`
    /// (gagal-tertutup) dan undangan dinilai dengan syarat kirim bawaan sesudah lunas.
    #[must_use]
    pub fn with_corporate_invitations(mut self, invitations: CorporateInvitations) -> Self {
        self.corporate_invitations = Arc::new(invitations);
        self
    }

    /// Memasang keyring DEK rekening settlement rekanan (CR-057 Paket 1, wadah `partner_bank_account`). Tanpa
    /// pemasangan, memasukkan rekening menjawab `503`, bukan menyimpan nomor tanpa enkripsi.
    #[must_use]
    pub fn with_partner_settlement(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.partner_settlement_keyring = Some(keyring);
        self
    }

    /// Memasang keyring DEK catatan penyelesaian kasus khusus dan penutupan manual pesanan korporat (US-1925, wadah
    /// `manual_settlement_note` dan `order_manual_closure`). Tanpa pemasangan, mencatat dan mengajukan menjawab `503`,
    /// bukan menyimpan teks bebas tanpa enkripsi.
    #[must_use]
    pub fn with_manual_settlement(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.manual_settlement_keyring = Some(keyring);
        self
    }

    /// Memasang keyring DEK alasan pengajuan pembalikan kewajiban rekanan Selesai (TD-2740, keputusan owner P1
    /// 2026-12-28; wadah `status_note` per pengajuan). Tanpa pemasangan, mengajukan dan membaca pengajuan menjawab `503`,
    /// bukan menyimpan teks bebas tanpa enkripsi.
    #[must_use]
    pub fn with_obligation_correction(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.obligation_correction_keyring = Some(keyring);
        self
    }

    /// Memasang keyring DEK permintaan hak subjek data (US-1602, wadah `data_subject_request`). Tanpa pemasangan,
    /// endpoint permintaan menjawab `503`, bukan menyimpan keterangan tanpa enkripsi.
    #[must_use]
    pub fn with_data_subject_requests(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.data_subject_request_keyring = Some(keyring);
        self
    }

    /// Memasang keyring DEK ringkasan hasil peserta korporat (US-1914, wadah `corporate_result_summary`). Tanpa
    /// pemasangan, pencatatan ringkasan dan pembacaan ringkasan yang disetujui dijawab `503`; pembacaan tanpa ringkasan
    /// yang boleh dibuka tetap berjalan.
    #[must_use]
    pub fn with_corporate_result_summary(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.corporate_result_summary_keyring = Some(keyring);
        self
    }

    /// Memasang keyring DEK hasil lab (US-901, wadah `lab_result`). Tanpa pemasangan, pesan hasil lab dari rekanan
    /// dijawab `503`, bukan menyimpan alasan koreksi tanpa enkripsi.
    #[must_use]
    pub fn with_lab_results(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.lab_result_keyring = Some(keyring);
        self
    }

    /// Memasang keyring DEK klaim refund pasien (US-807, wadah `claim`). Tanpa pemasangan, endpoint klaim dijawab `503`,
    /// bukan menyimpan alasan klaim tanpa enkripsi.
    #[must_use]
    pub fn with_refund_claims(mut self, keyring: Arc<dyn crypto::DataKeyring>) -> Self {
        self.refund_claim_keyring = Some(keyring);
        self
    }

    /// Memasang dependensi tiket keluhan (US-1103/US-1104: keyring DEK). Tanpa pemasangan, endpoint tiket
    /// menjawab `503`, bukan berjalan tanpa enkripsi.
    #[must_use]
    pub fn with_complaints(mut self, complaints: ComplaintServices) -> Self {
        self.complaints = Some(Arc::new(complaints));
        self
    }

    /// Memasang pembaca database audit untuk halaman Audit Log (US-1502; login `rs_audit_reader_login`, hanya
    /// SELECT). Tanpa ini endpoint Audit Log menjawab `503` (gagal tertutup).
    #[must_use]
    pub fn with_audit_log(mut self, reader: AuditLogReader) -> Self {
        self.audit_log = Some(Arc::new(reader));
        self
    }

    /// Memasang use case kelola akun admin (US-208). Tanpa ini endpoint kelola admin menjawab `503`
    /// (gagal tertutup). Use case untuk `api` tidak memegang klien Keycloak (ADR-030, TD-26).
    #[must_use]
    pub fn with_admin_accounts(mut self, accounts: AdminAccounts) -> Self {
        self.admin_accounts = Some(Arc::new(accounts));
        self
    }

    /// Proxy tepercaya untuk alamat klien (`TRUSTED_PROXY_CIDRS`, KEPUTUSAN-400); bawaan tidak ada.
    #[must_use]
    pub fn with_trusted_proxies(mut self, proxies: TrustedProxies) -> Self {
        self.trusted_proxies = Arc::new(proxies);
        self
    }

    /// Mengganti batas laju dan konkurensi ekspor laporan transaksi pasien (bawaan
    /// [`PatientTransactionExportLimits::standard`]; test).
    #[must_use]
    pub fn with_patient_transaction_export_limits(
        mut self,
        limits: PatientTransactionExportLimits,
    ) -> Self {
        self.patient_transaction_export = Arc::new(limits);
        self
    }

    /// Mengganti anggaran batas laju nilai hasil lab per akun pasien (bawaan [`LAB_RESULT_VALUES_BUDGET`]; test).
    #[must_use]
    pub fn with_lab_result_values_budget(mut self, budget: RateBudget) -> Self {
        self.lab_result_values_limit = Arc::new(RateLimiter::new(budget));
        self
    }

    /// Mengganti batas laju dan waktu respons minimum pendaftaran perusahaan (test dan konfigurasi).
    #[must_use]
    pub fn with_registration_guard(mut self, guard: RegistrationGuard) -> Self {
        self.registration = Arc::new(guard);
        self
    }

    /// Mengganti batas laju, waktu respons minimum, dan kuota email pendaftaran pasien (perakitan `serve`, test).
    #[must_use]
    pub fn with_patient_registration_guard(mut self, guard: PatientRegistrationGuard) -> Self {
        self.patient_registration = Arc::new(guard);
        self
    }

    /// Menolak teks persetujuan berstatus draf di semua jalur layanan (endpoint teks dan `privacy::api`);
    /// dipasang untuk `DEPLOY_ENV=production` (KEPUTUSAN-289).
    #[must_use]
    pub fn reject_consent_drafts(mut self) -> Self {
        self.consent_drafts = DraftPolicy::Reject;
        self
    }

    /// Kebijakan teks draf untuk pemanggil `privacy::api` (pendaftaran pasien, pendaftaran perusahaan).
    pub fn consent_draft_policy(&self) -> DraftPolicy {
        self.consent_drafts
    }

    pub(crate) fn problem_type_base(&self) -> &str {
        &self.problem_type_base
    }

    pub(crate) fn readiness(&self) -> &[Arc<dyn ReadinessCheck>] {
        &self.readiness
    }

    pub(crate) fn audit_log(&self) -> Option<&AuditLogReader> {
        self.audit_log.as_deref()
    }

    pub(crate) fn admin_accounts(&self) -> Option<&AdminAccounts> {
        self.admin_accounts.as_deref()
    }

    pub(crate) fn pool(&self) -> &PgPool {
        &self.services.pool
    }

    pub(crate) fn clock(&self) -> &dyn Clock {
        self.services.clock.as_ref()
    }

    /// Jam server yang dapat dipindahkan ke future transaksi beraudit (`audit::in_audited_tx` menuntut nilai milik).
    pub(crate) fn shared_clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.services.clock)
    }

    pub(crate) fn corporate_payments(&self) -> Option<&CorporatePayments> {
        self.corporate_payments.as_deref()
    }

    pub(crate) fn patient_payments(&self) -> Option<&PatientPayments> {
        self.patient_payments.as_deref()
    }

    pub(crate) fn payment_notifications(&self) -> Option<&PaymentNotificationServices> {
        self.payment_notifications.as_deref()
    }

    pub(crate) fn corporate_billing(&self) -> &CorporateBilling {
        &self.corporate_billing
    }

    pub(crate) fn corporate_invitations(&self) -> &CorporateInvitations {
        &self.corporate_invitations
    }

    pub(crate) fn files(&self) -> &FileStorage {
        &self.services.files
    }

    pub(crate) fn identity(&self) -> &IdentityServices {
        &self.services.identity
    }

    pub(crate) fn partner_settlement_keyring(&self) -> Option<Arc<dyn crypto::DataKeyring>> {
        self.partner_settlement_keyring.clone()
    }

    pub(crate) fn manual_settlement_keyring(&self) -> Option<Arc<dyn crypto::DataKeyring>> {
        self.manual_settlement_keyring.clone()
    }

    pub(crate) fn obligation_correction_keyring(&self) -> Option<Arc<dyn crypto::DataKeyring>> {
        self.obligation_correction_keyring.clone()
    }

    pub(crate) fn data_subject_request_keyring(&self) -> Option<&dyn crypto::DataKeyring> {
        self.data_subject_request_keyring.as_deref()
    }

    pub(crate) fn corporate_result_summary_keyring(&self) -> Option<Arc<dyn crypto::DataKeyring>> {
        self.corporate_result_summary_keyring.clone()
    }

    pub(crate) fn lab_result_keyring(&self) -> Option<&dyn crypto::DataKeyring> {
        self.lab_result_keyring.as_deref()
    }

    pub(crate) fn refund_claim_keyring(&self) -> Option<&dyn crypto::DataKeyring> {
        self.refund_claim_keyring.as_deref()
    }

    pub(crate) fn complaints(&self) -> Option<&ComplaintServices> {
        self.complaints.as_deref()
    }

    pub(crate) fn public_content_limit(&self) -> &RateLimiter {
        &self.services.public_content_limit
    }

    pub(crate) fn public_image_limit(&self) -> &RateLimiter {
        &self.services.public_image_limit
    }

    pub(crate) fn corporate_hr(&self) -> &CorporateHrAccounts {
        &self.services.corporate_hr
    }

    pub(crate) fn patient_registration(&self) -> &PatientRegistrationGuard {
        &self.patient_registration
    }

    pub(crate) fn corporate_recovery(&self) -> Option<&CorporateRecoveryServices> {
        self.corporate_recovery.as_deref()
    }

    pub(crate) fn registration(&self) -> &RegistrationGuard {
        &self.registration
    }

    /// Batas laju pengajuan ulang verifikasi perusahaan per akun HR (KEPUTUSAN-389).
    pub(crate) fn corporate_resubmission_limit(&self) -> &RateLimiter<Uuid> {
        &self.corporate_resubmission_limit
    }

    /// Batas laju pratinjau dan konfirmasi impor peserta per akun HR (TD-589).
    pub(crate) fn participant_import_limit(&self) -> &RateLimiter<Uuid> {
        &self.participant_import_limit
    }

    /// Batas laju membuka nilai hasil lab per akun pasien (TD-1680).
    pub(crate) fn lab_result_values_limit(&self) -> &RateLimiter<Uuid> {
        &self.lab_result_values_limit
    }

    /// Batas laju dan konkurensi ekspor laporan transaksi pasien (TD-1622).
    pub(crate) fn patient_transaction_export(&self) -> &PatientTransactionExportLimits {
        &self.patient_transaction_export
    }

    pub(crate) fn consent_text_limit(&self) -> &RateLimiter {
        &self.services.consent_text_limit
    }
}

/// Router endpoint operasional beserta spesifikasinya (`openapi/ops.json`); setiap rute berkebijakan.
pub(crate) fn ops_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(OpsApiDoc::openapi()).merge(platform::router())
}

/// Router API backoffice (`openapi/backoffice.json`, awalan `/backoffice/v1`, KEPUTUSAN-120). Setiap endpoint dipetakan
/// ke aplikasi Back Office (CR-063, [`crate::backoffice_apps`]).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(BackofficeApiDoc::openapi())
        .merge(content_support::backoffice_router())
        .merge(profile::backoffice_router())
        .merge(corporate::backoffice_router())
        .merge(catalog::backoffice_router())
        .merge(payment::backoffice_router())
        .merge(audit_log::backoffice_router())
        .merge(identity::backoffice_router())
        .merge(identity::backoffice_profile_router())
        .merge(platform::backoffice_router())
        .merge(privacy::backoffice_router())
        .merge(practitioner::backoffice_router())
        .merge(integration_gateway::backoffice_router())
        // CR-063: setiap endpoint menyatakan aplikasi Back Office-nya lewat tabel pusat; yang belum dipetakan = start gagal.
        .scope_admin_apps(crate::backoffice_apps::backoffice_app_scope)
}

/// Router API aplikasi pasien (`openapi/pasien.json`, awalan `/patient/v1`, KEPUTUSAN-120, realm `pasien`).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(PatientApiDoc::openapi())
        .merge(profile::patient_router())
        .merge(privacy::patient_router())
        .merge(content_support::patient_router())
        .merge(identity::patient_router())
        .merge(corporate::patient_router())
        .merge(notification::patient_router())
        .merge(catalog::patient_router())
        .merge(ordering::patient_router())
        .merge(ordering::consultation_patient_router())
        .merge(payment::patient_router())
        .merge(practitioner::patient_router())
        .merge(lab_result::patient_router())
}

/// Router API aplikasi tenaga kesehatan (`openapi/nakes.json`, awalan `/practitioner/v1`, KEPUTUSAN-120, realm `nakes`).
/// US-202 bagian B1: pendaftaran mandiri dan daftar klinik penaung, keduanya tanpa login. Bagian B2: status verifikasi
/// dan unggah berkas STR/SIP oleh tenaga kesehatan yang sudah login.
pub(crate) fn practitioner_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(PractitionerApiDoc::openapi())
        .merge(identity::practitioner_router())
        .merge(catalog::practitioner_router())
        .merge(practitioner::practitioner_router())
        .merge(notification::practitioner_router())
}

/// Router API publik tanpa login (`openapi/public.json`, awalan `/v1/public/`: konten situs dan pendaftaran
/// perusahaan mandiri, ADR-027 butir 2 dan 5, ADR-012 butir 3). Jaringan `web/situs` hanya menjangkau `/v1/public/*` (ADR-027 butir 6).
pub(crate) fn public_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(PublicApiDoc::openapi())
        .merge(content_support::public_router())
        .merge(corporate::public_router())
}

/// Router API korporat untuk HR perusahaan (`openapi/korporat.json`, awalan `/v1/corporate/`, realm
/// `korporat`, ADR-027 butir 3, ADR-028 butir 1). Setiap endpoint wajib punya kasus di harness isolasi.
pub(crate) fn corporate_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(CorporateApiDoc::openapi())
        .merge(identity::corporate_router())
        .merge(corporate::corporate_router())
        .merge(catalog::corporate_router())
}

/// Router notifikasi payment gateway (`openapi/webhook.json`, awalan `/webhook/<penyedia>`, KEPUTUSAN-120; ADR-033,
/// `PublicReason::PaymentGatewayNotification`).
pub(crate) fn webhook_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(WebhookApiDoc::openapi()).merge(payment::webhook_router())
}

/// Router Partner Integration API v1 (`openapi/partner-v1.json`, awalan `/partner/v1`, KEPUTUSAN-120; realm `integrasi`,
/// ADR-014 butir 3). Rekanan dari kredensial klien, tidak pernah dari isi pesan.
pub(crate) fn partner_router() -> PolicyRouter<AppState> {
    PolicyRouter::with_openapi(PartnerApiDoc::openapi())
        .merge(integration_gateway::partner_router())
}

/// Endpoint terdaftar di namespace API korporat `/v1/corporate/` beserta kebijakannya (F1-T100, ADR-028
/// butir 1). Dipakai harness isolasi `tests/corporate_isolation.rs`, yang gagal bila ada endpoint di sini
/// tanpa kasus harness (H-18).
pub fn corporate_endpoints() -> Vec<(EndpointKey, Policy)> {
    all_routes()
        .registry()
        .iter()
        .filter(|((_, path), _)| is_corporate_path(path))
        .map(|(k, p)| (k.clone(), p.clone()))
        .collect()
}

/// Semua endpoint terautentikasi proses `api` di luar namespace korporat (F1-T100): harness memastikan
/// token realm `korporat` ditolak di semuanya (US-1904 AC4).
pub fn non_corporate_authenticated_endpoints() -> Vec<EndpointKey> {
    all_routes()
        .registry()
        .iter()
        .filter(|((_, path), p)| !is_corporate_path(path) && matches!(p, Policy::Require(_)))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Semua rute proses `api` (ops, backoffice, pasien, tenaga kesehatan, publik, korporat, webhook, rekanan), masing-masing
/// dengan kebijakannya.
pub(crate) fn all_routes() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .merge(ops_router())
        .merge(backoffice_router())
        .merge(patient_router())
        .merge(practitioner_router())
        .merge(public_router())
        .merge(corporate_router())
        .merge(webhook_router())
        .merge(partner_router())
}

/// Memasang [`ClientIp`] untuk field "Sumber" audit (PRD §7.2), E-05 penolakan, dan batas laju per sumber. Dasarnya
/// alamat peer TCP (`ConnectInfo`, tersedia lewat `EnforcedRouter::serve_with_peer_addr`); `X-Forwarded-For` hanya
/// dibaca bila peer termasuk proxy tepercaya, alamat paling kanan yang bukan proxy tepercaya
/// ([`TrustedProxies::client_ip`], KEPUTUSAN-400, TD-22).
async fn client_ip_middleware(
    State(proxies): State<Arc<TrustedProxies>>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Some(peer) = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
    {
        let ip = proxies.client_ip(peer, req.headers().get_all(FORWARDED_FOR_HEADER).iter());
        req.extensions_mut().insert(ClientIp(ip));
    }
    next.run(req).await
}

/// Router lengkap siap dilayani (`EnforcedRouter::serve_with_peer_addr`).
///
/// - `PolicyRouter::finish` memeriksa saat start bahwa setiap rute punya kebijakan, kebijakan dapat
///   dipenuhi, dan realm yang dibutuhkan diterima validator token (galat = start gagal); lalu memasang
///   middleware penegak: rute tidak dikenal, metode tidak diizinkan, atau rute tanpa kebijakan dijawab
///   `404` envelope (`3001`). Registry `docs/05-response-codes.md` tidak memuat kode 405, dan 404 tidak
///   membedakan "tidak ada" dari "tidak boleh" (KU-03).
/// - Endpoint terautentikasi memakai `auth` (validasi token realm `admin` untuk backoffice dan realm `pasien`
///   untuk `/patient/v1`), `resolver` dan
///   `sessions` (modul identity `AccountDirectory`, F1-T33), dan `denials` (E-05 hasil gagal, F1-T38).
/// - Endpoint HR perusahaan memakai pembaca keanggotaan aktif modul `corporate` di atas pool aplikasi
///   ([`CorporateDirectory`], F1-T100, ADR-028 butir 1).
/// - Endpoint klien integrasi rekanan (`/partner/v1/`) memakai pembaca klien modul `integration_gateway`
///   ([`IntegrationClientDirectory`], US-1401) bila Partner Integration API dipasang ([`AppState::with_partner_api`]).
/// - Middleware korelasi dan IP klien dipasang terakhir dengan `EnforcedRouter::layer`, sehingga membungkus
///   penegak dan `MatchedPath` tersedia. Penangan galat global (`response_guard`, ADR-034) berada di antaranya. Router hasil `finish` tertutup untuk penambahan rute (TD-15).
pub fn build_router(
    state: AppState,
    auth: AuthState,
    resolver: Arc<dyn PrincipalResolver>,
    sessions: Arc<dyn SessionGuard>,
    denials: DenialSink,
) -> Result<EnforcedRouter, PolicySetupError> {
    let corporate = Arc::new(CorporateDirectory::new(state.pool().clone()));
    let proxies = Arc::clone(&state.trusted_proxies);
    let renderer = EnvelopeRenderer::new(state.problem_type_base());
    let mut enforcement =
        Enforcement::new(auth, resolver, sessions, denials).with_corporate_scopes(corporate);
    if state.partner_api.is_some() {
        enforcement = enforcement.with_partner_clients(Arc::new(IntegrationClientDirectory::new(
            state.pool().clone(),
        )));
    }
    let (router, _spec) = all_routes().finish(enforcement)?;
    Ok(router
        .with_state(state)
        .layer(axum::middleware::from_fn_with_state(
            proxies,
            client_ip_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            renderer,
            response_guard,
        ))
        .layer(axum::middleware::from_fn(correlation_middleware)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use authz::{Policy, PublicReason};

    #[test]
    fn every_ops_route_has_a_policy() {
        // KEPUTUSAN-127: pemeriksaan cakupan dijalankan finish(); galat = start gagal.
        let router = ops_router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 2);
        for ((method, _path), policy) in entries {
            assert_eq!(method, "GET");
            assert_eq!(policy, &Policy::Public(PublicReason::Operational));
        }
    }

    /// Aplikasi Back Office yang diharapkan per endpoint (CR-063, pengelompokan menu disetujui pemilik `[USER]`
    /// 2026-12-19, KEPUTUSAN-1850). Ditulis per segmen pertama path, terpisah dari tabel awalan produksi
    /// (`backoffice_apps.rs`), supaya salah satu yang keliru terdeteksi.
    fn expected_admin_app(method: &str, path: &str) -> authz::AdminAppScope {
        use authz::AdminApp::{
            CorporateWeb, General, PartnerPortal, PatientApp, PractitionerApp, PublicSite,
        };
        use authz::AdminAppScope;
        let rest = path.strip_prefix("/backoffice/v1/").unwrap_or(path);
        let first = rest.split('/').next().unwrap_or(rest);
        match (method, rest) {
            // Profil sesi dan ringkasan Beranda: tanpa syarat aplikasi, isinya disaring per aplikasi.
            ("GET", "me" | "me/decision-summary" | "work-queue-summary") => {
                return AdminAppScope::Session;
            }
            // US-110 bagian Back Office: sesi aktif akun pemanggil sendiri, tanpa syarat aplikasi.
            ("POST", "me/session-lists" | "me/sessions/end-others")
            | ("GET", "me/session-lists/{session_list_id}")
            | ("DELETE", "me/sessions/{session_id}") => return AdminAppScope::Session,
            // Bacaan bersama: daftar jenis layanan (Master jenis layanan + Layanan dan harga rekanan) dan detail
            // invoice korporat (Invoice korporat + Mutasi bank).
            ("GET", "service-types") => return AdminAppScope::any_of(&[General, PartnerPortal]),
            ("GET", "corporate-invoices/{b2b_invoice_id}") => {
                return AdminAppScope::any_of(&[CorporateWeb, General]);
            }
            _ => {}
        }
        let app = match first {
            "patient-account-searches"
            | "patient-accounts"
            | "identity-verification-reasons"
            | "identity-verifications"
            | "complaints"
            | "data-subject-request-summary"
            | "data-subject-request-evidence-upload-slots"
            | "data-subject-requests" => PatientApp,
            "health-worker-licenses"
            | "health-worker-verification-reasons"
            | "health-worker-verifications" => PractitionerApp,
            "corporate-verification-reasons"
            | "corporate-verifications"
            | "corporate-clients"
            | "corporate-client-summaries"
            | "corporate-client-document-upload-slots"
            | "corporate-legal-change-requests"
            | "corporate-super-admin-evidence-upload-slots"
            | "corporate-orders"
            | "corporate-access-recovery-requests"
            | "corporate-invoices"
            | "overdue-invoice-summary" => CorporateWeb,
            "partner-onboarding"
            | "partner-license-document-upload-slots"
            | "partner-license-documents"
            | "partner-finance"
            | "partner-integrations"
            | "partners"
            | "settlement-account-document-upload-slots"
            | "settlement-accounts" => PartnerPortal,
            "contents" | "content-images" => PublicSite,
            "bank-statement-entries"
            | "bank-statement-settings"
            | "bank-statement-summary"
            | "bank-transfer-proof-upload-slots"
            | "payment-allocations"
            | "allocatable-invoices"
            | "finance-approvals"
            | "corporate-payment-reconciliations"
            | "corporate-order-manual-closures"
            | "manual-settlement-cases"
            | "manual-settlement-notes"
            | "corporate-fee-tax-treatments"
            | "corporate-payment-method-fees"
            | "patient-payment-method-fees"
            | "patient-refund-queue"
            | "refunds"
            | "refund-claims"
            | "refund-claim-rejection-reasons"
            | "partner-obligations"
            | "partner-obligation-reversal-requests"
            | "patient-transactions"
            | "tax-settings"
            | "tax-rates"
            | "platform-tax-profiles"
            | "service-types"
            | "business-parameters"
            | "audit-events"
            | "audit-export"
            | "audit-sync-status"
            | "admin-accounts" => General,
            other => panic!("endpoint backoffice tanpa aplikasi di test: {method} /{other}"),
        };
        AdminAppScope::app(app)
    }

    // trace: US-1802 AC4 (CMS hanya sub-peran Konten), US-201 AC6 (verifikasi identitas hanya Verifikator),
    // US-1902 AC5 (verifikasi perusahaan hanya Verifikator)
    #[test]
    fn every_backoffice_route_requires_exactly_one_sub_role() {
        let router = backoffice_router();
        let entries: Vec<_> = router.registry().iter().collect();
        // + 2 ekspor Audit Log khusus Auditor (US-1503: CSV dan hak ekspor)
        // + 6 tiket keluhan (US-1104: antrean, detail, status, balasan, penerusan, catatan tanggapan rekanan)
        // + 3 Audit Log (US-1502) + 8 katalog layanan dan harga rekanan (CR-047 C8) + 2 kelola admin (US-208)
        // + 1 profil sesi admin (TD-89(a): GET /backoffice/v1/me)
        // + 10 pemulihan akses HR (A32-T13b: antrean, catat, detail, ambil, verifikasi, bukti, setujui, tolak, tutup, batal)
        // + 1 tanda PPN jenis layanan khusus Keuangan (CR-047 Paket 1, KEPUTUSAN-1141)
        // + 1 pembatalan + invoice pengganti khusus Keuangan (CR-047 Paket 5a, KEPUTUSAN-1327)
        // + 1 daftar invoice korporat khusus Keuangan (CR-047 Paket 5b, KEPUTUSAN-1377)
        // + 15 mutasi bank dan pelunasan (US-1910: pengaturan, ringkasan, slot bukti, daftar, catat, detail, URL bukti,
        //   keputusan mutasi, pembalik mutasi, alokasi, keputusan alokasi, pembalik alokasi, antrean persetujuan,
        //   invoice teralokasikan, detail invoice Keuangan)
        // + 3 Beranda staf (CR-055: ringkasan antrean kerja, ringkasan keputusan sendiri, ringkasan invoice lewat tempo)
        // + 9 perubahan data legal dan penetapan Super Admin HR khusus Verifikator (CR-054 P2 Bagian B: antrean, detail,
        //   URL dokumen, setujui, tolak, cari perusahaan per NIB, daftar HR, slot bukti, tetapkan)
        // + 11 keuangan rekanan dan pajak (CR-057 Paket 1: daftar, detail, slot dokumen, rekening, URL dokumen, keputusan,
        //   perjanjian korporat, profil pajak klinik, pengaturan pajak, profil pajak Ruang Sehat, perlakuan PPN biaya)
        // + 1 daftar perusahaan khusus Verifikator (US-1916 K1, TD-39)
        // + 2 tarif biaya layanan pembayaran korporat khusus Keuangan (CR-057 Paket 1C, US-1927: daftar, simpan)
        // + 2 buat dan nonaktifkan akun admin khusus Super Admin (US-208 AC1, AC2, AC5, TD-102)
        // + 1 margin per rekanan khusus Keuangan (US-809 AC1, AC4)
        // + 6 pendaftaran rekanan khusus Verifikator (US-205 AC1: daftar, daftarkan, detail, hapus, slot dokumen izin,
        //   URL dokumen izin)
        // + 3 parameter bisnis khusus Super Admin (US-812: daftar, simpan, batalkan nilai mendatang)
        // + 3 status perusahaan khusus Verifikator (US-1916 AC2, TD-51: nonaktifkan, aktifkan kembali, riwayat)
        // + 1 biaya rekanan klinik dan lab khusus Keuangan (US-810 AC1)
        // + 1 batal undangan admin khusus Super Admin (US-208 TD-653)
        // + 4 riwayat berpaginasi (Keuangan atau Verifikator, TD-655) dan pembatalan baris mendatang (khusus Keuangan,
        //   TD-674) untuk margin dan biaya rekanan
        // + 1 slot unggah dokumen perusahaan buatan Verifikator (US-1903 AC1, TD-633)
        // + 3 tarif PPN PB-21 khusus Keuangan (US-812 AC4: simpan, riwayat, batalkan tarif mendatang)
        // + 2 pemeriksaan dokumen izin dan keputusan verifikasi rekanan khusus Verifikator (US-205 AC2)
        // + 5 permintaan hak subjek data khusus Petugas PDP (US-1603: antrean, angka antrean, detail, mulai proses,
        //   keputusan)
        // + 3 akun pasien khusus Super Admin dan Layanan Pelanggan (US-207 AC1, AC4: cari, nonaktifkan, aktifkan kembali)
        // + 1 atur ulang verifikasi WhatsApp pasien khusus Layanan Pelanggan (US-207 AC5, KU-03: Super Admin ditolak)
        // + 7 verifikasi tenaga kesehatan khusus Verifikator (US-203: antrean, detail, konfirmasi afiliasi, setujui,
        //   tolak, URL berkas STR/SIP, daftar alasan)
        // + 1 URL foto lampiran tiket keluhan khusus Layanan Pelanggan (US-1103 AC1, E-05)
        // + 1 penetapan jadwal pesanan korporat khusus Layanan Pelanggan (US-1911 AC1, PT-63 usulan teknis)
        // + 2 daftar dan detail pesanan korporat khusus Layanan Pelanggan (layar penjadwalan TD-738, penanda klinik
        //   tanpa integrasi TD-740(f))
        // + 2 nomor faktur pajak klinik khusus Keuangan (US-1926 AC4-AC5, KEPUTUSAN-1637: catat, balik)
        // + 11 catatan penyelesaian kasus khusus dan penutupan manual pesanan khusus Keuangan (US-1925: antrean kasus,
        //   daftar, catat, detail, keputusan, pembalik, URL bukti; daftar, ajukan, detail, keputusan penutupan)
        // + 2 kehadiran peserta pesanan korporat khusus Layanan Pelanggan (US-1912, KEPUTUSAN-1788: daftar, catat)
        // + 3 rekonsiliasi pembayaran korporat khusus Keuangan (US-1924: daftar, jalankan sekarang, detail)
        // + 1 perubahan jadwal pesanan korporat Terjadwal khusus Layanan Pelanggan (KEPUTUSAN-1791, PT-63 sebagian)
        // + 2 tarif biaya layanan pembayaran segmen pasien khusus Keuangan (TD-749(g), AB-12: daftar, simpan)
        // + 2 pesanan dan invoice satu perusahaan khusus Verifikator (US-1916 AC1, TD-643)
        // + 1 ubah data pendaftaran rekanan Menunggu verifikasi khusus Verifikator (TD-656, KEPUTUSAN-1821)
        // + 1 ganti aplikasi Back Office akun admin khusus Super Admin (CR-063, KEPUTUSAN-1850; aplikasi Umum)
        // + 1 cabut pembatasan pemrosesan khusus Petugas PDP (US-1603 AC6; aplikasi Pasien)
        // + 2 berkas bukti pengerjaan hak subjek data khusus Petugas PDP (US-1603 AC7: slot unggah, URL unduh; aplikasi
        //   Pasien)
        // + 2 data diri subjek permintaan perbaikan khusus Petugas PDP (US-1603 AC5: baca, perbaiki; aplikasi Pasien)
        // + 3 pemantauan integrasi rekanan Super Admin atau Verifikator (US-1405: daftar, detail, ubah status)
        // + 1 antrean dana pasien yang perlu dikembalikan manual khusus Keuangan (TD-1205, KEPUTUSAN-2029; aplikasi Umum)
        // + 3 laporan transaksi pasien (US-811 AC1, AC3: daftar, ringkasan Keuangan dan Super Admin; ekspor khusus
        //   Keuangan; aplikasi Umum)
        // + 1 catat ringkasan hasil peserta korporat khusus Layanan Pelanggan (US-1914, KEPUTUSAN-1789)
        // + 4 perangkat dan sesi aktif akun admin sendiri, setiap admin bersub-peran (US-110 bagian Back Office: minta
        //   daftar, baca daftar, akhiri satu sesi, akhiri semua sesi lain; tanpa syarat aplikasi)
        // + 5 tindak lanjut refund pasien dan kewajiban rekanan khusus Keuangan (TD-1942, US-808 AC2, AC5: antrean,
        //   proses ulang, transfer manual; daftar kewajiban, tandai Selesai; aplikasi Umum)
        // + 4 gambar paket jenis layanan (KEPUTUSAN-1471, TD-580: slot unggah, pasang, lepas khusus Super Admin; pratinjau
        //   dibaca admin bersub-peran apa pun; aplikasi Umum)
        // + 5 koreksi kewajiban rekanan (TD-2740, keputusan owner P1/P2 2026-12-28: pembalikan langsung, ajukan
        //   pembalikan, dan pengganti khusus Keuangan; daftar pengajuan Keuangan dan Super Admin; keputusan khusus Super
        //   Admin; aplikasi Umum)
        // + 4 klaim refund pasien Layanan Pelanggan atau Super Admin (US-807 AC3-AC5: antrean, detail, keputusan, daftar
        //   alasan penolakan; wewenang per klaim AB-33 di service; aplikasi Umum)
        // + 1 Keuangan membuat refund atas dana di antrean dana pasien (US-806 RF-12/RF-13/RF-14, TD-1605; aplikasi Umum)
        // + 1 URL unduh foto bukti klaim refund untuk Layanan Pelanggan atau Super Admin (US-807 AC1, TD-2892; aplikasi Umum)
        // + 1 URL swafoto memegang KTP untuk Verifikator (KEPUTUSAN-4007, KEPUTUSAN-4044)
        assert_eq!(entries.len(), 209);
        for ((method, path), policy) in entries {
            assert!(path.starts_with("/backoffice/v1/"), "{path}");
            // CR-063: setiap endpoint menyatakan aplikasi Back Office-nya (diperiksa terpisah dari sub-peran di bawah).
            assert_eq!(
                policy.admin_app_scope(),
                Some(&expected_admin_app(method, path)),
                "{method} {path}"
            );
            let policy = &policy
                .clone()
                .with_admin_app_scope(authz::AdminAppScope::Undeclared);
            // trace: US-110 bagian Back Office (sesi aktif akun sendiri: setiap admin bersub-peran)
            if path.starts_with("/backoffice/v1/me/session") {
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&authz::AdminSubRole::ALL),
                    "{method} {path}"
                );
                continue;
            }
            if path == "/backoffice/v1/me" {
                // TD-89(a), KEPUTUSAN-620: profil sesi untuk menu, setiap admin bersub-peran; hanya baca
                assert_eq!(method, "GET", "{path}");
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&authz::AdminSubRole::ALL),
                    "{path}"
                );
                continue;
            }
            // trace: CR-055 (Beranda staf, hanya baca). Antrean: setiap sub-peran yang memegang salah satu antrean;
            // keputusan: sub-peran yang memutus; invoice lewat tempo: Keuangan dan Super Admin.
            if path == "/backoffice/v1/work-queue-summary"
                || path == "/backoffice/v1/me/decision-summary"
                || path == "/backoffice/v1/overdue-invoice-summary"
            {
                use authz::AdminSubRole::{CustomerService, Finance, SuperAdmin, Verifier};
                assert_eq!(method, "GET", "{path}");
                let expected = match path.as_str() {
                    "/backoffice/v1/work-queue-summary" => {
                        Policy::rs_admin(&[Verifier, CustomerService, Finance, SuperAdmin])
                    }
                    "/backoffice/v1/me/decision-summary" => {
                        Policy::rs_admin(&[Verifier, Finance, SuperAdmin])
                    }
                    _ => Policy::rs_admin(&[Finance, SuperAdmin]),
                };
                assert_eq!(policy, &expected, "{path}");
                continue;
            }
            if path.starts_with("/backoffice/v1/audit-export") {
                // trace: US-1503 AC2 (ekspor Audit Log hanya Auditor, Super Admin ditolak), US-1504 AC1 (hanya baca)
                assert_eq!(method, "GET", "{path}");
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Auditor]),
                    "{path}"
                );
                continue;
            }
            // trace: TD-2740 (keputusan owner P1/P2 2026-12-28): pembalikan langsung, pengajuan pembalikan, dan kewajiban
            // pengganti hanya Keuangan; daftar pengajuan Keuangan dan Super Admin; keputusan hanya Super Admin.
            if path.starts_with("/backoffice/v1/partner-obligation-reversal-requests")
                || path == "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal"
                || path
                    == "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal-requests"
                || path == "/backoffice/v1/partner-obligations/{partner_obligation_id}/reissue"
            {
                use authz::AdminSubRole::{Finance, SuperAdmin};
                let expected = if path.ends_with("/decision") {
                    Policy::rs_admin(&[SuperAdmin])
                } else if method == "GET" {
                    Policy::rs_admin(&[Finance, SuperAdmin])
                } else {
                    Policy::rs_admin(&[Finance])
                };
                assert_eq!(policy, &expected, "{method} {path}");
                continue;
            }
            // trace: US-811 AC1 (laporan dan ringkasan: Keuangan dan Super Admin), AC3 (ekspor CSV hanya Keuangan,
            // Super Admin ditolak), TC-US-811-2 (Konten dan Auditor ditolak)
            if path.starts_with("/backoffice/v1/patient-transactions") {
                use authz::AdminSubRole::{Finance, SuperAdmin};
                assert_eq!(method, "GET", "{path}");
                let expected = if path.ends_with("/export") {
                    Policy::rs_admin(&[Finance])
                } else {
                    Policy::rs_admin(&[Finance, SuperAdmin])
                };
                assert_eq!(policy, &expected, "{path}");
                continue;
            }
            if path.starts_with("/backoffice/v1/audit-") {
                // trace: US-1502 AC3 (Audit Log hanya Auditor dan Super Admin), US-1504 AC1 (hanya baca)
                assert_eq!(method, "GET", "{path}");
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[
                        authz::AdminSubRole::Auditor,
                        authz::AdminSubRole::SuperAdmin
                    ]),
                    "{path}"
                );
                continue;
            }
            // CR-047 Paket 1: tanda kena/bebas PPN hanya Keuangan (KEPUTUSAN-674, KEPUTUSAN-1141); Super Admin ditolak.
            if path.ends_with("/tax-treatment") {
                assert!(path.starts_with("/backoffice/v1/service-types/"), "{path}");
                assert_eq!(method, "PUT", "{path}");
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Finance]),
                    "{path}"
                );
                continue;
            }
            // CR-047 C8: master jenis layanan. Baca: admin dengan sub-peran apa pun; tulis (POST, PUT): hanya Super Admin
            // (KEPUTUSAN-577, menutup TD-91).
            if path.starts_with("/backoffice/v1/service-types") {
                let expected = if method == "GET" {
                    Policy::rs_admin(&authz::AdminSubRole::ALL)
                } else {
                    Policy::rs_admin(&[authz::AdminSubRole::SuperAdmin])
                };
                assert_eq!(policy, &expected, "{method} {path}");
                continue;
            }
            // trace: CR-057 Paket 1 (US-1923 AC1-AC3, US-1926 AC1, KEPUTUSAN-1641): baca dan dokumen rekening Keuangan
            // atau Verifikator; memasukkan rekening, perjanjian, dan profil pajak klinik hanya Keuangan; keputusan
            // rekening hanya Verifikator; pengaturan pajak Ruang Sehat hanya Keuangan. Super Admin ditolak.
            {
                use authz::AdminSubRole::{Finance, Verifier};
                let rule_series = path == "/backoffice/v1/partners/{partner_id}/margin-rules"
                    || path == "/backoffice/v1/partners/{partner_id}/partner-fee-rules";
                let read = path == "/backoffice/v1/partner-finance"
                    || path == "/backoffice/v1/partners/{partner_id}/finance"
                    // TD-655: riwayat margin dan biaya rekanan dibaca Keuangan atau Verifikator (KEPUTUSAN-1694)
                    || (method == "GET" && rule_series)
                    || (path.ends_with("/document-download-url")
                        && path.starts_with("/backoffice/v1/settlement-accounts/"));
                let decide =
                    path == "/backoffice/v1/settlement-accounts/{settlement_account_id}/decision";
                let finance_only = path
                    == "/backoffice/v1/settlement-account-document-upload-slots"
                    || path == "/backoffice/v1/partners/{partner_id}/settlement-accounts"
                    || path == "/backoffice/v1/partners/{partner_id}/corporate-agreements"
                    || path == "/backoffice/v1/partners/{partner_id}/tax-profiles"
                    // US-809 AC4, US-810 AC1: margin dan biaya rekanan klinik/lab hanya ditulis Keuangan
                    || (method == "POST" && rule_series)
                    // TD-674: pembatalan margin dan biaya rekanan mendatang hanya Keuangan
                    || path == "/backoffice/v1/partners/{partner_id}/margin-rules/{margin_rule_id}/cancel"
                    || path
                        == "/backoffice/v1/partners/{partner_id}/partner-fee-rules/{partner_fee_rule_id}/cancel"
                    || path == "/backoffice/v1/tax-settings"
                    || path == "/backoffice/v1/platform-tax-profiles"
                    || path == "/backoffice/v1/corporate-fee-tax-treatments"
                    // US-812 AC4: tarif PPN PB-21 diatur Keuangan (simpan, riwayat, batalkan mendatang).
                    || path == "/backoffice/v1/tax-rates"
                    || path == "/backoffice/v1/tax-rates/{tax_rate_id}/cancel"
                    // CR-057 Paket 1C (US-1927): tarif biaya layanan pembayaran korporat diatur Keuangan.
                    || path == "/backoffice/v1/corporate-payment-method-fees"
                    // TD-749(g) (AB-12, ADR-015 butir 8): tarif segmen pasien diatur Keuangan.
                    || path == "/backoffice/v1/patient-payment-method-fees"
                    // TD-1205 (KEPUTUSAN-2029): antrean refund manual dana pasien hanya Keuangan; Super Admin ditolak.
                    || path == "/backoffice/v1/patient-refund-queue"
                    // US-806 (TD-1605): refund RF-12/RF-13/RF-14 atas dana di antrean dibuat Keuangan.
                    || path == "/backoffice/v1/patient-refund-queue/{payment_receipt_id}/refund"
                    // TD-1942 (US-808 AC2, AC5): tindak lanjut refund dan kewajiban rekanan hanya Keuangan.
                    || path == "/backoffice/v1/refunds"
                    || path == "/backoffice/v1/refunds/{refund_id}/requeue"
                    || path == "/backoffice/v1/refunds/{refund_id}/manual-transfer"
                    || path == "/backoffice/v1/partner-obligations"
                    || path
                        == "/backoffice/v1/partner-obligations/{partner_obligation_id}/settlement";
                let expected = if read {
                    Some(Policy::rs_admin(&[Finance, Verifier]))
                } else if decide {
                    Some(Policy::rs_admin(&[Verifier]))
                } else if finance_only {
                    Some(Policy::rs_admin(&[Finance]))
                } else {
                    None
                };
                if let Some(expected) = expected {
                    assert_eq!(policy, &expected, "{method} {path}");
                    continue;
                }
            }
            // trace: US-203 (BR-005): verifikasi tenaga kesehatan (antrean, detail, berkas STR/SIP, konfirmasi afiliasi,
            // setuju/tolak, daftar alasan) hanya Verifikator; Super Admin dan sub-peran lain ditolak.
            if path.starts_with("/backoffice/v1/health-worker-") {
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Verifier]),
                    "{method} {path}"
                );
                continue;
            }
            // trace: US-205 AC1 (TD-90): pendaftaran rekanan beserta slot dan URL unduh dokumen izin hanya Verifikator;
            // Super Admin dan sub-peran lain ditolak.
            if path.starts_with("/backoffice/v1/partner-onboarding")
                || path.starts_with("/backoffice/v1/partner-license-document")
            {
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Verifier]),
                    "{method} {path}"
                );
                continue;
            }
            // trace: US-1405 AC1 (KEPUTUSAN-2042): pemantauan dan ubah status integrasi rekanan Super Admin atau
            // Verifikator; sub-peran lain (Konten, Petugas PDP, ...) ditolak (TC-US-1405-4).
            if path.starts_with("/backoffice/v1/partner-integrations") {
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[
                        authz::AdminSubRole::SuperAdmin,
                        authz::AdminSubRole::Verifier
                    ]),
                    "{method} {path}"
                );
                continue;
            }
            // KEPUTUSAN-578: pilihan layanan, harga, dan kapasitas paket rekanan hanya Super Admin.
            if path.starts_with("/backoffice/v1/partners") {
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::SuperAdmin]),
                    "{method} {path}"
                );
                continue;
            }
            if path.starts_with("/backoffice/v1/corporate-access-recovery-requests") {
                // trace: `[USER]` Q-02 A (KEPUTUSAN-920): Layanan Pelanggan mencatat, mengambil, dan memverifikasi;
                // Verifikator membuka bukti, menyetujui, menolak, dan menutup; keduanya membaca dan membatalkan
                use authz::AdminSubRole::{CustomerService, Verifier};
                let both = method == "GET" || path.ends_with("/cancel");
                let cs = method == "POST"
                    && (path == "/backoffice/v1/corporate-access-recovery-requests"
                        || path.ends_with("/claim")
                        || path.ends_with("/verifications"));
                let expected = if both {
                    Policy::rs_admin(&[CustomerService, Verifier])
                } else if cs {
                    Policy::rs_admin(&[CustomerService])
                } else {
                    Policy::rs_admin(&[Verifier])
                };
                assert_eq!(policy, &expected, "{method} {path}");
                continue;
            }
            // trace: US-1910 AC6, AC7, AC8 (KEPUTUSAN-1543): mencatat, mengalokasikan, meminta pembalik, membaca, dan
            // membuka bukti hanya Keuangan; keputusan orang kedua dan antreannya Keuangan atau Super Admin.
            let payment_decision = path == "/backoffice/v1/finance-approvals"
                || (path.ends_with("/decision")
                    && (path.starts_with("/backoffice/v1/bank-statement-entries/")
                        || path.starts_with("/backoffice/v1/payment-allocations/")));
            let payment = payment_decision
                || path.starts_with("/backoffice/v1/bank-")
                || path.starts_with("/backoffice/v1/payment-allocations/")
                || path == "/backoffice/v1/allocatable-invoices"
                || (method == "GET"
                    && path == "/backoffice/v1/corporate-invoices/{b2b_invoice_id}");
            if payment {
                let expected = if payment_decision {
                    let expected_method = if path.ends_with("/decision") {
                        "POST"
                    } else {
                        "GET"
                    };
                    assert_eq!(method, expected_method, "{path}");
                    Policy::rs_admin(&[
                        authz::AdminSubRole::Finance,
                        authz::AdminSubRole::SuperAdmin,
                    ])
                } else {
                    Policy::rs_admin(&[authz::AdminSubRole::Finance])
                };
                assert_eq!(policy, &expected, "{method} {path}");
                continue;
            }
            if path.starts_with("/backoffice/v1/corporate-payment-reconciliations") {
                // trace: US-1924 AC1 (laporan rekonsiliasi untuk Keuangan; ADR-036 butir 8)
                if path == "/backoffice/v1/corporate-payment-reconciliations" {
                    assert!(method == "GET" || method == "POST", "{method} {path}");
                } else {
                    assert_eq!(
                        (method.as_str(), path.as_str()),
                        (
                            "GET",
                            "/backoffice/v1/corporate-payment-reconciliations/{reconciliation_run_id}"
                        )
                    );
                }
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Finance]),
                    "{method} {path}"
                );
                continue;
            }
            // trace: US-1925 AC2, AC3, AC7 (mencatat, mengajukan, memutuskan, membaca, dan membuka bukti hanya
            // Keuangan; Super Admin ditolak karena AC6 menyebut "Keuangan lain yang bukan pengaju").
            if path.starts_with("/backoffice/v1/manual-settlement-")
                || path.starts_with("/backoffice/v1/corporate-order-manual-closures")
            {
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Finance]),
                    "{method} {path}"
                );
                continue;
            }
            if path.starts_with("/backoffice/v1/corporate-invoices") {
                // trace: US-1909 AC2, KEPUTUSAN-1327 ([USER] 2026-12-06: pembatalan + pengganti hanya Keuangan);
                // daftar (GET persis di jalur koleksi) juga hanya Keuangan (CR-047 Paket 5b, KEPUTUSAN-1377);
                // nomor faktur pajak klinik dan pembaliknya hanya Keuangan (US-1926 AC4-AC5, KEPUTUSAN-1637)
                if method == "GET" {
                    assert_eq!(path, "/backoffice/v1/corporate-invoices", "{path}");
                } else {
                    assert_eq!(method, "POST", "{path}");
                }
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::Finance]),
                    "{path}"
                );
                continue;
            }
            if path.starts_with("/backoffice/v1/business-parameters") {
                // trace: US-812 (parameter bisnis diatur Super Admin, PRD §3.7 kolom "Diatur oleh")
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::SuperAdmin]),
                    "{method} {path}"
                );
                continue;
            }
            if path.starts_with("/backoffice/v1/admin-accounts") {
                // trace: US-208 (kelola akun admin dan sub-peran hanya Super Admin); CR-063 (ganti aplikasi juga)
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::SuperAdmin]),
                    "{path}"
                );
                continue;
            }
            if path == "/backoffice/v1/patient-accounts/{account_id}/factor-resets" {
                // trace: US-207 AC5, KU-03 (atur ulang verifikasi WhatsApp hanya Layanan Pelanggan; Super Admin ditolak)
                assert_eq!(method, "POST", "{path}");
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[authz::AdminSubRole::CustomerService]),
                    "{path}"
                );
                continue;
            }
            if path.starts_with("/backoffice/v1/refund-claim") {
                // trace: US-807 AC3, AC5, AB-33 (klaim refund: Layanan Pelanggan, Super Admin untuk klaim tereskalasi;
                // wewenang per klaim di service `3242`; Keuangan, Verifikator, dan lainnya ditolak)
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[
                        authz::AdminSubRole::CustomerService,
                        authz::AdminSubRole::SuperAdmin
                    ]),
                    "{method} {path}"
                );
                continue;
            }
            if path.starts_with("/backoffice/v1/patient-account") {
                // trace: US-207 AC1 (akun pasien: Super Admin dan Layanan Pelanggan; Verifikator dan lainnya ditolak)
                assert_eq!(method, "POST", "{path}");
                assert_eq!(
                    policy,
                    &Policy::rs_admin(&[
                        authz::AdminSubRole::SuperAdmin,
                        authz::AdminSubRole::CustomerService
                    ]),
                    "{path}"
                );
                continue;
            }
            let role = if path.starts_with("/backoffice/v1/data-subject-request") {
                // trace: US-1603 (permintaan hak subjek data hanya Petugas PDP, default deny)
                authz::AdminSubRole::PrivacyOfficer
            } else if path.starts_with("/backoffice/v1/complaints") {
                // trace: US-1104 (tiket keluhan hanya Layanan Pelanggan, default deny)
                authz::AdminSubRole::CustomerService
            } else if path.starts_with("/backoffice/v1/corporate-orders") {
                // trace: US-1911 AC1 (daftar, detail, dan penetapan jadwal pesanan korporat: Layanan Pelanggan, usulan
                // teknis PT-63; Super Admin ditolak); US-1912 (kehadiran, KEPUTUSAN-1788); KEPUTUSAN-1791 (ubah jadwal)
                authz::AdminSubRole::CustomerService
            } else if path.starts_with("/backoffice/v1/identity-verification")
                || path.starts_with("/backoffice/v1/corporate-verification")
                || path.starts_with("/backoffice/v1/corporate-clients")
                || path == "/backoffice/v1/corporate-client-summaries"
                || path == "/backoffice/v1/corporate-client-document-upload-slots"
                || path.starts_with("/backoffice/v1/corporate-legal-change-requests")
                || path.starts_with("/backoffice/v1/corporate-super-admin-")
            {
                authz::AdminSubRole::Verifier
            } else {
                authz::AdminSubRole::Content
            };
            assert_eq!(policy, &Policy::rs_admin(&[role]), "{path}");
        }
    }

    // trace: ADR-012 butir 1, KEPUTUSAN-120 (endpoint pasien hanya untuk akun pasien, awalan /patient/v1)
    #[test]
    fn every_patient_route_has_patient_policy_or_public_registration() {
        let router = patient_router();
        let entries: Vec<_> = router.registry().iter().collect();
        // 4 identitas (US-106) + 6 profil dan alamat (US-105) + 1 teks persetujuan tanpa login (US-104)
        // + 2 pendaftaran dan kirim ulang verifikasi tanpa login (US-101) + 1 konfirmasi data diri (US-101 AC1d)
        // + 4 tiket keluhan (US-1103: buat, daftar, detail, balas)
        // + 3 ubah email (US-105 AC4 / F1-T57: ajukan, tukar tautan, status pengajuan terakhir)
        // + 3 undangan peserta korporat (US-1908: pratinjau, terima, tolak)
        // + 3 permintaan hak subjek data (US-1602: ajukan, daftar, detail)
        // + 1 daftar persetujuan milik sendiri (US-1601 AC1)
        // + 1 persetujuan ulang versi teks yang berlaku (US-104 AC4, TD-689)
        // + 4 perangkat dan sesi aktif (US-110: minta daftar, baca daftar, akhiri satu sesi, akhiri semua sesi lain)
        // + 4 kotak notifikasi (US-1001 AC4: daftar, jumlah belum dibaca, tandai satu, tandai semua dibaca)
        // + 2 pencarian dan detail klinik/lab (US-401)
        // + 1 penarikan persetujuan (US-1601 AC2, AC4) + 2 konten aplikasi tanpa login (US-1102: daftar, detail)
        // + 2 salinan data pribadi (US-1604: keadaan salinan, URL unduh)
        // + 1 kelayakan layanan per penerima (US-107) + 1 konfirmasi atur ulang faktor kedua tanpa login (US-207 AC5)
        // + 2 informasi biaya MCU dan lab tanpa login (US-601: daftar, rincian)
        // + 3 pendaftaran klinik/lab (US-402: pesan; dasar US-403/US-406: daftar, detail)
        // + 6 anggota keluarga (US-108, US-109: persyaratan, daftar, tambah, detail, ubah, hapus)
        // + 2 foto lampiran tiket keluhan (US-1103 AC1: slot unggah, URL unduh)
        // + 2 keadaan persetujuan dan teks versi terjadwal (US-104 AC4, TD-709)
        // + 1 pesanan terdampak penarikan persetujuan (US-1601 AC3, TD-709)
        // + 1 layanan korporat peserta tertaut beserta jadwal (US-1911 AC3)
        // + 2 persetujuan berbagi ringkasan hasil oleh peserta tertaut (US-1913: baca, beri/tarik)
        // + 4 pembayaran pendaftaran klinik/lab (US-802 slice 2: ringkasan, bayar, halaman simulasi, hasil simulasi)
        // + 1 bukti pembayaran pendaftaran klinik/lab (US-804 AC1)
        // + 3 cari dan pilih tenaga kesehatan (US-303: daftar, kartu, slot kosong)
        // + 1 jadwal tersedia satu layanan klinik/lab (US-401 AC1, US-402 AC1; KEPUTUSAN-2061)
        // + 3 hasil lab (US-902: daftar, URL unduh PDF per versi; TD-1100: nilai terstruktur per versi)
        // + 1 batalkan pendaftaran klinik/lab sebelum bayar (PRD §3.6, KEPUTUSAN-2240)
        // + 5 pemesanan sesi konsultasi (US-304, ADR-038: pesan, detail, ringkasan bayar, bayar, bukti pembayaran)
        // + 1 batalkan pesanan konsultasi sebelum bayar (ADR-038 butir 3.5)
        // + 2 batalkan pendaftaran klinik/lab sesudah bayar (US-805: syarat pembatalan, batalkan dengan konfirmasi nominal)
        // + 1 riwayat konsultasi pasien (US-310 AC1, AC3)
        // + 2 batalkan pesanan konsultasi sesudah bayar (TD-1604: syarat pembatalan, batalkan dengan konfirmasi nominal)
        // + 1 hasil lab pemeriksaan korporat peserta (US-1915 AC1)
        // + 1 penerima layanan untuk saringan riwayat termasuk anggota keluarga terhapus (TD-1641)
        // + 4 klaim refund (US-807: penanda kelayakan per pesanan, ajukan, daftar, detail)
        // + 1 membuka ruang sesi konsultasi (US-305 AC1, US-306 AC1)
        // + 3 bukti klaim refund (US-807 AC1, TD-2892: slot unggah, tambah bukti, URL unduh)
        assert_eq!(entries.len(), 99);
        for ((method, path), policy) in entries {
            assert!(path.starts_with("/patient/v1/"), "{path}");
            match (method.as_str(), path.as_str()) {
                ("GET", "/patient/v1/service-offers" | "/patient/v1/service-offers/{offer_id}") => {
                    // trace: US-601 AC1 (informasi biaya terbuka untuk pengguna yang belum masuk)
                    assert_eq!(
                        policy,
                        &Policy::Public(PublicReason::PublicContent),
                        "{path}"
                    );
                }
                ("GET", "/patient/v1/contents" | "/patient/v1/contents/{content_id}") => {
                    // trace: US-1102 AC1 (konten tayang terbuka untuk pengguna yang belum masuk)
                    assert_eq!(
                        policy,
                        &Policy::Public(PublicReason::PublicContent),
                        "{path}"
                    );
                }
                ("GET", "/patient/v1/consent-texts/current") => {
                    // trace: US-104 AC1 (teks persetujuan terbuka untuk layar pendaftaran)
                    assert_eq!(
                        policy,
                        &Policy::Public(PublicReason::PublicContent),
                        "{path}"
                    );
                }
                ("POST", "/patient/v1/factor-reset-confirmations") => {
                    // trace: US-207 AC5 (tanpa login: pasien kehilangan faktor kedua, bukti = tautan email akun)
                    assert_eq!(
                        policy,
                        &Policy::Public(PublicReason::PatientFactorReset),
                        "{path}"
                    );
                }
                ("POST", "/patient/v1/registrations" | "/patient/v1/email-verifications") => {
                    // trace: US-101 AC1, AC2b (tanpa login: akun belum ada atau belum dapat masuk)
                    assert_eq!(
                        policy,
                        &Policy::Public(PublicReason::AccountRegistration),
                        "{path}"
                    );
                }
                _ => assert_eq!(policy, &Policy::patient(), "{path}"),
            }
        }
    }

    // trace: KEPUTUSAN-120, US-202 B1 (awalan /practitioner/v1; pendaftaran dan daftar klinik tanpa login), US-202 B2
    // (layanan mandiri hanya akun tenaga kesehatan realm `nakes`)
    #[test]
    fn every_practitioner_route_is_listed_with_its_public_reason() {
        let router = practitioner_router();
        let entries: Vec<_> = router.registry().iter().collect();
        // 1 pendaftaran tenaga kesehatan + 1 daftar klinik penaung (US-202 B1) + 3 layanan mandiri (US-202 B2) + 4 kotak
        // notifikasi tenaga kesehatan (US-1003, TD-1003)
        assert_eq!(entries.len(), 9);
        for ((method, path), policy) in entries {
            assert!(path.starts_with("/practitioner/v1/"), "{path}");
            match (method.as_str(), path.as_str()) {
                ("POST", "/practitioner/v1/registrations") => assert_eq!(
                    policy,
                    &Policy::Public(PublicReason::AccountRegistration),
                    "{path}"
                ),
                ("GET", "/practitioner/v1/clinics") => assert_eq!(
                    policy,
                    &Policy::Public(PublicReason::PublicContent),
                    "{path}"
                ),
                ("GET", "/practitioner/v1/me/verification")
                | ("POST", "/practitioner/v1/license-document-upload-slots")
                | ("POST", "/practitioner/v1/license-documents")
                | ("GET", "/practitioner/v1/notifications")
                | ("GET", "/practitioner/v1/notifications/unread-count")
                | ("POST", "/practitioner/v1/notifications/{notification_id}/read")
                | ("POST", "/practitioner/v1/notifications/read-all") => {
                    assert_eq!(policy, &Policy::health_worker(), "{path}")
                }
                _ => panic!("rute tenaga kesehatan tidak dikenal: {method} {path}"),
            }
        }
    }

    // trace: ADR-012 butir 3
    #[test]
    fn every_public_route_is_public_content_under_v1_public() {
        let router = public_router();
        let entries: Vec<_> = router.registry().iter().collect();
        // 5 konten situs (GET; CR-043 menambah teks situs) + 2 pendaftaran perusahaan mandiri (F1-T101: POST + GET
        // teks persetujuan) + 2 pemulihan akses HR (A32-T13: pengajuan, pembatalan dengan token; keduanya POST)
        assert_eq!(entries.len(), 9);
        for ((method, path), policy) in entries {
            if path.starts_with("/v1/public/corporate-access-recovery-") {
                // trace: ADR-032 butir 7.3, KEPUTUSAN-915
                assert_eq!(method, "POST", "{path}");
                assert_eq!(
                    policy,
                    &Policy::Public(PublicReason::CorporateAccessRecovery),
                    "{path}"
                );
                continue;
            }
            if path.starts_with("/v1/public/corporate-registrations") {
                // trace: US-1901, ADR-012 butir 3 (amandemen KEPUTUSAN-323)
                assert!(method == "POST" || method == "GET", "{path}");
                assert_eq!(
                    policy,
                    &Policy::Public(PublicReason::CorporateRegistration),
                    "{path}"
                );
                continue;
            }
            assert_eq!(method, "GET", "{path}");
            assert!(path.starts_with("/v1/public/content/"), "{path}");
            assert_eq!(
                policy,
                &Policy::Public(PublicReason::PublicContent),
                "{path}"
            );
        }
    }

    // trace: ADR-033, ADR-012 butir 3 (satu rute publik notifikasi payment gateway, ADR-036 butir 7)
    #[test]
    fn webhook_router_has_exactly_one_payment_notification_route() {
        let router = webhook_router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 1);
        for ((method, path), policy) in entries {
            assert_eq!(method, "POST");
            assert_eq!(path, "/webhook/doku/payment-notifications");
            assert_eq!(
                policy,
                &Policy::Public(PublicReason::PaymentGatewayNotification)
            );
        }
        // Alasan publik ini tidak dipakai rute lain mana pun.
        let users = all_routes()
            .registry()
            .iter()
            .filter(|(_, p)| **p == Policy::Public(PublicReason::PaymentGatewayNotification))
            .count();
        assert_eq!(users, 1);
    }

    // trace: US-1401 AC1, ADR-014 butir 3, KEPUTUSAN-120: endpoint Partner Integration API v1 (termasuk kehadiran
    // peserta korporat, US-1917 AC4, hasil lab, US-901, dan hasil lab peserta korporat, US-1915), semuanya klien integrasi; kebijakan klien integrasi tidak dipakai di luar /partner/v1/.
    #[test]
    fn partner_router_is_partner_clients_only() {
        let router = partner_router();
        let mut entries: Vec<_> = router
            .registry()
            .iter()
            .map(|((m, p), policy)| (m.clone(), p.clone(), policy.clone()))
            .collect();
        entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        assert_eq!(
            entries,
            vec![
                (
                    "GET".to_string(),
                    "/partner/v1/slots/{external_id}".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "POST".to_string(),
                    "/partner/v1/corporate-attendance".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "POST".to_string(),
                    "/partner/v1/corporate-lab-results".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "POST".to_string(),
                    "/partner/v1/lab-result-files".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "POST".to_string(),
                    "/partner/v1/lab-results".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "POST".to_string(),
                    "/partner/v1/registration-status".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "POST".to_string(),
                    "/partner/v1/slot-changes".to_string(),
                    Policy::PartnerClient
                ),
                (
                    "PUT".to_string(),
                    "/partner/v1/services/{service_external_id}/slots".to_string(),
                    Policy::PartnerClient
                ),
            ]
        );
        let users = all_routes()
            .registry()
            .iter()
            .filter(|(_, p)| **p == Policy::PartnerClient)
            .count();
        assert_eq!(users, 8);
    }

    // trace: ADR-028 butir 1, US-1904 AC3 (endpoint korporat hanya untuk HR, awalan /v1/corporate/)
    #[test]
    fn every_corporate_route_requires_corporate_hr_under_v1_corporate() {
        let router = corporate_router();
        let entries: Vec<_> = router.registry().iter().collect();
        // + 3 rute pemulihan akses HR (A32-T13b), + 2 rute pesanan (CR-047 Paket 2), + ringkasan dan konfirmasi
        // pesanan (CR-047 Paket 3), + 3 rute invoice HR: daftar, detail, unduh PDF
        // (CR-047 Paket 5b, KEPUTUSAN-1372), + 5 rute peserta perusahaan (CR-051 US-1918), + 8 rute grup peserta:
        // daftar, buat, detail, ganti nama, hapus, daftar/tambah/keluarkan anggota (CR-051 P3, US-1919), + kerangka
        // member area HR dan ringkasan Beranda (TD-500, KEPUTUSAN-1439), + pratinjau peserta pesanan dan daftar
        // peserta beku pesanan (CR-051 P4, US-1906), + pratinjau dan konfirmasi impor peserta CSV (CR-051 P5, US-1907),
        // + Profil perusahaan (CR-054 paket 1), + pembatalan pesanan oleh HR (CR-051 P6, US-1920), + ubah peran HR dan
        // ubah kontak kantor (CR-054 paket 2, Super Admin HR), + slot dan pengajuan perubahan data legal (CR-054 P2
        // Bagian B, Super Admin HR), + kirim ulang undangan peserta pesanan (US-1908), + 3 pembayaran invoice lewat
        // payment gateway (CR-057 Paket 3, US-1921: pilihan, buat, lanjutkan) dan 2 halaman bayar tiruan (KEPUTUSAN-1773;
        // 404 di luar mode simulasi), + rekap dan ekspor CSV kehadiran peserta pesanan (US-1912), + 3 ringkasan hasil peserta:
        // daftar, detail, ekspor CSV (US-1914), + gambar paket jenis
        // layanan di kartu katalog (KEPUTUSAN-1471)
        assert_eq!(entries.len(), 57);
        for ((_method, path), policy) in entries {
            assert!(is_corporate_path(path), "{path}");
            assert!(
                matches!(policy, Policy::Require(r) if r.is_corporate()),
                "{path}"
            );
        }
        assert_eq!(corporate_endpoints().len(), 57);
    }

    #[test]
    fn authenticated_routes_cannot_start_without_token_validation() {
        let renderer = Arc::new(crate::http_support::EnvelopeRenderer::new(
            "https://d.example/problems",
        ));
        let e = all_routes()
            .finish(Enforcement::public_only(renderer))
            .err();
        assert_eq!(e, Some(PolicySetupError::MissingAuthentication));
    }
}
