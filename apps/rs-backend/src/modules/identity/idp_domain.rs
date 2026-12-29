//! Aturan murni penyediaan identitas lewat worker (ADR-030 butir 2-6, KEPUTUSAN-302, KEPUTUSAN-305). Tanpa I/O.
//!
//! - [`IdpJobKind`]: daftar jenis job **tertutup** (ADR-030 butir 3). Jenis lain tidak pernah dijalankan.
//! - [`IntentPurpose`]: tujuan niat; menentukan susunan required action dan `lifespan` email aksi lewat
//!   [`activation_plan`] (ditetapkan di kode per realm dan per tujuan, tidak pernah dari muatan job atau baris
//!   niat).
//! - [`intent_id_from_payload`]: muatan job hanya ID niat; field lain apa pun = job ditolak tanpa panggilan
//!   Keycloak.
//! - Prasyarat yang diperiksa terhadap **keadaan Keycloak** ([`KcUserFacts`]): atribut `rs_intent_id` dicocokkan
//!   persis, dan pengguna berkredensial tidak pernah dikirimi email aktivasi atau dihapus.

use super::domain::IdpRealm;
use foundation::Uuid;
use platform_jobs::JobPayload;
use status_flow::TransitionRules;

/// Nama atribut user profile Keycloak berisi ID niat pembuat pengguna (ADR-030 butir 6). Dideklarasikan di
/// `infra/keycloak/realms/korporat.json` (hanya Admin, tanpa mapper token).
pub const INTENT_ATTRIBUTE: &str = "rs_intent_id";

/// Atribut nomor WhatsApp terverifikasi realm `korporat` (ADR-032 butir 6; `WaUser.ATTR_PHONE`). Worker hanya membaca
/// keberadaannya, tidak pernah nilainya.
pub const WA_PHONE_ATTRIBUTE: &str = "rs_wa_phone";
/// Atribut nomor WhatsApp calon (belum terverifikasi; `WaUser.ATTR_PHONE_PENDING`).
pub const WA_PHONE_PENDING_ATTRIBUTE: &str = "rs_wa_phone_pending";
/// Atribut penanda pemulihan menunggu berisi ID niat reset (ADR-032 butir 7.3; `WaUser.ATTR_RESET_PENDING`).
pub const WA_RESET_PENDING_ATTRIBUTE: &str = "rs_wa_reset_pending";

/// Satu-satunya kunci muatan job IdP.
pub const PAYLOAD_INTENT_KEY: &str = "intent_id";

/// Jenis job IdP (ADR-030 butir 3). Menambah jenis = revisi ADR-030 + review keamanan T1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdpJobKind {
    /// `POST users` tanpa kredensial dengan atribut `rs_intent_id`.
    CreateUser,
    /// `PUT users/{id}/execute-actions-email`.
    SendActivation,
    /// `PUT users/{id}` `enabled=false` lalu `POST users/{id}/logout`.
    DisableUser,
    /// `POST users/{id}/logout`.
    LogoutUser,
    /// `DELETE users/{id}` (kompensasi).
    DeleteOrphan,
    /// Pencarian pengguna lewat atribut (hanya baca) dan adopsi `idp_subject`.
    Reconcile,
    /// Reset faktor WhatsApp HR sesudah pemulihan akses dieksekusi (ADR-030 amandemen 2026-12-05, ADR-032 butir
    /// 7.3, rancangan A32-T14 §3.2). Sejak B5a: prasyarat riwayat, konteks eksekusi, pengikatan, batas harian, dan
    /// GET Keycloak saja (KEPUTUSAN-1049); sejak B5b urutan tulis §2.5 di balik sakelar tulis worker (KEPUTUSAN-1190).
    ResetWaFactor,
    /// `PUT users/{id}/execute-actions-email` `[rs-wa-enroll]` 86400 detik sesudah reset faktor berhasil (rancangan
    /// A32-T14 §3.3, KEPUTUSAN-990; B6). Niat asal wajib niat `reset_wa_factor` yang `succeeded`.
    SendWaReenroll,
    /// Ubah email pasien sesudah token tautan ditukar pemilik akun (US-105 AC4d, F1-T57; ADR-030 amandemen
    /// 2026-12-07, **Diusulkan**): bukti event `LOGIN` Keycloak, `PUT users/{id}` dua kunci (`email`,
    /// `emailVerified`), GET verifikasi, lalu hasil "email berganti" (salinan email akun + pemberitahuan ke email
    /// lama) di satu transaksi. Realm `pasien` saja.
    UpdateEmail,
    /// Langkah lanjutan sesudah email berganti (review keamanan US-105 BLOKIR-1 b): `GET users/{id}/sessions` lalu
    /// `DELETE sessions/{id}` untuk sesi selain sesi penukar token, paling banyak [`EMAIL_CHANGE_SESSIONS_PER_JOB`]
    /// per percobaan. Niat asal wajib niat `update_email`; kegagalannya tidak membatalkan pemberitahuan email lama.
    EndOtherSessions,
    /// Daftar sesi aktif pemilik akun (US-110 AC1; ADR-030 amandemen 2026-12-13): `GET users/{id}/sessions` saja, hasil
    /// ditulis sebagai potret berumur pendek (`idp_session_list_entry`). Realm `pasien` saja, tujuan `user_request`.
    ListSessions,
    /// Akhiri satu sesi atas permintaan pemilik akun (US-110 AC2; ADR-030 amandemen 2026-12-13): `GET users/{id}/sessions`
    /// membuktikan sesi itu milik pengguna, lalu `DELETE sessions/{id}`. Sesi yang tidak ada di daftar pengguna = niat
    /// ditolak tanpa panggilan tulis. Realm `pasien` saja, tujuan `user_request`.
    EndSession,
    /// `PUT users/{id}` `{"enabled": true}` saat admin mengaktifkan kembali akun nonaktif (US-207 AC4; usulan amandemen
    /// ADR-030 2026-12-14). Prasyarat: akun aplikasi sudah `active`; sesudah PUT status dibaca ulang dan bila akun sudah
    /// dinonaktifkan lagi, pengguna Keycloak dinonaktifkan kembali (gagal-tertutup). Semua realm akun, tujuan
    /// `account_reactivation`, tanpa niat asal.
    EnableUser,
    /// Salin nomor WhatsApp terverifikasi pasien ke nomor HP profil (KEPUTUSAN-752 satu nomor, TD-460; usulan
    /// amandemen ADR-030 2026-12-28): satu `GET users/{id}` (hanya baca), atribut `rs_wa_phone` dalam bentuk simpan
    /// ditulis ke `patient.phone` di transaksi hasil. Dicatat pengambil event saat `UPDATE_CREDENTIAL`
    /// `credential_type=rs-wa-phone` sukses. Realm `pasien` saja, tujuan `wa_phone_sync`, tanpa niat asal.
    SyncWaPhone,
}

impl IdpJobKind {
    /// Semua jenis.
    pub const ALL: [Self; 14] = [
        Self::CreateUser,
        Self::SendActivation,
        Self::DisableUser,
        Self::LogoutUser,
        Self::DeleteOrphan,
        Self::Reconcile,
        Self::ResetWaFactor,
        Self::SendWaReenroll,
        Self::UpdateEmail,
        Self::EndOtherSessions,
        Self::ListSessions,
        Self::EndSession,
        Self::EnableUser,
        Self::SyncWaPhone,
    ];

    /// Awalan `job_type` yang dicadangkan untuk job IdP (jenis lain berawalan ini digagalkan penyapu).
    pub const JOB_TYPE_PREFIX: &'static str = "idp_";

    /// Nilai `app.job.job_type`.
    pub fn job_type(self) -> &'static str {
        match self {
            Self::CreateUser => "idp_create_user",
            Self::SendActivation => "idp_send_activation",
            Self::DisableUser => "idp_disable_user",
            Self::LogoutUser => "idp_logout_user",
            Self::DeleteOrphan => "idp_delete_orphan",
            Self::Reconcile => "idp_reconcile",
            Self::ResetWaFactor => "idp_reset_wa_factor",
            Self::SendWaReenroll => "idp_send_wa_reenroll",
            Self::UpdateEmail => "idp_update_email",
            Self::EndOtherSessions => "idp_end_other_sessions",
            Self::ListSessions => "idp_list_sessions",
            Self::EndSession => "idp_end_session",
            Self::EnableUser => "idp_enable_user",
            Self::SyncWaPhone => "idp_sync_wa_phone",
        }
    }

    /// Jenis dari `job_type`; selain daftar = `None`.
    pub fn from_job_type(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.job_type() == s)
    }

    /// Nilai kolom `idp_provisioning_intent.operation`.
    pub fn operation(self) -> &'static str {
        match self {
            Self::CreateUser => "create_user",
            Self::SendActivation => "send_activation",
            Self::DisableUser => "disable_user",
            Self::LogoutUser => "logout_user",
            Self::DeleteOrphan => "delete_orphan",
            Self::Reconcile => "reconcile",
            Self::ResetWaFactor => "reset_wa_factor",
            Self::SendWaReenroll => "send_wa_reenroll",
            Self::UpdateEmail => "update_email",
            Self::EndOtherSessions => "end_other_sessions",
            Self::ListSessions => "list_sessions",
            Self::EndSession => "end_session",
            Self::EnableUser => "enable_user",
            Self::SyncWaPhone => "sync_wa_phone",
        }
    }

    /// Jenis dari kolom `operation`.
    pub fn from_operation(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.operation() == s)
    }

    /// Operasi ini wajib punya niat asal: niat `create_user` (atribut `rs_intent_id`) atau, untuk
    /// [`Self::SendWaReenroll`], niat `reset_wa_factor`; untuk [`Self::EndOtherSessions`] bertujuan
    /// [`IntentPurpose::EmailChange`], niat `update_email` (CHECK `ck_idp_provisioning_intent_origin`).
    /// [`Self::EndOtherSessions`] bertujuan [`IntentPurpose::UserRequest`] (US-110 AC3) tanpa niat asal.
    pub fn needs_origin(self, purpose: IntentPurpose) -> bool {
        match self {
            Self::SendActivation | Self::DeleteOrphan | Self::Reconcile | Self::SendWaReenroll => {
                true
            }
            Self::EndOtherSessions => purpose == IntentPurpose::EmailChange,
            _ => false,
        }
    }
}

