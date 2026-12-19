//! Kebijakan endpoint (ADR-012 butir 1: setiap endpoint menyatakan kebijakannya; default deny).

use crate::corporate::CorporateAccess;
use crate::principal::Principal;
use crate::role::{AccountType, AdminApp, AdminSubRole};
use authn::Realm;
use std::collections::BTreeSet;

/// Alasan sah sebuah endpoint tanpa login (ADR-012 butir 3). Wajib disebut supaya endpoint publik
/// selalu keputusan yang terlihat di review, bukan kelalaian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicReason {
    /// Endpoint operasional tanpa data (kesehatan proses; F1-T11).
    Operational,
    /// Konten yang memang publik (UP-21).
    PublicContent,
    /// Halaman verifikasi resep dengan kode acak (US-309 AC6–AC8).
    PrescriptionVerification,
    /// Pendaftaran perusahaan mandiri oleh calon HR yang belum punya akun, dan teks persetujuannya (US-1901,
    /// ADR-012 butir 3 butir tambahan; KEPUTUSAN-323). Jawaban seragam (anti-enumerasi), batas laju, dan
    /// penolakan teks persetujuan draf di production.
    CorporateRegistration,
    /// Pendaftaran pasien dan kirim ulang tautan verifikasi email oleh calon pasien yang belum punya akun aktif
    /// (US-101, ADR-011 butir 6, KEPUTUSAN-495), serta pendaftaran tenaga kesehatan oleh calon tenaga kesehatan yang
    /// belum punya akun realm `nakes` (US-202, ADR-011 butir 6 "pola yang sama"): jawaban seragam (anti-enumerasi),
    /// batas laju per IP, kuota email per alamat.
    AccountRegistration,
    /// Pemulihan akses HR korporat yang kehilangan faktor kedua (A32-T13, ADR-032 butir 7.3): pengajuan dan
    /// pembatalan dengan token. Jawaban seragam, penyamaan waktu respons, batas laju (KEPUTUSAN-915).
    CorporateAccessRecovery,
    /// Pembukaan tautan konfirmasi atur ulang faktor kedua pasien (US-207 AC5, KEPUTUSAN-204 butir 2): pasien yang
    /// kehilangan nomor WhatsApp dan kode pemulihannya tidak dapat masuk, sehingga tautan sekali pakai (60 menit, ke
    /// email akun) adalah satu-satunya bukti. Jawaban seragam untuk semua token tidak sah, batas laju per IP, tanpa
    /// data akun di jawaban.
    PatientFactorReset,
    /// Notifikasi payment gateway dari server penyedia yang tidak dapat membawa token Keycloak (ADR-033,
    /// amandemen ADR-012 butir 3, KEPUTUSAN-677; CR-057 Paket 2, TD-126). Keaslian ditentukan tanda tangan HMAC
    /// penyedia; satu rute di namespace `/webhook/<penyedia>`, badan terbatas, batas laju terpisah, jawaban
    /// seragam, tanpa data di jawaban. Hanya untuk notifikasi payment gateway; rute lain butuh amandemen baru.
    PaymentGatewayNotification,
}

/// Cakupan aplikasi Back Office sebuah endpoint admin Ruang Sehat (CR-063, amandemen ADR-012 butir 1,
/// KEPUTUSAN-1850). Berlaku bila kebijakan memuat [`AccountType::RsAdmin`]; jenis akun lain tidak terpengaruh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminAppScope {
    /// Belum dinyatakan: kebijakan admin tidak dapat dipenuhi dan router gagal start
    /// ([`crate::PolicySetupError::MissingAdminApp`]); saat runtime ditolak `403` (default deny).
    Undeclared,
    /// Admin wajib memegang salah satu aplikasi ini (umumnya tepat satu; lebih dari satu hanya untuk data
    /// rujukan yang dibaca layar beberapa aplikasi). Himpunan kosong tidak dapat dipenuhi.
    AnyOf(BTreeSet<AdminApp>),
    /// Tanpa syarat aplikasi: hanya untuk profil sesi dan ringkasan Beranda yang menyaring isinya sendiri menurut
    /// aplikasi pemanggil. Sub-peran tetap diperiksa.
    Session,
}

impl AdminAppScope {
    /// Tepat satu aplikasi.
    pub fn app(app: AdminApp) -> Self {
        Self::AnyOf(BTreeSet::from([app]))
    }

