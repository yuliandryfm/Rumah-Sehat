//! Galat modul `identity` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md §3 dan §6 modul 01).
//!
//! Kode spesifik modul (F1-T65, US-208): `3101` aksi atas akun sendiri (AC3, AC5), `3102` Super Admin
//! aktif terakhir (AC2), `3103` Auditor aktif terakhir (AC7). Pemisahan tugas Auditor (AC6) memakai
//! `1001` dengan galat isian `sub_roles`/`auditor_exclusive`.
//!
//! F1-T107 (US-1904 AC2): HR menonaktifkan dirinya sendiri memakai `3101` yang sama `[ASUMSI]`; HR aktif
//! terakhir perusahaan `3105`. CR-054 P2: Super Admin HR aktif terakhir `3134`; pemanggil yang baru diturunkan `2003`;
//! peran sama dengan yang diminta `1001` (galat isian `role`/`no_change`).

use super::admin_domain::AdminRuleViolation;
use super::corporate_hr_domain::HrRuleViolation;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case identitas, sesi, dan akun admin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityError {
    /// PostgreSQL tidak tersedia atau query gagal (503; detail hanya di log).
    Database,
    /// Valkey tidak tersedia saat menulis cache (503). Pemanggil mencoba ulang lewat job.
    CacheUnavailable,
    /// Pencabutan tanpa ID sesi atau dengan `expires_at` yang sudah lewat (500: kesalahan pemanggil).
    InvalidRevocation,
    /// Aturan akun admin dilanggar (US-208).
    AdminRule(AdminRuleViolation),
    /// Aturan kelola anggota HR perusahaan dilanggar (US-1904 AC2).
    HrRule(HrRuleViolation),
    /// Akun admin sasaran tidak ada (atau bukan akun admin Ruang Sehat).
    NotFound,
    /// Isian tidak valid.
    Invalid(Vec<FieldError>),
    /// Badan permintaan bukan JSON yang dapat dibaca (400, F1-T107 undangan HR).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`, KEPUTUSAN-789).
    PayloadTooLarge,
    /// Keycloak menolak atau tidak dapat dihubungi (502). Perubahan yang sudah di-commit tetap berlaku;
    /// langkah Keycloak dicoba ulang (lihat dokumentasi use case).
    IdentityProvider,
    /// Pencatatan audit gagal; aksi dibatalkan (500).
    Audit,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database => f.write_str("database tidak tersedia"),
            Self::CacheUnavailable => f.write_str("cache tidak tersedia"),
            Self::InvalidRevocation => f.write_str("pencabutan sesi tidak valid"),
            Self::AdminRule(v) => write!(f, "aturan akun admin dilanggar: {v:?}"),
            Self::HrRule(v) => write!(f, "aturan anggota HR dilanggar: {v:?}"),
            Self::NotFound => f.write_str("akun admin tidak ditemukan"),
            Self::Invalid(_) => f.write_str("isian tidak valid"),
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::IdentityProvider => f.write_str("Keycloak gagal"),
            Self::Audit => f.write_str("pencatatan audit gagal"),
        }
    }
}

impl std::error::Error for IdentityError {}

impl IdentityError {
    /// Kode tetap untuk log.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::CacheUnavailable => "cache_unavailable",
            Self::InvalidRevocation => "invalid_revocation",
            Self::AdminRule(_) => "admin_rule",
            Self::HrRule(_) => "hr_rule",
            Self::NotFound => "not_found",
            Self::Invalid(_) => "invalid",
            Self::BadRequest => "bad_request",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::PayloadTooLarge => "payload_too_large",
            Self::IdentityProvider => "identity_provider",
            Self::Audit => "audit",
        }
    }

    /// Galat isian tunggal.
    pub fn field(field: &str, code: &str, message: &str) -> Self {
        Self::Invalid(vec![FieldError::new(field, code, message)])
    }
}

impl From<HrRuleViolation> for IdentityError {
    fn from(v: HrRuleViolation) -> Self {
        match v {
            HrRuleViolation::RoleUnchanged => Self::field(
                "role",
                "no_change",
                "Peran sama dengan peran yang sudah dipegang",
            ),
            other => Self::HrRule(other),
        }
    }
}

