//! Klien SMTP submission: satu koneksi per pesan, tanpa coba ulang.
//!
//! TLS dipasang crate ini (rustls + penyedia aws-lc-rs dari crate `crypto`, root dari berkas PEM), bukan oleh lettre:
//! - [`TlsMode::Implicit`]: TCP → jabat tangan TLS → aliran TLS diserahkan ke lettre (salam server dibaca lettre).
//! - [`TlsMode::StartTls`]: TCP → salam 220 → `EHLO` → STARTTLS WAJIB ada di daftar kemampuan (bila tidak:
//!   [`SmtpError::StartTlsUnavailable`], tidak pernah lanjut teks polos) → `STARTTLS` → balasan 220 tanpa byte
//!   tambahan (cegah injeksi perintah STARTTLS, RFC 3207 §6) → jabat tangan TLS → aliran TLS diserahkan ke lettre
//!   dengan salam 220 lokal agar lettre mengirim `EHLO` ulang di dalam TLS (kemampuan AUTH dibaca dari EHLO
//!   terenkripsi, bukan dari EHLO teks polos).
//!
//! Sesudahnya lettre (`AsyncSmtpConnection`) menjalankan AUTH PLAIN/LOGIN dan `MAIL`/`RCPT`/`DATA` (dot-stuffing)
//! dengan MIME mentah apa adanya. Teks balasan server tidak pernah dibawa ke galat (dapat menggemakan alamat).

use crate::config::{SmtpConfig, TlsMode};
use crate::error::SmtpError;
use foundation::Sensitive;
use lettre::address::{Address, Envelope};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, AsyncTokioStream};
use lettre::transport::smtp::extension::ClientId;
use rustls::RootCertStore;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName};
use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf,
};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

/// Batas ukuran pesan mentah yang diteruskan (byte). Batas relay dan email aplikasi jauh lebih kecil.
pub const MAX_RAW_BYTES: usize = 10 * 1024 * 1024;
/// Panjang maksimum satu baris balasan yang dibaca sebelum TLS (RFC 5321 §4.5.3.1.5: 512 termasuk CRLF; diberi
/// kelonggaran).
const MAX_REPLY_LINE: usize = 1024;
/// Jumlah baris maksimum satu balasan multi-baris sebelum TLS.
const MAX_REPLY_LINES: usize = 64;
/// Nama EHLO: alamat literal yang sama dengan bawaan lettre tanpa fitur `hostname` (tidak membocorkan nama host).
const EHLO_LINE: &[u8] = b"EHLO [127.0.0.1]\r\n";
/// Salam lokal untuk lettre sesudah STARTTLS (tidak pernah dikirim ke jaringan).
const LOCAL_GREETING: &[u8] = b"220 starttls-complete\r\n";

/// Pesan yang dikirim. Alamat dan isi tidak pernah muncul di `Debug`.
pub struct RawEmail<'a> {
    /// Pengirim amplop (`MAIL FROM`).
    pub from: &'a str,
    /// Satu-satunya penerima (`RCPT TO`).
    pub to: &'a str,
    /// Pesan MIME mentah dengan pemisah CRLF.
    pub raw: &'a [u8],
}

impl fmt::Debug for RawEmail<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RawEmail({} byte)", self.raw.len())
    }
}

/// Pesan diterima server. `queue_id` hanya diisi bila balasan 250 memuat `queued as <ID>` dengan ID alfanumerik
/// 1-64 karakter (aman dicatat); selain itu `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// ID antrean server bila ada.
    pub queue_id: Option<String>,
}

/// Klien SMTP yang sudah divalidasi.
pub struct SmtpClient {
    host: String,
    port: u16,
    tls_mode: TlsMode,
    server_name: ServerName<'static>,
    connector: TlsConnector,
    timeout: Duration,
    username: String,
    password: Sensitive<String>,
}

impl fmt::Debug for SmtpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpClient")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls_mode", &self.tls_mode)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// Memuat CA dari berkas PEM; sertifikat yang tidak dapat dipakai rustls dilewati (pola `ses`), minimal satu terpakai.
fn load_roots(path: &std::path::Path) -> Result<RootCertStore, SmtpError> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path)
        .map_err(|_| SmtpError::CaBundle)?
        .collect::<Result<_, _>>()
        .map_err(|_| SmtpError::CaBundle)?;
    let mut roots = RootCertStore::empty();
    let (added, _ignored) = roots.add_parsable_certificates(certs);
    if added == 0 {
        return Err(SmtpError::CaBundle);
    }
    Ok(roots)
}

/// Aliran TLS dengan awalan baca lokal (salam 220 sesudah STARTTLS) untuk lettre.
struct Prefixed {
    prefix: &'static [u8],
    pos: usize,
    inner: TlsStream<TcpStream>,
}

impl fmt::Debug for Prefixed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Prefixed(tls)")
    }
}