    /// Salah satu dari `apps`.
    pub fn any_of(apps: &[AdminApp]) -> Self {
        Self::AnyOf(apps.iter().copied().collect())
    }

    pub(crate) fn is_declared(&self) -> bool {
        match self {
            Self::Undeclared => false,
            Self::AnyOf(apps) => !apps.is_empty(),
            Self::Session => true,
        }
    }

    fn allows(&self, principal: &Principal) -> bool {
        match self {
            Self::Undeclared => false,
            Self::AnyOf(apps) => apps.iter().any(|a| principal.has_admin_app(*a)),
            Self::Session => true,
        }
    }
}

/// Syarat akses endpoint terautentikasi. Dibangun lewat [`Policy`]; tanpa konstruktor publik supaya
/// syarat selalu memuat minimal satu jenis akun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    account_types: BTreeSet<AccountType>,
    any_sub_role: BTreeSet<AdminSubRole>,
    admin_app: AdminAppScope,
    corporate_access: CorporateAccess,
    corporate_super_admin: bool,
}

impl Requirement {
    /// Jenis akun yang diizinkan.
    pub fn account_types(&self) -> &BTreeSet<AccountType> {
        &self.account_types
    }

    /// Sub-peran admin yang diizinkan (cukup salah satu). Kosong = jenis akun saja yang diperiksa.
    pub fn any_sub_role(&self) -> &BTreeSet<AdminSubRole> {
        &self.any_sub_role
    }

    /// Cakupan aplikasi Back Office untuk admin Ruang Sehat (CR-063).
    pub fn admin_app(&self) -> &AdminAppScope {
        &self.admin_app
    }

    /// Kebijakan ini dapat dilewati admin Ruang Sehat.
    pub fn includes_rs_admin(&self) -> bool {
        self.account_types.contains(&AccountType::RsAdmin)
    }

    /// Syarat status perusahaan untuk HR (berlaku bila kebijakan memuat [`AccountType::CorporateAdmin`]).
    pub fn corporate_access(&self) -> CorporateAccess {
        self.corporate_access
    }

    /// HR wajib berperan Super Admin di perusahaannya ([`crate::CorporateMemberRole::SuperAdmin`]; adendum ADR-028
    /// 2026-12-08). Hanya bermakna untuk kebijakan HR.
    pub fn corporate_super_admin(&self) -> bool {
        self.corporate_super_admin
    }

    /// Kebijakan untuk HR perusahaan (cakupan perusahaan wajib, [`crate::CorporateScope`]).
    pub fn is_corporate(&self) -> bool {
        self.account_types.contains(&AccountType::CorporateAdmin)
    }

    /// Realm yang dapat menerbitkan token untuk endpoint ini (dari jenis akun).
    pub fn realms(&self) -> BTreeSet<Realm> {
        self.account_types.iter().map(|t| t.realm()).collect()
    }

    /// Token realm lain tidak diterima endpoint ini (coding-standards §7.3 butir 2: `401`).
    pub(crate) fn accepts_realm(&self, realm: Realm) -> bool {
        self.account_types.iter().any(|t| t.realm() == realm)
    }

    /// Keputusan peran atas pemanggil yang sudah diautentikasi dan aktif.
    pub(crate) fn allows(&self, principal: &Principal) -> bool {
        if !self.account_types.contains(&principal.account_type()) {
            return false;
        }
        if principal.account_type() == AccountType::RsAdmin {
            // Admin Ruang Sehat wajib memegang salah satu sub-peran yang disebut kebijakan **dan** akses aplikasi
            // Back Office endpoint ini (CR-063).
            return self.any_sub_role.iter().any(|r| principal.has_sub_role(*r))
                && self.admin_app.allows(principal);
        }
        true
    }

    /// Dapat dipenuhi: minimal satu jenis akun; admin Ruang Sehat dengan minimal satu sub-peran dan cakupan
    /// aplikasi yang dinyatakan (CR-063); HR perusahaan tidak digabung dengan jenis akun lain (namespace dan audience
    /// sendiri, ADR-027 butir 2).
    pub(crate) fn is_satisfiable(&self) -> bool {
        !self.account_types.is_empty()
            && (!self.includes_rs_admin()
                || (!self.any_sub_role.is_empty() && self.admin_app.is_declared()))
            && (!self.is_corporate() || self.account_types.len() == 1)
            && (!self.corporate_super_admin || self.is_corporate())
    }
}