impl From<AdminRuleViolation> for IdentityError {
    fn from(v: AdminRuleViolation) -> Self {
        // Pelanggaran yang berbentuk isian dinyatakan sebagai galat validasi supaya pesannya tampil di isian.
        match v {
            AdminRuleViolation::AuditorNotExclusive => Self::field(
                "sub_roles",
                "auditor_exclusive",
                "Pemisahan tugas: Auditor tidak dapat digabung dengan sub-peran lain",
            ),
            AdminRuleViolation::NoSubRole => {
                Self::field("sub_roles", "required", "Pilih minimal satu sub-peran")
            }
            AdminRuleViolation::NoChange => Self::field(
                "sub_roles",
                "no_change",
                "Sub-peran sama dengan yang sudah dipegang",
            ),
            AdminRuleViolation::NoApp => {
                Self::field("apps", "required", "Pilih minimal satu aplikasi")
            }
            AdminRuleViolation::NoAppChange => Self::field(
                "apps",
                "no_change",
                "Aplikasi sama dengan yang sudah dipegang",
            ),
            other => Self::AdminRule(other),
        }
    }
}

impl ApiError for IdentityError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Database | Self::CacheUnavailable => codes::UNAVAILABLE,
            Self::InvalidRevocation | Self::Audit => codes::INTERNAL,
            Self::NotFound => codes::NOT_FOUND,
            Self::Invalid(_) => codes::INVALID,
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::IdentityProvider => codes::UPSTREAM_BAD_GATEWAY,
            Self::HrRule(v) => match v {
                HrRuleViolation::SelfDeactivation => codes::SELF_ACTION_REJECTED,
                HrRuleViolation::LastActiveHr => codes::LAST_ACTIVE_CORPORATE_HR,
                HrRuleViolation::TargetInactive | HrRuleViolation::TargetProvisioning => {
                    codes::STATUS_CONFLICT
                }
                HrRuleViolation::TargetNotFound => codes::NOT_FOUND,
                // Pemanggil baru saja dinonaktifkan HR lain: sama dengan penolakan middleware (KU-10).
                HrRuleViolation::ActorNotActive => codes::UNAUTHENTICATED,
                // Pemanggil baru saja diturunkan Super Admin lain: sama dengan penolakan middleware (403).
                HrRuleViolation::ActorNotSuperAdmin => codes::FORBIDDEN,
                HrRuleViolation::LastSuperAdmin => codes::LAST_CORPORATE_SUPER_ADMIN,
                // Dipetakan ke Invalid lewat From; bila dibangun langsung tetap 422.
                HrRuleViolation::RoleUnchanged => codes::INVALID,
            },
            Self::AdminRule(v) => match v {
                AdminRuleViolation::SelfRoleChange
                | AdminRuleViolation::SelfDeactivation
                | AdminRuleViolation::SelfAppChange => codes::SELF_ACTION_REJECTED,
                AdminRuleViolation::LastSuperAdmin => codes::LAST_SUPER_ADMIN,
                AdminRuleViolation::LastAuditor => codes::LAST_AUDITOR,
                AdminRuleViolation::ActorNotSuperAdmin => codes::FORBIDDEN,
                AdminRuleViolation::TargetInactive
                | AdminRuleViolation::TargetProvisioning
                | AdminRuleViolation::SuperAdminExists
                | AdminRuleViolation::NoPendingBootstrapAccount
                | AdminRuleViolation::InvitationAccepted
                | AdminRuleViolation::InvitationCancelled => codes::STATUS_CONFLICT,
                // Dipetakan ke Invalid lewat From; bila dibangun langsung tetap 422.
                AdminRuleViolation::AuditorNotExclusive
                | AdminRuleViolation::NoSubRole
                | AdminRuleViolation::NoChange
                | AdminRuleViolation::NoApp
                | AdminRuleViolation::NoAppChange => codes::INVALID,
            },
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Invalid(e) => e,
            _ => &[],
        }
    }
}

/// Galat pendaftaran pasien dan kirim ulang verifikasi (F1-T50, F1-T51).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Badan bukan JSON (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`, KEPUTUSAN-789).
    PayloadTooLarge,
    /// Batas laju per alamat IP (429).
    RateLimited,
    /// Isian tidak valid (422), termasuk persetujuan wajib tidak dipilih (US-101 AC4).
    Validation(Vec<FieldError>),
    /// Versi teks persetujuan atau butirnya bukan milik versi berlaku (409 `3104`); klien memuat ulang teks.
    ConsentOutdated,
    /// Klinik penaung pendaftaran tenaga kesehatan tidak dapat dipilih (409 `3160`, US-202 AC4).
    ClinicUnavailable,
    /// Keycloak, database, atau teks persetujuan tidak tersedia (503); dapat dicoba lagi (KU-02).
    Unavailable,
}

