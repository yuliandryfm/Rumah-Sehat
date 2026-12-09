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

/// Jenis job: email aplikasi ke HR korporat (CR-047 Paket 4). Antrean terpisah dari [`JOB_EMAIL`] karena tautannya ke
/// member area web, bukan aplikasi pasien: pekerjanya hanya berjalan bila tautan itu dikonfigurasi (KEPUTUSAN-1292).
pub const JOB_CORPORATE_EMAIL: &str = "notification_corporate_email";
/// Kunci payload email korporat: perusahaan pemilik kejadian (penerima wajib HR aktif perusahaan ini saat kirim).
pub(super) const KEY_CORPORATE_CLIENT: &str = "corporate_client_id";

/// Kejadian yang memicu email ke HR korporat (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorporateNotificationEvent {
    /// Invoice pesanan korporat terbit (US-1909 AC7, US-1906 AC2): dijadwalkan di transaksi yang menerbitkan invoice.
    InvoiceIssued,
    /// Pengajuan perubahan data legal perusahaan disetujui Verifikator (CR-054 P2 Bagian B, Q4).
    LegalChangeApproved,
    /// Pengajuan perubahan data legal perusahaan ditolak Verifikator (CR-054 P2 Bagian B, Q4).
    LegalChangeRejected,
    /// Super Admin HR ditetapkan Verifikator dari Back Office (CR-054 P2 Bagian B, Q3).
    SuperAdminAssigned,
    /// Alamat/telepon kantor diubah Super Admin HR (CR-054 P2 Bagian A, KEPUTUSAN-1618, TD-605).
    OfficeContactChanged,
}

impl CorporateNotificationEvent {
    /// Semua kejadian.
    pub const ALL: [Self; 5] = [
        Self::InvoiceIssued,
        Self::LegalChangeApproved,
        Self::LegalChangeRejected,
        Self::SuperAdminAssigned,
        Self::OfficeContactChanged,
    ];

    /// Kode tetap di payload dan kunci deduplikasi.
    pub fn code(self) -> &'static str {
        match self {
            Self::InvoiceIssued => "corporate_invoice_issued",
            Self::LegalChangeApproved => "corporate_legal_change_approved",
            Self::LegalChangeRejected => "corporate_legal_change_rejected",
            Self::SuperAdminAssigned => "corporate_super_admin_assigned",
            Self::OfficeContactChanged => "corporate_office_contact_changed",
        }
    }

    /// Kejadian untuk `code`; `None` bila tidak dikenal (termasuk kode kejadian pasien).
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    /// Templat email (teks DRAF, TD-420).
    pub(super) fn template(self) -> Notification {
        match self {
            Self::InvoiceIssued => catalog::corporate_invoice_issued(),
            Self::LegalChangeApproved => catalog::corporate_legal_change_decision(true),
            Self::LegalChangeRejected => catalog::corporate_legal_change_decision(false),
            Self::SuperAdminAssigned => catalog::corporate_super_admin_assigned(),
            Self::OfficeContactChanged => catalog::corporate_office_contact_changed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corporate_codes_roundtrip_and_never_overlap_patient_codes() {
        for e in CorporateNotificationEvent::ALL {
            assert_eq!(CorporateNotificationEvent::parse(e.code()), Some(e));
            assert_eq!(NotificationEvent::parse(e.code()), None);
        }
        for e in NotificationEvent::ALL {
            assert_eq!(CorporateNotificationEvent::parse(e.code()), None);
        }
        assert_eq!(
            CorporateNotificationEvent::InvoiceIssued.template(),
            catalog::corporate_invoice_issued()
        );
        assert_eq!(
            CorporateNotificationEvent::OfficeContactChanged.template(),
            catalog::corporate_office_contact_changed()
        );
        assert_ne!(JOB_CORPORATE_EMAIL, JOB_EMAIL);
    }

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
