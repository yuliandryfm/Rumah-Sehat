//! Klien HTTPS keluar ke endpoint rekanan (US-1403; ADR-014 butir 3 dan 5; pola crates/ses: TCP → rustls dengan
//! penyedia aws-lc-rs dari crate `crypto` → hyper HTTP/1, satu koneksi per permintaan).
//!
//! Pencegahan SSRF saat dipanggil (INT-09/M-19, `[SRC-81]`): nama host di-resolve sekali, **semua** alamat wajib
//! publik ([`super::outbound::is_public_ip`]), lalu TCP dibuka ke alamat hasil validasi itu (tanpa resolve ulang,
//! sehingga DNS rebinding tidak mengubah tujuan). SNI dan header `Host` tetap nama host URL. Redirect tidak diikuti:
//! 3xx menjadi [`OutboundError::Rejected`]. Batas waktu mencakup resolve, koneksi, TLS, kirim, dan baca respons.
//! Badan respons dibaca paling banyak [`MAX_PARTNER_RESPONSE_BYTES`]. URL, isi, dan tanda tangan tidak pernah masuk
//! log.

use super::outbound::{EndpointUrl, MAX_PARTNER_RESPONSE_BYTES, OutboundError, is_public_ip};
use bytes::Bytes;
use http::{Request, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use rustls::RootCertStore;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName};
use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Future koneksi TCP.
pub(super) type DialFuture<'a> =
    Pin<Box<dyn Future<Output = Result<TcpStream, OutboundError>> + Send + 'a>>;

/// Pembuka koneksi TCP ke endpoint rekanan.
pub(super) trait Dialer: Send + Sync {
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> DialFuture<'a>;
}

/// Pembuka koneksi produksi: resolve, tolak bila ada satu saja alamat non-publik, sambung ke alamat tervalidasi.
pub(super) struct PublicDialer;

/// Memeriksa daftar alamat hasil resolve: kosong atau ada yang non-publik = ditolak (ADR-014 butir 3).
pub(super) fn validated_addresses(
    addrs: Vec<SocketAddr>,
) -> Result<Vec<SocketAddr>, OutboundError> {
    if addrs.is_empty() || addrs.iter().any(|a| !is_public_ip(a.ip())) {
        return Err(OutboundError::EgressRefused);
    }
    Ok(addrs)
}

/// Resolve `host:port` lalu validasi semua alamatnya (juga dipakai saat URL disimpan).
pub(super) async fn resolve_public(
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, OutboundError> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| OutboundError::Unreachable)?
        .collect();
    validated_addresses(addrs)
}

impl Dialer for PublicDialer {
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> DialFuture<'a> {
        Box::pin(async move {
            let addrs = resolve_public(host, port).await?;
            for addr in addrs {
                if let Ok(s) = TcpStream::connect(addr).await {
                    return Ok(s);
                }
            }
            Err(OutboundError::Unreachable)
        })
    }
}

/// Jawaban rekanan.
#[derive(Debug)]
pub(super) struct HttpReply {
    pub(super) status: u16,
    pub(super) body: Bytes,
}

/// Header keluar selain `Host`, `Content-Type`, dan `Content-Length`.
pub(super) struct OutboundHeaders<'a> {
    pub(super) idempotency_key: &'a str,
    pub(super) timestamp: i64,
    pub(super) signature: &'a str,
    pub(super) correlation_id: &'a str,
}

/// Klien HTTPS keluar ke rekanan (satu per proses).
pub struct PartnerHttpClient {
    connector: TlsConnector,
    dialer: Arc<dyn Dialer>,
}

impl std::fmt::Debug for PartnerHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartnerHttpClient").finish_non_exhaustive()
    }
}

/// Memuat CA tepercaya dari berkas PEM; minimal satu sertifikat harus terbaca.
fn load_roots(path: &Path) -> Result<RootCertStore, OutboundError> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path)
        .map_err(|_| OutboundError::NotConfigured)?
        .collect::<Result<_, _>>()
        .map_err(|_| OutboundError::NotConfigured)?;
    let mut roots = RootCertStore::empty();
    let (added, _ignored) = roots.add_parsable_certificates(certs);
    if added == 0 {
        return Err(OutboundError::NotConfigured);
    }
    Ok(roots)
}

