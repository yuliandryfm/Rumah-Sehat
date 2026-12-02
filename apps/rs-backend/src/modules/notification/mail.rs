//! Pengirim email: trait dan adaptor SES v2 (ADR-026 butir 7). Alamat dan isi tidak ditulis ke log atau galat.

use email_template::{RenderedEmail, mime_message};
use foundation::{Clock, Sensitive};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use time::format_description::well_known::Rfc2822;

/// Kegagalan penyerahan email.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailError {
    /// Dapat dicoba ulang (jaringan, SES 429/5xx, kredensial).
    Temporary,
    /// Ditolak permanen (SES 4xx lain, alamat atau pesan tidak sah).
    Permanent,
}

impl From<&ses::SesError> for MailError {
    fn from(e: &ses::SesError) -> Self {
        if e.is_temporary() {
            Self::Temporary
        } else {
            Self::Permanent
        }
    }
}

/// Future pengiriman.
pub type MailFuture<'a> = Pin<Box<dyn Future<Output = Result<(), MailError>> + Send + 'a>>;

/// Penyerahan satu email ke penyedia. Produksi: [`SesMailSender`]; test memakai tiruan.
pub trait MailSender: Send + Sync {
    /// Mengirim `mail` ke `to`.
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a>;
}

/// Pengirim lewat adaptor SES v2.
pub struct SesMailSender {
    client: ses::SesClient,
    from_address: String,
    from_header: String,
    clock: Arc<dyn Clock>,
}

impl SesMailSender {
    /// `from_address` = alamat pengirim terverifikasi SES; `from_header` = nilai header `From`.
    pub fn new(
        client: ses::SesClient,
        from_address: String,
        from_header: String,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            client,
            from_address,
            from_header,
            clock,
        }
    }
}

impl MailSender for SesMailSender {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            let now = self.clock.now();
            let date = now.format(&Rfc2822).map_err(|_| MailError::Permanent)?;
            let raw = mime_message(&self.from_header, to.expose(), &date, mail)
                .ok_or(MailError::Permanent)?;
            let message = ses::RawEmail {
                from: &self.from_address,
                to: to.expose(),
                raw: &raw,
            };
            match self.client.send_raw(&message, now).await {
                Ok(id) => {
                    tracing::info!(message_id = id.as_str(), "notification_mail_handed_over");
                    Ok(())
                }
                Err(e) => {
                    tracing::warn!(error_kind = e.kind(), "notification_mail_not_handed_over");
                    Err(MailError::from(&e))
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ses::SesError;

    // trace: US-1001 AC3 (sementara dicoba ulang, permanen tidak)
    #[test]
    fn ses_errors_map_to_retry_or_final() {
        for e in [
            SesError::Unavailable,
            SesError::Tls,
            SesError::Timeout,
            SesError::Throttled,
            SesError::ServerError { status: 503 },
            SesError::AuthRejected { status: 403 },
            SesError::InvalidResponse,
        ] {
            assert_eq!(MailError::from(&e), MailError::Temporary);
        }
        for e in [
            SesError::Rejected { status: 400 },
            SesError::InvalidInput("to"),
            SesError::Signing,
        ] {
            assert_eq!(MailError::from(&e), MailError::Permanent);
        }
    }
}