impl AsyncRead for Prefixed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if let Some(rest) = this.prefix.get(this.pos..)
            && !rest.is_empty()
        {
            let n = rest.len().min(buf.remaining());
            if let Some(chunk) = rest.get(..n) {
                buf.put_slice(chunk);
            }
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Prefixed {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl AsyncTokioStream for Prefixed {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.inner.get_ref().0.peer_addr()
    }
}

/// Satu balasan SMTP sebelum TLS: kode dan teks per baris (tanpa kode). Hanya untuk keputusan protokol, tidak
/// pernah dibawa ke galat.
struct Reply {
    code: u16,
    lines: Vec<String>,
}

/// Membaca satu balasan (multi-baris `NNN-`, baris akhir `NNN `) dengan batas panjang dan jumlah baris.
async fn read_reply(reader: &mut BufReader<TcpStream>) -> Result<Reply, SmtpError> {
    let mut lines = Vec::new();
    let mut code: Option<u16> = None;
    loop {
        if lines.len() >= MAX_REPLY_LINES {
            return Err(SmtpError::InvalidResponse);
        }
        let mut line = Vec::new();
        let n = (&mut *reader)
            .take(MAX_REPLY_LINE as u64)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| SmtpError::Unavailable)?;
        if n == 0 {
            return Err(SmtpError::Unavailable);
        }
        let text = std::str::from_utf8(&line).map_err(|_| SmtpError::InvalidResponse)?;
        let text = text
            .strip_suffix("\r\n")
            .ok_or(SmtpError::InvalidResponse)?;
        let (num, rest) = text.split_at_checked(3).ok_or(SmtpError::InvalidResponse)?;
        let this_code: u16 = num
            .parse()
            .ok()
            .filter(|c| (200..=599).contains(c))
            .ok_or(SmtpError::InvalidResponse)?;
        if code.is_some_and(|c| c != this_code) {
            return Err(SmtpError::InvalidResponse);
        }
        code = Some(this_code);
        let (more, body) = match rest.as_bytes().first() {
            Some(b'-') => (true, rest.get(1..).unwrap_or("")),
            Some(b' ') => (false, rest.get(1..).unwrap_or("")),
            None => (false, ""),
            Some(_) => return Err(SmtpError::InvalidResponse),
        };
        lines.push(body.to_string());
        if !more {
            return Ok(Reply {
                code: this_code,
                lines,
            });
        }
    }
}

/// Balasan harus `expected`; balasan negatif dipetakan ke kode, selain itu galat protokol.
fn expect(reply: &Reply, expected: u16) -> Result<(), SmtpError> {
    if reply.code == expected {
        Ok(())
    } else if reply.code >= 400 {
        Err(SmtpError::from_code(reply.code))
    } else {
        Err(SmtpError::InvalidResponse)
    }
}

/// Prelude STARTTLS teks polos. Mengembalikan TCP siap jabat tangan TLS.
async fn starttls_prelude(tcp: TcpStream) -> Result<TcpStream, SmtpError> {
    let mut reader = BufReader::new(tcp);
    expect(&read_reply(&mut reader).await?, 220)?;
    reader
        .get_mut()
        .write_all(EHLO_LINE)
        .await
        .map_err(|_| SmtpError::Unavailable)?;
    let ehlo = read_reply(&mut reader).await?;
    expect(&ehlo, 250)?;
    // Baris pertama EHLO adalah sapaan server; kemampuan di baris berikutnya.
    let offers_starttls = ehlo
        .lines
        .iter()
        .skip(1)
        .any(|l| l.trim().eq_ignore_ascii_case("STARTTLS"));
    if !offers_starttls {
        let _ = reader.get_mut().write_all(b"QUIT\r\n").await;
        return Err(SmtpError::StartTlsUnavailable);
    }
    reader
        .get_mut()
        .write_all(b"STARTTLS\r\n")
        .await
        .map_err(|_| SmtpError::Unavailable)?;
    expect(&read_reply(&mut reader).await?, 220)?;
    // Byte apa pun sesudah balasan 220 datang tanpa perlindungan TLS: koneksi dibuang (injeksi STARTTLS).
    if !reader.buffer().is_empty() {
        return Err(SmtpError::InvalidResponse);
    }
    Ok(reader.into_inner())
}

