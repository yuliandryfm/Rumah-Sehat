//! Pengirim pesan yang sudah lolos pemeriksaan relay: [`SesSender`] (crate `ses`, SES API v2) atau [`SmtpSender`]
//! (crate `smtp-submit`, SMTP kotak surat Hostinger, CR-059). [`ProviderSender`] memilih salah satunya saat start
//! (`EMAIL_PROVIDER`) dan juga dipakai jalur email aplikasi di `rs-backend`.

use foundation::Clock;
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// Pesan keluar: alamat dari amplop/daftar izin dan MIME mentah ber-CRLF. Isi tidak muncul di `Debug`.
pub struct OutboundMessage {
    /// Pengirim (nilai kanonik dari daftar izin).
    pub from: String,
    /// Satu-satunya penerima (dari RCPT).
    pub to: String,
    /// Pesan MIME mentah.
    pub raw: Vec<u8>,
}

impl fmt::Debug for OutboundMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OutboundMessage({} byte)", self.raw.len())
    }
}

/// Hasil pengiriman. Label galat tanpa nilai; aman dicatat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    /// Diterima penyedia; isinya `MessageId` penyedia.
    Accepted(String),
    /// Galat sementara (balasan SMTP 4xx).
    Temporary {
        /// Jenis galat.
        kind: &'static str,
        /// Kode status penyedia bila ada: HTTP untuk SES, kode balasan SMTP untuk SMTP.
        status: Option<u16>,
    },
    /// Galat permanen (balasan SMTP 5xx).
    Permanent {
        /// Jenis galat.
        kind: &'static str,
        /// Kode status penyedia bila ada: HTTP untuk SES, kode balasan SMTP untuk SMTP.
        status: Option<u16>,
    },
}

/// Pengirim pesan.
pub trait MailSender: Send + Sync + 'static {
    /// Mengirim satu pesan secara sinkron (selesai setelah penyedia menjawab atau batas waktu habis).
    fn send(&self, msg: &OutboundMessage) -> impl Future<Output = SendOutcome> + Send;
}

/// Pengirim lewat SES API v2 (ADR-026 butir 3).
pub struct SesSender {
    client: ses::SesClient,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for SesSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SesSender({:?})", self.client)
    }
}

impl SesSender {
    /// Membungkus klien SES.
    pub fn new(client: ses::SesClient, clock: Arc<dyn Clock>) -> Self {
        Self { client, clock }
    }
}

impl MailSender for SesSender {
    async fn send(&self, msg: &OutboundMessage) -> SendOutcome {
        let email = ses::RawEmail {
            from: &msg.from,
            to: &msg.to,
            raw: &msg.raw,
        };
        match self.client.send_raw(&email, self.clock.now()).await {
            Ok(id) => SendOutcome::Accepted(id.as_str().to_string()),
            Err(e) if e.is_temporary() => SendOutcome::Temporary {
                kind: e.kind(),
                status: e.status(),
            },
            Err(e) => SendOutcome::Permanent {
                kind: e.kind(),
                status: e.status(),
            },
        }
    }
}

/// `MessageId` pengganti untuk SMTP bila server tidak memberi ID antrean yang aman dicatat.
pub const SMTP_ACCEPTED_WITHOUT_ID: &str = "smtp-accepted";

/// Pengirim lewat server SMTP kotak surat (CR-059): TLS implisit atau STARTTLS wajib, AUTH, MIME mentah apa adanya.
/// 4xx → sementara, 5xx → permanen; penolakan AUTH dan galat jaringan/TLS/batas waktu → sementara.
pub struct SmtpSender {
    client: smtp_submit::SmtpClient,
}

impl fmt::Debug for SmtpSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SmtpSender({:?})", self.client)
    }
}

impl SmtpSender {
    /// Membungkus klien SMTP.
    pub fn new(client: smtp_submit::SmtpClient) -> Self {
        Self { client }
    }
}

impl MailSender for SmtpSender {
    async fn send(&self, msg: &OutboundMessage) -> SendOutcome {
        let email = smtp_submit::RawEmail {
            from: &msg.from,
            to: &msg.to,
            raw: &msg.raw,
        };
        match self.client.send_raw(&email).await {
            Ok(accepted) => SendOutcome::Accepted(
                accepted
                    .queue_id
                    .unwrap_or_else(|| SMTP_ACCEPTED_WITHOUT_ID.to_string()),
            ),
            Err(e) if e.is_temporary() => SendOutcome::Temporary {
                kind: e.kind(),
                status: e.code(),
            },
            Err(e) => SendOutcome::Permanent {
                kind: e.kind(),
                status: e.code(),
            },
        }
    }
}

/// Penyedia email yang dipilih konfigurasi (`EMAIL_PROVIDER=ses|smtp`).
#[derive(Debug)]
pub enum ProviderSender {
    /// Amazon SES API v2 Jakarta (ADR-026).
    Ses(SesSender),
    /// SMTP kotak surat Hostinger (CR-059).
    Smtp(SmtpSender),
}

impl ProviderSender {
    /// Label penyedia untuk log.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ses(_) => "ses",
            Self::Smtp(_) => "smtp",
        }
    }
}

impl MailSender for ProviderSender {
    async fn send(&self, msg: &OutboundMessage) -> SendOutcome {
        match self {
            Self::Ses(s) => s.send(msg).await,
            Self::Smtp(s) => s.send(msg).await,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn smtp_timeout_limit_matches_ses_limit() {
        // Keduanya di bawah batas tulis Keycloak 10 detik (ADR-026 butir 3).
        assert_eq!(smtp_submit::MAX_TIMEOUT, ses::MAX_TIMEOUT);
    }
}
