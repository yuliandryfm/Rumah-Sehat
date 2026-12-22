//! Aturan murni akun dan sub-peran admin Ruang Sehat (F1-T65, US-208 AC1–AC7, klarifikasi T-19 / UP-76,
//! ADR-012 butir 7). Tanpa I/O: service membaca keadaan di bawah kunci tabel lalu memanggil aturan ini.
//!
//! - AC1: kombinasi sub-peran apa pun dari tujuh sub-peran, minimal satu.
//! - AC2: Super Admin aktif terakhir tidak dapat dicabut sub-perannya maupun dinonaktifkan.
//! - AC3: admin tidak dapat mengubah sub-peran akunnya sendiri.
//! - AC4: bootstrap hanya bila tidak ada Super Admin aktif maupun menunggu aktivasi; undangan ulang hanya
//!   bila tidak ada Super Admin aktif dan tepat satu menunggu aktivasi.
//! - AC5: admin tidak dapat menonaktifkan akunnya sendiri.
//! - AC6: Auditor eksklusif (tidak digabung dengan sub-peran lain).
//! - AC7: Auditor aktif terakhir tidak dapat dicabut sub-perannya maupun dinonaktifkan.
//! - CR-063 (KEPUTUSAN-1850): setiap admin memegang daftar aplikasi Back Office eksplisit (minimal satu), termasuk
//!   Super Admin. Admin tidak dapat mengubah aplikasi akunnya sendiri. Super Admin aktif terakhir dan Auditor aktif
//!   terakhir yang memegang aplikasi Umum (kelola admin, audit log) tidak dapat kehilangan aplikasi Umum, sub-peran,
//!   maupun status aktifnya, sehingga Back Office tidak pernah terkunci tanpa pengelola admin dan pembaca audit.
//! - Akun yang masih menunggu penyediaan identitas oleh worker IdP (`pending_provisioning`, US-208 TD-102) dihitung
//!   sebagai "menunggu aktivasi" untuk semua aturan di atas (termasuk bootstrap), tetapi belum dapat dinonaktifkan
//!   karena pengguna Keycloak-nya belum ada (`TargetProvisioning`, sama dengan HR korporat).

use authz::{AccountStatus, AdminApp, AdminSubRole};
use foundation::Uuid;
use std::collections::BTreeSet;

/// Umur undangan aktivasi admin: 24 jam (US-208 AC4, 6.4.1 L1 [SRC-265]).
pub const ACTIVATION_INVITE_LIFESPAN_SECONDS: u32 = 24 * 60 * 60;

/// Pelanggaran aturan akun admin (arti bisnis; pemetaan ke kode respons di `error.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminRuleViolation {
    /// Daftar sub-peran kosong.
    NoSubRole,
    /// Auditor digabung dengan sub-peran lain (AC6).
    AuditorNotExclusive,
    /// Mengubah sub-peran akun sendiri (AC3).
    SelfRoleChange,
    /// Menonaktifkan akun sendiri (AC5).
    SelfDeactivation,
    /// Mencabut/menonaktifkan Super Admin aktif terakhir (AC2).
    LastSuperAdmin,
    /// Mencabut/menonaktifkan Auditor aktif terakhir (AC7).
    LastAuditor,
    /// Pelaku bukan Super Admin aktif (dibaca ulang dari database, M-13).
    ActorNotSuperAdmin,
    /// Akun sasaran sudah nonaktif.
    TargetInactive,
    /// Akun sasaran masih disediakan worker IdP (belum ada pengguna Keycloak untuk dinonaktifkan; coba sesaat lagi).
    TargetProvisioning,
    /// Sub-peran yang diminta sama dengan yang sudah dipegang.
    NoChange,
    /// Bootstrap ditolak: sudah ada Super Admin aktif atau menunggu aktivasi (AC4).
    SuperAdminExists,
    /// Undangan ulang bootstrap ditolak: ada Super Admin aktif, atau tidak tepat satu yang menunggu aktivasi.
    NoPendingBootstrapAccount,
    /// Batal undangan ditolak: undangan sudah diterima (akun aktif, login pertama selesai; US-208 TD-653).
    InvitationAccepted,
    /// Batal undangan ditolak: undangan sudah dibatalkan sebelumnya (US-208 TD-653).
    InvitationCancelled,
    /// Daftar aplikasi Back Office kosong (CR-063).
    NoApp,
    /// Aplikasi yang diminta sama dengan yang sudah dipegang (CR-063).
    NoAppChange,
    /// Mengubah aplikasi akun sendiri (CR-063, pemisahan tugas seperti AC3).
    SelfAppChange,
}

impl AdminRuleViolation {
    /// Kode alasan untuk audit hasil gagal dan log (daftar tertutup, tanpa data pribadi).
    pub const fn reason_code(self) -> &'static str {
        match self {
            Self::NoSubRole => "no_sub_role",
            Self::AuditorNotExclusive => "auditor_not_exclusive",
            Self::SelfRoleChange => "self_role_change",
            Self::SelfDeactivation => "self_deactivation",
            Self::LastSuperAdmin => "last_super_admin",
            Self::LastAuditor => "last_auditor",
            Self::ActorNotSuperAdmin => "actor_not_super_admin",
            Self::TargetInactive => "target_inactive",
            Self::TargetProvisioning => "target_provisioning",
            Self::NoChange => "no_change",
            Self::SuperAdminExists => "super_admin_exists",
            Self::NoPendingBootstrapAccount => "no_pending_bootstrap_account",
            Self::InvitationAccepted => "invitation_already_accepted",
            Self::InvitationCancelled => "invitation_already_cancelled",
            Self::NoApp => "no_app",
            Self::NoAppChange => "no_app_change",
            Self::SelfAppChange => "self_app_change",
        }
    }
}