/// Kebijakan satu endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Policy {
    /// Tanpa login, dengan alasan yang sah (ADR-012 butir 3).
    Public(PublicReason),
    /// Login wajib, dengan syarat jenis akun dan sub-peran.
    Require(Requirement),
    /// Klien integrasi rekanan (realm `integrasi`, OAuth 2.0 client credentials, ADR-014 butir 3): hanya di
    /// namespace `/partner/v1/` ([`crate::PARTNER_API_PATH_PREFIX`]). Rekanan dari klien terautentikasi
    /// ([`crate::PartnerClient`], [`crate::PartnerScope`]), tidak pernah dari isi permintaan.
    PartnerClient,
}

impl Policy {
    /// Pasien (realm `pasien`). Kepemilikan objek diperiksa di service (F1-T38).
    pub fn patient() -> Self {
        Self::accounts(&[AccountType::Patient])
    }

    /// Tenaga kesehatan (realm `nakes`). Penugasan diperiksa di service.
    pub fn health_worker() -> Self {
        Self::accounts(&[AccountType::HealthWorker])
    }

    /// Admin rekanan (realm `admin`). Cakupan tenant dari sesi (KEPUTUSAN-128).
    pub fn partner_admin() -> Self {
        Self::accounts(&[AccountType::PartnerAdmin])
    }

    /// HR perusahaan (realm `korporat`) dengan perusahaan **Aktif**. Cakupan perusahaan dari keanggotaan
    /// aktif di sesi ([`crate::CorporateScope`], ADR-028 butir 1); hanya di namespace `/v1/corporate/`.
    pub fn corporate_hr() -> Self {
        Self::Require(Requirement {
            account_types: BTreeSet::from([AccountType::CorporateAdmin]),
            any_sub_role: BTreeSet::new(),
            admin_app: AdminAppScope::Undeclared,
            corporate_access: CorporateAccess::ActiveClient,
            corporate_super_admin: false,
        })
    }

    /// HR perusahaan yang perusahaannya Aktif, Menunggu verifikasi, atau Ditolak: hanya untuk status
    /// verifikasi, alasan penolakan, dan profil perusahaan sendiri (US-1901 AC6). Perusahaan nonaktif tetap
    /// ditolak.
    pub fn corporate_hr_any_verification_state() -> Self {
        Self::Require(Requirement {
            account_types: BTreeSet::from([AccountType::CorporateAdmin]),
            any_sub_role: BTreeSet::new(),
            admin_app: AdminAppScope::Undeclared,
            corporate_access: CorporateAccess::AnyVerificationState,
            corporate_super_admin: false,
        })
    }

    /// Super Admin HR (realm `korporat`) dengan perusahaan **Aktif** (adendum ADR-028 2026-12-08, KEPUTUSAN-1587):
    /// undang dan nonaktifkan HR, ubah peran, ubah alamat/telepon kantor. HR biasa ditolak `403` setelah status
    /// perusahaan diperiksa. Use case tetap memeriksa ulang peran di transaksi berkunci.
    pub fn corporate_super_admin() -> Self {
        Self::Require(Requirement {
            account_types: BTreeSet::from([AccountType::CorporateAdmin]),
            any_sub_role: BTreeSet::new(),
            admin_app: AdminAppScope::Undeclared,
            corporate_access: CorporateAccess::ActiveClient,
            corporate_super_admin: true,
        })
    }

    /// Admin Ruang Sehat yang memegang **salah satu** sub-peran `roles` (UP-18, hak minimum per fungsi).
    /// Daftar kosong menghasilkan kebijakan yang tidak dapat dipenuhi dan ditolak saat start. Cakupan aplikasi
    /// (CR-063) wajib dinyatakan lewat [`Policy::in_admin_app`], [`Policy::with_admin_app_scope`], atau
    /// [`crate::PolicyRouter::scope_admin_apps`]; tanpa itu router gagal start.
    pub fn rs_admin(roles: &[AdminSubRole]) -> Self {
        Self::Require(Requirement {
            account_types: BTreeSet::from([AccountType::RsAdmin]),
            any_sub_role: roles.iter().copied().collect(),
            admin_app: AdminAppScope::Undeclared,
            corporate_access: CorporateAccess::ActiveClient,
            corporate_super_admin: false,
        })
    }

