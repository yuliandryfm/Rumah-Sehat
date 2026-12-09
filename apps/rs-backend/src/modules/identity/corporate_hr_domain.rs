//! Aturan murni kelola anggota HR perusahaan (F1-T107, US-1904 AC2, AC5; ADR-027 butir 3, ADR-028 butir 1).
//! Tanpa I/O; dipanggil di transaksi berkunci (`corporate::api::lock_members`, pola KEPUTUSAN-290).
//!
//! - "HR aktif" = keanggotaan belum dicabut **dan** akun berstatus `active`. HR yang diundang tetapi belum
//!   aktivasi (`pending_activation`) atau yang penggunanya belum dibuat worker (`pending_provisioning`,
//!   ADR-030 butir 5) tidak dihitung.
//! - Undangan HR lain (US-1904 AC2): pemanggil wajib masih HR aktif saat transaksi berkunci membaca ulang
//!   daftar ([`check_invite`]); sama dengan penonaktifan, supaya HR yang baru dinonaktifkan tidak sempat
//!   menambah anggota.
//! - HR yang penggunanya belum dibuat (`provisioning`) tidak dapat dinonaktifkan sampai worker menyelesaikan
//!   penyediaan (`TargetProvisioning`): tanpa `idp_subject` belum ada pengguna Keycloak untuk dinonaktifkan dan
//!   adopsi worker akan ditolak untuk akun yang sudah `inactive`.
//! - HR aktif terakhir perusahaan tidak dapat dinonaktifkan (US-1904 AC2). Selama pemanggil wajib HR aktif
//!   dan tidak boleh menonaktifkan dirinya sendiri, aturan ini sudah tersirat; tetap diperiksa eksplisit
//!   ([`active_after_removal`]) supaya invarian tidak bergantung pada urutan pemeriksaan lain.
//! - HR tidak dapat menonaktifkan dirinya sendiri `[ASUMSI]`: PRD US-1904 AC2 hanya menyebut "HR lain";
//!   mengikuti pola US-208 AC5 untuk admin (arahan orkestrator F1-T107, menunggu konfirmasi PRD).
//! - Pemanggil wajib masih HR aktif saat transaksi berkunci membaca ulang daftar: dua HR yang saling
//!   menonaktifkan bersamaan tidak menyisakan nol HR aktif (yang kedua ditolak).
//!
//! **Super Admin HR** (CR-054 paket 2, adendum ADR-028 2026-12-08, KEPUTUSAN-1587):
//! - Hanya Super Admin aktif yang mengundang, menonaktifkan, dan mengubah peran ([`HrRuleViolation::ActorNotSuperAdmin`]).
//!   Middleware sudah menolak HR biasa; aturan ini memeriksa ulang di transaksi berkunci (peran dapat berubah sesudah
//!   middleware), sehingga dua Super Admin yang saling menurunkan bersamaan diserialkan dan yang kedua ditolak.
//! - "Super Admin aktif" = peran `super_admin` dengan akun `active` (bukan undangan yang belum aktivasi). Penonaktifan
//!   atau penurunan yang menyisakan nol Super Admin aktif ditolak ([`HrRuleViolation::LastSuperAdmin`]); Super Admin
//!   boleh menurunkan dirinya sendiri (mundur) asal masih ada Super Admin aktif lain.
//! - Pengangkatan: sasaran keanggotaan hidup yang akunnya belum nonaktif (undangan yang belum aktivasi boleh, sama dengan
//!   opsi "jadikan Super Admin" saat mengundang). Peran yang sama ditolak ([`HrRuleViolation::RoleUnchanged`]).

use authz::{AccountStatus, CorporateMemberRole};
use foundation::Uuid;

/// Satu anggota HR perusahaan beserta status akunnya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HrMember {
    /// `corporate_member.id`.
    pub member_id: Uuid,
    /// `account.id`.
    pub account_id: Uuid,
    /// Status akun. Akun `pending_provisioning` dinyatakan `PendingActivation` dengan [`Self::provisioning`].
    pub status: AccountStatus,
    /// Akun `pending_provisioning`: pengguna Keycloak belum dibuat worker (ADR-030 butir 5).
    pub provisioning: bool,
    /// Peran di dalam perusahaan (CR-054 P2).
    pub role: CorporateMemberRole,
}