/// Tujuan niat (kolom `purpose`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntentPurpose {
    /// Pendaftaran mandiri HR (US-1901, KEPUTUSAN-303 R1).
    HrSelfRegistration,
    /// Undangan HR oleh Verifikator atau HR lain (US-1903 AC1, US-1904 AC2).
    HrInvitation,
    /// Penonaktifan akun.
    AccountDeactivation,
    /// Pencabutan sesi sisi server (TD-33).
    SessionRevocation,
    /// Kompensasi penyediaan yang gagal.
    ProvisioningCompensation,
    /// Rekonsiliasi.
    Reconciliation,
    /// Pendaftaran mandiri pasien dan kirim ulang tautan verifikasi (US-101, KEPUTUSAN-303, KEPUTUSAN-495).
    PatientSelfRegistration,
    /// Pembersihan pendaftaran pasien yang tidak diaktivasi dalam 7 hari: hapus pengguna Keycloak miliknya
    /// (KEPUTUSAN-526, `[USER]` S1).
    RegistrationExpiry,
    /// Pemulihan akses HR korporat (ADR-032 butir 7.3; migrasi 20261205100000, realm `korporat` saja).
    HrAccessRecovery,
    /// Ubah email pasien (US-105 AC4, F1-T57; migrasi 20261207900000, realm `pasien` saja).
    EmailChange,
    /// Undangan akun admin Ruang Sehat oleh Super Admin lewat backoffice (US-208 AC1, TD-102; ADR-030 langkah 5;
    /// migrasi 20261210600000, realm `admin` saja). Bootstrap Super Admin pertama (AC4) tetap lewat perintah CLI.
    AdminInvitation,
    /// Pembatalan undangan admin yang belum diterima oleh Super Admin (US-208 TD-653, `[USER]` 2026-12-12 "A";
    /// migrasi 20261211500000, realm `admin` saja, hanya `delete_orphan`): hapus pengguna Keycloak undangan menurut
    /// atribut niat `create_user` asalnya, lalu akun dihapus lunak di transaksi hasil.
    AdminInvitationCancellation,
    /// Permintaan pemilik akun dari layar "Perangkat dan sesi aktif" (US-110; migrasi 20261213100000 realm `pasien`,
    /// migrasi 20261225430000 menambah realm `admin` untuk Back Office): daftar sesi, akhiri satu sesi, atau akhiri
    /// semua sesi lain.
    UserRequest,
    /// Pengaktifan kembali akun nonaktif oleh admin Ruang Sehat (US-207 AC4; migrasi 20261215000000, semua realm akun,
    /// hanya `enable_user`).
    AccountReactivation,
    /// Pendaftaran mandiri tenaga kesehatan (US-202 bagian B1, ADR-011 butir 6 "pola yang sama" dengan pasien;
    /// migrasi 20261215100000, realm `nakes` saja): `create_user` dan `send_activation`.
    HealthWorkerSelfRegistration,
    /// Atur ulang faktor kedua pasien yang dimulai Layanan Pelanggan dan dikonfirmasi lewat tautan email akun (US-207
    /// AC5, KEPUTUSAN-204 butir 2, KEPUTUSAN-665; migrasi 20261215300000, realm `pasien` saja, hanya
    /// `reset_wa_factor` dan `send_wa_reenroll`).
    PatientFactorReset,
    /// Salin nomor WhatsApp terverifikasi ke nomor HP profil pasien (KEPUTUSAN-752, TD-460; migrasi 20261229200000,
    /// realm `pasien` saja, hanya `sync_wa_phone`).
    WaPhoneSync,
}

impl IntentPurpose {
    /// Semua tujuan.
    pub const ALL: [Self; 17] = [
        Self::HrSelfRegistration,
        Self::HrInvitation,
        Self::AccountDeactivation,
        Self::SessionRevocation,
        Self::ProvisioningCompensation,
        Self::Reconciliation,
        Self::PatientSelfRegistration,
        Self::RegistrationExpiry,
        Self::HrAccessRecovery,
        Self::EmailChange,
        Self::AdminInvitation,
        Self::AdminInvitationCancellation,
        Self::UserRequest,
        Self::AccountReactivation,
        Self::HealthWorkerSelfRegistration,
        Self::PatientFactorReset,
        Self::WaPhoneSync,
    ];

    /// Nilai kolom `purpose`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HrSelfRegistration => "hr_self_registration",
            Self::HrInvitation => "hr_invitation",
            Self::AccountDeactivation => "account_deactivation",
            Self::SessionRevocation => "session_revocation",
            Self::ProvisioningCompensation => "provisioning_compensation",
            Self::Reconciliation => "reconciliation",
            Self::PatientSelfRegistration => "patient_self_registration",
            Self::RegistrationExpiry => "registration_expiry",
            Self::HrAccessRecovery => "hr_access_recovery",
            Self::EmailChange => "email_change",
            Self::AdminInvitation => "admin_invitation",
            Self::AdminInvitationCancellation => "admin_invitation_cancellation",
            Self::UserRequest => "user_request",
            Self::AccountReactivation => "account_reactivation",
            Self::HealthWorkerSelfRegistration => "health_worker_self_registration",
            Self::PatientFactorReset => "patient_factor_reset",
            Self::WaPhoneSync => "wa_phone_sync",
        }
    }

    /// Tujuan dari kolom `purpose`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// Pasangan jenis, tujuan, dan realm yang sah (sama dengan CHECK `ck_idp_provisioning_intent_purpose*` di
/// migrasi 20261125100000; diperiksa lagi di kode supaya baris yang disisipkan langsung tetap ditolak).
pub fn valid_combination(kind: IdpJobKind, purpose: IntentPurpose, realm: IdpRealm) -> bool {
    use IdpJobKind as K;
    use IntentPurpose as P;
    let pair = match kind {
        K::CreateUser | K::SendActivation => matches!(
            purpose,
            P::HrSelfRegistration
                | P::HrInvitation
                | P::PatientSelfRegistration
                | P::AdminInvitation
                | P::HealthWorkerSelfRegistration
        ),
        K::DisableUser => purpose == P::AccountDeactivation,
        K::EnableUser => purpose == P::AccountReactivation,
        K::LogoutUser => purpose == P::SessionRevocation,
        K::DeleteOrphan => matches!(
            purpose,
            P::ProvisioningCompensation | P::RegistrationExpiry | P::AdminInvitationCancellation
        ),
        K::Reconcile => purpose == P::Reconciliation,
        K::ResetWaFactor | K::SendWaReenroll => {
            matches!(purpose, P::HrAccessRecovery | P::PatientFactorReset)
        }
        K::UpdateEmail => purpose == P::EmailChange,
        K::EndOtherSessions => matches!(purpose, P::EmailChange | P::UserRequest),
        K::ListSessions | K::EndSession => purpose == P::UserRequest,
        K::SyncWaPhone => purpose == P::WaPhoneSync,
    };
    let hr = matches!(
        purpose,
        P::HrSelfRegistration | P::HrInvitation | P::HrAccessRecovery
    );
    let patient = matches!(
        purpose,
        P::PatientSelfRegistration
            | P::RegistrationExpiry
            | P::EmailChange
            | P::PatientFactorReset
            | P::WaPhoneSync
    );
    // US-110: sesi aktif pemilik akun di aplikasi pasien dan Back Office (migrasi 20261225430000).
    let own_sessions = purpose == P::UserRequest;
    let admin = matches!(purpose, P::AdminInvitation | P::AdminInvitationCancellation);
    let health_worker = purpose == P::HealthWorkerSelfRegistration;
    pair && (!hr || realm == IdpRealm::Korporat)
        && (!patient || realm == IdpRealm::Pasien)
        && (!own_sessions || matches!(realm, IdpRealm::Pasien | IdpRealm::Admin))
        && (!admin || realm == IdpRealm::Admin)
        && (!health_worker || realm == IdpRealm::Nakes)
}

/// Susunan email aksi per realm dan tujuan (ADR-030 butir 3 dan butir 4 R1, KEPUTUSAN-303).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivationPlan {
    /// Required action, urut.
    pub actions: &'static [&'static str],
    /// Masa berlaku tautan (detik).
    pub lifespan_seconds: u32,
}

/// Required action tautan aktivasi HR: verifikasi email, atur password, daftarkan nomor WhatsApp (KEPUTUSAN-303:
/// password dibuat saat membuka tautan, R1). Sejak A32-T6 faktor kedua HR adalah kode WhatsApp (ADR-032 butir 2,
/// KEPUTUSAN-843): `rs-wa-enroll` menggantikan `CONFIGURE_TOTP`, yang dimatikan di realm `korporat`. Urutan deploy:
/// realm dulu, lalu backend, dalam satu rilis (`infra/keycloak/README.md`); backend ini ke realm lama ditolak 400
/// karena `rs-wa-enroll` belum dikenal (gagal-tertutup). Aksi hanya lewat tautan email, tidak pernah di badan
/// `POST users` (TD-182).
pub const HR_ACTIVATION_ACTIONS: &[&str] = &["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"];

/// Masa berlaku tautan aktivasi HR: 24 jam, sama dengan undangan admin US-208 AC1
/// (`ACTIVATION_INVITE_LIFESPAN_SECONDS`). PRD US-1901/US-1903/US-1904 tidak menyebut angka; nilai dikonfirmasi
/// user 2026-11-25 (KEPUTUSAN-306).
pub const HR_ACTIVATION_LIFESPAN_SECONDS: u32 = 86_400;

/// Required action tautan aktivasi pasien: verifikasi email, atur password (KEPUTUSAN-303 R1), dan daftarkan nomor
/// WhatsApp. Sejak CR-048 B48-T3 faktor kedua pasien adalah kode WhatsApp (ADR-032, KEPUTUSAN-662, KEPUTUSAN-1342),
/// sama dengan HR: `rs-wa-enroll` menggantikan TOTP saat login pertama (US-101 AC5 lama, KEPUTUSAN-495), dan
/// `CONFIGURE_TOTP` dimatikan di realm `pasien`. Selama isian nomor WhatsApp belum ada di formulir daftar (B48-T5),
/// pasien mengetik nomornya di langkah `input` rs-wa-enroll. Urutan deploy sama dengan HR: realm dulu, lalu backend
/// (`infra/keycloak/README.md`); ke realm lama ditolak 400 (gagal-tertutup).
pub const PATIENT_ACTIVATION_ACTIONS: &[&str] =
    &["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"];

/// Masa berlaku tautan verifikasi pasien: 24 jam (US-101 AC2, KEPUTUSAN-187).
pub const PATIENT_ACTIVATION_LIFESPAN_SECONDS: u32 = 86_400;

/// Required action tautan aktivasi tenaga kesehatan (US-202 B1; ADR-011 butir 6 "pola yang sama" dengan pasien):
/// verifikasi email, atur password, dan daftarkan nomor WhatsApp dari formulir daftar (`rs_wa_phone_pending`, dibuktikan
/// dengan kode di tautan yang sama). Realm `nakes` sejak dibuat memakai kode WhatsApp sebagai faktor kedua dan
/// `CONFIGURE_TOTP` dimatikan (KEPUTUSAN-1741, `infra/keycloak/realms/nakes.json`).
pub const HEALTH_WORKER_ACTIVATION_ACTIONS: &[&str] =
    &["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"];

/// Masa berlaku tautan aktivasi tenaga kesehatan: 24 jam, sama dengan pasien (US-101 AC2, KEPUTUSAN-187). PRD US-202
/// tidak menyebut angka; nilai pola pendaftaran pasien (ADR-011 butir 6 "pola yang sama").
pub const HEALTH_WORKER_ACTIVATION_LIFESPAN_SECONDS: u32 = 86_400;

/// Required action tautan undangan admin Ruang Sehat (US-208 AC1: MFA wajib saat pertama masuk): sama persis dengan
/// undangan F1-T65 ([`super::keycloak::ACTIVATION_ACTIONS`]); realm `admin` masih memakai TOTP (ADR-011,
/// `infra/keycloak/realms/admin.json`).
pub const ADMIN_ACTIVATION_ACTIONS: &[&str] = super::keycloak::ACTIVATION_ACTIONS;

/// Masa berlaku tautan undangan admin: 24 jam (US-208 AC4, sama dengan
/// [`super::admin_domain::ACTIVATION_INVITE_LIFESPAN_SECONDS`]).
pub const ADMIN_ACTIVATION_LIFESPAN_SECONDS: u32 =
    super::admin_domain::ACTIVATION_INVITE_LIFESPAN_SECONDS;

