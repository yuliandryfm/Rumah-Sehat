//! Antarmuka publik modul `notification`.
//!
//! - [`enqueue`]: dipanggil use case modul bisnis di dalam transaksinya sendiri, setelah kejadian di matriks EP-10.
//! - [`NotificationJobs`]: pekerja email (`rs-backend worker`), dengan [`MailSender`] dan [`RecipientDirectory`].

pub use super::domain::{JOB_EMAIL, NotificationEvent};
pub use super::jobs::{NotificationJobs, worker_config};
pub use super::mail::{MailError, MailFuture, MailSender, SesMailSender};
pub use super::recipient::{
    DirectoryError, IdentityRecipientDirectory, RecipientDirectory, RecipientFuture,
};
pub use super::service::{MAX_ATTEMPTS, enqueue};
