//! Antarmuka publik modul `ordering` untuk perakitan aplikasi (coding-standards §1.3).

pub use super::error::OrderingError;
pub use super::reminder::{
    ReminderReport, ReminderSettings, run_appointment_reminders, sweep_appointment_reminders,
};
pub use super::service::{RegistrationOutbound, ScheduledPaidOrder, scheduled_paid_orders};