/// Rencana email aksi; `None` = realm/tujuan tidak punya email aktivasi (job ditolak).
pub fn activation_plan(realm: IdpRealm, purpose: IntentPurpose) -> Option<ActivationPlan> {
    match (realm, purpose) {
        (IdpRealm::Korporat, IntentPurpose::HrSelfRegistration | IntentPurpose::HrInvitation) => {
            Some(ActivationPlan {
                actions: HR_ACTIVATION_ACTIONS,
                lifespan_seconds: HR_ACTIVATION_LIFESPAN_SECONDS,
            })
        }
        (IdpRealm::Pasien, IntentPurpose::PatientSelfRegistration) => Some(ActivationPlan {
            actions: PATIENT_ACTIVATION_ACTIONS,
            lifespan_seconds: PATIENT_ACTIVATION_LIFESPAN_SECONDS,
        }),
        (IdpRealm::Nakes, IntentPurpose::HealthWorkerSelfRegistration) => Some(ActivationPlan {
            actions: HEALTH_WORKER_ACTIVATION_ACTIONS,
            lifespan_seconds: HEALTH_WORKER_ACTIVATION_LIFESPAN_SECONDS,
        }),
        (IdpRealm::Admin, IntentPurpose::AdminInvitation) => Some(ActivationPlan {
            actions: ADMIN_ACTIVATION_ACTIONS,
            lifespan_seconds: ADMIN_ACTIVATION_LIFESPAN_SECONDS,
        }),
        _ => None,
    }
}

/// Status niat (ADR-008 jalur tulis status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentStatus {
    /// Menunggu worker.
    Pending,
    /// Efek Keycloak sudah terjadi dan hasilnya tercatat.
    Succeeded,
    /// Prasyarat ditolak (keamanan), tidak dicoba ulang.
    Rejected,
    /// Gagal permanen atau percobaan habis.
    Failed,
}

impl IntentStatus {
    /// Nilai kolom status.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Succeeded => "succeeded",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
        }
    }

    /// Status dari kolom.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "succeeded" => Some(Self::Succeeded),
            "rejected" => Some(Self::Rejected),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Transisi niat: dibuat `pending`, lalu satu hasil akhir. Hasil pertama yang tersimpan berlaku.
pub struct IntentRules;

impl TransitionRules<IntentStatus> for IntentRules {
    fn allows(&self, from: Option<IntentStatus>, to: IntentStatus) -> bool {
        use IntentStatus as S;
        matches!(
            (from, to),
            (None, S::Pending) | (Some(S::Pending), S::Succeeded | S::Rejected | S::Failed)
        )
    }
}

/// Alasan penolakan atau kegagalan (kode `reason_code` dan alasan security log; daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `job_type` di luar [`IdpJobKind`].
    UnknownJobType,
    /// Muatan job memuat selain ID niat.
    InvalidPayload,
    /// Niat tidak ditemukan.
    IntentNotFound,
    /// Jenis job tidak sama dengan operasi niat.
    KindMismatch,
    /// Kombinasi realm/tujuan/operasi tidak sah, atau realm tanpa klien worker.
    InvalidIntent,
    /// Keadaan akun di database tidak memenuhi prasyarat.
    AccountState,
    /// Niat asal tidak sah (bukan `create_user`, atau belum berakhir/berhasil sesuai operasi).
    OriginState,
    /// Pengguna Keycloak tidak ditemukan.
    IdpUserMissing,
    /// Atribut `rs_intent_id` di Keycloak kosong atau tidak sama dengan niat.
    IntentAttributeMismatch,
    /// Pengguna Keycloak sudah punya kredensial.
    Credentialed,
    /// Pengguna Keycloak sudah menyelesaikan login pertama (kredensial OTP ada): tidak dihapus karena kedaluwarsa,
    /// akun aplikasi diaktivasi.
    AlreadyLoggedIn,
    /// Pengguna Keycloak nonaktif.
    IdpUserDisabled,
    /// Email sudah dipakai pengguna Keycloak lain (409 tanpa atribut yang cocok).
    EmailTaken,
    /// Percobaan habis.
    RetriesExhausted,
    /// Niat reset tanpa tautan ke permintaan pemulihan `executed` yang prasyarat DB-nya lulus (rancangan A32-T14
    /// §3.2, KEPUTUSAN-985).
    RecoveryNotExecuted,
    /// Tautan eksekusi menunjuk akun lain dari akun niat.
    RecoveryLinkMismatch,
    /// Pengguna Keycloak tidak terikat ke akun lewat niat `create_user` tunggal (KEPUTUSAN-986, -1045).
    IdpBindingMismatch,
    /// `rs_wa_reset_pending` berisi pemulihan lain yang belum selesai, atau nilainya tidak sah (KEPUTUSAN-1051).
    ResetPendingConflict,
    /// Riwayat append-only niat sudah memuat status terminal (pemutaran ulang, KEPUTUSAN-1024).
    IntentReplayed,
    /// Eksekusi pemulihan lebih tua dari [`RESET_EXECUTION_MAX_AGE`] menurut jam server (KEPUTUSAN-1024).
    StaleExecution,
    /// Diff penuh sesudah urutan tulis reset menemukan perubahan di luar rencana (`enabled`, email, nama, atribut
    /// lain): gagal permanen tanpa penulisan ulang (rancangan A32-T14 §2.5 langkah 8, review keamanan S-2).
    ResetLostUpdate,
    /// `rs_wa_reset_pending` pengguna bukan tepat niat asal reenroll (kosong, niat lain, atau tidak sah; rancangan
    /// A32-T14 §3.3, H-A4).
    ReenrollPendingMismatch,
    /// Pengguna sudah punya nomor WhatsApp terverifikasi saat reenroll (rancangan A32-T14 §3.3).
    WaPhonePresent,
    /// Niat `update_email` tanpa konfirmasi penukaran token yang sah untuk akun niat (F1-T57).
    EmailChangeNotConfirmed,
    /// Pengajuan ubah email sudah digantikan pengajuan yang lebih baru (KEPUTUSAN-187).
    EmailChangeSuperseded,
    /// Konfirmasi dibuat sesudah pengajuan kedaluwarsa, atau lebih tua dari batas umur (jam server).
    EmailChangeStale,
    /// Tidak ada event `LOGIN` Keycloak pengguna itu dari klien aplikasi pasien di jendela autentikasi ulang sekitar
    /// waktu pengajuan (ADR-030 amandemen 2026-12-07, bukti A4).
    LoginProofMissing,
    /// GET verifikasi sesudah PUT email menemukan keadaan di luar rencana (email/username tidak berganti,
    /// `emailVerified` salah, atau `enabled`/atribut berubah): gagal permanen tanpa penulisan ulang.
    EmailChangeLostUpdate,
    /// Email Keycloak sudah berganti, tetapi salinan `account.email` tidak dapat mengikutinya: alamat keburu dipakai
    /// akun lain (`23505`), atau akun tidak hidup lagi. Gagal permanen untuk rekonsiliasi; email lama tetap diberi tahu.
    EmailChangeAccountConflict,
    /// Sesi sasaran `end_session` tidak ada di daftar sesi pengguna Keycloak akun niat (sudah berakhir, atau bukan
    /// miliknya): nol panggilan tulis (US-110 AC5).
    SessionNotListed,
    /// Niat sesi aktif tanpa baris `idp_session_request` yang sah untuk akun niat (US-110).
    SessionRequestMissing,
    /// Pengguna Keycloak tidak punya tepat satu nomor WhatsApp terverifikasi dalam bentuk simpan saat salin nomor ke
    /// profil (KEPUTUSAN-752; misalnya faktor direset sesudah event pengikatan). Profil tidak diubah.
    WaPhoneMissing,
}

impl Refusal {
    /// Kode `reason_code`/security log.
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownJobType => "unknown_job_type",
            Self::InvalidPayload => "invalid_payload",
            Self::IntentNotFound => "intent_not_found",
            Self::KindMismatch => "job_kind_mismatch",
            Self::InvalidIntent => "invalid_intent",
            Self::AccountState => "account_state",
            Self::OriginState => "origin_state",
            Self::IdpUserMissing => "idp_user_missing",
            Self::IntentAttributeMismatch => "intent_attribute_mismatch",
            Self::Credentialed => "idp_user_credentialed",
            Self::AlreadyLoggedIn => "idp_user_logged_in",
            Self::IdpUserDisabled => "idp_user_disabled",
            Self::EmailTaken => "idp_email_taken",
            Self::RetriesExhausted => "retries_exhausted",
            Self::RecoveryNotExecuted => "recovery_not_executed",
            Self::RecoveryLinkMismatch => "recovery_link_mismatch",
            Self::IdpBindingMismatch => "idp_binding_mismatch",
            Self::ResetPendingConflict => "reset_pending_conflict",
            Self::IntentReplayed => "intent_replayed",
            Self::StaleExecution => "stale_execution",
            Self::ResetLostUpdate => "reset_lost_update",
            Self::ReenrollPendingMismatch => "reenroll_pending_mismatch",
            Self::WaPhonePresent => "wa_phone_present",
            Self::EmailChangeNotConfirmed => "email_change_not_confirmed",
            Self::EmailChangeSuperseded => "email_change_superseded",
            Self::EmailChangeStale => "email_change_stale",
            Self::LoginProofMissing => "login_proof_missing",
            Self::EmailChangeLostUpdate => "email_change_lost_update",
            Self::EmailChangeAccountConflict => "email_change_account_conflict",
            Self::SessionNotListed => "session_not_listed",
            Self::SessionRequestMissing => "session_request_missing",
            Self::WaPhoneMissing => "wa_phone_missing",
        }
    }

    /// Penolakan ini tanda penyalahgunaan (peringatan keamanan, ADR-030 butir 3 dan 9), bukan kegagalan biasa.
    pub fn is_security_relevant(self) -> bool {
        !matches!(
            self,
            Self::RetriesExhausted
                | Self::EmailTaken
                | Self::AlreadyLoggedIn
                | Self::EmailChangeSuperseded
                | Self::EmailChangeStale
                | Self::SessionNotListed
                | Self::WaPhoneMissing
        )
    }
}

/// Batas umur eksekusi pemulihan untuk niat reset: `now()` server - `car_execution.created_at` paling lama 48 jam
/// (rancangan A32-T14 §2.2a, KEPUTUSAN-1024; sama dengan kelonggaran token batal pemulihan di rancangan A32-T14 §2.2a).
pub const RESET_EXECUTION_MAX_AGE: time::Duration = time::Duration::hours(48);

/// Batas harian reset faktor lapis IdP: paling banyak 5 niat `reset_wa_factor` `succeeded` per 24 jam (jam server),
/// independen dari batas korporat KEPUTUSAN-969 (KEPUTUSAN-1051).
pub const WA_RESET_DAILY_LIMIT: i64 = 5;

/// Ruang nama kunci advisory transaksi batas harian reset lapis IdP (modul 01 identitas, kunci 02; physical schema
/// §6.4). Kunci kedua per realm ([`wa_reset_daily_lock_key`]): satu kunci untuk seluruh realm `korporat`, satu untuk
/// realm `pasien` (US-207 AC5).
pub const WA_RESET_DAILY_LOCK_NAMESPACE: i32 = 102;
/// Kunci kedua batas harian reset lapis IdP realm `korporat`.
pub const WA_RESET_DAILY_LOCK_KEY: i32 = 1;
/// Kunci kedua batas harian reset lapis IdP realm `pasien` (US-207 AC5).
pub const WA_RESET_DAILY_LOCK_KEY_PASIEN: i32 = 2;

/// Kunci kedua advisory lock batas harian per realm niat. Realm lain tidak punya jenis reset (CHECK tujuan-realm);
/// tetap diberi kunci sendiri supaya tidak pernah berbagi hitungan (gagal-tertutup lewat CHECK, bukan lewat kunci).
pub fn wa_reset_daily_lock_key(realm: &str) -> i32 {
    match realm {
        "korporat" => WA_RESET_DAILY_LOCK_KEY,
        "pasien" => WA_RESET_DAILY_LOCK_KEY_PASIEN,
        _ => 3,
    }
}

