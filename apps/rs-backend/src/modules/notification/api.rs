//! Antarmuka publik modul `notification`.
//!
//! - [`notify_patient`]: dipanggil use case modul bisnis di dalam transaksinya sendiri, setelah kejadian di matriks
//!   EP-10; menulis setiap kanal kejadian itu (email lewat [`enqueue`], notifikasi di dalam aplikasi).
//! - [`enqueue`]: email saja (dipakai [`notify_patient`]).
//! - [`NotificationJobs`]: pekerja email (`rs-backend worker`), dengan [`MailSender`], [`RecipientDirectory`], dan
//!   [`PaymentReceiptSource`] (bukti pembayaran di email pembayaran berhasil, US-804 AC1).
//! - [`enqueue_corporate`] dan [`CorporateNotificationJobs`]: email aplikasi ke HR korporat (CR-047 Paket 4), antrean
//!   [`JOB_CORPORATE_EMAIL`] dengan [`CorporateRecipientDirectory`].
//! - [`enqueue_admin`] dan [`AdminNotificationJobs`]: email ke admin Ruang Sehat (US-1003 bagian admin, US-208 AC8),
//!   antrean [`JOB_ADMIN_EMAIL`] dengan [`AdminRecipientDirectory`].
//! - [`notify_practitioner`] dan [`PractitionerNotificationJobs`]: email dan notifikasi di dalam aplikasi untuk tenaga
//!   kesehatan (US-1003, TD-1003), antrean [`JOB_PRACTITIONER_EMAIL`] dengan [`PractitionerRecipientDirectory`].
//! - [`inbox_for_data_export`]: seluruh kotak notifikasi satu akun untuk salinan data pribadi (US-1604 AC1, TD-1420).

pub use super::admin::{
    AdminEnqueueReport, AdminNotificationEvent, AdminNotificationJobs, JOB_ADMIN_EMAIL,
    admin_worker_config, enqueue_admin,
};
pub use super::domain::{
    CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, NotificationEvent,
};
/// Kotak notifikasi untuk salinan data pribadi pasien (US-1604 AC1, TD-1420).
pub use super::inbox::{InboxExportEntry, InboxExportError, inbox_for_data_export};
pub use super::jobs::{
    CorporateNotificationJobs, NotificationJobs, corporate_worker_config, worker_config,
};
pub use super::mail::{MailError, MailFuture, MailSender, ProviderMailSender};
pub use super::practitioner::{
    JOB_PRACTITIONER_EMAIL, PractitionerNotificationEvent, PractitionerNotificationJobs,
    PractitionerNotifyError, notify_practitioner, practitioner_worker_config,
};
pub use super::receipt::{
    PaymentReceiptFacts, PaymentReceiptSource, ReceiptFuture, ReceiptLookupError,
};
pub use super::recipient::{
    AdminIdentityRecipientDirectory, AdminRecipientDirectory, CorporateHrRecipientDirectory,
    CorporateRecipientDirectory, DirectoryError, IdentityRecipientDirectory,
    PractitionerIdentityRecipientDirectory, PractitionerRecipientDirectory, RecipientDirectory,
    RecipientFuture,
};
pub use super::service::{
    CorporateEnqueueError, CorporateEnqueueReport, MAX_ATTEMPTS, NotifyError, enqueue,
    enqueue_corporate, notify_patient,
};