impl HrMember {
    fn is_active(&self) -> bool {
        self.status == AccountStatus::Active && !self.provisioning
    }

    fn is_active_super_admin(&self) -> bool {
        self.is_active() && self.role == CorporateMemberRole::SuperAdmin
    }
}

/// Semua anggota HR (keanggotaan belum dicabut) satu perusahaan.
#[derive(Debug, Clone, Default)]
pub struct HrRoster {
    /// Anggota.
    pub members: Vec<HrMember>,
}

impl HrRoster {
    fn by_member(&self, member_id: Uuid) -> Option<&HrMember> {
        self.members.iter().find(|m| m.member_id == member_id)
    }

    fn by_account(&self, account_id: Uuid) -> Option<&HrMember> {
        self.members.iter().find(|m| m.account_id == account_id)
    }
}

/// Jumlah HR aktif yang tersisa bila keanggotaan `member_id` dicabut.
pub fn active_after_removal(roster: &HrRoster, member_id: Uuid) -> usize {
    roster
        .members
        .iter()
        .filter(|m| m.member_id != member_id && m.status == AccountStatus::Active)
        .count()
}

/// Jumlah Super Admin aktif yang tersisa bila keanggotaan `member_id` dicabut atau diturunkan.
pub fn super_admins_after_removal(roster: &HrRoster, member_id: Uuid) -> usize {
    roster
        .members
        .iter()
        .filter(|m| m.member_id != member_id && m.is_active_super_admin())
        .count()
}

/// Pemanggil masih Super Admin aktif perusahaan itu.
fn require_super_admin(roster: &HrRoster, actor: Uuid) -> Result<(), HrRuleViolation> {
    match roster.by_account(actor) {
        Some(m) if m.is_active_super_admin() => Ok(()),
        Some(m) if m.is_active() => Err(HrRuleViolation::ActorNotSuperAdmin),
        _ => Err(HrRuleViolation::ActorNotActive),
    }
}

/// Pelanggaran aturan kelola anggota HR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HrRuleViolation {
    /// Pemanggil tidak lagi HR aktif perusahaan itu (dinonaktifkan HR lain sesaat sebelumnya).
    ActorNotActive,
    /// Keanggotaan sasaran tidak ada di perusahaan pemanggil (perusahaan lain atau sudah dicabut).
    TargetNotFound,
    /// HR menonaktifkan dirinya sendiri `[ASUMSI]` (lihat dokumentasi modul).
    SelfDeactivation,
    /// Akun sasaran sudah nonaktif.
    TargetInactive,
    /// Sasaran adalah HR aktif terakhir perusahaan (US-1904 AC2).
    LastActiveHr,
    /// Sasaran masih menunggu pembuatan pengguna Keycloak oleh worker (`pending_provisioning`).
    TargetProvisioning,
    /// Pemanggil HR aktif tetapi bukan Super Admin (diturunkan sesaat sebelumnya; CR-054 P2).
    ActorNotSuperAdmin,
    /// Sasaran adalah Super Admin aktif terakhir perusahaan (CR-054 P2).
    LastSuperAdmin,
    /// Peran sasaran sudah sama dengan peran yang diminta.
    RoleUnchanged,
}

impl HrRuleViolation {
    /// Kode alasan untuk audit hasil gagal dan log.
    pub const fn reason_code(self) -> &'static str {
        match self {
            Self::ActorNotActive => "actor_not_active",
            Self::TargetNotFound => "target_not_found",
            Self::SelfDeactivation => "self_deactivation",
            Self::TargetInactive => "target_inactive",
            Self::LastActiveHr => "last_active_hr",
            Self::TargetProvisioning => "target_provisioning",
            Self::ActorNotSuperAdmin => "actor_not_super_admin",
            Self::LastSuperAdmin => "last_super_admin",
            Self::RoleUnchanged => "role_unchanged",
        }
    }
}