/// Riwayat append-only niat (status per versi, urut) sudah memuat status terminal di versi **mana pun**, bukan hanya
/// versi terakhir (KEPUTUSAN-1024, syarat TD-265 butir 1). Nilai yang tidak dikenal dianggap terminal
/// (gagal-tertutup). Database menolak membentuk riwayat [`pending`, `succeeded`, `pending`] sejak migrasi
/// 20261205700000; fungsi ini tetap menilainya sebagai pemutaran ulang.
pub fn history_has_terminal(statuses: &[String]) -> bool {
    statuses
        .iter()
        .any(|s| IntentStatus::parse(s) != Some(IntentStatus::Pending))
}

/// Eksekusi lebih tua dari [`RESET_EXECUTION_MAX_AGE`]; kedua waktu dari jam server DB.
pub fn execution_stale(executed_at: time::OffsetDateTime, db_now: time::OffsetDateTime) -> bool {
    db_now - executed_at > RESET_EXECUTION_MAX_AGE
}

/// Jendela bukti A4 sebelum waktu pengajuan ubah email: jendela autentikasi ulang 5 menit (KEPUTUSAN-195) ditambah
/// toleransi jam 60 detik pemeriksaan `auth_time` (ADR-030 amandemen 2026-12-07).
pub const LOGIN_PROOF_BEFORE: time::Duration = time::Duration::seconds(360);
/// Jendela bukti A4 sesudah waktu pengajuan: toleransi jam 60 detik.
pub const LOGIN_PROOF_AFTER: time::Duration = time::Duration::seconds(60);
/// Masa berlaku tautan ubah email sejak pengajuan (KEPUTUSAN-187).
pub const EMAIL_CHANGE_LINK_VALIDITY: time::Duration = time::Duration::hours(24);
/// Umur maksimal konfirmasi ubah email saat worker menjalankannya (job tertahan lebih lama = ditolak).
pub const EMAIL_CHANGE_CONFIRMATION_MAX_AGE: time::Duration = time::Duration::hours(48);
/// Retensi baris ubah email (review DBA US-105 B1 b): pengajuan lebih tua dari masa berlaku tautan (24 jam) + umur
/// maksimal konfirmasi (48 jam) + margin 24 jam disapu worker IdP, kecuali yang konfirmasinya masih punya niat
/// `pending` (niat `update_email` atau lanjutannya).
pub const EMAIL_CHANGE_RETENTION: time::Duration = time::Duration::hours(96);
/// Masa tenang pemulihan nomor WhatsApp lewat tautan email sesudah email akun berganti (US-105 AC4g; keputusan
/// pemilik 2026-12-07 15:49 UTC "A"): selama 72 jam sejak perubahan diterapkan (jam server database) pemulihan nomor
/// ditolak dan pasien diarahkan ke Layanan Pelanggan.
pub const WA_RECOVERY_EMAIL_COOL_OFF: time::Duration = time::Duration::hours(72);

/// Masa tenang [`WA_RECOVERY_EMAIL_COOL_OFF`] masih berlaku: ada perubahan email yang diterapkan pada `applied_at` dan
/// `db_now` belum mencapai `applied_at` + 72 jam. Keduanya jam server database.
pub fn wa_recovery_cooling_off(
    applied_at: Option<time::OffsetDateTime>,
    db_now: time::OffsetDateTime,
) -> bool {
    applied_at.is_some_and(|a| db_now < a + WA_RECOVERY_EMAIL_COOL_OFF)
}

/// Sesi lain yang diakhiri paling banyak per percobaan job [`IdpJobKind::EndOtherSessions`] (anggaran 12 panggilan
/// Admin REST per job: satu daftar sesi + paling banyak 10 `DELETE`); sisanya pada percobaan berikutnya.
pub const EMAIL_CHANGE_SESSIONS_PER_JOB: usize = 10;

/// Masa berlaku tautan konfirmasi atur ulang faktor pasien sejak pengajuan Layanan Pelanggan (US-207 AC5,
/// KEPUTUSAN-204 butir 2: disamakan dengan tautan atur ulang password, KEPUTUSAN-06).
pub const FACTOR_RESET_LINK_VALIDITY: time::Duration = time::Duration::minutes(60);

/// Tautan konfirmasi atur ulang faktor pasien masih berlaku: `now` di [pengajuan, pengajuan + 60 menit). Keduanya jam
/// server; pengajuan sesudah `now` (jam mundur) = tidak berlaku.
pub fn factor_reset_link_fresh(
    requested_at: time::OffsetDateTime,
    now: time::OffsetDateTime,
) -> bool {
    now >= requested_at && now < requested_at + FACTOR_RESET_LINK_VALIDITY
}

/// Jendela event `LOGIN` bukti A4 dalam milidetik epoch, inklusif: [pengajuan − 360 detik, pengajuan + 60 detik].
pub fn login_proof_window(requested_at: time::OffsetDateTime) -> Option<(i64, i64)> {
    let ms = |t: time::OffsetDateTime| i64::try_from(t.unix_timestamp_nanos() / 1_000_000).ok();
    Some((
        ms(requested_at.checked_sub(LOGIN_PROOF_BEFORE)?)?,
        ms(requested_at.checked_add(LOGIN_PROOF_AFTER)?)?,
    ))
}

/// Konfirmasi ubah email tidak sah menurut waktu: dibuat sebelum pengajuan, pada atau sesudah pengajuan kedaluwarsa,
/// atau sudah lebih tua dari [`EMAIL_CHANGE_CONFIRMATION_MAX_AGE`] terhadap `now`. Waktu pengajuan dan konfirmasi dari
/// trigger jam server.
pub fn email_change_stale(
    requested_at: time::OffsetDateTime,
    confirmed_at: time::OffsetDateTime,
    now: time::OffsetDateTime,
) -> bool {
    confirmed_at < requested_at
        || confirmed_at >= requested_at + EMAIL_CHANGE_LINK_VALIDITY
        || now - confirmed_at > EMAIL_CHANGE_CONFIRMATION_MAX_AGE
}

/// Hasil penilaian prasyarat Keycloak reset faktor yang lulus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetGate {
    /// Prasyarat lulus.
    Proceed,
    /// `rs_wa_reset_pending` berisi niat lain: lulus hanya bila niat itu sudah `succeeded` dan niat reenroll-nya
    /// berstatus terminal (diperiksa di database, KEPUTUSAN-1051).
    NeedsPriorCheck(Uuid),
}

/// Prasyarat Keycloak `idp_reset_wa_factor` dari GET pengguna dan kredensial (rancangan A32-T14 §3.2): pengikatan
/// KEPUTUSAN-986 (tepat satu niat `create_user` `succeeded` = `rs_intent_id`), pengguna aktif, dan aturan
/// `rs_wa_reset_pending` KEPUTUSAN-1051 (kosong atau sama dengan niat ini = lanjut; nilai tidak sah = konflik).
pub fn reset_gate(
    user: &KcUserFacts,
    create_intents: &[Uuid],
    intent: Uuid,
) -> Result<ResetGate, Refusal> {
    if !user.bound_to(create_intents) {
        return Err(Refusal::IdpBindingMismatch);
    }
    if !user.enabled {
        return Err(Refusal::IdpUserDisabled);
    }
    match user.reset_pending {
        ResetPending::Absent => Ok(ResetGate::Proceed),
        ResetPending::Intent(id) if id == intent => Ok(ResetGate::Proceed),
        ResetPending::Intent(other) => Ok(ResetGate::NeedsPriorCheck(other)),
        ResetPending::Invalid => Err(Refusal::ResetPendingConflict),
    }
}

/// Required action tautan daftar ulang nomor WhatsApp sesudah reset faktor (rancangan A32-T14 §3.3, ADR-032 butir 7.3
/// langkah 2): hanya `rs-wa-enroll`, tanpa `UPDATE_PASSWORD`, sehingga provider memilih mode pemulihan (password saat
/// ini wajib) hanya bila `rs_wa_reset_pending` ada (`EnrollMode.decide`).
pub const WA_REENROLL_ACTIONS: &[&str] = &["rs-wa-enroll"];
/// Masa berlaku tautan daftar ulang: 24 jam (KEPUTUSAN-990).
pub const WA_REENROLL_LIFESPAN_SECONDS: u32 = 86_400;

/// Rencana email aksi daftar ulang, tetap di kode (bukan dari muatan job atau baris niat).
pub fn reenroll_plan() -> ActivationPlan {
    ActivationPlan {
        actions: WA_REENROLL_ACTIONS,
        lifespan_seconds: WA_REENROLL_LIFESPAN_SECONDS,
    }
}

/// Nama field audit (nama saja, tanpa nilai) untuk penanda pemulihan menunggu di event E-04 reset (rancangan A32-T14
/// §3.2, KEPUTUSAN-1196). Hanya nama kolom audit; worker tidak menulis atribut lewat konstanta ini.
pub const RESET_PENDING_AUDIT_FIELD: &str = "rs_wa_reset_pending";
/// Nama field audit nomor WhatsApp terverifikasi (nama saja).
pub const WA_PHONE_AUDIT_FIELD: &str = "rs_wa_phone";

/// Riwayat append-only niat asal reenroll lulus TD-264 butir 2: tepat satu event berstatus terminal, yaitu
/// `succeeded`, dan event itu yang terakhir (tidak ada event sesudahnya). Nilai tidak dikenal = gagal-tertutup.
pub fn reenroll_origin_settled(statuses: &[String]) -> bool {
    let terminal = statuses
        .iter()
        .filter(|s| IntentStatus::parse(s) != Some(IntentStatus::Pending))
        .count();
    terminal == 1 && statuses.last().map(String::as_str) == Some(IntentStatus::Succeeded.as_str())
}

/// Prasyarat Keycloak `idp_send_wa_reenroll` (rancangan A32-T14 §3.3, KEPUTUSAN-990): pengikatan KEPUTUSAN-986,
/// pengguna aktif, `rs_wa_reset_pending` tepat niat asal (`origin`), dan tanpa nomor terverifikasi.
pub fn may_send_reenroll(
    user: &KcUserFacts,
    create_intents: &[Uuid],
    origin: Uuid,
) -> Result<(), Refusal> {
    if !user.bound_to(create_intents) {
        return Err(Refusal::IdpBindingMismatch);
    }
    if !user.enabled {
        return Err(Refusal::IdpUserDisabled);
    }
    if user.reset_pending != ResetPending::Intent(origin) {
        return Err(Refusal::ReenrollPendingMismatch);
    }
    if user.wa_verified {
        return Err(Refusal::WaPhonePresent);
    }
    Ok(())
}

/// Mengambil ID niat dari muatan job. Muatan wajib tepat satu entri `intent_id` berupa UUID; entri lain apa pun
/// (misalnya email, `redirect_uri`, susunan aksi) menolak job (ADR-030 butir 2 dan 3).
pub fn intent_id_from_payload(payload: &JobPayload) -> Result<Uuid, Refusal> {
    if payload.len() != 1 {
        return Err(Refusal::InvalidPayload);
    }
    payload
        .id(PAYLOAD_INTENT_KEY)
        .ok_or(Refusal::InvalidPayload)
}

/// Isi atribut `rs_wa_reset_pending` (rancangan A32-T14 §3.1). Nilai yang bukan tepat satu UUID bentuk kanonik
/// (huruf kecil, dengan tanda hubung) = [`ResetPending::Invalid`], tidak pernah dianggap kosong (gagal-tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetPending {
    /// Atribut tidak ada atau tanpa nilai.
    Absent,
    /// Tepat satu ID niat reset.
    Intent(Uuid),
    /// Lebih dari satu nilai atau bukan UUID kanonik.
    Invalid,
}

