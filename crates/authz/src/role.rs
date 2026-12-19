//! Jenis akun dan sub-peran admin Ruang Sehat. Kode sama dengan CHECK di migrasi
//! `db/migrations/app/20261119100000_identity_account.sql` (`ck_account_account_type`,
//! `ck_account_idp_realm`, `ck_account_account_type_idp_realm`, `ck_account_status`,
//! `ck_rs_admin_role_sub_role`), diperluas `db/migrations/app/20261123110000_corporate_member_account_korporat.sql`
//! (`corporate_admin` di realm `korporat`, F1-T99).

use authn::Realm;
use std::fmt;

/// Jenis akun aplikasi (`account.account_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccountType {
    /// Pasien (realm `pasien`).
    Patient,
    /// Tenaga kesehatan (realm `nakes`).
    HealthWorker,
    /// Admin Ruang Sehat (realm `admin`), dengan sub-peran UP-18.
    RsAdmin,
    /// Admin rekanan (realm `admin`).
    PartnerAdmin,
    /// HR perusahaan (realm `korporat`, ADR-027 butir 3). Selalu dibatasi cakupan perusahaan
    /// ([`crate::CorporateScope`], ADR-028 butir 1).
    CorporateAdmin,
}

impl AccountType {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::HealthWorker => "health_worker",
            Self::RsAdmin => "rs_admin",
            Self::PartnerAdmin => "partner_admin",
            Self::CorporateAdmin => "corporate_admin",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (ditolak).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "patient" => Some(Self::Patient),
            "health_worker" => Some(Self::HealthWorker),
            "rs_admin" => Some(Self::RsAdmin),
            "partner_admin" => Some(Self::PartnerAdmin),
            "corporate_admin" => Some(Self::CorporateAdmin),
            _ => None,
        }
    }

    /// Realm Keycloak akun jenis ini (`ck_account_account_type_idp_realm`).
    pub const fn realm(self) -> Realm {
        match self {
            Self::Patient => Realm::Pasien,
            Self::HealthWorker => Realm::Nakes,
            Self::RsAdmin | Self::PartnerAdmin => Realm::Admin,
            Self::CorporateAdmin => Realm::Korporat,
        }
    }
}

impl fmt::Display for AccountType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Status akun (`account.status`). Hanya `Active` yang boleh mengakses endpoint terautentikasi (KU-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountStatus {
    /// Menunggu aktivasi.
    PendingActivation,
    /// Aktif.
    Active,
    /// Nonaktif.
    Inactive,
}

impl AccountStatus {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingActivation => "pending_activation",
            Self::Active => "active",
            Self::Inactive => "inactive",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (ditolak).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "pending_activation" => Some(Self::PendingActivation),
            "active" => Some(Self::Active),
            "inactive" => Some(Self::Inactive),
            _ => None,
        }
    }
}

/// Sub-peran admin Ruang Sehat (PRD §1.2 `[UP-18]`, `rs_admin_role.sub_role`). Tidak ada sub-peran
/// yang otomatis memegang hak sub-peran lain: Super Admin pun hanya lolos kebijakan yang menyebutnya
/// (PRD §3.1: misalnya tidak ada admin yang melihat isi klinis). PRD v1.3 tidak menambah sub-peran
/// untuk CR-021 (Verifikator memperoleh tugas korporat; PT-67 masih terbuka soal sub-peran baru).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AdminSubRole {
    /// Super Admin.
    SuperAdmin,
    /// Verifikator.
    Verifier,
    /// Layanan Pelanggan.
    CustomerService,
    /// Keuangan.
    Finance,
    /// Konten.
    Content,
    /// Auditor.
    Auditor,
    /// Petugas PDP.
    PrivacyOfficer,
}

impl AdminSubRole {
    /// Semua sub-peran.
    pub const ALL: [AdminSubRole; 7] = [
        Self::SuperAdmin,
        Self::Verifier,
        Self::CustomerService,
        Self::Finance,
        Self::Content,
        Self::Auditor,
        Self::PrivacyOfficer,
    ];

    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SuperAdmin => "super_admin",
            Self::Verifier => "verifier",
            Self::CustomerService => "customer_service",
            Self::Finance => "finance",
            Self::Content => "content",
            Self::Auditor => "auditor",
            Self::PrivacyOfficer => "privacy_officer",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (diabaikan, tidak memberi hak).
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == code)
    }
}