    /// Gabungan jenis akun bebas (tanpa admin Ruang Sehat; pakai [`Policy::rs_admin`] untuk admin). HR
    /// perusahaan lewat fungsi ini memperoleh syarat bawaan [`CorporateAccess::ActiveClient`], dan bila
    /// digabung dengan jenis akun lain kebijakannya tidak dapat dipenuhi (ditolak saat start).
    pub fn accounts(types: &[AccountType]) -> Self {
        Self::Require(Requirement {
            account_types: types.iter().copied().collect(),
            any_sub_role: BTreeSet::new(),
            admin_app: AdminAppScope::Undeclared,
            corporate_access: CorporateAccess::ActiveClient,
            corporate_super_admin: false,
        })
    }

    /// Menetapkan cakupan aplikasi Back Office untuk admin Ruang Sehat (CR-063). Kebijakan tanpa admin Ruang Sehat
    /// tidak berubah.
    #[must_use]
    pub fn with_admin_app_scope(self, scope: AdminAppScope) -> Self {
        match self {
            Self::Require(mut r) if r.includes_rs_admin() => {
                r.admin_app = scope;
                Self::Require(r)
            }
            other => other,
        }
    }

    /// Singkatan [`Policy::with_admin_app_scope`] untuk tepat satu aplikasi.
    #[must_use]
    pub fn in_admin_app(self, app: AdminApp) -> Self {
        self.with_admin_app_scope(AdminAppScope::app(app))
    }

    /// Cakupan aplikasi admin Ruang Sehat kebijakan ini; `None` bila kebijakan tidak memuat admin Ruang Sehat.
    pub fn admin_app_scope(&self) -> Option<&AdminAppScope> {
        match self {
            Self::Require(r) if r.includes_rs_admin() => Some(&r.admin_app),
            _ => None,
        }
    }

    /// Klien integrasi rekanan realm `integrasi` (Partner Integration API v1, ADR-014 butir 3).
    pub fn partner_client() -> Self {
        Self::PartnerClient
    }