impl fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadRequest => "permintaan tidak dapat dibaca",
            Self::UnsupportedMediaType => "jenis media tidak didukung",
            Self::PayloadTooLarge => "permintaan terlalu besar",
            Self::RateLimited => "batas laju",
            Self::Validation(_) => "data tidak valid",
            Self::ConsentOutdated => "versi teks persetujuan berganti",
            Self::ClinicUnavailable => "klinik tidak tersedia",
            Self::Unavailable => "layanan tidak tersedia",
        })
    }
}

impl std::error::Error for RegistrationError {}

impl ApiError for RegistrationError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Validation(_) => codes::INVALID,
            Self::ConsentOutdated => codes::CONSENT_OUTDATED,
            Self::ClinicUnavailable => codes::HEALTH_WORKER_CLINIC_UNAVAILABLE,
            Self::Unavailable => codes::UNAVAILABLE,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

/// Galat daftar dan pengakhiran sesi aktif pasien (US-110 AC1-AC5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// Isian tidak valid, termasuk mengakhiri "Sesi ini" lewat endpoint ini (422 `1001`; pakai keluar, US-103 AC5).
    Validation(Vec<FieldError>),
    /// Autentikasi terakhir lebih tua dari 5 menit atau tidak ada (401 `2008`, AC2, KEPUTUSAN-195).
    ReauthRequired,
    /// Daftar atau sesi tidak ada, kedaluwarsa sebagai bukti, atau milik akun lain (404 `3001`, AC5, KU-03).
    NotFound,
    /// Batas laju aksi sesi per akun terlampaui (429 `1006`, TD-699).
    RateLimited,
    /// Database atau dependensi tidak tersedia (503).
    Unavailable,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Validation(_) => "data tidak valid",
            Self::ReauthRequired => "autentikasi ulang diperlukan",
            Self::NotFound => "data tidak ditemukan",
            Self::RateLimited => "batas laju",
            Self::Unavailable => "layanan tidak tersedia",
        })
    }
}

impl std::error::Error for SessionError {}

impl ApiError for SessionError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Validation(_) => codes::INVALID,
            Self::ReauthRequired => codes::REAUTHENTICATION_REQUIRED,
            Self::NotFound => codes::NOT_FOUND,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Unavailable => codes::UNAVAILABLE,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

/// Galat ubah email pasien (F1-T57; US-105 AC4, AC4a, AC4c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailChangeError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Badan bukan JSON (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Batas laju per alamat IP (429 `1006`, KEPUTUSAN-192).
    RateLimited,
    /// Isian tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Autentikasi terakhir lebih tua dari 5 menit atau tidak ada (401 `2008`, AC4a, KEPUTUSAN-195).
    ReauthRequired,
    /// Token tautan tidak berlaku, satu kode untuk semua sebab (409 `3130`, AC4c).
    LinkInvalid,
    /// Database atau dependensi tidak tersedia (503).
    Unavailable,
}

impl fmt::Display for EmailChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadRequest => "permintaan tidak dapat dibaca",
            Self::UnsupportedMediaType => "jenis media tidak didukung",
            Self::PayloadTooLarge => "permintaan terlalu besar",
            Self::RateLimited => "batas laju",
            Self::Validation(_) => "data tidak valid",
            Self::ReauthRequired => "autentikasi ulang diperlukan",
            Self::LinkInvalid => "tautan ubah email tidak berlaku",
            Self::Unavailable => "layanan tidak tersedia",
        })
    }
}

impl std::error::Error for EmailChangeError {}

