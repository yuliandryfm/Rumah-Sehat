//! Antarmuka publik modul `notification`.
//!
//! - [`notify_patient`]: dipanggil use case modul bisnis di dalam transaksinya sendiri, setelah kejadian di matriks
//!   EP-10; menulis setiap kanal kejadian itu (email lewat [`enqueue`], notifikasi di dalam aplikasi).
//! - [`enqueue`]: email saja (dipakai [`notify_patient`]).
//! - [`NotificationJobs`]: pekerja email (`rs-backend worker`), dengan [`MailSender`], [`RecipientDirectory`], dan
//!   [`PaymentReceiptSource`] (bukti pembayaran di email pembayaran berhasil, US-804 AC1).
//! - [`enqueue_corporate`] dan [`CorporateNotificationJobs`]: email aplikasi ke HR korporat (CR-047 Paket 4), antrean
//!   [`JOB_CORPORATE_EMAIL`] dengan [`CorporateRecipientDirectory`].

pub use super::domain::{
    CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, NotificationEvent,
};
pub use super::jobs::{
    CorporateNotificationJobs, NotificationJobs, corporate_worker_config, worker_config,
};
pub use super::mail::{MailError, MailFuture, MailSender, ProviderMailSender};
pub use super::receipt::{
    PaymentReceiptFacts, PaymentReceiptSource, ReceiptFuture, ReceiptLookupError,
};
pub use super::recipient::{
    CorporateHrRecipientDirectory, CorporateRecipientDirectory, DirectoryError,
    IdentityRecipientDirectory, RecipientDirectory, RecipientFuture,
};
pub use super::service::{
    CorporateEnqueueError, CorporateEnqueueReport, MAX_ATTEMPTS, NotifyError, enqueue,
    enqueue_corporate, notify_patient,
};