/// Akun admin Ruang Sehat seperti tersimpan (hanya akun `rs_admin`, belum dihapus).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminAccount {
    /// `account.id`.
    pub id: Uuid,
    /// Status akun (`pending_provisioning` dibaca sebagai [`AccountStatus::PendingActivation`]).
    pub status: AccountStatus,
    /// Akun masih `pending_provisioning` (worker IdP belum membuat pengguna Keycloak).
    pub provisioning: bool,
    /// Sub-peran aktif (`rs_admin_role` tanpa `deleted_at`).
    pub sub_roles: BTreeSet<AdminSubRole>,
    /// Aplikasi Back Office aktif (`rs_admin_app_access` tanpa `deleted_at`, CR-063).
    pub apps: BTreeSet<AdminApp>,
}

impl AdminAccount {
    fn is_active_with(&self, role: AdminSubRole) -> bool {
        self.status == AccountStatus::Active && self.sub_roles.contains(&role)
    }

    /// Aktif, memegang `role`, dan memegang aplikasi Umum (tempat kelola admin dan audit log, CR-063).
    fn is_active_general_with(&self, role: AdminSubRole) -> bool {
        self.is_active_with(role) && self.apps.contains(&AdminApp::General)
    }
}

/// Seluruh akun admin Ruang Sehat yang belum dihapus, dibaca di bawah kunci tabel `rs_admin_role`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdminCensus {
    /// Semua akun admin.
    pub accounts: Vec<AdminAccount>,
}

impl AdminCensus {
    /// Akun dengan ID tertentu.
    pub fn get(&self, id: Uuid) -> Option<&AdminAccount> {
        self.accounts.iter().find(|a| a.id == id)
    }

    fn active_with(&self, role: AdminSubRole, except: Uuid) -> usize {
        self.accounts
            .iter()
            .filter(|a| a.id != except && a.is_active_with(role))
            .count()
    }

    fn active_general_with(&self, role: AdminSubRole, except: Uuid) -> usize {
        self.accounts
            .iter()
            .filter(|a| a.id != except && a.is_active_general_with(role))
            .count()
    }

    fn with_status(&self, role: AdminSubRole, status: AccountStatus) -> Vec<&AdminAccount> {
        self.accounts
            .iter()
            .filter(|a| a.status == status && a.sub_roles.contains(&role))
            .collect()
    }
}

/// Validasi kombinasi sub-peran (AC1, AC6).
pub fn validate_sub_roles(roles: &BTreeSet<AdminSubRole>) -> Result<(), AdminRuleViolation> {
    if roles.is_empty() {
        return Err(AdminRuleViolation::NoSubRole);
    }
    if roles.contains(&AdminSubRole::Auditor) && roles.len() > 1 {
        return Err(AdminRuleViolation::AuditorNotExclusive);
    }
    Ok(())
}

/// Pelaku wajib Super Admin aktif menurut database saat ini.
pub fn require_super_admin(census: &AdminCensus, actor: Uuid) -> Result<(), AdminRuleViolation> {
    match census.get(actor) {
        Some(a) if a.is_active_with(AdminSubRole::SuperAdmin) => Ok(()),
        _ => Err(AdminRuleViolation::ActorNotSuperAdmin),
    }
}

/// Sisa pemegang aktif setelah `target` kehilangan `losing` (AC2, AC7) dan, bila `losing_general`, aplikasi Umum
/// (CR-063). Dua syarat per sub-peran Super Admin dan Auditor:
/// 1. AC2/AC7: kehilangan sub-peran tidak boleh menyisakan nol pemegang aktif.
/// 2. CR-063: bila `target` saat ini pemegang aktif sub-peran itu **dengan** aplikasi Umum dan sesudah perubahan tidak
///    lagi, harus ada pemegang aktif lain yang juga memegang aplikasi Umum.
fn guard_last_holder(
    census: &AdminCensus,
    target: &AdminAccount,
    losing: &BTreeSet<AdminSubRole>,
    losing_general: bool,
) -> Result<(), AdminRuleViolation> {
    if target.status != AccountStatus::Active {
        return Ok(());
    }
    for (role, violation) in [
        (AdminSubRole::SuperAdmin, AdminRuleViolation::LastSuperAdmin),
        (AdminSubRole::Auditor, AdminRuleViolation::LastAuditor),
    ] {
        let loses_role = losing.contains(&role);
        if loses_role && census.active_with(role, target.id) == 0 {
            return Err(violation);
        }
        let stops_counting = target.is_active_general_with(role) && (loses_role || losing_general);
        if stops_counting && census.active_general_with(role, target.id) == 0 {
            return Err(violation);
        }
    }
    Ok(())
}

/// Perubahan aplikasi Back Office yang sah (CR-063).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDiff {
    /// Aplikasi baru.
    pub granted: BTreeSet<AdminApp>,
    /// Aplikasi yang dicabut.
    pub revoked: BTreeSet<AdminApp>,
}

/// Validasi daftar aplikasi: minimal satu (CR-063).
pub fn validate_apps(apps: &BTreeSet<AdminApp>) -> Result<(), AdminRuleViolation> {
    if apps.is_empty() {
        Err(AdminRuleViolation::NoApp)
    } else {
        Ok(())
    }
}

