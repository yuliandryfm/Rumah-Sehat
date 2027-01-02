//! Kejadian matriks EP-10 beserta kanalnya (email, di dalam aplikasi); murni, tanpa I/O.

use email_template::{Notification, catalog};

/// Jenis job: email notifikasi pasien.
pub const JOB_EMAIL: &str = "notification_email";
/// Kunci payload: kode kejadian.
pub(super) const KEY_EVENT: &str = "event";
/// Kunci payload: ID akun penerima.
pub(super) const KEY_ACCOUNT: &str = "account_id";
/// Kunci payload: ID entitas kejadian, hanya untuk kejadian yang isinya dibaca saat kirim
/// ([`NotificationEvent::carries_subject`]).
pub(super) const KEY_SUBJECT: &str = "subject_id";

/// Kejadian pasien yang memicu notifikasi (daftar tertutup). Kanal per kejadian mengikuti matriks EP-10 (PRD,
/// disesuaikan CR-007): [`Self::sends_email`] dan [`Self::shows_in_app`]. Kejadian matriks lain dipasang saat modul
/// sumbernya ada (pembayaran, pesanan, hasil lab, klaim).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEvent {
    /// Verifikasi identitas disetujui (US-201 AC2; matriks: email dan di dalam aplikasi).
    IdentityApproved,
    /// Verifikasi identitas ditolak (US-201 AC3/AC7; matriks: email dan di dalam aplikasi).
    IdentityRejected,
    /// Layanan Pelanggan membalas tiket keluhan pasien (US-1103 AC2 "pasien diberi tahu"). Kejadian ini tidak ada di
    /// matriks EP-10; kanal di dalam aplikasi saja sampai kanal email diputuskan pemilik produk (usulan keputusan
    /// US-1001 slice 3). Isi tanpa teks balasan (AB-73).
    ComplaintReplied,
    /// Petugas PDP menyelesaikan permintaan hak subjek data (US-1603 AC3; matriks "Permintaan hak subjek data
    /// ditanggapi": email dan di dalam aplikasi). Untuk permintaan akses/portabilitas, Selesai = salinan data pribadi
    /// siap diunduh (US-1604, KEPUTUSAN-1752), sehingga tidak ada kejadian "salinan siap" tersendiri.
    DataSubjectRequestCompleted,
    /// Petugas PDP menolak permintaan hak subjek data (US-1603 AC3; matriks: email dan di dalam aplikasi). Isi tanpa
    /// alasan atau teks tanggapan (dibaca di detail permintaan).
    DataSubjectRequestRejected,
    /// Pengingat jadwal layanan terjadwal "Terkonfirmasi" (US-1002 AC1; matriks "Pengingat jadwal (PB-08)": email dan
    /// di dalam aplikasi). Entitas = pesanan; isi tanpa nama layanan, rekanan, atau waktu (dibaca di detail pesanan).
    AppointmentReminder,
    /// Pengingat jadwal sesi konsultasi online "Terkonfirmasi" (US-1002 AC1 untuk konsultasi, TD-743(a); matriks
    /// "Pengingat jadwal (PB-08)": email dan di dalam aplikasi). Kejadian tersendiri karena sesi online tidak punya
    /// lokasi atau kode check-in, dan supaya aplikasi membuka detail pesanan konsultasi
    /// (`GET /patient/v1/consultation-bookings/{order_id}`). Entitas = pesanan; isi tanpa nama tenaga kesehatan,
    /// keluhan, atau waktu (AB-73).
    ConsultationReminder,
    /// Jadwal layanan korporat yang ditautkan peserta diubah Layanan Pelanggan (`[USER]` KEPUTUSAN-1791 "peserta diberi
    /// tahu"). Kejadian ini tidak ada di matriks EP-10; kanal mengikuti baris gangguan layanan terjadwal oleh rekanan
    /// ("Pesanan dibatalkan rekanan": email dan di dalam aplikasi). Entitas = pesanan korporat; isi tanpa waktu, lokasi,
    /// atau sebab (dibaca di layanan korporat di aplikasi).
    CorporateServiceRescheduled,
    /// Pembayaran pesanan berhasil dan bukti bayar (US-804 AC1; matriks EP-10 "Pembayaran berhasil dan bukti bayar":
    /// email dan di dalam aplikasi). Entitas = pesanan. Email memuat bukti pembayaran lengkap yang dibaca saat kirim
    /// (KEPUTUSAN-1806; nominal bukan data kesehatan, AB-73); notifikasi di dalam aplikasi tanpa isi (bukti dibuka dari
    /// detail pesanan).
    PaymentSucceeded,
    /// Jadwal pertama layanan korporat yang ditautkan peserta ditetapkan Layanan Pelanggan (US-1911 AC1; `[USER]`
    /// KEPUTUSAN-1809: peserta tertaut email + di dalam aplikasi, pola [`Self::CorporateServiceRescheduled`]). Entitas =
    /// pesanan korporat. Email memuat tanggal dan jam dalam zona waktu lokasi (AB-40) yang dibaca saat kirim, tanpa nama
    /// layanan (preseden US-1908); notifikasi di dalam aplikasi tanpa isi (jadwal dibuka dari layanan korporat di aplikasi).
    CorporateServiceScheduled,
    /// Sistem rekanan mencatat pasien "Check-in" di pendaftaran klinik/lab (US-404 AC1; `[USER]` KEPUTUSAN-1831: di
    /// dalam aplikasi saja, baris matriks EP-10 "Perubahan status lain"). Entitas = pesanan; isi tanpa nama layanan,
    /// rekanan, atau waktu (dibaca di detail pendaftaran).
    RegistrationCheckedIn,
    /// Pendaftaran klinik/lab "Selesai", oleh sistem rekanan atau oleh sistem di akhir hari kalender rekanan (US-404
    /// AC2; KEPUTUSAN-1831: di dalam aplikasi saja). Entitas = pesanan.
    RegistrationCompleted,
    /// Pendaftaran klinik/lab "Pasien tidak hadir" oleh sistem: pesanan ditutup tanpa refund (US-404 AC3, RF-03,
    /// KEPUTUSAN-1827; KEPUTUSAN-1831: di dalam aplikasi saja). Entitas = pesanan.
    RegistrationNoShow,
    /// Sesi konsultasi online "Pasien tidak hadir" oleh sistem: tenaga kesehatan sudah bergabung tetapi pasien belum
    /// bergabung sampai batas PB-02 (atau akhir sesi), pesanan ditutup tanpa refund (US-307 AC2, RF-03). Di dalam
    /// aplikasi saja, sama dengan [`Self::RegistrationNoShow`] (baris matriks EP-10 "Perubahan status lain"). Kejadian
    /// tersendiri supaya aplikasi membuka detail pesanan konsultasi. Entitas = pesanan; isi tanpa nama tenaga kesehatan,
    /// keluhan, atau waktu (AB-73).
    ConsultationPatientNoShow,
    /// Lab rekanan mengirim hasil lab baru untuk pendaftaran lab (US-901 AC2; matriks EP-10 "Hasil lab tersedia atau
    /// dikoreksi": email dan di dalam aplikasi). Penerima = akun pemilik pesanan (juga untuk anggota keluarga). Entitas =
    /// hasil lab; isi tanpa nama pemeriksaan, nilai, atau rekanan (AB-73).
    LabResultAvailable,
    /// Lab rekanan mengoreksi hasil lab (versi baru; US-901 AC3; baris matriks yang sama). Entitas = hasil lab; isi tanpa
    /// alasan koreksi.
    LabResultCorrected,
    /// Refund pasien dibuat otomatis, misalnya saat pasien membatalkan pesanan terbayar (US-806 AC1 "pasien diberi tahu",
    /// TD-1801; matriks EP-10 "Pesanan dibatalkan rekanan, tenaga kesehatan tidak hadir, refund dibuat": email dan di
    /// dalam aplikasi). Entitas = pesanan; isi tanpa nominal, nama layanan, atau rekanan (dibaca di detail pesanan).
    RefundCreated,
    /// Refund pasien dikonfirmasi berhasil oleh penyedia (US-808, TD-1603; matriks EP-10 "Klaim diputuskan, refund
    /// berhasil atau gagal": email dan di dalam aplikasi). Entitas = pesanan; isi tanpa nominal, nama layanan, atau
    /// rekanan (dibaca di detail pesanan).
    RefundSucceeded,
    /// Refund pasien gagal dieksekusi dan masuk antrean Keuangan (US-808 AC2, AB-32, TD-1603; baris matriks yang sama).
    /// Pasien diberi tahu bahwa refund sedang ditangani Ruang Sehat, tanpa kode galat penyedia. Entitas = pesanan.
    RefundFailed,
    /// Klaim refund pasien ditolak Layanan Pelanggan atau Super Admin (US-807 AC4; matriks EP-10 "Klaim diputuskan":
    /// email dan di dalam aplikasi). Entitas = klaim; alasan hanya di detail klaim di aplikasi (tidak di email, AB-73).
    RefundClaimRejected,
}

