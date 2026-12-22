//! Blok rincian pemberian sub-peran sensitif di email pemberitahuan admin Ruang Sehat (US-208 AC8, US-1003 bagian
//! admin, UP-76 d-2, KEPUTUSAN-220): siapa memberi, kepada siapa, sub-peran apa, dan kapan.
//!
//! Pola sama dengan blok jadwal ([`crate::ServiceSchedule`]): label konstanta, nilai dinamis bertipe sempit yang
//! divalidasi saat dibentuk (pihak = nama dan email akun admin tanpa karakter kontrol dengan batas panjang, sub-peran
//! dari daftar tertutup, waktu dari komponen angka WIB), lalu di-escape saat dirender. Tanpa password, kode faktor
//! kedua, tautan undangan, NIK staf, atau alasan.

use crate::escape::clean_text;
use crate::schedule::ScheduleTime;
use crate::types::TemplateError;
use std::fmt;

/// Judul blok rincian.
pub(crate) const ROLE_GRANT_HEADING: &str = "Rincian pemberian";
/// Label baris.
pub(crate) const LABEL_GRANTED_BY: &str = "Diberikan oleh";
pub(crate) const LABEL_GRANTED_TO: &str = "Diberikan kepada";
pub(crate) const LABEL_SUB_ROLE: &str = "Sub-peran";
pub(crate) const LABEL_GRANTED_AT: &str = "Waktu";
/// Pemberi bila sub-peran diberikan perintah bootstrap (US-208 AC4, aktor "sistem (bootstrap)").
pub(crate) const SYSTEM_GRANTOR: &str = "Sistem (bootstrap)";

/// Sub-peran sensitif yang pemberiannya diberitahukan (US-208 AC8; daftar tertutup, sama dengan
/// `identity::api::is_sensitive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitiveSubRole {
    /// Super Admin.
    SuperAdmin,
    /// Auditor.
    Auditor,
    /// Verifikator.
    Verifier,
    /// Keuangan.
    Finance,
    /// Petugas PDP.
    PrivacyOfficer,
}

impl SensitiveSubRole {
    /// Label tampilan (sama dengan layar Kelola admin).
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::SuperAdmin => "Super Admin",
            Self::Auditor => "Auditor",
            Self::Verifier => "Verifikator",
            Self::Finance => "Keuangan",
            Self::PrivacyOfficer => "Petugas PDP",
        }
    }
}

/// Satu pihak (akun admin): nama dan email. Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct GrantParty {
    name: String,
    email: String,
}

impl GrantParty {
    /// Panjang maksimal nama (karakter; sama dengan batas nama lengkap admin).
    pub const MAX_NAME_CHARS: usize = 200;
    /// Panjang maksimal email (karakter; sama dengan batas email admin).
    pub const MAX_EMAIL_CHARS: usize = 254;

    /// Pihak dari nilai yang dibaca saat kirim. Nama atau email kosong/terlalu panjang setelah karakter kontrol dibuang,
    /// atau email tanpa `@` = [`TemplateError::InvalidRoleGrant`] (gagal-tertutup).
    pub fn new(name: &str, email: &str) -> Result<Self, TemplateError> {
        let name = clean_text(name);
        let email = clean_text(email);
        let ok = !name.is_empty()
            && name.chars().count() <= Self::MAX_NAME_CHARS
            && email.chars().count() <= Self::MAX_EMAIL_CHARS
            && email.contains('@')
            && !email.chars().any(char::is_whitespace);
        if ok {
            Ok(Self { name, email })
        } else {
            Err(TemplateError::InvalidRoleGrant)
        }
    }

    fn text(&self) -> String {
        format!("{} ({})", self.name, self.email)
    }
}

impl fmt::Debug for GrantParty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GrantParty(..)")
    }
}

/// Rincian pemberian sub-peran sensitif bervalidasi. Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct RoleGrantNotice {
    /// `None` = diberikan perintah bootstrap (aktor sistem).
    granted_by: Option<GrantParty>,
    granted_to: GrantParty,
    sub_role: SensitiveSubRole,
    granted_at: ScheduleTime,
}