/// Ada `rustls::Error` di rantai galat (tokio-rustls membungkusnya dalam `io::Error`).
fn has_tls_cause(e: &(dyn StdError + 'static)) -> bool {
    let mut cur: Option<&(dyn StdError + 'static)> = Some(e);
    while let Some(err) = cur {
        if err.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        if let Some(io) = err.downcast_ref::<io::Error>()
            && io
                .get_ref()
                .is_some_and(|inner| inner.downcast_ref::<rustls::Error>().is_some())
        {
            return true;
        }
        cur = err.source();
    }
    false
}

/// Klasifikasi galat lettre tanpa membawa teks balasan server.
fn classify(e: &lettre::transport::smtp::Error) -> SmtpError {
    if let Some(code) = e.status() {
        return SmtpError::from_code(u16::from(code));
    }
    if e.is_timeout() {
        return SmtpError::Timeout;
    }
    if has_tls_cause(e) {
        return SmtpError::Tls;
    }
    if e.is_client() {
        // Teks galat klien berasal dari lettre sendiri (bukan dari server), aman diperiksa.
        if e.to_string()
            .contains("No compatible authentication mechanism")
        {
            return SmtpError::AuthUnavailable;
        }
        return SmtpError::InvalidResponse;
    }
    if e.is_response() {
        return SmtpError::InvalidResponse;
    }
    SmtpError::Unavailable
}

/// `queued as <ID>` pada baris pertama balasan 250, hanya ID alfanumerik 1-64 karakter.
fn queue_id(response: &lettre::transport::smtp::response::Response) -> Option<String> {
    let line = response.first_line()?;
    let (_, rest) = line.split_once("queued as ")?;
    let id = rest.split_whitespace().next()?;
    ((1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| id.to_string())
}

impl SmtpClient {
    /// Memvalidasi konfigurasi dan memuat CA. Tidak membuka koneksi.
    pub fn new(config: &SmtpConfig) -> Result<Self, SmtpError> {
        config.validate()?;
        let roots = load_roots(&config.ca_file)?;
        let tls = rustls::ClientConfig::builder_with_provider(crypto::tls_crypto_provider())
            .with_safe_default_protocol_versions()
            .map_err(|_| SmtpError::InvalidConfig("tls"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server_name = ServerName::try_from(config.host.clone())
            .map_err(|_| SmtpError::InvalidConfig("host"))?;
        Ok(Self {
            host: config.host.clone(),
            port: config.port,
            tls_mode: config.tls_mode,
            server_name,
            connector: TlsConnector::from(Arc::new(tls)),
            timeout: config.timeout,
            username: config.credentials.username.clone(),
            password: config.credentials.password.clone(),
        })
    }

    /// Mengirim satu pesan: TCP, TLS, AUTH, `MAIL`/`RCPT`/`DATA`. Seluruh langkah dibatasi batas waktu konfigurasi.
    pub async fn send_raw(&self, email: &RawEmail<'_>) -> Result<Accepted, SmtpError> {
        if email.raw.is_empty() || email.raw.len() > MAX_RAW_BYTES {
            return Err(SmtpError::InvalidInput("raw"));
        }
        let from = Address::from_str(email.from).map_err(|_| SmtpError::InvalidInput("from"))?;
        let to = Address::from_str(email.to).map_err(|_| SmtpError::InvalidInput("to"))?;
        let envelope =
            Envelope::new(Some(from), vec![to]).map_err(|_| SmtpError::InvalidInput("to"))?;
        tokio::time::timeout(self.timeout, self.deliver(&envelope, email.raw))
            .await
            .unwrap_or(Err(SmtpError::Timeout))
    }

    async fn tls_stream(&self) -> Result<Prefixed, SmtpError> {
        let tcp = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|_| SmtpError::Unavailable)?;
        let _ = tcp.set_nodelay(true);
        let (tcp, prefix): (TcpStream, &'static [u8]) = match self.tls_mode {
            TlsMode::Implicit => (tcp, b""),
            TlsMode::StartTls => (starttls_prelude(tcp).await?, LOCAL_GREETING),
        };
        let inner = self
            .connector
            .connect(self.server_name.clone(), tcp)
            .await
            .map_err(|e| {
                if has_tls_cause(&e) {
                    SmtpError::Tls
                } else {
                    SmtpError::Unavailable
                }
            })?;
        Ok(Prefixed {
            prefix,
            pos: 0,
            inner,
        })
    }

    async fn deliver(&self, envelope: &Envelope, raw: &[u8]) -> Result<Accepted, SmtpError> {
        let stream = self.tls_stream().await?;
        let mut conn =
            AsyncSmtpConnection::connect_with_transport(Box::new(stream), &ClientId::default())
                .await
                .map_err(|e| classify(&e))?;
        let credentials = Credentials::new(self.username.clone(), self.password.expose().clone());
        let result = match conn
            .auth(&[Mechanism::Plain, Mechanism::Login], &credentials)
            .await
        {
            Ok(_) => conn.send(envelope, raw).await.map_err(|e| classify(&e)),
            Err(e) => Err(classify(&e)),
        };
        conn.abort().await;
        result.map(|response| Accepted {
            queue_id: queue_id(&response),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lettre::transport::smtp::response::Response;

    #[test]
    fn queue_id_only_from_safe_token() {
        let r = |s: &str| Response::from_str(s).ok().and_then(|r| queue_id(&r));
        assert_eq!(
            r("250 2.0.0 Ok: queued as 4ABCdef123\r\n"),
            Some("4ABCdef123".to_string())
        );
        assert_eq!(r("250 2.0.0 Ok\r\n"), None);
        assert_eq!(r("250 queued as <pasien@uji.invalid>\r\n"), None);
        assert_eq!(r("250 queued as a-b\r\n"), None);
    }

    #[test]
    fn debug_does_not_leak_message() {
        let e = RawEmail {
            from: "a@uji.invalid",
            to: "b@uji.invalid",
            raw: b"Subject: rahasia\r\n\r\nisi",
        };
        let out = format!("{e:?}");
        assert!(!out.contains("uji.invalid") && !out.contains("rahasia"));
    }
}