impl NotificationEvent {
    /// Semua kejadian.
    pub const ALL: [Self; 20] = [
        Self::IdentityApproved,
        Self::IdentityRejected,
        Self::ComplaintReplied,
        Self::DataSubjectRequestCompleted,
        Self::DataSubjectRequestRejected,
        Self::AppointmentReminder,
        Self::ConsultationReminder,
        Self::CorporateServiceRescheduled,
        Self::PaymentSucceeded,
        Self::CorporateServiceScheduled,
        Self::RegistrationCheckedIn,
        Self::RegistrationCompleted,
        Self::RegistrationNoShow,
        Self::ConsultationPatientNoShow,
        Self::LabResultAvailable,
        Self::LabResultCorrected,
        Self::RefundCreated,
        Self::RefundSucceeded,
        Self::RefundFailed,
        Self::RefundClaimRejected,
    ];

    /// Kode tetap di payload, kunci deduplikasi, dan kolom `event_type`/`template_code` kotak notifikasi.
    pub fn code(self) -> &'static str {
        match self {
            Self::IdentityApproved => "identity_approved",
            Self::IdentityRejected => "identity_rejected",
            Self::ComplaintReplied => "complaint_replied",
            Self::DataSubjectRequestCompleted => "data_subject_request_completed",
            Self::DataSubjectRequestRejected => "data_subject_request_rejected",
            Self::AppointmentReminder => "appointment_reminder",
            Self::ConsultationReminder => "consultation_reminder",
            Self::CorporateServiceRescheduled => "corporate_service_rescheduled",
            Self::PaymentSucceeded => "payment_succeeded",
            Self::CorporateServiceScheduled => "corporate_service_scheduled",
            Self::RegistrationCheckedIn => "registration_checked_in",
            Self::RegistrationCompleted => "registration_completed",
            Self::RegistrationNoShow => "registration_no_show",
            Self::ConsultationPatientNoShow => "consultation_patient_no_show",
            Self::LabResultAvailable => "lab_result_available",
            Self::LabResultCorrected => "lab_result_corrected",
            Self::RefundCreated => "refund_created",
            Self::RefundSucceeded => "refund_succeeded",
            Self::RefundFailed => "refund_failed",
            Self::RefundClaimRejected => "refund_claim_rejected",
        }
    }

    /// Kejadian untuk `code`; `None` bila tidak dikenal.
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    /// Kanal email menurut matriks EP-10.
    pub(super) fn sends_email(self) -> bool {
        match self {
            Self::IdentityApproved
            | Self::IdentityRejected
            | Self::DataSubjectRequestCompleted
            | Self::DataSubjectRequestRejected
            | Self::AppointmentReminder
            | Self::ConsultationReminder
            | Self::CorporateServiceRescheduled
            | Self::PaymentSucceeded
            | Self::CorporateServiceScheduled
            | Self::LabResultAvailable
            | Self::LabResultCorrected
            | Self::RefundCreated
            | Self::RefundSucceeded
            | Self::RefundFailed
            | Self::RefundClaimRejected => true,
            Self::ComplaintReplied
            | Self::RegistrationCheckedIn
            | Self::RegistrationCompleted
            | Self::RegistrationNoShow
            | Self::ConsultationPatientNoShow => false,
        }
    }

    /// Kanal di dalam aplikasi menurut matriks EP-10 (CR-007: setiap kejadian pasien tampil di kotak notifikasi).
    pub(super) fn shows_in_app(self) -> bool {
        match self {
            Self::IdentityApproved
            | Self::IdentityRejected
            | Self::ComplaintReplied
            | Self::DataSubjectRequestCompleted
            | Self::DataSubjectRequestRejected
            | Self::AppointmentReminder
            | Self::ConsultationReminder
            | Self::CorporateServiceRescheduled
            | Self::PaymentSucceeded
            | Self::CorporateServiceScheduled
            | Self::RegistrationCheckedIn
            | Self::RegistrationCompleted
            | Self::RegistrationNoShow
            | Self::ConsultationPatientNoShow
            | Self::LabResultAvailable
            | Self::LabResultCorrected
            | Self::RefundCreated
            | Self::RefundSucceeded
            | Self::RefundFailed
            | Self::RefundClaimRejected => true,
        }
    }

    /// Email kejadian ini memuat isi yang dibaca saat kirim dari entitas kejadian, sehingga payload job membawa ID
    /// entitas ([`KEY_SUBJECT`]). Kejadian lain: payload persis kode kejadian dan ID akun.
    pub(super) fn carries_subject(self) -> bool {
        matches!(
            self,
            Self::PaymentSucceeded | Self::CorporateServiceScheduled
        )
    }

    /// Jenis entitas tujuan saat notifikasi diketuk (`target_type`); ID-nya = entitas kejadian.
    pub(super) fn target_type(self) -> &'static str {
        match self {
            Self::IdentityApproved | Self::IdentityRejected => "identity_verification_request",
            Self::ComplaintReplied => "complaint_ticket",
            Self::DataSubjectRequestCompleted | Self::DataSubjectRequestRejected => {
                "data_subject_request"
            }
            Self::AppointmentReminder
            | Self::ConsultationReminder
            | Self::PaymentSucceeded
            | Self::RegistrationCheckedIn
            | Self::RegistrationCompleted
            | Self::RegistrationNoShow
            | Self::ConsultationPatientNoShow
            | Self::RefundCreated
            | Self::RefundSucceeded
            | Self::RefundFailed => "patient_order",
            Self::CorporateServiceRescheduled | Self::CorporateServiceScheduled => {
                "corporate_service"
            }
            Self::LabResultAvailable | Self::LabResultCorrected => "lab_result",
            Self::RefundClaimRejected => "refund_claim",
        }
    }

    /// Templat email (teks DRAF, TD-135); `None` untuk kejadian tanpa kanal email.
    pub(super) fn template(self) -> Option<Notification> {
        match self {
            Self::IdentityApproved => Some(catalog::identity_decision(true)),
            Self::IdentityRejected => Some(catalog::identity_decision(false)),
            Self::ComplaintReplied
            | Self::RegistrationCheckedIn
            | Self::RegistrationCompleted
            | Self::RegistrationNoShow
            | Self::ConsultationPatientNoShow => None,
            Self::DataSubjectRequestCompleted => Some(catalog::data_subject_request_decision(true)),
            Self::DataSubjectRequestRejected => Some(catalog::data_subject_request_decision(false)),
            Self::AppointmentReminder => Some(catalog::appointment_reminder()),
            Self::ConsultationReminder => Some(catalog::consultation_reminder()),
            Self::CorporateServiceRescheduled => Some(catalog::corporate_service_rescheduled()),
            Self::PaymentSucceeded => Some(catalog::payment_succeeded()),
            Self::CorporateServiceScheduled => Some(catalog::corporate_service_scheduled()),
            Self::LabResultAvailable => Some(catalog::lab_result_available(false)),
            Self::LabResultCorrected => Some(catalog::lab_result_available(true)),
            Self::RefundCreated => Some(catalog::refund_created()),
            Self::RefundSucceeded => Some(catalog::refund_outcome(true)),
            Self::RefundFailed => Some(catalog::refund_outcome(false)),
            Self::RefundClaimRejected => Some(catalog::refund_claim_rejected()),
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
    /// Peran Super Admin HR anggota Tim HR diubah Super Admin HR (dijadikan, dicabut, atau mundur; CR-054, TD-605 sisa,
    /// KEPUTUSAN-1970): dijadwalkan di transaksi ubah peran, subjek dedupe = baris riwayat peran.
    MemberRoleChanged,
    /// Invoice korporat Lunas lewat payment gateway (CR-057 Paket 3, US-1922 AC1): dijadwalkan di transaksi pelunasan.
    InvoicePaid,
    /// Pesanan korporat Ditutup manual setelah persetujuan orang kedua (US-1925 AC6): dijadwalkan di transaksi
    /// persetujuan. Tanpa nominal dan tanpa alasan internal Keuangan.
    OrderClosedManually,
    /// Jadwal pesanan korporat Terjadwal diubah Layanan Pelanggan (`[USER]` KEPUTUSAN-1791 "HR diberi tahu"): dijadwalkan
    /// di transaksi perubahan jadwal. Tanpa jadwal, lokasi, dan sebab perubahan.
    OrderRescheduled,
    /// Jadwal pertama pesanan korporat ditetapkan Layanan Pelanggan setelah Lunas (US-1911 AC1; `[USER]`
    /// KEPUTUSAN-1809): dijadwalkan di transaksi penetapan jadwal. Email memuat layanan serta tanggal dan jam dalam zona
    /// waktu lokasi (AB-40) yang dibaca saat kirim; tanpa nominal dan catatan internal.
    OrderScheduled,
}

impl CorporateNotificationEvent {
    /// Semua kejadian.
    pub const ALL: [Self; 10] = [
        Self::InvoiceIssued,
        Self::InvoicePaid,
        Self::LegalChangeApproved,
        Self::LegalChangeRejected,
        Self::SuperAdminAssigned,
        Self::OfficeContactChanged,
        Self::MemberRoleChanged,
        Self::OrderClosedManually,
        Self::OrderRescheduled,
        Self::OrderScheduled,
    ];

    /// Kode tetap di payload dan kunci deduplikasi.
    pub fn code(self) -> &'static str {
        match self {
            Self::InvoiceIssued => "corporate_invoice_issued",
            Self::LegalChangeApproved => "corporate_legal_change_approved",
            Self::LegalChangeRejected => "corporate_legal_change_rejected",
            Self::SuperAdminAssigned => "corporate_super_admin_assigned",
            Self::OfficeContactChanged => "corporate_office_contact_changed",
            Self::MemberRoleChanged => "corporate_member_role_changed",
            Self::InvoicePaid => "corporate_invoice_paid",
            Self::OrderClosedManually => "corporate_order_closed_manually",
            Self::OrderRescheduled => "corporate_order_rescheduled",
            Self::OrderScheduled => "corporate_order_scheduled",
        }
    }

    /// Kejadian untuk `code`; `None` bila tidak dikenal (termasuk kode kejadian pasien).
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    /// Email kejadian ini memuat isi yang dibaca saat kirim dari pesanan (jadwal), sehingga payload job membawa ID
    /// pesanan ([`KEY_SUBJECT`]). Kejadian lain: payload persis kode kejadian, ID akun, dan ID perusahaan.
    pub(super) fn carries_subject(self) -> bool {
        matches!(self, Self::OrderScheduled)
    }

    /// Templat email (teks DRAF, TD-420).
    pub(super) fn template(self) -> Notification {
        match self {
            Self::InvoiceIssued => catalog::corporate_invoice_issued(),
            Self::LegalChangeApproved => catalog::corporate_legal_change_decision(true),
            Self::LegalChangeRejected => catalog::corporate_legal_change_decision(false),
            Self::SuperAdminAssigned => catalog::corporate_super_admin_assigned(),
            Self::OfficeContactChanged => catalog::corporate_office_contact_changed(),
            Self::MemberRoleChanged => catalog::corporate_member_role_changed(),
            Self::InvoicePaid => catalog::corporate_invoice_paid(),
            Self::OrderClosedManually => catalog::corporate_order_closed_manually(),
            Self::OrderRescheduled => catalog::corporate_order_rescheduled(),
            Self::OrderScheduled => catalog::corporate_order_scheduled(),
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
        assert_eq!(
            CorporateNotificationEvent::MemberRoleChanged.template(),
            catalog::corporate_member_role_changed()
        );
        assert!(!CorporateNotificationEvent::MemberRoleChanged.carries_subject());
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
            Some(catalog::identity_decision(true))
        );
        assert_eq!(
            NotificationEvent::IdentityRejected.template(),
            Some(catalog::identity_decision(false))
        );
    }

    // trace: US-1001 AC1 (matriks EP-10), CR-007 (setiap kejadian pasien di dalam aplikasi)
    #[test]
    fn channels_follow_the_matrix_and_email_needs_a_template() {
        for e in NotificationEvent::ALL {
            assert!(e.shows_in_app(), "{e:?}");
            assert_eq!(e.sends_email(), e.template().is_some(), "{e:?}");
            let t = e.target_type();
            assert!(!t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        }
        assert!(NotificationEvent::IdentityApproved.sends_email());
        assert!(NotificationEvent::IdentityRejected.sends_email());
        assert!(!NotificationEvent::ComplaintReplied.sends_email());
        assert!(NotificationEvent::DataSubjectRequestCompleted.sends_email());
        assert!(NotificationEvent::DataSubjectRequestRejected.sends_email());
    }

    // trace: TD-1801, US-806 AC1 ("pasien diberi tahu" saat refund dibuat), matriks EP-10 "refund dibuat" (email dan di
    // dalam aplikasi), KEPUTUSAN-2884 (tujuan pesanan; templat sendiri, berbeda dari berhasil/gagal)
    #[test]
    fn refund_created_is_sent_by_email_and_in_app_and_opens_the_order() {
        let e = NotificationEvent::RefundCreated;
        assert!(e.sends_email() && e.shows_in_app());
        assert_eq!(e.code(), "refund_created");
        assert_eq!(e.target_type(), "patient_order");
        assert!(!e.carries_subject());
        assert_eq!(e.template(), Some(catalog::refund_created()));
        assert_ne!(e.template(), NotificationEvent::RefundSucceeded.template());
        assert_ne!(e.template(), NotificationEvent::RefundFailed.template());
    }

    // trace: US-807 AC4 (pasien diberi tahu penolakan klaim; alasan dibaca di detail klaim), matriks EP-10 "Klaim
    // diputuskan" (email dan di dalam aplikasi), AB-73 (alasan tidak di email)
    #[test]
    fn refund_claim_rejected_is_sent_by_email_and_in_app_and_opens_the_claim() {
        let e = NotificationEvent::RefundClaimRejected;
        assert!(e.sends_email() && e.shows_in_app());
        assert_eq!(e.code(), "refund_claim_rejected");
        assert_eq!(NotificationEvent::parse("refund_claim_rejected"), Some(e));
        assert_eq!(e.target_type(), "refund_claim");
        assert!(!e.carries_subject());
        assert_eq!(e.template(), Some(catalog::refund_claim_rejected()));
    }

    // trace: US-1603 AC3 (tanggapan lewat email dan aplikasi), matriks EP-10 "Permintaan hak subjek data ditanggapi"
    #[test]
    fn data_subject_request_events_use_their_own_templates_and_target() {
        assert_eq!(
            NotificationEvent::DataSubjectRequestCompleted.template(),
            Some(catalog::data_subject_request_decision(true))
        );
        assert_eq!(
            NotificationEvent::DataSubjectRequestRejected.template(),
            Some(catalog::data_subject_request_decision(false))
        );
        for e in [
            NotificationEvent::DataSubjectRequestCompleted,
            NotificationEvent::DataSubjectRequestRejected,
        ] {
            assert_eq!(e.target_type(), "data_subject_request");
            assert!(e.code().len() <= 64);
        }
    }

    // trace: KEPUTUSAN-1791 (HR dan peserta tertaut diberi tahu perubahan jadwal pesanan korporat)
    #[test]
    fn reschedule_events_use_their_own_templates_and_target_the_corporate_service() {
        let e = NotificationEvent::CorporateServiceRescheduled;
        assert!(e.sends_email() && e.shows_in_app());
        assert_eq!(e.template(), Some(catalog::corporate_service_rescheduled()));
        assert_eq!(e.target_type(), "corporate_service");
        assert_eq!(
            CorporateNotificationEvent::OrderRescheduled.template(),
            catalog::corporate_order_rescheduled()
        );
        assert_eq!(
            CorporateNotificationEvent::parse("corporate_order_rescheduled"),
            Some(CorporateNotificationEvent::OrderRescheduled)
        );
    }

    // trace: US-804 AC1, matriks EP-10 "Pembayaran berhasil dan bukti bayar" (email dan di dalam aplikasi; tujuan =
    // pesanan; hanya kejadian ini membawa ID entitas di payload)
    #[test]
    fn payment_succeeded_uses_email_and_inbox_and_carries_the_order() {
        let e = NotificationEvent::PaymentSucceeded;
        assert!(e.sends_email() && e.shows_in_app() && e.carries_subject());
        assert_eq!(e.template(), Some(catalog::payment_succeeded()));
        assert_eq!(e.target_type(), "patient_order");
        assert_eq!(NotificationEvent::parse("payment_succeeded"), Some(e));
        for other in NotificationEvent::ALL.into_iter().filter(|x| {
            !matches!(
                x,
                NotificationEvent::PaymentSucceeded | NotificationEvent::CorporateServiceScheduled
            )
        }) {
            assert!(!other.carries_subject(), "{other:?}");
        }
    }

    // trace: US-1911 AC1, KEPUTUSAN-1809 (jadwal pertama: HR email, peserta tertaut email + di dalam aplikasi; isi
    // jadwal dibaca saat kirim sehingga payload membawa ID pesanan)
    #[test]
    fn first_schedule_events_carry_the_order_and_use_their_own_templates() {
        let e = NotificationEvent::CorporateServiceScheduled;
        assert!(e.sends_email() && e.shows_in_app() && e.carries_subject());
        assert_eq!(e.template(), Some(catalog::corporate_service_scheduled()));
        assert_eq!(e.target_type(), "corporate_service");
        assert_eq!(
            NotificationEvent::parse("corporate_service_scheduled"),
            Some(e)
        );
        let h = CorporateNotificationEvent::OrderScheduled;
        assert!(h.carries_subject());
        assert_eq!(h.template(), catalog::corporate_order_scheduled());
        assert_eq!(
            CorporateNotificationEvent::parse("corporate_order_scheduled"),
            Some(h)
        );
        for other in CorporateNotificationEvent::ALL
            .into_iter()
            .filter(|x| *x != h)
        {
            assert!(!other.carries_subject(), "{other:?}");
        }
    }

    // trace: US-404 AC1-AC3, KEPUTUSAN-1831 (Check-in, Selesai, Pasien tidak hadir: di dalam aplikasi saja, baris
    // matriks EP-10 "Perubahan status lain"; tujuan = pesanan; tanpa ID entitas di payload karena tanpa email)
    #[test]
    fn registration_attendance_events_are_in_app_only_and_target_the_order() {
        for (e, c) in [
            (
                NotificationEvent::RegistrationCheckedIn,
                "registration_checked_in",
            ),
            (
                NotificationEvent::RegistrationCompleted,
                "registration_completed",
            ),
            (
                NotificationEvent::RegistrationNoShow,
                "registration_no_show",
            ),
            // US-307 AC2 (konsultasi): baris matriks yang sama, kode sendiri.
            (
                NotificationEvent::ConsultationPatientNoShow,
                "consultation_patient_no_show",
            ),
        ] {
            assert!(
                e.shows_in_app() && !e.sends_email() && !e.carries_subject(),
                "{e:?}"
            );
            assert_eq!(e.template(), None);
            assert_eq!(e.target_type(), "patient_order");
            assert_eq!(e.code(), c);
            assert_eq!(NotificationEvent::parse(c), Some(e));
        }
    }

    // trace: US-901 AC2, AC3 (matriks EP-10 "Hasil lab tersedia atau dikoreksi": email dan di dalam aplikasi; tujuan =
    // hasil lab; tanpa ID entitas di payload karena email tanpa isi yang dibaca saat kirim)
    #[test]
    fn lab_result_events_use_email_and_inbox_and_target_the_result() {
        for (e, c, corrected) in [
            (
                NotificationEvent::LabResultAvailable,
                "lab_result_available",
                false,
            ),
            (
                NotificationEvent::LabResultCorrected,
                "lab_result_corrected",
                true,
            ),
        ] {
            assert!(
                e.sends_email() && e.shows_in_app() && !e.carries_subject(),
                "{e:?}"
            );
            assert_eq!(e.template(), Some(catalog::lab_result_available(corrected)));
            assert_eq!(e.target_type(), "lab_result");
            assert_eq!(e.code(), c);
            assert_eq!(NotificationEvent::parse(c), Some(e));
        }
    }

    // trace: US-1002 AC1 (matriks EP-10 "Pengingat jadwal (PB-08)": email dan di dalam aplikasi; tujuan = pesanan)
    #[test]
    fn appointment_reminder_uses_email_and_inbox_and_targets_the_order() {
        let e = NotificationEvent::AppointmentReminder;
        assert!(e.sends_email() && e.shows_in_app());
        assert_eq!(e.template(), Some(catalog::appointment_reminder()));
        assert_eq!(e.target_type(), "patient_order");
        assert_eq!(NotificationEvent::parse("appointment_reminder"), Some(e));
    }

    // trace: US-1002 AC1 untuk konsultasi (TD-743(a)): kanal sama dengan pengingat layanan, templat sendiri tanpa
    // lokasi/check-in, tujuan = pesanan
    #[test]
    fn consultation_reminder_uses_email_and_inbox_with_its_own_template() {
        let e = NotificationEvent::ConsultationReminder;
        assert!(e.sends_email() && e.shows_in_app() && !e.carries_subject());
        assert_eq!(e.template(), Some(catalog::consultation_reminder()));
        assert_ne!(
            e.template(),
            NotificationEvent::AppointmentReminder.template()
        );
        assert_eq!(e.target_type(), "patient_order");
        assert_eq!(e.code(), "consultation_reminder");
        assert_eq!(NotificationEvent::parse("consultation_reminder"), Some(e));
    }
}