impl RoleGrantNotice {
    /// Rincian dari nilai yang dibaca saat kirim; `granted_by = None` bila pemberinya sistem (bootstrap).
    pub fn new(
        granted_by: Option<GrantParty>,
        granted_to: GrantParty,
        sub_role: SensitiveSubRole,
        granted_at: ScheduleTime,
    ) -> Self {
        Self {
            granted_by,
            granted_to,
            sub_role,
            granted_at,
        }
    }

    /// Baris blok (label konstanta, nilai teks).
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                LABEL_GRANTED_BY,
                self.granted_by
                    .as_ref()
                    .map_or_else(|| SYSTEM_GRANTOR.to_owned(), GrantParty::text),
            ),
            (LABEL_GRANTED_TO, self.granted_to.text()),
            (LABEL_SUB_ROLE, self.sub_role.label().to_owned()),
            (LABEL_GRANTED_AT, self.granted_at.text()),
        ]
    }
}

impl fmt::Debug for RoleGrantNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RoleGrantNotice(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::ScheduleZone;

    fn at() -> ScheduleTime {
        ScheduleTime::new(2026, 12, 21, 9, 5, ScheduleZone::Wib).unwrap_or_else(|_| unreachable!())
    }

    #[test]
    fn parties_are_cleaned_and_validated() {
        let p = GrantParty::new(" Rina\r\nAdmin ", " rina@example.test ")
            .unwrap_or_else(|_| unreachable!());
        assert_eq!(p.text(), "RinaAdmin (rina@example.test)");
        let long_name = "a".repeat(GrantParty::MAX_NAME_CHARS + 1);
        let long_mail = format!("{}@example.test", "a".repeat(GrantParty::MAX_EMAIL_CHARS));
        for (name, email) in [
            ("", "a@example.test"),
            (" \r\n ", "a@example.test"),
            (long_name.as_str(), "a@example.test"),
            ("Rina", ""),
            ("Rina", "bukan-email"),
            ("Rina", "a b@example.test"),
            ("Rina", long_mail.as_str()),
        ] {
            assert_eq!(
                GrantParty::new(name, email),
                Err(TemplateError::InvalidRoleGrant),
                "{name}|{email}"
            );
        }
        assert_eq!(format!("{p:?}"), "GrantParty(..)");
    }

    #[test]
    fn rows_name_grantor_grantee_role_and_time() {
        let by = GrantParty::new("Sari Superadmin", "sari@example.test")
            .unwrap_or_else(|_| unreachable!());
        let to = GrantParty::new("Budi Keuangan", "budi@example.test")
            .unwrap_or_else(|_| unreachable!());
        let n = RoleGrantNotice::new(Some(by), to.clone(), SensitiveSubRole::Finance, at());
        assert_eq!(
            n.rows(),
            vec![
                (
                    LABEL_GRANTED_BY,
                    "Sari Superadmin (sari@example.test)".to_owned()
                ),
                (
                    LABEL_GRANTED_TO,
                    "Budi Keuangan (budi@example.test)".to_owned()
                ),
                (LABEL_SUB_ROLE, "Keuangan".to_owned()),
                (LABEL_GRANTED_AT, "21 Desember 2026 09.05 WIB".to_owned()),
            ]
        );
        let system = RoleGrantNotice::new(None, to, SensitiveSubRole::SuperAdmin, at());
        assert_eq!(
            system.rows().first().map(|r| r.1.as_str()),
            Some(SYSTEM_GRANTOR)
        );
        assert_eq!(format!("{system:?}"), "RoleGrantNotice(..)");
        for (r, l) in [
            (SensitiveSubRole::SuperAdmin, "Super Admin"),
            (SensitiveSubRole::Auditor, "Auditor"),
            (SensitiveSubRole::Verifier, "Verifikator"),
            (SensitiveSubRole::Finance, "Keuangan"),
            (SensitiveSubRole::PrivacyOfficer, "Petugas PDP"),
        ] {
            assert_eq!(r.label(), l);
        }
    }
}
