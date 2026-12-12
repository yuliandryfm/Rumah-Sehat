//! Pengirim email: trait dan adaptor penyedia (SES v2, ADR-026 butir 7; atau SMTP kotak surat, CR-059). Alamat dan
//! isi tidak ditulis ke log atau galat.

use email_template::{RenderedEmail, mime_message};
use foundation::{Clock, Sensitive};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use time::format_description::well_known::Rfc2822;

/// Kegagalan penyerahan email.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailError {
    /// Dapat dicoba ulang (jaringan, TLS, batas waktu, SES 429/5xx, SMTP 4xx, kredensial ditolak).
    Temporary,
    /// Ditolak permanen (SES 4xx lain, SMTP 5xx, alamat atau pesan tidak sah).
    Permanent,
}

/// Hasil penyedia → hasil penyerahan; `Ok` membawa ID pesan/antrean penyedia (aman dicatat).
pub(crate) fn outcome_result(
    outcome: email_relay::SendOutcome,
) -> Result<String, (MailError, &'static str)> {
    match outcome {
        email_relay::SendOutcome::Accepted(id) => Ok(id),
        email_relay::SendOutcome::Temporary { kind, .. } => Err((MailError::Temporary, kind)),
        email_relay::SendOutcome::Permanent { kind, .. } => Err((MailError::Permanent, kind)),
    }
}

/// Future pengiriman.
pub type MailFuture<'a> = Pin<Box<dyn Future<Output = Result<(), MailError>> + Send + 'a>>;

/// Penyerahan satu email ke penyedia. Produksi: [`ProviderMailSender`]; test memakai tiruan.
pub trait MailSender: Send + Sync {
    /// Mengirim `mail` ke `to`.
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a>;
}

/// Pengirim lewat penyedia email yang dipilih konfigurasi (`EMAIL_PROVIDER`): SES v2 (ADR-026 butir 7) atau SMTP
/// kotak surat (CR-059).
pub struct ProviderMailSender {
    sender: email_relay::ProviderSender,
    from_address: String,
    from_header: String,
    clock: Arc<dyn Clock>,
}

impl ProviderMailSender {
    /// `from_address` = alamat pengirim (terverifikasi SES / kotak surat SMTP); `from_header` = nilai header `From`.
    pub fn new(
        sender: email_relay::ProviderSender,
        from_address: String,
        from_header: String,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            sender,
            from_address,
            from_header,
            clock,
        }
    }
}

impl MailSender for ProviderMailSender {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            let now = self.clock.now();
            let date = now.format(&Rfc2822).map_err(|_| MailError::Permanent)?;
            let raw = mime_message(&self.from_header, to.expose(), &date, mail)
                .ok_or(MailError::Permanent)?;
            let message = email_relay::OutboundMessage {
                from: self.from_address.clone(),
                to: to.expose().clone(),
                raw,
            };
            match outcome_result(email_relay::MailSender::send(&self.sender, &message).await) {
                Ok(id) => {
                    tracing::info!(
                        message_id = id.as_str(),
                        provider = self.sender.label(),
                        "notification_mail_handed_over"
                    );
                    Ok(())
                }
                Err((e, kind)) => {
                    tracing::warn!(
                        error_kind = kind,
                        provider = self.sender.label(),
                        "notification_mail_not_handed_over"
                    );
                    Err(e)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use email_relay::SendOutcome;

    // trace: US-1001 AC3 (sementara dicoba ulang, permanen tidak)
    #[test]
    fn provider_outcomes_map_to_retry_or_final() {
        assert_eq!(
            outcome_result(SendOutcome::Accepted("id-1".into())),
            Ok("id-1".to_string())
        );
        for (kind, status) in [
            ("timeout", None),
            ("throttled", Some(429)),
            ("auth_rejected", Some(535)),
            ("transient", Some(451)),
        ] {
            assert_eq!(
                outcome_result(SendOutcome::Temporary { kind, status }),
                Err((MailError::Temporary, kind))
            );
        }
        for (kind, status) in [("rejected", Some(400)), ("rejected", Some(550))] {
            assert_eq!(
                outcome_result(SendOutcome::Permanent { kind, status }),
                Err((MailError::Permanent, kind))
            );
        }
    }

    // trace: US-1001 AC3 — pemetaan galat SES ke sementara/permanen tetap sama lewat ProviderSender.
    #[test]
    fn ses_errors_keep_their_retry_classification() {
        use ses::SesError;
        for e in [
            SesError::Unavailable,
            SesError::Tls,
            SesError::Timeout,
            SesError::Throttled,
            SesError::ServerError { status: 503 },
            SesError::AuthRejected { status: 403 },
            SesError::InvalidResponse,
        ] {
            assert!(e.is_temporary(), "{e:?}");
        }
        for e in [
            SesError::Rejected { status: 400 },
            SesError::InvalidInput("to"),
            SesError::Signing,
        ] {
            assert!(!e.is_temporary(), "{e:?}");
        }
    }

    // trace: CR-059 — galat SMTP: 4xx/AUTH/jaringan sementara, 5xx permanen.
    #[test]
    fn smtp_errors_map_to_retry_or_final() {
        use smtp_submit::SmtpError;
        for e in [
            SmtpError::Unavailable,
            SmtpError::Tls,
            SmtpError::StartTlsUnavailable,
            SmtpError::AuthUnavailable,
            SmtpError::Timeout,
            SmtpError::AuthRejected { code: 535 },
            SmtpError::Transient { code: 451 },
            SmtpError::InvalidResponse,
        ] {
            assert!(e.is_temporary(), "{e:?}");
        }
        for e in [
            SmtpError::Rejected { code: 550 },
            SmtpError::InvalidInput("to"),
        ] {
            assert!(!e.is_temporary(), "{e:?}");
        }
    }
}