impl ApiError for EmailChangeError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Validation(_) => codes::INVALID,
            Self::ReauthRequired => codes::REAUTHENTICATION_REQUIRED,
            Self::LinkInvalid => codes::EMAIL_CHANGE_LINK_INVALID,
            Self::Unavailable => codes::UNAVAILABLE,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-105 AC4a, AC4c (F1-T57)
    #[test]
    fn email_change_errors_map_to_registered_codes() {
        for (e, code) in [
            (EmailChangeError::BadRequest, "1003"),
            (EmailChangeError::UnsupportedMediaType, "1004"),
            (EmailChangeError::PayloadTooLarge, "1005"),
            (EmailChangeError::RateLimited, "1006"),
            (EmailChangeError::Validation(vec![]), "1001"),
            (EmailChangeError::ReauthRequired, "2008"),
            (EmailChangeError::LinkInvalid, "3130"),
            (EmailChangeError::Unavailable, "9003"),
        ] {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    // trace: US-110 AC2, AC5
    #[test]
    fn session_errors_map_to_registered_codes() {
        for (e, code) in [
            (SessionError::Validation(vec![]), "1001"),
            (SessionError::ReauthRequired, "2008"),
            (SessionError::NotFound, "3001"),
            (SessionError::RateLimited, "1006"),
            (SessionError::Unavailable, "9003"),
        ] {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    #[test]
    fn registration_errors_map_to_registered_codes() {
        for (e, code) in [
            (RegistrationError::BadRequest, "1003"),
            (RegistrationError::UnsupportedMediaType, "1004"),
            (RegistrationError::PayloadTooLarge, "1005"),
            (RegistrationError::RateLimited, "1006"),
            (RegistrationError::Validation(vec![]), "1001"),
            (RegistrationError::ConsentOutdated, "3104"),
            (RegistrationError::Unavailable, "9003"),
        ] {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    #[test]
    fn errors_map_to_registered_codes() {
        assert_eq!(IdentityError::Database.response_code().as_str(), "9003");
        assert_eq!(
            IdentityError::CacheUnavailable.response_code().as_str(),
            "9003"
        );
        assert_eq!(
            IdentityError::InvalidRevocation.response_code().as_str(),
            "9001"
        );
        let code = |v: AdminRuleViolation| IdentityError::from(v).response_code().as_str();
        assert_eq!(code(AdminRuleViolation::SelfRoleChange), "3101");
        assert_eq!(code(AdminRuleViolation::SelfDeactivation), "3101");
        assert_eq!(code(AdminRuleViolation::SelfAppChange), "3101");
        assert_eq!(code(AdminRuleViolation::NoApp), "1001");
        assert_eq!(code(AdminRuleViolation::NoAppChange), "1001");
        assert_eq!(code(AdminRuleViolation::LastSuperAdmin), "3102");
        assert_eq!(code(AdminRuleViolation::LastAuditor), "3103");
        assert_eq!(code(AdminRuleViolation::ActorNotSuperAdmin), "2003");
        assert_eq!(code(AdminRuleViolation::TargetInactive), "3005");
        assert_eq!(code(AdminRuleViolation::TargetProvisioning), "3005");
        assert_eq!(code(AdminRuleViolation::AuditorNotExclusive), "1001");
        assert_eq!(IdentityError::NotFound.response_code().as_str(), "3001");
        let hr = |v: HrRuleViolation| IdentityError::HrRule(v).response_code().as_str();
        assert_eq!(hr(HrRuleViolation::SelfDeactivation), "3101");
        assert_eq!(hr(HrRuleViolation::LastActiveHr), "3105");
        assert_eq!(hr(HrRuleViolation::TargetInactive), "3005");
        assert_eq!(hr(HrRuleViolation::TargetProvisioning), "3005");
        assert_eq!(IdentityError::BadRequest.response_code().as_str(), "1003");
        assert_eq!(
            IdentityError::PayloadTooLarge.response_code().as_str(),
            "1005"
        );
        assert_eq!(
            IdentityError::UnsupportedMediaType.response_code().as_str(),
            "1004"
        );
        assert_eq!(hr(HrRuleViolation::TargetNotFound), "3001");
        assert_eq!(hr(HrRuleViolation::ActorNotActive), "2001");
        assert_eq!(hr(HrRuleViolation::ActorNotSuperAdmin), "2003");
        assert_eq!(hr(HrRuleViolation::LastSuperAdmin), "3134");
        assert_eq!(
            IdentityError::from(HrRuleViolation::RoleUnchanged)
                .response_code()
                .as_str(),
            "1001"
        );
        assert_eq!(
            IdentityError::IdentityProvider.response_code().as_str(),
            "4002"
        );
    }

    #[test]
    fn auditor_exclusivity_is_a_field_error_with_separation_of_duties_message() {
        let e = IdentityError::from(AdminRuleViolation::AuditorNotExclusive);
        let f = e.field_errors();
        assert_eq!(f.len(), 1);
        assert_eq!(
            f.first().map(|x| x.code.as_str()),
            Some("auditor_exclusive")
        );
        assert!(
            f.first()
                .is_some_and(|x| x.message.contains("Pemisahan tugas"))
        );
    }

    #[test]
    fn specific_codes_belong_to_module_01_and_match_http() {
        for c in [
            codes::SELF_ACTION_REJECTED,
            codes::LAST_SUPER_ADMIN,
            codes::LAST_AUDITOR,
            codes::LAST_ACTIVE_CORPORATE_HR,
        ] {
            assert!(c.as_str().starts_with("31"), "{}", c.as_str());
            assert_eq!(c.http_status().as_u16(), 409, "{}", c.as_str());
        }
    }
}