/// Keputusan penonaktifan keanggotaan `target_member` oleh akun `actor`. Mengembalikan anggota sasaran.
pub fn check_deactivation(
    roster: &HrRoster,
    actor: Uuid,
    target_member: Uuid,
) -> Result<HrMember, HrRuleViolation> {
    require_super_admin(roster, actor)?;
    let target = roster
        .by_member(target_member)
        .ok_or(HrRuleViolation::TargetNotFound)?;
    if target.account_id == actor {
        return Err(HrRuleViolation::SelfDeactivation);
    }
    if target.provisioning {
        return Err(HrRuleViolation::TargetProvisioning);
    }
    if target.status == AccountStatus::Inactive {
        return Err(HrRuleViolation::TargetInactive);
    }
    if active_after_removal(roster, target.member_id) == 0 {
        return Err(HrRuleViolation::LastActiveHr);
    }
    if target.role == CorporateMemberRole::SuperAdmin
        && super_admins_after_removal(roster, target.member_id) == 0
    {
        return Err(HrRuleViolation::LastSuperAdmin);
    }
    Ok(target.clone())
}

/// Keputusan perubahan peran keanggotaan `target_member` menjadi `to` oleh akun `actor` (CR-054 P2). Mengembalikan
/// anggota sasaran (peran lama ada di `role`).
pub fn check_role_change(
    roster: &HrRoster,
    actor: Uuid,
    target_member: Uuid,
    to: CorporateMemberRole,
) -> Result<HrMember, HrRuleViolation> {
    require_super_admin(roster, actor)?;
    let target = roster
        .by_member(target_member)
        .ok_or(HrRuleViolation::TargetNotFound)?;
    if target.status == AccountStatus::Inactive {
        return Err(HrRuleViolation::TargetInactive);
    }
    if target.role == to {
        return Err(HrRuleViolation::RoleUnchanged);
    }
    if to == CorporateMemberRole::Hr && super_admins_after_removal(roster, target.member_id) == 0 {
        return Err(HrRuleViolation::LastSuperAdmin);
    }
    Ok(target.clone())
}