impl PartnerHttpClient {
    /// Klien produksi dengan CA tepercaya dari berkas PEM `ca_file` (mis. bundel CA sistem). Galat = berkas tidak
    /// terbaca atau tanpa sertifikat.
    pub fn new(ca_file: &Path) -> Result<Self, OutboundError> {
        Self::with_dialer(load_roots(ca_file)?, Arc::new(PublicDialer))
    }

    pub(super) fn with_dialer(
        roots: RootCertStore,
        dialer: Arc<dyn Dialer>,
    ) -> Result<Self, OutboundError> {
        let tls = rustls::ClientConfig::builder_with_provider(crypto::tls_crypto_provider())
            .with_safe_default_protocol_versions()
            .map_err(|_| OutboundError::Internal)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            connector: TlsConnector::from(Arc::new(tls)),
            dialer,
        })
    }

    #[cfg(test)]
    pub(super) fn with_roots_file(
        ca_file: &Path,
        dialer: Arc<dyn Dialer>,
    ) -> Result<Self, OutboundError> {
        Self::with_dialer(load_roots(ca_file)?, dialer)
    }

    /// `POST` JSON bertanda tangan dalam batas waktu `timeout`.
    pub(super) async fn post(
        &self,
        url: &EndpointUrl,
        headers: &OutboundHeaders<'_>,
        body: Vec<u8>,
        timeout: Duration,
    ) -> Result<HttpReply, OutboundError> {
        let transmitted = AtomicBool::new(false);
        match tokio::time::timeout(timeout, self.exchange(url, headers, body, &transmitted)).await {
            Ok(r) => r,
            Err(_) => Err(OutboundError::Timeout {
                transmitted: transmitted.load(Ordering::SeqCst),
            }),
        }
    }

    async fn exchange(
        &self,
        url: &EndpointUrl,
        headers: &OutboundHeaders<'_>,
        body: Vec<u8>,
        transmitted: &AtomicBool,
    ) -> Result<HttpReply, OutboundError> {
        let server_name =
            ServerName::try_from(url.host.clone()).map_err(|_| OutboundError::EgressRefused)?;
        let tcp = self.dialer.dial(&url.host, url.port).await?;
        let tls = self
            .connector
            .connect(server_name, tcp)
            .await
            .map_err(|_| OutboundError::Unreachable)?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|_| OutboundError::Unreachable)?;
        // Task koneksi dihentikan saat future ini dibuang (batas waktu atau galat), seperti crates/ses.
        let _driver = AbortOnDrop(tokio::spawn(conn));
        let mut signature =
            http::HeaderValue::from_str(headers.signature).map_err(|_| OutboundError::Internal)?;
        signature.set_sensitive(true);
        let request = Request::builder()
            .method(http::Method::POST)
            .uri(url.path_and_query.as_str())
            .header(header::HOST, url.authority.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, body.len())
            .header(header::CONNECTION, "close")
            .header(
                super::outbound::HEADER_IDEMPOTENCY_KEY,
                headers.idempotency_key,
            )
            .header(super::outbound::HEADER_TIMESTAMP, headers.timestamp)
            .header(super::outbound::HEADER_SIGNATURE, signature)
            .header(
                super::outbound::HEADER_CORRELATION_ID,
                headers.correlation_id,
            )
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| OutboundError::Internal)?;
        transmitted.store(true, Ordering::SeqCst);
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| OutboundError::InvalidResponse { status: None })?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            return Err(OutboundError::Rejected { status });
        }
        let body = Limited::new(response.into_body(), MAX_PARTNER_RESPONSE_BYTES)
            .collect()
            .await
            .map_err(|_| OutboundError::InvalidResponse {
                status: Some(status),
            })?
            .to_bytes();
        Ok(HttpReply { status, body })
    }
}

/// Menghentikan task saat dibuang.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