/// CR-063: Super Admin `actor` mengganti aplikasi Back Office akun `target` menjadi `wanted`. Aturan: pelaku Super
/// Admin aktif, bukan akun sendiri, sasaran tidak nonaktif, minimal satu aplikasi, ada perubahan, dan Super Admin/Auditor
/// aktif terakhir yang memegang aplikasi Umum tidak kehilangan aplikasi Umum.
pub fn plan_app_change(
    census: &AdminCensus,
    actor: Uuid,
    target: &AdminAccount,
    wanted: &BTreeSet<AdminApp>,
) -> Result<AppDiff, AdminRuleViolation> {
    require_super_admin(census, actor)?;
    if actor == target.id {
        return Err(AdminRuleViolation::SelfAppChange);
    }
    if target.status == AccountStatus::Inactive {
        return Err(AdminRuleViolation::TargetInactive);
    }
    validate_apps(wanted)?;
    let granted: BTreeSet<_> = wanted.difference(&target.apps).copied().collect();
    let revoked: BTreeSet<_> = target.apps.difference(wanted).copied().collect();
    if granted.is_empty() && revoked.is_empty() {
        return Err(AdminRuleViolation::NoAppChange);
    }
    guard_last_holder(
        census,
        target,
        &BTreeSet::new(),
        revoked.contains(&AdminApp::General),
    )?;
    Ok(AppDiff { granted, revoked })
}

/// Perubahan sub-peran yang sah: yang ditambahkan dan yang dicabut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDiff {
    /// Sub-peran baru.
    pub granted: BTreeSet<AdminSubRole>,
    /// Sub-peran yang dicabut.
    pub revoked: BTreeSet<AdminSubRole>,
}

/// AC1–AC3, AC6, AC7: Super Admin `actor` mengganti sub-peran akun `target` menjadi `wanted`.
/// Akun sasaran yang tidak ada atau bukan admin Ruang Sehat ditangani service (`NotFound`).
pub fn plan_role_change(
    census: &AdminCensus,
    actor: Uuid,
    target: &AdminAccount,
    wanted: &BTreeSet<AdminSubRole>,
) -> Result<RoleDiff, AdminRuleViolation> {
    require_super_admin(census, actor)?;
    if actor == target.id {
        return Err(AdminRuleViolation::SelfRoleChange);
    }
    if target.status == AccountStatus::Inactive {
        return Err(AdminRuleViolation::TargetInactive);
    }
    validate_sub_roles(wanted)?;
    let granted: BTreeSet<_> = wanted.difference(&target.sub_roles).copied().collect();
    let revoked: BTreeSet<_> = target.sub_roles.difference(wanted).copied().collect();
    if granted.is_empty() && revoked.is_empty() {
        return Err(AdminRuleViolation::NoChange);
    }
    guard_last_holder(census, target, &revoked, false)?;
    Ok(RoleDiff { granted, revoked })
}

/// AC2, AC5, AC7: Super Admin `actor` menonaktifkan akun `target`.
pub fn check_deactivation(
    census: &AdminCensus,
    actor: Uuid,
    target: &AdminAccount,
) -> Result<(), AdminRuleViolation> {
    require_super_admin(census, actor)?;
    if actor == target.id {
        return Err(AdminRuleViolation::SelfDeactivation);
    }
    if target.status == AccountStatus::Inactive {
        return Err(AdminRuleViolation::TargetInactive);
    }
    if target.provisioning {
        return Err(AdminRuleViolation::TargetProvisioning);
    }
    guard_last_holder(census, target, &target.sub_roles, true)
}

/// AC1: Super Admin `actor` membuat akun admin dengan `roles` dan aplikasi `apps` (CR-063: minimal satu).
pub fn check_creation(
    census: &AdminCensus,
    actor: Uuid,
    roles: &BTreeSet<AdminSubRole>,
    apps: &BTreeSet<AdminApp>,
) -> Result<(), AdminRuleViolation> {
    require_super_admin(census, actor)?;
    validate_sub_roles(roles)?;
    validate_apps(apps)
}

/// AC4: bootstrap hanya bila tidak ada Super Admin aktif maupun menunggu aktivasi.
pub fn check_bootstrap(census: &AdminCensus) -> Result<(), AdminRuleViolation> {
    let exists = census.accounts.iter().any(|a| {
        a.sub_roles.contains(&AdminSubRole::SuperAdmin)
            && matches!(
                a.status,
                AccountStatus::Active | AccountStatus::PendingActivation
            )
    });
    if exists {
        Err(AdminRuleViolation::SuperAdminExists)
    } else {
        Ok(())
    }
}

/// AC4 (undangan kedaluwarsa): undangan ulang lewat perintah bootstrap hanya bila belum ada Super Admin
/// aktif dan tepat satu Super Admin menunggu aktivasi; mengembalikan akun itu.
pub fn bootstrap_reissue_target(census: &AdminCensus) -> Result<Uuid, AdminRuleViolation> {
    if !census
        .with_status(AdminSubRole::SuperAdmin, AccountStatus::Active)
        .is_empty()
    {
        return Err(AdminRuleViolation::NoPendingBootstrapAccount);
    }
    match census
        .with_status(AdminSubRole::SuperAdmin, AccountStatus::PendingActivation)
        .as_slice()
    {
        [only] => Ok(only.id),
        _ => Err(AdminRuleViolation::NoPendingBootstrapAccount),
    }
}

/// Kode alasan pembatalan undangan admin (US-208 TD-653): `account.status_reason` akun `pending_activation` yang
/// dibatalkan (menjadi `inactive` sampai worker IdP menghapus pengguna Keycloak-nya), `account.delete_reason` akun
/// yang dihapus lunak karena pembatalan, dan `rs_admin_role.delete_reason` sub-peran yang dicabut karenanya.
pub const INVITATION_CANCELLED: &str = "admin_invitation_cancelled";