impl ResetPending {
    /// Dari nilai atribut apa adanya.
    pub fn from_values(values: &[String]) -> Self {
        match values {
            [] => Self::Absent,
            [v] => match Uuid::parse_str(v) {
                Ok(id) if id.hyphenated().to_string() == *v => Self::Intent(id),
                _ => Self::Invalid,
            },
            _ => Self::Invalid,
        }
    }
}

/// Fakta pengguna Keycloak yang dibaca worker (bukan dari database aplikasi). Nomor WhatsApp hanya keberadaannya
/// (rancangan A32-T14 §3.1); `Debug` aman karena tidak ada nilai pribadi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KcUserFacts {
    /// Nilai atribut `rs_intent_id` apa adanya (bisa kosong atau lebih dari satu).
    pub intent_attribute: Vec<String>,
    /// Jenis kredensial yang terdaftar (`password`, `otp`, ...).
    pub credential_types: Vec<String>,
    /// `enabled`.
    pub enabled: bool,
    /// Atribut [`WA_PHONE_ATTRIBUTE`] berisi nilai tidak kosong (nilai tidak dibaca; konservatif terhadap bentuk).
    pub wa_verified: bool,
    /// Isi atribut [`WA_RESET_PENDING_ATTRIBUTE`].
    pub reset_pending: ResetPending,
}

impl KcUserFacts {
    /// Atribut berisi tepat satu nilai yang sama persis dengan `intent` (bentuk UUID huruf kecil dengan tanda hubung).
    pub fn created_by(&self, intent: Uuid) -> bool {
        let want = intent.hyphenated().to_string();
        matches!(self.intent_attribute.as_slice(), [v] if *v == want)
    }

    /// Pengguna punya kredensial password (rancangan A32-T14 §3.1, §5.5).
    pub fn has_password(&self) -> bool {
        self.credential_types.iter().any(|t| t == "password")
    }

    /// Pengikatan KEPUTUSAN-986: akun punya tepat satu niat `create_user` berstatus `succeeded` (`create_intents`,
    /// dibaca dari riwayat append-only) dan atribut `rs_intent_id` tepat satu nilai yang sama dengannya. Dua niat
    /// pembuat atau lebih = tidak terikat (review keamanan B3-B4 M-1, KEPUTUSAN-1045; database menolak niat
    /// `create_user` kedua lewat `uqp_idp_intent_account_id_create_user`, ini lapis kedua di kode).
    pub fn bound_to(&self, create_intents: &[Uuid]) -> bool {
        matches!(create_intents, [only] if self.created_by(*only))
    }
}

/// Prasyarat `idp_send_activation` (ADR-030 butir 3): pengguna dibuat oleh niat asal, aktif, dan belum
/// punya kredensial apa pun.
pub fn may_send_activation(user: &KcUserFacts, origin: Uuid) -> Result<(), Refusal> {
    if !user.created_by(origin) {
        return Err(Refusal::IntentAttributeMismatch);
    }
    if !user.credential_types.is_empty() {
        return Err(Refusal::Credentialed);
    }
    if !user.enabled {
        return Err(Refusal::IdpUserDisabled);
    }
    Ok(())
}

/// Prasyarat `idp_delete_orphan` (ADR-030 butir 3, KEPUTUSAN-201 butir 2): pengguna dibuat oleh niat asal dan
/// tanpa kredensial. Pengguna tanpa atribut atau dengan atribut niat lain tidak pernah dihapus.
pub fn may_delete_orphan(user: &KcUserFacts, origin: Uuid) -> Result<(), Refusal> {
    if !user.created_by(origin) {
        return Err(Refusal::IntentAttributeMismatch);
    }
    if !user.credential_types.is_empty() {
        return Err(Refusal::Credentialed);
    }
    Ok(())
}

/// Jenis kredensial Keycloak untuk TOTP.
pub const OTP_CREDENTIAL: &str = "otp";

/// Jenis kredensial kode pemulihan Keycloak 26.8.2 (`RecoveryAuthnCodesCredentialModel.TYPE`, SRC-623). Satu-satunya
/// jenis yang boleh dihapus worker (reset faktor WhatsApp, review keamanan B3-B4 L-2).
pub const RECOVERY_CODES_CREDENTIAL: &str = "recovery-authn-codes";

/// Prasyarat `idp_delete_orphan` tujuan `registration_expiry` (KEPUTUSAN-526, revisi usulan ADR-030 butir 3):
/// pengguna dibuat oleh niat asal (atribut `rs_intent_id` sama persis). Berbeda dari [`may_delete_orphan`], pengguna
/// BERKREDENSIAL boleh dihapus: pendaftar yang sudah memakai tautan aktivasi (password dibuat) tetapi tidak pernah
/// masuk dalam 7 hari tetap dibersihkan, supaya emailnya dapat mendaftar lagi. Pengaman: pengguna yang sudah punya
/// kredensial OTP (akun lama, TOTP dibuat pada login pertama) atau nomor WhatsApp terverifikasi (CR-048 B48-T3,
/// KEPUTUSAN-1345: nomor terikat di tautan aktivasi sesudah email, password, dan kode WhatsApp terbukti) TIDAK
/// dihapus ([`Refusal::AlreadyLoggedIn`]; pemanggil mengaktivasi akunnya). Pengguna tanpa atribut atau beratribut
/// niat lain tidak pernah dihapus.
pub fn may_delete_expired(user: &KcUserFacts, origin: Uuid) -> Result<(), Refusal> {
    if !user.created_by(origin) {
        return Err(Refusal::IntentAttributeMismatch);
    }
    if user.wa_verified || user.credential_types.iter().any(|c| c == OTP_CREDENTIAL) {
        return Err(Refusal::AlreadyLoggedIn);
    }
    Ok(())
}

/// Prasyarat `idp_delete_orphan` tujuan `admin_invitation_cancellation` (US-208 TD-653): pengguna dibuat oleh niat
/// asal (atribut `rs_intent_id` sama persis). Berbeda dari [`may_delete_orphan`] dan [`may_delete_expired`], pengguna
/// berkredensial (password atau TOTP sudah dibuat lewat tautan undangan) TETAP dihapus: Super Admin sudah membatalkan
/// undangan dan akun aplikasinya sudah `inactive` tanpa sub-peran sebelum niat dicatat (aktivasi login pertama hanya
/// dari `pending_activation`), sehingga pengguna itu tidak pernah memberi akses. Pengguna tanpa atribut atau
/// beratribut niat lain tidak pernah dihapus.
pub fn may_delete_cancelled_invitation(user: &KcUserFacts, origin: Uuid) -> Result<(), Refusal> {
    if user.created_by(origin) {
        Ok(())
    } else {
        Err(Refusal::IntentAttributeMismatch)
    }
}