impl fmt::Display for AdminSubRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Aplikasi yang dikelola Back Office (CR-063, keputusan pemilik Telegram 2026-12-19 opsi A `[USER]`;
/// `rs_admin_app_access.app`). Akses admin Ruang Sehat = sub-peran **dan** aplikasi: endpoint backoffice
/// menyatakan aplikasinya ([`crate::AdminAppScope`]), dan admin hanya lolos bila memegang aplikasi itu. Tidak ada
/// aplikasi yang otomatis memberi akses ke aplikasi lain; Super Admin pun memegang daftar aplikasi eksplisit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AdminApp {
    /// Aplikasi Pasien (akun pasien, verifikasi identitas, keluhan, hak subjek data).
    PatientApp,
    /// Aplikasi Tenaga Kesehatan (verifikasi tenaga kesehatan).
    PractitionerApp,
    /// Web Korporat (verifikasi, data, pesanan, pemulihan akses, dan invoice perusahaan).
    CorporateWeb,
    /// Portal Rekanan (pendaftaran, layanan dan harga, keuangan rekanan).
    PartnerPortal,
    /// Situs Ruang Sehat (konten CMS).
    PublicSite,
    /// Umum, lintas aplikasi (keuangan platform, master, parameter, audit log, kelola admin).
    General,
}

impl AdminApp {
    /// Semua aplikasi, urutan tampilan.
    pub const ALL: [AdminApp; 6] = [
        Self::PatientApp,
        Self::PractitionerApp,
        Self::CorporateWeb,
        Self::PartnerPortal,
        Self::PublicSite,
        Self::General,
    ];

    /// Kode di database (`ck_rs_admin_app_access_app`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PatientApp => "patient_app",
            Self::PractitionerApp => "practitioner_app",
            Self::CorporateWeb => "corporate_web",
            Self::PartnerPortal => "partner_portal",
            Self::PublicSite => "public_site",
            Self::General => "general",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (diabaikan, tidak memberi hak).
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == code)
    }
}

impl fmt::Display for AdminApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_database_check_constraints() {
        let codes: Vec<&str> = AdminSubRole::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(
            codes,
            [
                "super_admin",
                "verifier",
                "customer_service",
                "finance",
                "content",
                "auditor",
                "privacy_officer"
            ]
        );
        for r in AdminSubRole::ALL {
            assert_eq!(AdminSubRole::parse(r.as_str()), Some(r));
        }
        assert_eq!(AdminSubRole::parse("Super_Admin"), None);
        assert_eq!(AdminSubRole::parse(""), None);
        let apps: Vec<&str> = AdminApp::ALL.iter().map(|a| a.as_str()).collect();
        assert_eq!(
            apps,
            [
                "patient_app",
                "practitioner_app",
                "corporate_web",
                "partner_portal",
                "public_site",
                "general"
            ]
        );
        for a in AdminApp::ALL {
            assert_eq!(AdminApp::parse(a.as_str()), Some(a));
        }
        assert_eq!(AdminApp::parse("General"), None);
        assert_eq!(AdminApp::parse(""), None);
        for t in [
            AccountType::Patient,
            AccountType::HealthWorker,
            AccountType::RsAdmin,
            AccountType::PartnerAdmin,
            AccountType::CorporateAdmin,
        ] {
            assert_eq!(AccountType::parse(t.as_str()), Some(t));
        }
        assert_eq!(AccountType::parse("admin"), None);
        assert_eq!(AccountStatus::parse("active"), Some(AccountStatus::Active));
        for s in [
            AccountStatus::PendingActivation,
            AccountStatus::Active,
            AccountStatus::Inactive,
        ] {
            assert_eq!(AccountStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(AccountStatus::parse("ACTIVE"), None);
    }

    #[test]
    fn account_type_realm_matches_database_constraint() {
        assert_eq!(AccountType::Patient.realm(), Realm::Pasien);
        assert_eq!(AccountType::HealthWorker.realm(), Realm::Nakes);
        assert_eq!(AccountType::RsAdmin.realm(), Realm::Admin);
        assert_eq!(AccountType::PartnerAdmin.realm(), Realm::Admin);
        assert_eq!(AccountType::CorporateAdmin.realm(), Realm::Korporat);
    }
}