/// Jalur pembatalan undangan admin menurut keadaan akun sasaran (US-208 TD-653).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelPath {
    /// Worker IdP belum membuat pengguna Keycloak (`pending_provisioning`): akun dihapus lunak seketika.
    Provisioning,
    /// Pengguna Keycloak dan email undangan sudah ada (`pending_activation`): akun `inactive`, worker IdP menghapus
    /// pengguna Keycloak lalu menghapus lunak akunnya.
    Activation,
}

/// Penolakan pembatalan undangan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelRefusal {
    /// Akun tidak ada, atau dihapus karena sebab lain (`404`).
    NotFound,
    /// Pelanggaran aturan (`409` `3005`).
    Rule(AdminRuleViolation),
}

/// Keadaan akun admin sasaran yang relevan untuk pembatalan undangan (dibaca dengan kunci baris).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvitationState<'a> {
    /// `account.status` apa adanya.
    pub status: &'a str,
    /// `account.status_reason`.
    pub status_reason: Option<&'a str>,
    /// Sudah dihapus lunak.
    pub deleted: bool,
    /// `account.delete_reason`.
    pub delete_reason: Option<&'a str>,
}

/// US-208 TD-653: undangan hanya dapat dibatalkan selama belum diterima (`pending_provisioning` atau
/// `pending_activation`). Undangan yang sudah dibatalkan (masih menunggu worker IdP atau sudah dihapus lunak karena
/// pembatalan) = `InvitationCancelled`; akun aktif = `InvitationAccepted`; akun yang dinonaktifkan = `TargetInactive`;
/// akun yang dihapus karena sebab lain (mis. penyediaan gagal) tidak ada lagi di daftar = `NotFound`.
pub fn plan_invitation_cancel(s: InvitationState<'_>) -> Result<CancelPath, CancelRefusal> {
    let cancelled = |r: Option<&str>| r == Some(INVITATION_CANCELLED);
    if s.deleted {
        return Err(if cancelled(s.delete_reason) {
            CancelRefusal::Rule(AdminRuleViolation::InvitationCancelled)
        } else {
            CancelRefusal::NotFound
        });
    }
    match s.status {
        "pending_provisioning" => Ok(CancelPath::Provisioning),
        "pending_activation" => Ok(CancelPath::Activation),
        "active" => Err(CancelRefusal::Rule(AdminRuleViolation::InvitationAccepted)),
        "inactive" if cancelled(s.status_reason) => {
            Err(CancelRefusal::Rule(AdminRuleViolation::InvitationCancelled))
        }
        "inactive" => Err(CancelRefusal::Rule(AdminRuleViolation::TargetInactive)),
        _ => Err(CancelRefusal::NotFound),
    }
}

/// Sub-peran sensitif yang pemberiannya wajib diberitahukan ke semua Super Admin dan Auditor aktif
/// (US-208 AC8, UP-76 d-2). Pemberian tercatat di E-11 dengan tanda `sensitive_grant` dan, sejak kanal email admin
/// US-1003, dijadwalkan sebagai email ke [`notice_recipients`] di transaksi yang sama.
pub fn is_sensitive(role: AdminSubRole) -> bool {
    matches!(
        role,
        AdminSubRole::SuperAdmin
            | AdminSubRole::Auditor
            | AdminSubRole::Verifier
            | AdminSubRole::Finance
            | AdminSubRole::PrivacyOfficer
    )
}

/// Penerima pemberitahuan pemberian sub-peran sensitif (US-208 AC8): semua akun admin `active` yang memegang Super
/// Admin atau Auditor menurut `census` (dibaca di bawah kunci `rs_admin_role`, sebelum perubahan transaksi itu), urut
/// ID. Akun menunggu aktivasi dan nonaktif tidak termasuk; aplikasi Back Office yang dipegang tidak menentukan
/// (AC8 "semua Super Admin dan Auditor aktif").
pub fn notice_recipients(census: &AdminCensus) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = census
        .accounts
        .iter()
        .filter(|a| {
            a.is_active_with(AdminSubRole::SuperAdmin) || a.is_active_with(AdminSubRole::Auditor)
        })
        .map(|a| a.id)
        .collect();
    ids.sort_unstable();
    ids
}

/// Alamat email admin: bentuk sederhana `lokal@domain` (validasi akhir oleh Keycloak), 3–254 karakter,
/// tanpa spasi atau karakter kontrol, huruf kecil (Keycloak menyimpan username huruf kecil).
pub fn normalize_email(raw: &str) -> Option<String> {
    let e = raw.trim().to_ascii_lowercase();
    let (local, domain) = e.split_once('@')?;
    let ok = (3..=254).contains(&e.len())
        && !local.is_empty()
        && local.len() <= 64
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && e.chars().all(|c| c.is_ascii_graphic());
    ok.then_some(e)
}

/// Nama lengkap admin: 1–200 karakter setelah dipangkas, tanpa karakter kontrol.
pub fn normalize_full_name(raw: &str) -> Option<String> {
    let n = raw.trim();
    let len = n.chars().count();
    ((1..=200).contains(&len) && !n.chars().any(char::is_control)).then(|| n.to_string())
}