/// Keputusan undangan HR lain oleh akun `actor` (US-1904 AC2; CR-054 P2): pemanggil masih Super Admin aktif
/// perusahaan itu.
pub fn check_invite(roster: &HrRoster, actor: Uuid) -> Result<(), HrRuleViolation> {
    require_super_admin(roster, actor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn member(status: AccountStatus) -> HrMember {
        HrMember {
            member_id: new_id(),
            account_id: new_id(),
            status,
            provisioning: false,
            role: CorporateMemberRole::Hr,
        }
    }

    fn admin(status: AccountStatus) -> HrMember {
        HrMember {
            role: CorporateMemberRole::SuperAdmin,
            ..member(status)
        }
    }

    fn roster(members: &[&HrMember]) -> HrRoster {
        HrRoster {
            members: members.iter().map(|m| (*m).clone()).collect(),
        }
    }

    // trace: US-1904 AC2 (HR menonaktifkan HR lain, termasuk undangan yang belum aktivasi)
    #[test]
    fn active_hr_may_deactivate_another_active_or_invited_hr() {
        let a = admin(AccountStatus::Active);
        let b = member(AccountStatus::Active);
        let c = member(AccountStatus::PendingActivation);
        let r = roster(&[&a, &b, &c]);
        assert_eq!(check_deactivation(&r, a.account_id, b.member_id), Ok(b));
        assert_eq!(check_deactivation(&r, a.account_id, c.member_id), Ok(c));
    }

    // trace: US-1904 AC2 (diri sendiri ditolak, [ASUMSI] pola US-208 AC5)
    #[test]
    fn self_deactivation_is_rejected_even_with_other_active_hr() {
        let a = admin(AccountStatus::Active);
        let b = admin(AccountStatus::Active);
        let r = roster(&[&a, &b]);
        assert_eq!(
            check_deactivation(&r, a.account_id, a.member_id),
            Err(HrRuleViolation::SelfDeactivation)
        );
    }

    // trace: US-1904 AC2 (HR aktif terakhir tidak dapat dinonaktifkan)
    #[test]
    fn active_count_after_removal_ignores_invited_and_inactive_hr() {
        let only = member(AccountStatus::Active);
        let invited = member(AccountStatus::PendingActivation);
        let gone = member(AccountStatus::Inactive);
        let r = roster(&[&only, &invited, &gone]);
        assert_eq!(active_after_removal(&r, only.member_id), 0);
        assert_eq!(active_after_removal(&r, invited.member_id), 1);
        let second = member(AccountStatus::Active);
        let r = roster(&[&only, &second, &invited]);
        assert_eq!(active_after_removal(&r, only.member_id), 1);
    }

    // trace: US-1904 AC2, KEPUTUSAN-290 (pemanggil yang baru dinonaktifkan tidak dapat lanjut)
    #[test]
    fn actor_no_longer_active_is_rejected() {
        let a = admin(AccountStatus::Inactive);
        let b = member(AccountStatus::Active);
        assert_eq!(
            check_deactivation(&roster(&[&a, &b]), a.account_id, b.member_id),
            Err(HrRuleViolation::ActorNotActive)
        );
        // Keanggotaan pemanggil sudah dicabut (tidak ada di daftar): yang tersisa HR aktif terakhir.
        assert_eq!(
            check_deactivation(&roster(&[&b]), a.account_id, b.member_id),
            Err(HrRuleViolation::ActorNotActive)
        );
    }

    // trace: US-1904 AC3 (keanggotaan perusahaan lain tidak ada di daftar pemanggil)
    #[test]
    fn unknown_or_foreign_member_is_not_found_and_inactive_target_conflicts() {
        let a = admin(AccountStatus::Active);
        let gone = member(AccountStatus::Inactive);
        let r = roster(&[&a, &gone]);
        assert_eq!(
            check_deactivation(&r, a.account_id, new_id()),
            Err(HrRuleViolation::TargetNotFound)
        );
        assert_eq!(
            check_deactivation(&r, a.account_id, gone.member_id),
            Err(HrRuleViolation::TargetInactive)
        );
    }
}

#[cfg(test)]
mod invite_tests {
    use super::*;
    use foundation::new_id;

    fn member(status: AccountStatus, provisioning: bool) -> HrMember {
        HrMember {
            member_id: new_id(),
            account_id: new_id(),
            status,
            provisioning,
            role: CorporateMemberRole::SuperAdmin,
        }
    }

    fn roster(members: &[&HrMember]) -> HrRoster {
        HrRoster {
            members: members.iter().map(|m| (*m).clone()).collect(),
        }
    }

    // trace: US-1904 AC2 (hanya HR aktif yang mengundang; undangan, nonaktif, dan bukan anggota ditolak)
    #[test]
    fn only_an_active_member_may_invite() {
        let active = member(AccountStatus::Active, false);
        let invited = member(AccountStatus::PendingActivation, false);
        let provisioning = member(AccountStatus::PendingActivation, true);
        let gone = member(AccountStatus::Inactive, false);
        let r = roster(&[&active, &invited, &provisioning, &gone]);
        assert_eq!(check_invite(&r, active.account_id), Ok(()));
        for m in [&invited, &provisioning, &gone] {
            assert_eq!(
                check_invite(&r, m.account_id),
                Err(HrRuleViolation::ActorNotActive)
            );
        }
        assert_eq!(
            check_invite(&r, new_id()),
            Err(HrRuleViolation::ActorNotActive)
        );
    }

    // trace: CR-054 P2 (KEPUTUSAN-1587: hanya Super Admin yang mengundang; HR biasa aktif ditolak)
    #[test]
    fn regular_active_hr_may_not_invite() {
        let regular = HrMember {
            role: CorporateMemberRole::Hr,
            ..member(AccountStatus::Active, false)
        };
        let r = roster(&[&regular]);
        assert_eq!(
            check_invite(&r, regular.account_id),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
    }

    // trace: ADR-030 butir 5 (HR yang penggunanya belum dibuat tidak dapat dinonaktifkan; tidak dihitung aktif)
    #[test]
    fn provisioning_hr_cannot_be_deactivated_and_is_not_active() {
        let a = member(AccountStatus::Active, false);
        let p = member(AccountStatus::PendingActivation, true);
        let r = roster(&[&a, &p]);
        assert_eq!(
            check_deactivation(&r, a.account_id, p.member_id),
            Err(HrRuleViolation::TargetProvisioning)
        );
        assert_eq!(active_after_removal(&r, a.member_id), 0);
    }
}

#[cfg(test)]
mod super_admin_tests {
    use super::*;
    use foundation::new_id;

    fn m(status: AccountStatus, role: CorporateMemberRole) -> HrMember {
        HrMember {
            member_id: new_id(),
            account_id: new_id(),
            status,
            provisioning: false,
            role,
        }
    }

    fn roster(members: &[&HrMember]) -> HrRoster {
        HrRoster {
            members: members.iter().map(|x| (*x).clone()).collect(),
        }
    }

    use AccountStatus::{Active, Inactive, PendingActivation};
    use CorporateMemberRole::{Hr, SuperAdmin};

    // trace: CR-054 P2 (KEPUTUSAN-1587: HR biasa ditolak menonaktifkan dan mengubah peran)
    #[test]
    fn regular_hr_may_not_deactivate_or_change_roles() {
        let sa = m(Active, SuperAdmin);
        let hr = m(Active, Hr);
        let other = m(Active, Hr);
        let r = roster(&[&sa, &hr, &other]);
        assert_eq!(
            check_deactivation(&r, hr.account_id, other.member_id),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
        for to in [SuperAdmin, Hr] {
            assert_eq!(
                check_role_change(&r, hr.account_id, other.member_id, to),
                Err(HrRuleViolation::ActorNotSuperAdmin)
            );
        }
        // HR biasa mengangkat dirinya sendiri juga ditolak.
        assert_eq!(
            check_role_change(&r, hr.account_id, hr.member_id, SuperAdmin),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
    }

    // trace: CR-054 P2 (Q2: angkat dan turunkan; boleh lebih dari satu Super Admin)
    #[test]
    fn super_admin_promotes_and_demotes_others() {
        let sa = m(Active, SuperAdmin);
        let hr = m(Active, Hr);
        let invited = m(PendingActivation, Hr);
        let r = roster(&[&sa, &hr, &invited]);
        assert_eq!(
            check_role_change(&r, sa.account_id, hr.member_id, SuperAdmin),
            Ok(hr.clone())
        );
        // Undangan yang belum aktivasi boleh diangkat (sama dengan opsi saat mengundang).
        assert_eq!(
            check_role_change(&r, sa.account_id, invited.member_id, SuperAdmin),
            Ok(invited.clone())
        );
        let sa2 = m(Active, SuperAdmin);
        let r = roster(&[&sa, &sa2, &hr]);
        assert_eq!(
            check_role_change(&r, sa.account_id, sa2.member_id, Hr),
            Ok(sa2.clone())
        );
        assert_eq!(
            check_role_change(&r, sa.account_id, hr.member_id, Hr),
            Err(HrRuleViolation::RoleUnchanged)
        );
        assert_eq!(
            check_role_change(&r, sa.account_id, sa2.member_id, SuperAdmin),
            Err(HrRuleViolation::RoleUnchanged)
        );
    }

    // trace: CR-054 P2 (Q2: boleh mundur asal bukan Super Admin terakhir; penjaga Super Admin terakhir)
    #[test]
    fn last_active_super_admin_cannot_resign_or_be_removed() {
        let sa = m(Active, SuperAdmin);
        let hr = m(Active, Hr);
        // Undangan Super Admin yang belum aktivasi tidak dihitung.
        let invited_sa = m(PendingActivation, SuperAdmin);
        let r = roster(&[&sa, &hr, &invited_sa]);
        assert_eq!(
            check_role_change(&r, sa.account_id, sa.member_id, Hr),
            Err(HrRuleViolation::LastSuperAdmin)
        );
        assert_eq!(super_admins_after_removal(&r, sa.member_id), 0);
        // Ada Super Admin aktif lain: mundur boleh.
        let sa2 = m(Active, SuperAdmin);
        let r = roster(&[&sa, &sa2, &hr]);
        assert_eq!(
            check_role_change(&r, sa.account_id, sa.member_id, Hr),
            Ok(sa.clone())
        );
        assert_eq!(super_admins_after_removal(&r, sa.member_id), 1);
    }

    // trace: CR-054 P2 (dua Super Admin saling menurunkan bersamaan: yang kedua membaca ulang daftar dan ditolak)
    #[test]
    fn second_of_two_concurrent_demotions_is_rejected_after_reread() {
        let a = m(Active, SuperAdmin);
        let b = m(Active, SuperAdmin);
        let r = roster(&[&a, &b]);
        assert!(check_role_change(&r, a.account_id, b.member_id, Hr).is_ok());
        // Sesudah A menurunkan B (dibaca ulang di transaksi berkunci), B tidak lagi Super Admin.
        let b_after = HrMember {
            role: Hr,
            ..b.clone()
        };
        let r = roster(&[&a, &b_after]);
        assert_eq!(
            check_role_change(&r, b.account_id, a.member_id, Hr),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
        assert_eq!(
            check_deactivation(&r, b.account_id, a.member_id),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
    }

    // trace: CR-054 P2 (Super Admin yang dinonaktifkan atau tidak dikenal ditolak; sasaran nonaktif)
    #[test]
    fn inactive_actor_and_inactive_target_are_rejected() {
        let gone = m(Inactive, SuperAdmin);
        let sa = m(Active, SuperAdmin);
        let hr_gone = m(Inactive, Hr);
        let r = roster(&[&gone, &sa, &hr_gone]);
        assert_eq!(
            check_role_change(&r, gone.account_id, sa.member_id, Hr),
            Err(HrRuleViolation::ActorNotActive)
        );
        assert_eq!(
            check_role_change(&r, new_id(), sa.member_id, Hr),
            Err(HrRuleViolation::ActorNotActive)
        );
        assert_eq!(
            check_role_change(&r, sa.account_id, hr_gone.member_id, SuperAdmin),
            Err(HrRuleViolation::TargetInactive)
        );
        assert_eq!(
            check_role_change(&r, sa.account_id, new_id(), SuperAdmin),
            Err(HrRuleViolation::TargetNotFound)
        );
    }

    // trace: CR-054 P2 (saran DBA: perusahaan tanpa Super Admin aktif adalah keadaan sah, misalnya backfill tanpa HR
    // aktif atau Super Admin satu-satunya dinonaktifkan Verifikator; aturan tidak panic, semua aksi kelola ditolak 403
    // dan pemulihan lewat Verifikator di Bagian B)
    #[test]
    fn company_without_active_super_admin_is_a_valid_state() {
        let hr = m(Active, Hr);
        let hr2 = m(Active, Hr);
        let invited_sa = m(PendingActivation, SuperAdmin);
        let r = roster(&[&hr, &hr2, &invited_sa]);
        assert_eq!(super_admins_after_removal(&r, hr.member_id), 0);
        assert_eq!(super_admins_after_removal(&r, new_id()), 0);
        assert_eq!(
            check_invite(&r, hr.account_id),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
        assert_eq!(
            check_role_change(&r, hr.account_id, hr2.member_id, SuperAdmin),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
        assert_eq!(
            check_role_change(&r, hr.account_id, hr.member_id, SuperAdmin),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
        assert_eq!(
            check_deactivation(&r, hr.account_id, hr2.member_id),
            Err(HrRuleViolation::ActorNotSuperAdmin)
        );
        // Daftar kosong pun tidak panic.
        let empty = roster(&[]);
        assert_eq!(super_admins_after_removal(&empty, new_id()), 0);
        assert_eq!(
            check_invite(&empty, new_id()),
            Err(HrRuleViolation::ActorNotActive)
        );
    }

    // trace: CR-054 P2 (Super Admin aktif lain tetap ada setelah menonaktifkan Super Admin lain)
    #[test]
    fn super_admin_may_deactivate_another_super_admin_while_one_remains() {
        let a = m(Active, SuperAdmin);
        let b = m(Active, SuperAdmin);
        let r = roster(&[&a, &b]);
        assert_eq!(
            check_deactivation(&r, a.account_id, b.member_id),
            Ok(b.clone())
        );
        assert_eq!(super_admins_after_removal(&r, b.member_id), 1);
    }
}