/// Email ternormalisasi untuk kunci advisory dan pencarian akun per realm: tanpa spasi tepi, huruf kecil
/// (Keycloak menyimpan username/email huruf kecil).
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Ruang nama kunci advisory transaksi dua-int4 per (realm, email ternormalisasi) (modul 01 identitas, kunci
/// 01; pola `pg_advisory_xact_lock(1101, ..)` modul konten; KEPUTUSAN-305).
pub const EMAIL_LOCK_NAMESPACE: i32 = 101;

/// Kunci kedua: 4 byte pertama SHA-256 dari `<realm>:<email ternormalisasi>`. Tabrakan hanya membuat dua
/// pendaftaran berbeda berjalan berurutan, tidak pernah melewatkan penguncian.
pub fn email_lock_key(realm: IdpRealm, email: &str) -> i32 {
    let digest =
        crypto::sha256(format!("{}:{}", realm.as_str(), normalize_email(email)).as_bytes());
    let mut b = [0u8; 4];
    for (dst, src) in b.iter_mut().zip(digest.iter()) {
        *dst = *src;
    }
    i32::from_be_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn facts(attr: &[&str], creds: &[&str], enabled: bool) -> KcUserFacts {
        KcUserFacts {
            intent_attribute: attr.iter().map(|s| (*s).to_string()).collect(),
            credential_types: creds.iter().map(|s| (*s).to_string()).collect(),
            enabled,
            wa_verified: false,
            reset_pending: ResetPending::Absent,
        }
    }

    #[test]
    fn job_types_are_a_closed_list_with_reserved_prefix() {
        for k in IdpJobKind::ALL {
            assert_eq!(IdpJobKind::from_job_type(k.job_type()), Some(k));
            assert_eq!(IdpJobKind::from_operation(k.operation()), Some(k));
            assert!(k.job_type().starts_with(IdpJobKind::JOB_TYPE_PREFIX));
            assert!(platform_jobs::JobType::new(k.job_type()).is_ok());
        }
        for bad in [
            "idp_reset_password",
            "idp_remove_credentials",
            "idp_update_email_address",
            "idp_role_mapping",
            "IDP_CREATE_USER",
            "",
        ] {
            assert_eq!(IdpJobKind::from_job_type(bad), None, "{bad}");
        }
    }

    // trace: ADR-030 butir 2 (muatan hanya ID niat)
    #[test]
    fn payload_must_hold_only_the_intent_id() {
        let id = new_id();
        let ok = JobPayload::new().with_id(PAYLOAD_INTENT_KEY, id).unwrap();
        assert_eq!(intent_id_from_payload(&ok), Ok(id));
        let extra = JobPayload::new()
            .with_id(PAYLOAD_INTENT_KEY, id)
            .unwrap()
            .with_code("actions", "update_password")
            .unwrap();
        assert_eq!(intent_id_from_payload(&extra), Err(Refusal::InvalidPayload));
        let other_key = JobPayload::new().with_id("account_id", id).unwrap();
        assert_eq!(
            intent_id_from_payload(&other_key),
            Err(Refusal::InvalidPayload)
        );
        let as_code = JobPayload::new()
            .with_code(PAYLOAD_INTENT_KEY, "bukan_uuid")
            .unwrap();
        assert_eq!(
            intent_id_from_payload(&as_code),
            Err(Refusal::InvalidPayload)
        );
        assert_eq!(
            intent_id_from_payload(&JobPayload::new()),
            Err(Refusal::InvalidPayload)
        );
    }

    #[test]
    fn combinations_follow_the_migration_checks() {
        use IdpJobKind as K;
        use IntentPurpose as P;
        assert!(valid_combination(
            K::CreateUser,
            P::HrInvitation,
            IdpRealm::Korporat
        ));
        assert!(valid_combination(
            K::SendActivation,
            P::HrSelfRegistration,
            IdpRealm::Korporat
        ));
        assert!(!valid_combination(
            K::CreateUser,
            P::HrInvitation,
            IdpRealm::Pasien
        ));
        // KEPUTUSAN-495: tujuan pasien hanya di realm pasien dan hanya untuk buat pengguna dan aktivasi.
        assert!(valid_combination(
            K::CreateUser,
            P::PatientSelfRegistration,
            IdpRealm::Pasien
        ));
        assert!(valid_combination(
            K::SendActivation,
            P::PatientSelfRegistration,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            K::CreateUser,
            P::PatientSelfRegistration,
            IdpRealm::Korporat
        ));
        assert!(!valid_combination(
            K::DeleteOrphan,
            P::PatientSelfRegistration,
            IdpRealm::Pasien
        ));
        // KEPUTUSAN-526: pembersihan kedaluwarsa hanya delete_orphan di realm pasien.
        assert!(valid_combination(
            K::DeleteOrphan,
            P::RegistrationExpiry,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            K::DeleteOrphan,
            P::RegistrationExpiry,
            IdpRealm::Korporat
        ));
        assert!(!valid_combination(
            K::DisableUser,
            P::RegistrationExpiry,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            K::CreateUser,
            P::RegistrationExpiry,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            K::DeleteOrphan,
            P::HrInvitation,
            IdpRealm::Korporat
        ));
        assert!(valid_combination(
            K::DisableUser,
            P::AccountDeactivation,
            IdpRealm::Admin
        ));
        assert!(!valid_combination(
            K::LogoutUser,
            P::AccountDeactivation,
            IdpRealm::Korporat
        ));
        assert!(valid_combination(
            K::Reconcile,
            P::Reconciliation,
            IdpRealm::Korporat
        ));
    }

    #[test]
    fn activation_plan_is_fixed_in_code_per_realm_and_purpose() {
        let p = activation_plan(IdpRealm::Korporat, IntentPurpose::HrInvitation).unwrap();
        assert_eq!(
            p.actions,
            &["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"]
        );
        assert_eq!(p.lifespan_seconds, 86_400);
        assert!(activation_plan(IdpRealm::Pasien, IntentPurpose::HrInvitation).is_none());
        let patient =
            activation_plan(IdpRealm::Pasien, IntentPurpose::PatientSelfRegistration).unwrap();
        // CR-048 B48-T3 (KEPUTUSAN-1342): pasien juga mendaftarkan nomor WhatsApp lewat tautan aktivasi.
        assert_eq!(
            patient.actions,
            &["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"]
        );
        assert!(!patient.actions.contains(&"CONFIGURE_TOTP"));
        assert_eq!(patient.lifespan_seconds, 86_400);
        assert!(
            activation_plan(IdpRealm::Korporat, IntentPurpose::PatientSelfRegistration).is_none()
        );
        assert!(activation_plan(IdpRealm::Korporat, IntentPurpose::AccountDeactivation).is_none());
        // US-208 AC1 (TD-102): undangan admin = password + TOTP + verifikasi email, 24 jam, realm admin saja.
        let admin = activation_plan(IdpRealm::Admin, IntentPurpose::AdminInvitation).unwrap();
        assert_eq!(
            admin.actions,
            &["VERIFY_EMAIL", "UPDATE_PASSWORD", "CONFIGURE_TOTP"]
        );
        assert_eq!(admin.lifespan_seconds, 86_400);
        for realm in [IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Nakes] {
            assert!(
                activation_plan(realm, IntentPurpose::AdminInvitation).is_none(),
                "{realm:?}"
            );
        }
        for p in IntentPurpose::ALL {
            if p != IntentPurpose::AdminInvitation {
                assert!(activation_plan(IdpRealm::Admin, p).is_none(), "{p:?}");
            }
        }
    }

    // trace: US-202 B1, ADR-011 butir 6 (tujuan pendaftaran tenaga kesehatan hanya realm nakes, hanya buat dan email)
    #[test]
    fn health_worker_registration_is_nakes_realm_create_or_activation_only() {
        use IdpJobKind as K;
        let p = IntentPurpose::HealthWorkerSelfRegistration;
        assert_eq!(p.as_str(), "health_worker_self_registration");
        assert_eq!(
            IntentPurpose::parse("health_worker_self_registration"),
            Some(p)
        );
        for k in IdpJobKind::ALL {
            let expected = matches!(k, K::CreateUser | K::SendActivation);
            assert_eq!(valid_combination(k, p, IdpRealm::Nakes), expected, "{k:?}");
            for realm in [IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Admin] {
                assert!(!valid_combination(k, p, realm), "{k:?} {realm:?}");
            }
        }
        // Tujuan realm lain tidak berlaku di realm nakes; kompensasi tetap berlaku (semua realm).
        for other in [
            IntentPurpose::PatientSelfRegistration,
            IntentPurpose::HrSelfRegistration,
            IntentPurpose::AdminInvitation,
        ] {
            assert!(
                !valid_combination(K::CreateUser, other, IdpRealm::Nakes),
                "{other:?}"
            );
        }
        assert!(valid_combination(
            K::DeleteOrphan,
            IntentPurpose::ProvisioningCompensation,
            IdpRealm::Nakes
        ));
        let plan = activation_plan(IdpRealm::Nakes, p).unwrap();
        assert_eq!(
            plan.actions,
            &["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"]
        );
        assert!(!plan.actions.contains(&"CONFIGURE_TOTP"));
        assert_eq!(plan.lifespan_seconds, 86_400);
        for realm in [IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Admin] {
            assert!(activation_plan(realm, p).is_none(), "{realm:?}");
        }
        for other in IntentPurpose::ALL {
            if other != p {
                assert!(
                    activation_plan(IdpRealm::Nakes, other).is_none(),
                    "{other:?}"
                );
            }
        }
    }

    // trace: US-208 AC1, TD-102, ADR-030 langkah 5 (tujuan undangan admin hanya realm admin, hanya buat dan email)
    #[test]
    fn admin_invitation_is_admin_realm_create_or_activation_only() {
        use IdpJobKind as K;
        for k in IdpJobKind::ALL {
            let expected = matches!(k, K::CreateUser | K::SendActivation);
            assert_eq!(
                valid_combination(k, IntentPurpose::AdminInvitation, IdpRealm::Admin),
                expected,
                "{k:?}"
            );
            for realm in [IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Nakes] {
                assert!(
                    !valid_combination(k, IntentPurpose::AdminInvitation, realm),
                    "{k:?} {realm:?}"
                );
            }
        }
        // Tujuan HR dan pasien tetap tidak dapat dipakai di realm admin; penonaktifan boleh (tanpa batas realm).
        for p in [
            IntentPurpose::HrInvitation,
            IntentPurpose::HrSelfRegistration,
            IntentPurpose::PatientSelfRegistration,
        ] {
            assert!(
                !valid_combination(K::CreateUser, p, IdpRealm::Admin),
                "{p:?}"
            );
        }
        assert!(valid_combination(
            K::DisableUser,
            IntentPurpose::AccountDeactivation,
            IdpRealm::Admin
        ));
        assert_eq!(
            IntentPurpose::parse("admin_invitation"),
            Some(IntentPurpose::AdminInvitation)
        );
    }

    // trace: US-207 AC4 (pengaktifan kembali: hanya enable_user, semua realm, tanpa niat asal)
    #[test]
    fn account_reactivation_is_enable_user_only_in_every_realm() {
        use IdpJobKind as K;
        let p = IntentPurpose::AccountReactivation;
        for k in IdpJobKind::ALL {
            for realm in [
                IdpRealm::Korporat,
                IdpRealm::Pasien,
                IdpRealm::Nakes,
                IdpRealm::Admin,
            ] {
                assert_eq!(valid_combination(k, p, realm), k == K::EnableUser, "{k:?}");
            }
        }
        for other in IntentPurpose::ALL {
            if other != p {
                assert!(
                    !valid_combination(K::EnableUser, other, IdpRealm::Pasien),
                    "{other:?}"
                );
            }
        }
        assert!(!K::EnableUser.needs_origin(p));
        assert_eq!(K::EnableUser.job_type(), "idp_enable_user");
        assert_eq!(K::from_operation("enable_user"), Some(K::EnableUser));
        assert_eq!(IntentPurpose::parse("account_reactivation"), Some(p));
        for realm in [IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Admin] {
            assert!(activation_plan(realm, p).is_none());
        }
    }

    // trace: KEPUTUSAN-752, TD-460 (salin nomor WhatsApp: hanya sync_wa_phone, hanya realm pasien, tanpa niat asal;
    // NEGATIF realm lain dan tujuan lain)
    #[test]
    fn wa_phone_sync_is_sync_wa_phone_only_in_the_patient_realm() {
        use IdpJobKind as K;
        let p = IntentPurpose::WaPhoneSync;
        for k in IdpJobKind::ALL {
            for realm in [
                IdpRealm::Korporat,
                IdpRealm::Pasien,
                IdpRealm::Nakes,
                IdpRealm::Admin,
            ] {
                assert_eq!(
                    valid_combination(k, p, realm),
                    k == K::SyncWaPhone && realm == IdpRealm::Pasien,
                    "{k:?} {realm:?}"
                );
            }
        }
        for other in IntentPurpose::ALL {
            if other != p {
                assert!(
                    !valid_combination(K::SyncWaPhone, other, IdpRealm::Pasien),
                    "{other:?}"
                );
            }
        }
        assert!(!K::SyncWaPhone.needs_origin(p));
        assert_eq!(K::SyncWaPhone.job_type(), "idp_sync_wa_phone");
        assert_eq!(K::from_operation("sync_wa_phone"), Some(K::SyncWaPhone));
        assert_eq!(IntentPurpose::parse("wa_phone_sync"), Some(p));
        assert!(activation_plan(IdpRealm::Pasien, p).is_none());
    }

    // trace: US-208 TD-653 (pembatalan undangan admin: hanya delete_orphan, hanya realm admin)
    #[test]
    fn admin_invitation_cancellation_is_admin_realm_delete_orphan_only() {
        use IdpJobKind as K;
        let p = IntentPurpose::AdminInvitationCancellation;
        for k in IdpJobKind::ALL {
            assert_eq!(
                valid_combination(k, p, IdpRealm::Admin),
                k == K::DeleteOrphan,
                "{k:?}"
            );
            for realm in [IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Nakes] {
                assert!(!valid_combination(k, p, realm), "{k:?} {realm:?}");
            }
        }
        assert!(K::DeleteOrphan.needs_origin(IntentPurpose::ProvisioningCompensation));
        assert_eq!(
            IntentPurpose::parse("admin_invitation_cancellation"),
            Some(p)
        );
        assert!(activation_plan(IdpRealm::Admin, p).is_none());
    }

    #[test]
    fn intent_transitions_allow_one_terminal_result() {
        use IntentStatus as S;
        let r = IntentRules;
        assert!(r.allows(None, S::Pending));
        assert!(r.allows(Some(S::Pending), S::Succeeded));
        assert!(r.allows(Some(S::Pending), S::Rejected));
        assert!(r.allows(Some(S::Pending), S::Failed));
        for from in [S::Succeeded, S::Rejected, S::Failed] {
            for to in [S::Pending, S::Succeeded, S::Rejected, S::Failed] {
                assert!(!r.allows(Some(from), to), "{from:?} -> {to:?}");
            }
        }
        assert!(!r.allows(None, S::Succeeded));
    }

    // trace: ADR-030 test negatif idp_send_activation
    #[test]
    fn activation_requires_matching_attribute_and_no_credentials() {
        let origin = new_id();
        let id = origin.hyphenated().to_string();
        assert_eq!(
            may_send_activation(&facts(&[&id], &[], true), origin),
            Ok(())
        );
        assert_eq!(
            may_send_activation(&facts(&[&id], &["password"], true), origin),
            Err(Refusal::Credentialed)
        );
        assert_eq!(
            may_send_activation(&facts(&[&id], &["otp"], true), origin),
            Err(Refusal::Credentialed)
        );
        let other = new_id().hyphenated().to_string();
        assert_eq!(
            may_send_activation(&facts(&[&other], &[], true), origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_send_activation(&facts(&[], &[], true), origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_send_activation(&facts(&[&id, &id], &[], true), origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_send_activation(&facts(&[&id.to_uppercase()], &[], true), origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_send_activation(&facts(&[&id], &[], false), origin),
            Err(Refusal::IdpUserDisabled)
        );
    }

    // trace: ADR-030 test negatif idp_delete_orphan, KEPUTUSAN-201 butir 2
    #[test]
    fn orphan_deletion_never_touches_foreign_or_credentialed_users() {
        let origin = new_id();
        let id = origin.hyphenated().to_string();
        assert_eq!(may_delete_orphan(&facts(&[&id], &[], true), origin), Ok(()));
        assert_eq!(
            may_delete_orphan(&facts(&[&id], &[], false), origin),
            Ok(())
        );
        assert_eq!(
            may_delete_orphan(&facts(&[&id], &["password"], true), origin),
            Err(Refusal::Credentialed)
        );
        assert_eq!(
            may_delete_orphan(&facts(&[], &[], true), origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_delete_orphan(
                &facts(&[&new_id().hyphenated().to_string()], &[], true),
                origin
            ),
            Err(Refusal::IntentAttributeMismatch)
        );
    }

    // trace: KEPUTUSAN-526 (pembersihan kedaluwarsa: hanya pengguna milik niat asal, berkredensial boleh)
    #[test]
    fn expired_registration_deletes_only_users_created_by_the_origin_intent() {
        let origin = new_id();
        let id = origin.hyphenated().to_string();
        assert_eq!(
            may_delete_expired(&facts(&[&id], &[], true), origin),
            Ok(())
        );
        assert_eq!(
            may_delete_expired(&facts(&[&id], &["password"], true), origin),
            Ok(())
        );
        // Login pertama sudah selesai (OTP dibuat): tidak dihapus.
        assert_eq!(
            may_delete_expired(&facts(&[&id], &["password", "otp"], true), origin),
            Err(Refusal::AlreadyLoggedIn)
        );
        // CR-048 B48-T3 (KEPUTUSAN-1345): nomor WhatsApp terverifikasi (aktivasi selesai: email, password, dan kode
        // WhatsApp terbukti) juga tidak pernah dihapus, walau login pertama belum terbaca; akunnya diaktivasi.
        let mut wa = facts(&[&id], &["password"], true);
        wa.wa_verified = true;
        assert_eq!(
            may_delete_expired(&wa, origin),
            Err(Refusal::AlreadyLoggedIn)
        );
        // NEGATIF: nomor terverifikasi tidak melonggarkan pengikatan niat.
        let mut lain = facts(&[&new_id().hyphenated().to_string()], &["password"], true);
        lain.wa_verified = true;
        assert_eq!(
            may_delete_expired(&lain, origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_delete_expired(&facts(&[], &[], true), origin),
            Err(Refusal::IntentAttributeMismatch)
        );
        assert_eq!(
            may_delete_expired(
                &facts(&[&new_id().hyphenated().to_string()], &[], true),
                origin
            ),
            Err(Refusal::IntentAttributeMismatch)
        );
    }

    // trace: US-208 TD-653 (batal undangan admin: hanya pengguna milik niat asal; berkredensial tetap dihapus)
    #[test]
    fn cancelled_admin_invitation_deletes_only_users_created_by_the_origin_intent() {
        let origin = new_id();
        let id = origin.hyphenated().to_string();
        for creds in [&[][..], &["password"][..], &["password", "otp"][..]] {
            assert_eq!(
                may_delete_cancelled_invitation(&facts(&[&id], creds, true), origin),
                Ok(()),
                "{creds:?}"
            );
        }
        assert_eq!(
            may_delete_cancelled_invitation(&facts(&[&id], &[], false), origin),
            Ok(())
        );
        // NEGATIF: tanpa atribut, atribut niat lain, atau atribut ganda tidak pernah dihapus.
        let other = new_id().hyphenated().to_string();
        for attrs in [
            &[][..],
            &[other.as_str()][..],
            &[id.as_str(), other.as_str()][..],
        ] {
            assert_eq!(
                may_delete_cancelled_invitation(&facts(attrs, &[], true), origin),
                Err(Refusal::IntentAttributeMismatch),
                "{attrs:?}"
            );
        }
    }

    // trace: review keamanan B3-B4 M-1, KEPUTUSAN-1045 (NEGATIF): pengikatan hanya ke niat `create_user` tunggal akun;
    // dua niat create_user sukses (DB menolaknya sejak migrasi 20261205810000) = tidak terikat, walau atribut cocok
    // dengan salah satunya. Merah dulu: cadangan/review/a32t14-3-m1-merah.log
    #[test]
    fn binding_requires_the_single_create_intent() {
        let first = new_id();
        let second = new_id();
        let attr = first.hyphenated().to_string();
        let user = facts(&[&attr], &[], true);
        assert!(user.bound_to(&[first]));
        assert!(!user.bound_to(&[]));
        assert!(!user.bound_to(&[second]));
        assert!(!user.bound_to(&[first, second]), "dua niat pembuat");
        assert!(!user.bound_to(&[second, first]), "dua niat pembuat");
        let other = facts(&[&second.hyphenated().to_string()], &[], true);
        assert!(
            !other.bound_to(&[first, second]),
            "niat kedua tidak mengikat"
        );
    }

    #[test]
    fn email_lock_key_is_per_realm_and_normalized() {
        let a = email_lock_key(IdpRealm::Korporat, "  HR@Contoh.Invalid ");
        assert_eq!(a, email_lock_key(IdpRealm::Korporat, "hr@contoh.invalid"));
        assert_ne!(a, email_lock_key(IdpRealm::Pasien, "hr@contoh.invalid"));
        assert_ne!(a, email_lock_key(IdpRealm::Korporat, "hr2@contoh.invalid"));
    }

    // trace: rancangan A32-T14 §3.1, §3.2, §9 B5a; KEPUTUSAN-1024 dan TD-265 butir 1 (NEGATIF): status terminal di
    // versi mana pun = pemutaran ulang, termasuk riwayat [pending, succeeded, pending] yang tidak dapat dibentuk DB
    // (diuji di memori) dan status yang tidak dikenal (gagal-tertutup).
    #[test]
    fn reset_history_counts_a_terminal_status_at_any_version() {
        let h = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(!history_has_terminal(&h(&["pending"])));
        assert!(history_has_terminal(&h(&[
            "pending",
            "succeeded",
            "pending"
        ])));
        assert!(history_has_terminal(&h(&["pending", "rejected"])));
        assert!(history_has_terminal(&h(&["pending", "failed", "pending"])));
        assert!(history_has_terminal(&h(&["pending", "selesai"])));
        assert!(history_has_terminal(&h(&["PENDING"])));
    }

    // trace: KEPUTUSAN-1024 (NEGATIF): umur eksekusi lebih dari 48 jam (jam server) = basi; tepat 48 jam masih sah.
    #[test]
    fn execution_older_than_48_hours_is_stale() {
        let at = time::macros::datetime!(2026-12-01 00:00 UTC);
        assert!(!execution_stale(at, at + time::Duration::hours(48)));
        assert!(execution_stale(
            at,
            at + time::Duration::hours(48) + time::Duration::SECOND
        ));
        assert!(execution_stale(at, at + time::Duration::hours(49)));
        assert!(!execution_stale(at, at));
    }

    // trace: rancangan A32-T14 §3.1, §3.2; KEPUTUSAN-986, -988 (NEGATIF dan positif): reset hanya untuk pengguna yang
    // terikat ke niat `create_user` tunggal dan aktif; `rs_wa_reset_pending` kosong atau niat ini = lanjut, niat lain =
    // diperiksa di DB, nilai tidak sah = konflik.
    #[test]
    fn reset_gate_requires_binding_an_enabled_user_and_the_pending_rule() {
        let create = new_id();
        let intent = new_id();
        let other = new_id();
        let mut u = facts(&[&create.hyphenated().to_string()], &["password"], true);
        assert_eq!(reset_gate(&u, &[create], intent), Ok(ResetGate::Proceed));
        assert_eq!(
            reset_gate(&u, &[new_id()], intent),
            Err(Refusal::IdpBindingMismatch)
        );
        assert_eq!(
            reset_gate(&u, &[], intent),
            Err(Refusal::IdpBindingMismatch)
        );
        u.reset_pending = ResetPending::Intent(intent);
        assert_eq!(reset_gate(&u, &[create], intent), Ok(ResetGate::Proceed));
        u.reset_pending = ResetPending::Intent(other);
        assert_eq!(
            reset_gate(&u, &[create], intent),
            Ok(ResetGate::NeedsPriorCheck(other))
        );
        u.reset_pending = ResetPending::Invalid;
        assert_eq!(
            reset_gate(&u, &[create], intent),
            Err(Refusal::ResetPendingConflict)
        );
        u.reset_pending = ResetPending::Absent;
        u.enabled = false;
        assert_eq!(
            reset_gate(&u, &[create], intent),
            Err(Refusal::IdpUserDisabled)
        );
    }

    // trace: US-207 AC5 (CHECK migrasi 20261215300000): reset faktor pasien hanya bertujuan `patient_factor_reset` di
    // realm `pasien`, hanya untuk `reset_wa_factor` dan `send_wa_reenroll` (yang terakhir wajib niat asal); NEG: realm
    // lain dan operasi lain ditolak, tujuan HR tidak berlaku di realm `pasien`.
    #[test]
    fn patient_factor_reset_is_pasien_reset_and_reenroll_only() {
        use IdpJobKind as K;
        use IntentPurpose as P;
        for k in [K::ResetWaFactor, K::SendWaReenroll] {
            assert!(
                valid_combination(k, P::PatientFactorReset, IdpRealm::Pasien),
                "{k:?}"
            );
            for realm in [IdpRealm::Korporat, IdpRealm::Admin] {
                assert!(
                    !valid_combination(k, P::PatientFactorReset, realm),
                    "{k:?} {realm:?}"
                );
            }
            assert!(
                !valid_combination(k, P::HrAccessRecovery, IdpRealm::Pasien),
                "{k:?}"
            );
        }
        for k in IdpJobKind::ALL {
            if !matches!(k, K::ResetWaFactor | K::SendWaReenroll) {
                assert!(
                    !valid_combination(k, P::PatientFactorReset, IdpRealm::Pasien),
                    "{k:?}"
                );
            }
        }
        assert!(!K::ResetWaFactor.needs_origin(P::PatientFactorReset));
        assert!(K::SendWaReenroll.needs_origin(P::PatientFactorReset));
        assert_eq!(
            activation_plan(IdpRealm::Pasien, P::PatientFactorReset),
            None
        );
        assert_eq!(
            P::parse("patient_factor_reset"),
            Some(P::PatientFactorReset)
        );
    }

    // trace: US-207 AC5: tautan konfirmasi berlaku 60 menit sejak pengajuan (jam server); tepat 60 menit = kedaluwarsa.
    #[test]
    fn factor_reset_link_is_valid_for_sixty_minutes() {
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        assert!(factor_reset_link_fresh(t0, t0));
        assert!(factor_reset_link_fresh(
            t0,
            t0 + time::Duration::minutes(59)
        ));
        assert!(!factor_reset_link_fresh(
            t0,
            t0 + time::Duration::minutes(60)
        ));
        assert!(!factor_reset_link_fresh(t0, t0 + time::Duration::hours(2)));
        // Jam mundur (pengajuan "di masa depan") = tidak berlaku (gagal-tertutup).
        assert!(!factor_reset_link_fresh(
            t0 + time::Duration::minutes(1),
            t0
        ));
    }

    // trace: rancangan A32-T14 §3.1 (CHECK migrasi 20261205100000): reset hanya bertujuan `hr_access_recovery` di realm
    // `korporat`; semua alasan baru tanda penyalahgunaan.
    #[test]
    fn reset_kind_is_korporat_recovery_only() {
        use IdpJobKind as K;
        use IntentPurpose as P;
        assert!(valid_combination(
            K::ResetWaFactor,
            P::HrAccessRecovery,
            IdpRealm::Korporat
        ));
        assert!(!valid_combination(
            K::ResetWaFactor,
            P::HrAccessRecovery,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            K::ResetWaFactor,
            P::HrAccessRecovery,
            IdpRealm::Admin
        ));
        for p in IntentPurpose::ALL {
            if p != P::HrAccessRecovery {
                assert!(
                    !valid_combination(K::ResetWaFactor, p, IdpRealm::Korporat),
                    "{p:?}"
                );
            }
        }
        for k in IdpJobKind::ALL {
            if !matches!(k, K::ResetWaFactor | K::SendWaReenroll) {
                assert!(
                    !valid_combination(k, P::HrAccessRecovery, IdpRealm::Korporat),
                    "{k:?}"
                );
            }
        }
        assert!(!K::ResetWaFactor.needs_origin(IntentPurpose::HrAccessRecovery));
        assert!(K::SendWaReenroll.needs_origin(IntentPurpose::HrAccessRecovery));
        assert!(valid_combination(
            K::SendWaReenroll,
            P::HrAccessRecovery,
            IdpRealm::Korporat
        ));
        assert!(!valid_combination(
            K::SendWaReenroll,
            P::HrAccessRecovery,
            IdpRealm::Pasien
        ));
        assert_eq!(
            activation_plan(IdpRealm::Korporat, P::HrAccessRecovery),
            None
        );
        for r in [
            Refusal::RecoveryNotExecuted,
            Refusal::RecoveryLinkMismatch,
            Refusal::IdpBindingMismatch,
            Refusal::ResetPendingConflict,
            Refusal::IntentReplayed,
            Refusal::StaleExecution,
            Refusal::ResetLostUpdate,
            Refusal::ReenrollPendingMismatch,
            Refusal::WaPhonePresent,
        ] {
            assert!(r.is_security_relevant(), "{r:?}");
        }
    }

    // trace: rancangan A32-T14 §3.3, §9 B6; KEPUTUSAN-990, TD-264 butir 2 (NEGATIF dan positif): rencana reenroll tetap
    // `[rs-wa-enroll]` 86400 detik; niat asal lulus hanya bila riwayatnya tepat satu terminal `succeeded` yang terakhir;
    // pengguna wajib terikat, aktif, `rs_wa_reset_pending` = niat asal, dan tanpa nomor terverifikasi.
    // Merah dulu: cadangan/review/a32t14-p4-b6-merah.log
    #[test]
    fn reenroll_requires_a_settled_origin_and_the_pending_marker() {
        let plan = reenroll_plan();
        assert_eq!(plan.actions, &["rs-wa-enroll"]);
        assert_eq!(plan.lifespan_seconds, 86_400);
        assert!(!plan.actions.contains(&"UPDATE_PASSWORD"));
        let h = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(reenroll_origin_settled(&h(&["pending", "succeeded"])));
        for bad in [
            h(&["pending"]),
            h(&["pending", "failed"]),
            h(&["pending", "rejected"]),
            h(&["pending", "succeeded", "pending"]),
            h(&["pending", "succeeded", "succeeded"]),
            h(&["pending", "selesai"]),
            h(&[]),
        ] {
            assert!(!reenroll_origin_settled(&bad), "{bad:?}");
        }
        let create = new_id();
        let origin = new_id();
        let mut u = facts(&[&create.hyphenated().to_string()], &["password"], true);
        u.reset_pending = ResetPending::Intent(origin);
        assert_eq!(may_send_reenroll(&u, &[create], origin), Ok(()));
        assert_eq!(
            may_send_reenroll(&u, &[new_id()], origin),
            Err(Refusal::IdpBindingMismatch)
        );
        assert_eq!(
            may_send_reenroll(&u, &[create], new_id()),
            Err(Refusal::ReenrollPendingMismatch)
        );
        u.wa_verified = true;
        assert_eq!(
            may_send_reenroll(&u, &[create], origin),
            Err(Refusal::WaPhonePresent)
        );
        u.wa_verified = false;
        for p in [ResetPending::Absent, ResetPending::Invalid] {
            u.reset_pending = p;
            assert_eq!(
                may_send_reenroll(&u, &[create], origin),
                Err(Refusal::ReenrollPendingMismatch)
            );
        }
        u.reset_pending = ResetPending::Intent(origin);
        u.enabled = false;
        assert_eq!(
            may_send_reenroll(&u, &[create], origin),
            Err(Refusal::IdpUserDisabled)
        );
    }

    // trace: ADR-030 amandemen 2026-12-07 (F1-T57, US-105 AC4d): jendela bukti LOGIN, umur konfirmasi, dan kombinasi
    // niat `update_email` (realm `pasien` saja, tanpa niat asal).
    #[test]
    fn update_email_window_staleness_and_combination() {
        use time::macros::datetime;
        let t = datetime!(2027-01-10 03:00:00 UTC);
        let ms = t.unix_timestamp() * 1000;
        assert_eq!(login_proof_window(t), Some((ms - 360_000, ms + 60_000)));
        assert!(!email_change_stale(t, t, t));
        assert!(!email_change_stale(
            t,
            t + time::Duration::hours(24) - time::Duration::seconds(1),
            t + time::Duration::hours(25)
        ));
        assert!(email_change_stale(
            t,
            t + time::Duration::hours(24),
            t + time::Duration::hours(24)
        ));
        assert!(email_change_stale(t, t - time::Duration::seconds(1), t));
        assert!(email_change_stale(
            t,
            t + time::Duration::hours(1),
            t + time::Duration::hours(49) + time::Duration::seconds(1)
        ));
        assert!(valid_combination(
            IdpJobKind::UpdateEmail,
            IntentPurpose::EmailChange,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            IdpJobKind::UpdateEmail,
            IntentPurpose::EmailChange,
            IdpRealm::Korporat
        ));
        for p in IntentPurpose::ALL {
            if p != IntentPurpose::EmailChange {
                assert!(
                    !valid_combination(IdpJobKind::UpdateEmail, p, IdpRealm::Pasien),
                    "{p:?}"
                );
            }
        }
        for k in IdpJobKind::ALL {
            if !matches!(k, IdpJobKind::UpdateEmail | IdpJobKind::EndOtherSessions) {
                assert!(
                    !valid_combination(k, IntentPurpose::EmailChange, IdpRealm::Pasien),
                    "{k:?}"
                );
            }
        }
        assert!(valid_combination(
            IdpJobKind::EndOtherSessions,
            IntentPurpose::EmailChange,
            IdpRealm::Pasien
        ));
        assert!(!valid_combination(
            IdpJobKind::EndOtherSessions,
            IntentPurpose::EmailChange,
            IdpRealm::Korporat
        ));
        assert!(!IdpJobKind::UpdateEmail.needs_origin(IntentPurpose::EmailChange));
        assert!(IdpJobKind::EndOtherSessions.needs_origin(IntentPurpose::EmailChange));
        assert!(!IdpJobKind::EndOtherSessions.needs_origin(IntentPurpose::UserRequest));
        for r in [
            Refusal::EmailChangeNotConfirmed,
            Refusal::LoginProofMissing,
            Refusal::EmailChangeLostUpdate,
            Refusal::EmailChangeAccountConflict,
        ] {
            assert!(r.is_security_relevant(), "{r:?}");
        }
        for r in [Refusal::EmailChangeSuperseded, Refusal::EmailChangeStale] {
            assert!(!r.is_security_relevant(), "{r:?}");
        }
    }

    // trace: US-105 AC4g (keputusan pemilik 2026-12-07): masa tenang 72 jam sejak perubahan email diterapkan, batas
    // atas eksklusif; tanpa perubahan = tidak ada masa tenang. Retensi = 24 jam tautan + 48 jam konfirmasi + 24 jam.
    #[test]
    fn wa_recovery_cool_off_and_email_change_retention() {
        let t = time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000);
        assert!(!wa_recovery_cooling_off(None, t));
        assert!(wa_recovery_cooling_off(Some(t), t));
        assert!(wa_recovery_cooling_off(
            Some(t),
            t + time::Duration::hours(72) - time::Duration::seconds(1)
        ));
        assert!(!wa_recovery_cooling_off(
            Some(t),
            t + time::Duration::hours(72)
        ));
        assert_eq!(
            EMAIL_CHANGE_RETENTION,
            EMAIL_CHANGE_LINK_VALIDITY
                + EMAIL_CHANGE_CONFIRMATION_MAX_AGE
                + time::Duration::hours(24)
        );
    }

    #[test]
    fn refusal_codes_are_job_error_codes() {
        for r in [
            Refusal::UnknownJobType,
            Refusal::InvalidPayload,
            Refusal::IntentNotFound,
            Refusal::KindMismatch,
            Refusal::InvalidIntent,
            Refusal::AccountState,
            Refusal::OriginState,
            Refusal::IdpUserMissing,
            Refusal::IntentAttributeMismatch,
            Refusal::Credentialed,
            Refusal::AlreadyLoggedIn,
            Refusal::IdpUserDisabled,
            Refusal::EmailTaken,
            Refusal::RetriesExhausted,
            Refusal::RecoveryNotExecuted,
            Refusal::RecoveryLinkMismatch,
            Refusal::IdpBindingMismatch,
            Refusal::ResetPendingConflict,
            Refusal::IntentReplayed,
            Refusal::StaleExecution,
            Refusal::ResetLostUpdate,
            Refusal::ReenrollPendingMismatch,
            Refusal::WaPhonePresent,
            Refusal::WaPhoneMissing,
            Refusal::EmailChangeNotConfirmed,
            Refusal::EmailChangeSuperseded,
            Refusal::EmailChangeStale,
            Refusal::LoginProofMissing,
            Refusal::EmailChangeLostUpdate,
            Refusal::EmailChangeAccountConflict,
        ] {
            assert!(platform_jobs::ErrorCode::new(r.code()).is_ok(), "{r:?}");
        }
    }

    // trace: US-110 AC1-AC3 (ADR-030 amandemen 2026-12-13): sesi aktif hanya realm pasien dan (bagian Back Office)
    // admin, tujuan user_request; akhiri semua sesi lain atas permintaan pemilik tanpa niat asal. NEGATIF: realm
    // korporat dan nakes ditolak.
    #[test]
    fn user_request_session_kinds_are_patient_and_admin_realm_only() {
        use IdpJobKind as K;
        for k in [K::ListSessions, K::EndSession, K::EndOtherSessions] {
            for realm in [IdpRealm::Pasien, IdpRealm::Admin] {
                assert!(
                    valid_combination(k, IntentPurpose::UserRequest, realm),
                    "{k:?} {realm:?}"
                );
            }
            for realm in [IdpRealm::Korporat, IdpRealm::Nakes] {
                assert!(
                    !valid_combination(k, IntentPurpose::UserRequest, realm),
                    "{k:?} {realm:?}"
                );
            }
            assert!(!k.needs_origin(IntentPurpose::UserRequest), "{k:?}");
        }
        for k in IdpJobKind::ALL {
            if !matches!(k, K::ListSessions | K::EndSession | K::EndOtherSessions) {
                for realm in [IdpRealm::Pasien, IdpRealm::Admin] {
                    assert!(
                        !valid_combination(k, IntentPurpose::UserRequest, realm),
                        "{k:?} {realm:?}"
                    );
                }
            }
        }
        for p in IntentPurpose::ALL {
            if p != IntentPurpose::UserRequest {
                assert!(
                    !valid_combination(K::ListSessions, p, IdpRealm::Pasien),
                    "{p:?}"
                );
                assert!(
                    !valid_combination(K::EndSession, p, IdpRealm::Pasien),
                    "{p:?}"
                );
            }
        }
        assert_eq!(K::from_job_type("idp_list_sessions"), Some(K::ListSessions));
        assert_eq!(K::from_job_type("idp_end_session"), Some(K::EndSession));
        assert_eq!(
            IntentPurpose::parse("user_request"),
            Some(IntentPurpose::UserRequest)
        );
        assert!(!Refusal::SessionNotListed.is_security_relevant());
        assert!(Refusal::SessionRequestMissing.is_security_relevant());
    }
}