/// Alasan penonaktifan: 1–500 karakter setelah dipangkas, tanpa karakter kontrol selain baris baru.
pub fn normalize_reason(raw: &str) -> Option<String> {
    let n = raw.trim();
    let len = n.chars().count();
    ((1..=500).contains(&len) && !n.chars().any(|c| c.is_control() && c != '\n'))
        .then(|| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use AdminSubRole::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// Akun uji dengan semua aplikasi Back Office (aturan sub-peran AC1–AC7 tidak bergantung aplikasi).
    fn acc(n: u128, status: AccountStatus, roles: &[AdminSubRole]) -> AdminAccount {
        acc_apps(n, status, roles, &AdminApp::ALL)
    }

    fn acc_apps(
        n: u128,
        status: AccountStatus,
        roles: &[AdminSubRole],
        apps: &[AdminApp],
    ) -> AdminAccount {
        AdminAccount {
            id: id(n),
            status,
            provisioning: false,
            sub_roles: roles.iter().copied().collect(),
            apps: apps.iter().copied().collect(),
        }
    }

    fn apps(a: &[AdminApp]) -> BTreeSet<AdminApp> {
        a.iter().copied().collect()
    }

    fn set(roles: &[AdminSubRole]) -> BTreeSet<AdminSubRole> {
        roles.iter().copied().collect()
    }

    fn census(accounts: Vec<AdminAccount>) -> AdminCensus {
        AdminCensus { accounts }
    }

    fn inv<'a>(
        status: &'a str,
        status_reason: Option<&'a str>,
        deleted: bool,
        delete_reason: Option<&'a str>,
    ) -> InvitationState<'a> {
        InvitationState {
            status,
            status_reason,
            deleted,
            delete_reason,
        }
    }

    // trace: US-208 TD-653 (batal undangan hanya sebelum diterima; sudah diterima/dibatalkan = 3005)
    #[test]
    fn invitation_cancel_depends_on_the_locked_account_state() {
        use CancelRefusal::*;
        let c = Some(INVITATION_CANCELLED);
        assert_eq!(
            plan_invitation_cancel(inv("pending_provisioning", None, false, None)),
            Ok(CancelPath::Provisioning)
        );
        assert_eq!(
            plan_invitation_cancel(inv("pending_activation", None, false, None)),
            Ok(CancelPath::Activation)
        );
        // NEGATIF: sudah diterima, sudah dibatalkan (menunggu worker atau sudah terhapus), dinonaktifkan, terhapus lain.
        assert_eq!(
            plan_invitation_cancel(inv("active", None, false, None)),
            Err(Rule(AdminRuleViolation::InvitationAccepted))
        );
        assert_eq!(
            plan_invitation_cancel(inv("inactive", c, false, None)),
            Err(Rule(AdminRuleViolation::InvitationCancelled))
        );
        assert_eq!(
            plan_invitation_cancel(inv("inactive", None, true, c)),
            Err(Rule(AdminRuleViolation::InvitationCancelled))
        );
        assert_eq!(
            plan_invitation_cancel(inv("pending_provisioning", None, true, c)),
            Err(Rule(AdminRuleViolation::InvitationCancelled))
        );
        assert_eq!(
            plan_invitation_cancel(inv("inactive", Some("Kontrak berakhir"), false, None)),
            Err(Rule(AdminRuleViolation::TargetInactive))
        );
        assert_eq!(
            plan_invitation_cancel(inv(
                "pending_provisioning",
                None,
                true,
                Some("provisioning_failed")
            )),
            Err(NotFound)
        );
        assert_eq!(
            plan_invitation_cancel(inv("pending_activation", None, true, Some("uji"))),
            Err(NotFound)
        );
        assert_eq!(
            plan_invitation_cancel(inv("lain", None, false, None)),
            Err(NotFound)
        );
    }

    const A: AccountStatus = AccountStatus::Active;
    const P: AccountStatus = AccountStatus::PendingActivation;
    const I: AccountStatus = AccountStatus::Inactive;

    #[test]
    fn sub_role_combinations_follow_ac1_and_ac6() {
        assert_eq!(
            validate_sub_roles(&set(&[])),
            Err(AdminRuleViolation::NoSubRole)
        );
        assert_eq!(validate_sub_roles(&set(&[Auditor])), Ok(()));
        for other in AdminSubRole::ALL.into_iter().filter(|r| *r != Auditor) {
            assert_eq!(
                validate_sub_roles(&set(&[Auditor, other])),
                Err(AdminRuleViolation::AuditorNotExclusive),
                "{other}"
            );
            assert_eq!(validate_sub_roles(&set(&[other])), Ok(()));
        }
        // Kombinasi lain diizinkan di rilis 1 (T-19 c).
        assert_eq!(
            validate_sub_roles(&set(&[SuperAdmin, Verifier, Finance, Content])),
            Ok(())
        );
    }

    #[test]
    fn only_active_super_admin_may_manage() {
        let c = census(vec![
            acc(1, A, &[SuperAdmin]),
            acc(2, P, &[SuperAdmin]),
            acc(3, I, &[SuperAdmin]),
            acc(4, A, &[Verifier]),
            acc(5, A, &[Auditor]),
        ]);
        assert_eq!(require_super_admin(&c, id(1)), Ok(()));
        for n in [2, 3, 4, 5, 99] {
            assert_eq!(
                require_super_admin(&c, id(n)),
                Err(AdminRuleViolation::ActorNotSuperAdmin),
                "{n}"
            );
            assert_eq!(
                check_creation(&c, id(n), &set(&[Verifier]), &apps(&[AdminApp::PatientApp])),
                Err(AdminRuleViolation::ActorNotSuperAdmin)
            );
        }
        assert_eq!(
            check_creation(&c, id(1), &set(&[Verifier]), &apps(&[AdminApp::PatientApp])),
            Ok(())
        );
        assert_eq!(
            check_creation(
                &c,
                id(1),
                &set(&[Auditor, Content]),
                &apps(&[AdminApp::General])
            ),
            Err(AdminRuleViolation::AuditorNotExclusive)
        );
        // trace: CR-063 (akun baru wajib memegang minimal satu aplikasi Back Office)
        assert_eq!(
            check_creation(&c, id(1), &set(&[Verifier]), &apps(&[])),
            Err(AdminRuleViolation::NoApp)
        );
    }

    #[test]
    fn own_roles_cannot_be_changed_and_own_account_cannot_be_deactivated() {
        let c = census(vec![acc(1, A, &[SuperAdmin]), acc(2, A, &[SuperAdmin])]);
        let me = c.get(id(1)).cloned().unwrap();
        assert_eq!(
            plan_role_change(&c, id(1), &me, &set(&[SuperAdmin, Verifier])),
            Err(AdminRuleViolation::SelfRoleChange)
        );
        assert_eq!(
            check_deactivation(&c, id(1), &me),
            Err(AdminRuleViolation::SelfDeactivation)
        );
    }

    #[test]
    fn last_active_super_admin_is_protected() {
        let c = census(vec![
            acc(1, A, &[SuperAdmin, Verifier]),
            acc(2, A, &[SuperAdmin]),
            acc(3, P, &[SuperAdmin]),
            acc(4, I, &[SuperAdmin]),
        ]);
        let two = c.get(id(2)).cloned().unwrap();
        // Masih ada Super Admin aktif lain (1): boleh.
        assert!(plan_role_change(&c, id(1), &two, &set(&[Content])).is_ok());
        assert_eq!(check_deactivation(&c, id(1), &two), Ok(()));

        // Hanya 2 yang aktif; yang menunggu aktivasi (3) dan nonaktif (4) tidak dihitung.
        let c = census(vec![
            acc(1, A, &[Verifier]),
            acc(2, A, &[SuperAdmin]),
            acc(3, P, &[SuperAdmin]),
            acc(4, I, &[SuperAdmin]),
            acc(5, A, &[SuperAdmin]),
        ]);
        let two = c.get(id(2)).cloned().unwrap();
        // Pelaku 5 menurunkan 2: 5 sendiri masih Super Admin aktif → boleh.
        assert!(plan_role_change(&c, id(5), &two, &set(&[Verifier])).is_ok());
        let c2 = census(vec![acc(2, A, &[SuperAdmin]), acc(3, P, &[SuperAdmin])]);
        let three = c2.get(id(3)).cloned().unwrap();
        // Super Admin menunggu aktivasi boleh dicabut (bukan Super Admin aktif).
        assert!(plan_role_change(&c2, id(2), &three, &set(&[Content])).is_ok());
        assert_eq!(check_deactivation(&c2, id(2), &three), Ok(()));
    }

    #[test]
    fn last_super_admin_guard_counts_only_other_active_holders() {
        // Satu-satunya Super Admin aktif lain = pelaku sendiri, jadi menurunkan target tetap menyisakan pelaku.
        // Kasus "terakhir" murni: target satu-satunya Super Admin aktif dan pelaku... tidak mungkin Super
        // Admin (pelaku wajib Super Admin aktif). Karena itu guard diuji langsung.
        let target = acc(2, A, &[SuperAdmin, Auditor]);
        let c = census(vec![
            target.clone(),
            acc(3, P, &[SuperAdmin]),
            acc(4, I, &[Auditor]),
        ]);
        assert_eq!(
            guard_last_holder(&c, &target, &set(&[SuperAdmin]), false),
            Err(AdminRuleViolation::LastSuperAdmin)
        );
        assert_eq!(
            guard_last_holder(&c, &target, &set(&[Auditor]), false),
            Err(AdminRuleViolation::LastAuditor)
        );
        assert_eq!(
            guard_last_holder(&c, &target, &set(&[Verifier]), false),
            Ok(())
        );
        let pending = acc(3, P, &[SuperAdmin]);
        assert_eq!(
            guard_last_holder(&c, &pending, &set(&[SuperAdmin]), false),
            Ok(())
        );
    }

    #[test]
    fn last_active_auditor_is_protected() {
        let c = census(vec![
            acc(1, A, &[SuperAdmin]),
            acc(2, A, &[SuperAdmin]),
            acc(10, A, &[Auditor]),
            acc(11, P, &[Auditor]),
            acc(12, I, &[Auditor]),
        ]);
        let auditor = c.get(id(10)).cloned().unwrap();
        assert_eq!(
            plan_role_change(&c, id(1), &auditor, &set(&[Content])),
            Err(AdminRuleViolation::LastAuditor)
        );
        assert_eq!(
            check_deactivation(&c, id(1), &auditor),
            Err(AdminRuleViolation::LastAuditor)
        );
        let mut c2 = c.clone();
        c2.accounts.push(acc(13, A, &[Auditor]));
        assert!(plan_role_change(&c2, id(1), &auditor, &set(&[Content])).is_ok());
        assert_eq!(check_deactivation(&c2, id(1), &auditor), Ok(()));
    }

    #[test]
    fn auditor_exclusivity_applies_both_ways_on_change() {
        let c = census(vec![
            acc(1, A, &[SuperAdmin]),
            acc(2, A, &[Verifier]),
            acc(3, A, &[Auditor]),
            acc(4, A, &[Auditor]),
        ]);
        let verifier = c.get(id(2)).cloned().unwrap();
        let auditor = c.get(id(3)).cloned().unwrap();
        assert_eq!(
            plan_role_change(&c, id(1), &verifier, &set(&[Verifier, Auditor])),
            Err(AdminRuleViolation::AuditorNotExclusive)
        );
        assert_eq!(
            plan_role_change(&c, id(1), &auditor, &set(&[Auditor, Content])),
            Err(AdminRuleViolation::AuditorNotExclusive)
        );
        // Mengganti Verifikator menjadi Auditor saja: sah.
        let d = plan_role_change(&c, id(1), &verifier, &set(&[Auditor])).unwrap();
        assert_eq!(d.granted, set(&[Auditor]));
        assert_eq!(d.revoked, set(&[Verifier]));
    }

    // trace: US-208 AC5, TD-102 (akun yang masih disediakan worker belum dapat dinonaktifkan; tetap menghalangi
    // bootstrap dan boleh diganti sub-perannya)
    #[test]
    fn provisioning_account_counts_as_pending_but_cannot_be_deactivated_yet() {
        let mut fresh = acc(2, P, &[SuperAdmin]);
        fresh.provisioning = true;
        let c = census(vec![acc(1, A, &[SuperAdmin]), fresh.clone()]);
        assert_eq!(
            check_deactivation(&c, id(1), &fresh),
            Err(AdminRuleViolation::TargetProvisioning)
        );
        assert_eq!(
            check_deactivation(&c, id(2), &fresh),
            Err(AdminRuleViolation::ActorNotSuperAdmin)
        );
        assert!(plan_role_change(&c, id(1), &fresh, &set(&[Content])).is_ok());
        assert_eq!(
            check_bootstrap(&census(vec![fresh])),
            Err(AdminRuleViolation::SuperAdminExists)
        );
    }

    #[test]
    fn role_change_rejects_inactive_target_empty_and_no_change() {
        let c = census(vec![
            acc(1, A, &[SuperAdmin]),
            acc(2, I, &[Verifier]),
            acc(3, A, &[Verifier]),
        ]);
        let inactive = c.get(id(2)).cloned().unwrap();
        let three = c.get(id(3)).cloned().unwrap();
        assert_eq!(
            plan_role_change(&c, id(1), &inactive, &set(&[Content])),
            Err(AdminRuleViolation::TargetInactive)
        );
        assert_eq!(
            check_deactivation(&c, id(1), &inactive),
            Err(AdminRuleViolation::TargetInactive)
        );
        assert_eq!(
            plan_role_change(&c, id(1), &three, &set(&[])),
            Err(AdminRuleViolation::NoSubRole)
        );
        assert_eq!(
            plan_role_change(&c, id(1), &three, &set(&[Verifier])),
            Err(AdminRuleViolation::NoChange)
        );
    }

    #[test]
    fn bootstrap_only_without_active_or_pending_super_admin() {
        assert_eq!(check_bootstrap(&AdminCensus::default()), Ok(()));
        let others = census(vec![
            acc(1, A, &[Verifier]),
            acc(2, I, &[SuperAdmin]),
            acc(3, P, &[Auditor]),
        ]);
        assert_eq!(check_bootstrap(&others), Ok(()));
        for status in [A, P] {
            let c = census(vec![acc(9, status, &[SuperAdmin, Content])]);
            assert_eq!(
                check_bootstrap(&c),
                Err(AdminRuleViolation::SuperAdminExists)
            );
        }
    }

    #[test]
    fn bootstrap_reissue_needs_exactly_one_pending_and_no_active_super_admin() {
        assert_eq!(
            bootstrap_reissue_target(&AdminCensus::default()),
            Err(AdminRuleViolation::NoPendingBootstrapAccount)
        );
        let one = census(vec![acc(7, P, &[SuperAdmin]), acc(8, I, &[SuperAdmin])]);
        assert_eq!(bootstrap_reissue_target(&one), Ok(id(7)));
        let with_active = census(vec![acc(7, P, &[SuperAdmin]), acc(9, A, &[SuperAdmin])]);
        assert_eq!(
            bootstrap_reissue_target(&with_active),
            Err(AdminRuleViolation::NoPendingBootstrapAccount)
        );
        let two = census(vec![acc(7, P, &[SuperAdmin]), acc(9, P, &[SuperAdmin])]);
        assert_eq!(
            bootstrap_reissue_target(&two),
            Err(AdminRuleViolation::NoPendingBootstrapAccount)
        );
    }

    // trace: CR-063 (aplikasi Back Office per admin: aturan ubah aplikasi)
    #[test]
    fn app_change_rules() {
        use AdminApp::{CorporateWeb, General, PatientApp};
        let c = census(vec![
            acc(1, A, &[SuperAdmin]),
            acc_apps(2, A, &[Verifier], &[PatientApp]),
            acc_apps(3, I, &[Verifier], &[PatientApp]),
            acc_apps(4, A, &[Content], &[PatientApp]),
        ]);
        let two = c.get(id(2)).cloned().unwrap();
        let d = plan_app_change(&c, id(1), &two, &apps(&[CorporateWeb, General])).unwrap();
        assert_eq!(d.granted, apps(&[CorporateWeb, General]));
        assert_eq!(d.revoked, apps(&[PatientApp]));
        // NEGATIF: bukan Super Admin, akun sendiri, sasaran nonaktif, daftar kosong, tanpa perubahan.
        assert_eq!(
            plan_app_change(&c, id(4), &two, &apps(&[General])),
            Err(AdminRuleViolation::ActorNotSuperAdmin)
        );
        let me = c.get(id(1)).cloned().unwrap();
        assert_eq!(
            plan_app_change(&c, id(1), &me, &apps(&[PatientApp])),
            Err(AdminRuleViolation::SelfAppChange)
        );
        let inactive = c.get(id(3)).cloned().unwrap();
        assert_eq!(
            plan_app_change(&c, id(1), &inactive, &apps(&[General])),
            Err(AdminRuleViolation::TargetInactive)
        );
        assert_eq!(
            plan_app_change(&c, id(1), &two, &apps(&[])),
            Err(AdminRuleViolation::NoApp)
        );
        assert_eq!(
            plan_app_change(&c, id(1), &two, &apps(&[PatientApp])),
            Err(AdminRuleViolation::NoAppChange)
        );
    }

    // trace: CR-063 (Super Admin dan Auditor aktif terakhir yang memegang aplikasi Umum tidak dapat kehilangannya)
    #[test]
    fn last_general_super_admin_and_auditor_are_protected() {
        use AdminApp::{General, PatientApp};
        let c = census(vec![
            acc(1, A, &[SuperAdmin]),
            acc_apps(2, A, &[SuperAdmin], &[General, PatientApp]),
            acc_apps(5, A, &[SuperAdmin], &[PatientApp]),
            acc_apps(6, P, &[SuperAdmin], &[General]),
            acc_apps(10, A, &[Auditor], &[General]),
            acc_apps(11, A, &[Auditor], &[PatientApp]),
        ]);
        let two = c.get(id(2)).cloned().unwrap();
        // Masih ada Super Admin aktif lain dengan Umum (1): boleh.
        assert!(plan_app_change(&c, id(1), &two, &apps(&[PatientApp])).is_ok());
        assert_eq!(check_deactivation(&c, id(1), &two), Ok(()));
        // Tanpa 1: 2 terakhir yang memegang Umum; 5 (tanpa Umum) dan 6 (menunggu aktivasi) tidak dihitung.
        let only = census(vec![
            two.clone(),
            acc_apps(5, A, &[SuperAdmin], &[PatientApp]),
            acc_apps(6, P, &[SuperAdmin], &[General]),
        ]);
        assert_eq!(
            guard_last_holder(&only, &two, &BTreeSet::new(), true),
            Err(AdminRuleViolation::LastSuperAdmin)
        );
        assert_eq!(
            guard_last_holder(&only, &two, &set(&[SuperAdmin]), false),
            Err(AdminRuleViolation::LastSuperAdmin)
        );
        // Kehilangan aplikasi selain Umum tetap boleh.
        assert_eq!(
            guard_last_holder(&only, &two, &BTreeSet::new(), false),
            Ok(())
        );
        // Super Admin tanpa Umum bukan pemegang Umum terakhir.
        let five = only.get(id(5)).cloned().unwrap();
        assert_eq!(
            guard_last_holder(&only, &five, &BTreeSet::new(), true),
            Ok(())
        );
        // Auditor: 10 satu-satunya Auditor aktif dengan Umum (11 tanpa Umum tidak dihitung).
        let auditor = c.get(id(10)).cloned().unwrap();
        assert_eq!(
            plan_app_change(&c, id(1), &auditor, &apps(&[PatientApp])),
            Err(AdminRuleViolation::LastAuditor)
        );
        assert_eq!(
            check_deactivation(&c, id(1), &auditor),
            Err(AdminRuleViolation::LastAuditor)
        );
        assert_eq!(
            plan_role_change(&c, id(1), &auditor, &set(&[Content])),
            Err(AdminRuleViolation::LastAuditor)
        );
    }

    #[test]
    fn sensitive_sub_roles_follow_ac8() {
        let sensitive: Vec<_> = AdminSubRole::ALL
            .into_iter()
            .filter(|r| is_sensitive(*r))
            .collect();
        assert_eq!(
            sensitive,
            vec![SuperAdmin, Verifier, Finance, Auditor, PrivacyOfficer]
        );
    }

    // trace: US-208 AC8, TC-US-208-26 (Super Admin dan Auditor aktif menerima; nonaktif tidak), TC-US-208-27 (sub-peran
    // lain tidak menerima)
    #[test]
    fn notice_recipients_are_active_super_admins_and_auditors_only() {
        let c = AdminCensus {
            accounts: vec![
                acc(5, AccountStatus::Active, &[Auditor]),
                acc(1, AccountStatus::Active, &[SuperAdmin]),
                acc(2, AccountStatus::Inactive, &[SuperAdmin]),
                acc(3, AccountStatus::PendingActivation, &[Auditor]),
                acc(
                    4,
                    AccountStatus::Active,
                    &[Verifier, Finance, PrivacyOfficer],
                ),
                acc(6, AccountStatus::Active, &[CustomerService, Content]),
                acc(7, AccountStatus::Active, &[SuperAdmin, Verifier]),
                acc_apps(
                    8,
                    AccountStatus::Active,
                    &[SuperAdmin],
                    &[AdminApp::PublicSite],
                ),
            ],
        };
        assert_eq!(notice_recipients(&c), vec![id(1), id(5), id(7), id(8)]);
        assert!(notice_recipients(&AdminCensus::default()).is_empty());
    }

    #[test]
    fn inputs_are_normalized_or_rejected() {
        assert_eq!(
            normalize_email("  Admin.Satu@Example.Invalid "),
            Some("admin.satu@example.invalid".into())
        );
        for bad in [
            "",
            "tanpa-at",
            "@example.invalid",
            "a@b",
            "a b@example.invalid",
            "a@@b.c",
            "a@.b",
            "a@b.",
            "a@b\t.c",
        ] {
            assert_eq!(normalize_email(bad), None, "{bad:?}");
        }
        assert_eq!(
            normalize_email(&format!("{}@example.invalid", "a".repeat(65))),
            None
        );
        assert_eq!(normalize_full_name("  Budi Uji "), Some("Budi Uji".into()));
        assert_eq!(normalize_full_name("   "), None);
        assert_eq!(normalize_full_name("a\u{7}b"), None);
        assert_eq!(normalize_full_name(&"x".repeat(201)), None);
        assert_eq!(
            normalize_reason("Pindah tugas\nper 1 Maret"),
            Some("Pindah tugas\nper 1 Maret".into())
        );
        assert_eq!(normalize_reason(""), None);
        assert_eq!(normalize_reason(&"x".repeat(501)), None);
    }
}