    /// Menambahkan admin Ruang Sehat dengan sub-peran `roles` ke kebijakan terautentikasi akun. Kebijakan publik
    /// dan klien integrasi tidak berubah (klien integrasi tidak digabung dengan akun manusia, ADR-014 butir 3).
    #[must_use]
    pub fn or_rs_admin(self, roles: &[AdminSubRole]) -> Self {
        match self {
            Self::Require(mut r) => {
                r.account_types.insert(AccountType::RsAdmin);
                r.any_sub_role.extend(roles.iter().copied());
                Self::Require(r)
            }
            other @ (Self::Public(_) | Self::PartnerClient) => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realms_follow_account_types() {
        let Policy::Require(r) = Policy::patient().or_rs_admin(&[AdminSubRole::CustomerService])
        else {
            panic!("bukan Require");
        };
        assert_eq!(r.realms(), BTreeSet::from([Realm::Pasien, Realm::Admin]));
        assert!(r.accepts_realm(Realm::Pasien));
        assert!(!r.accepts_realm(Realm::Nakes));
        assert!(!r.accepts_realm(Realm::Rme));
    }

    // trace: CR-063 (setiap endpoint admin menyatakan aplikasi Back Office; tanpa itu tidak dapat dipenuhi)
    #[test]
    fn rs_admin_requirements_need_a_declared_admin_app_scope() {
        let undeclared = Policy::rs_admin(&[AdminSubRole::Verifier]);
        assert_eq!(
            undeclared.admin_app_scope(),
            Some(&AdminAppScope::Undeclared)
        );
        let Policy::Require(r) = undeclared.clone() else {
            panic!("bukan Require");
        };
        assert!(!r.is_satisfiable());
        let Policy::Require(r) = undeclared.clone().in_admin_app(AdminApp::PatientApp) else {
            panic!("bukan Require");
        };
        assert!(r.is_satisfiable());
        assert_eq!(r.admin_app(), &AdminAppScope::app(AdminApp::PatientApp));
        let Policy::Require(r) = undeclared
            .clone()
            .with_admin_app_scope(AdminAppScope::Session)
        else {
            panic!("bukan Require");
        };
        assert!(r.is_satisfiable());
        // Himpunan kosong = tidak dapat dipenuhi.
        let Policy::Require(r) = undeclared.with_admin_app_scope(AdminAppScope::any_of(&[])) else {
            panic!("bukan Require");
        };
        assert!(!r.is_satisfiable());
        // Kebijakan tanpa admin Ruang Sehat tidak terpengaruh.
        assert_eq!(
            Policy::patient().in_admin_app(AdminApp::General),
            Policy::patient()
        );
        assert_eq!(Policy::patient().admin_app_scope(), None);
        let Policy::Require(r) = Policy::patient() else {
            panic!("bukan Require");
        };
        assert!(r.is_satisfiable());
    }

    #[test]
    fn unsatisfiable_requirements_are_detected() {
        let Policy::Require(r) = Policy::rs_admin(&[]) else {
            panic!("bukan Require");
        };
        assert!(!r.is_satisfiable());
        let Policy::Require(r) = Policy::accounts(&[]) else {
            panic!("bukan Require");
        };
        assert!(!r.is_satisfiable());
        let Policy::Require(r) = Policy::partner_admin() else {
            panic!("bukan Require");
        };
        assert!(r.is_satisfiable());
    }

    #[test]
    fn corporate_policies_are_korporat_only_and_never_mixed() {
        for (policy, access) in [
            (Policy::corporate_hr(), CorporateAccess::ActiveClient),
            (
                Policy::corporate_super_admin(),
                CorporateAccess::ActiveClient,
            ),
            (
                Policy::corporate_hr_any_verification_state(),
                CorporateAccess::AnyVerificationState,
            ),
            (
                Policy::accounts(&[AccountType::CorporateAdmin]),
                CorporateAccess::ActiveClient,
            ),
        ] {
            let Policy::Require(r) = policy else {
                panic!("bukan Require");
            };
            assert!(r.is_corporate());
            assert!(r.is_satisfiable());
            assert_eq!(r.corporate_access(), access);
            assert_eq!(r.realms(), BTreeSet::from([Realm::Korporat]));
            assert!(r.accepts_realm(Realm::Korporat));
            for other in [
                Realm::Pasien,
                Realm::Nakes,
                Realm::Admin,
                Realm::Rme,
                Realm::Integrasi,
            ] {
                assert!(!r.accepts_realm(other), "{other}");
            }
        }
        // HR digabung dengan jenis akun lain = tidak dapat dipenuhi (ditolak saat start).
        let mixed = [
            Policy::accounts(&[AccountType::CorporateAdmin, AccountType::Patient]),
            Policy::accounts(&[AccountType::PartnerAdmin, AccountType::CorporateAdmin]),
            Policy::corporate_hr().or_rs_admin(&[AdminSubRole::Verifier]),
        ];
        for policy in mixed {
            let Policy::Require(r) = policy else {
                panic!("bukan Require");
            };
            assert!(!r.is_satisfiable(), "{r:?}");
        }
        let Policy::Require(r) = Policy::patient() else {
            panic!("bukan Require");
        };
        assert!(!r.is_corporate());
        assert!(!r.corporate_super_admin());
        // Syarat Super Admin hanya untuk HR; Super Admin HR tidak digabung admin Ruang Sehat.
        let Policy::Require(r) = Policy::corporate_super_admin() else {
            panic!("bukan Require");
        };
        assert!(r.corporate_super_admin());
        let Policy::Require(r) = Policy::corporate_hr() else {
            panic!("bukan Require");
        };
        assert!(!r.corporate_super_admin());
        let Policy::Require(r) =
            Policy::corporate_super_admin().or_rs_admin(&[AdminSubRole::Verifier])
        else {
            panic!("bukan Require");
        };
        assert!(!r.is_satisfiable());
    }

    #[test]
    fn or_rs_admin_keeps_public_public() {
        assert_eq!(
            Policy::Public(PublicReason::Operational).or_rs_admin(&[AdminSubRole::SuperAdmin]),
            Policy::Public(PublicReason::Operational)
        );
        assert_eq!(
            Policy::partner_client().or_rs_admin(&[AdminSubRole::SuperAdmin]),
            Policy::PartnerClient
        );
    }
}
