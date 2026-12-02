//! Kejadian matriks EP-10 yang dikirim lewat email; murni, tanpa I/O.

use email_template::{Notification, catalog};

/// Jenis job: email notifikasi pasien.
pub const JOB_EMAIL: &str = "notification_email";
/// Kunci payload: kode kejadian.
pub(super) const KEY_EVENT: &str = "event";
/// Kunci payload: ID akun penerima.
pub(super) const KEY_ACCOUNT: &str = "account_id";

/// Kejadian yang memicu notifikasi (daftar tertutup). Kejadian lain matriks EP-10 menyusul di slice 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEvent {
    /// Verifikasi identitas disetujui (US-201 AC2).
    IdentityApproved,
    /// Verifikasi identitas ditolak (US-201).
    IdentityRejected,
}

impl NotificationEvent {
    /// Semua kejadian.
    pub const ALL: [Self; 2] = [Self::IdentityApproved, Self::IdentityRejected];

    /// Kode tetap di payload dan kunci deduplikasi.
    pub fn code(self) -> &'static str {
        match self {
            Self::IdentityApproved => "identity_approved",
            Self::IdentityRejected => "identity_rejected",
        }
    }

    /// Kejadian untuk `code`; `None` bila tidak dikenal.
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    /// Templat email (teks DRAF, TD-135).
    pub(super) fn template(self) -> Notification {
        match self {
            Self::IdentityApproved => catalog::identity_decision(true),
            Self::IdentityRejected => catalog::identity_decision(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_roundtrip_and_unknown_is_rejected() {
        for e in NotificationEvent::ALL {
            assert_eq!(NotificationEvent::parse(e.code()), Some(e));
        }
        for bad in ["", "identity", "IDENTITY_APPROVED", "identity_approved "] {
            assert_eq!(NotificationEvent::parse(bad), None);
        }
    }

    #[test]
    fn each_event_has_its_own_template() {
        assert_eq!(
            NotificationEvent::IdentityApproved.template(),
            catalog::identity_decision(true)
        );
        assert_eq!(
            NotificationEvent::IdentityRejected.template(),
            catalog::identity_decision(false)
        );
    }
}
