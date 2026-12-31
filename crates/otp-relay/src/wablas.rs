//! Adaptor pengirim kode keluar lewat gateway WhatsApp pihak ketiga WABLAS (A32-T10; ADR-032 butir 3 addendum
//! 2026-12-31; KEPUTUSAN-4010 s.d. KEPUTUSAN-4013 `[USER]`). Modul kritis T1.
//!
//! - Hanya demo dan staging: [`WablasSender::new`] menuntut [`DemoEnv`], yang tidak punya nilai production (pola
//!   penjaga lapis 1 kode tetap). Production tetap `OTP_SENDER=none` sampai owner memutuskan lain (KEPUTUSAN-4010).
//! - Kode keluar (*forward OTP*, KEPUTUSAN-4013): relay membangkitkan kode CSPRNG, mengirimnya ke WABLAS, dan
//!   memverifikasinya lewat MAC seperti `static`. Webhook WABLAS tidak dipakai (tanpa tanda tangan terdokumentasi).
//! - Permintaan `[SRC-1992]`, dibuktikan uji langsung owner 2026-12-31: `POST <endpoint>/api/send-message`, header
//!   `Authorization: TOKEN.SECRET_KEY` (tidak pernah di query string), badan `application/x-www-form-urlencoded`
//!   `phone` (format internasional tanpa `+`), `message`, `flag=instant`.
//! - Sukses = HTTP 2xx dengan `"status": true` (antrean diterima, status pesan `pending`; bukan bukti terkirim).
//!   Jawaban WABLAS memantulkan nomor lengkap dan teks pesan (berisi kode): badan jawaban **tidak pernah** dicatat;
//!   yang dicatat hanya kelas galat tertutup ([`Failure`]) dan status HTTP.
//! - Satu koneksi per pesan, tanpa coba ulang (pengguna menekan "Kirim ulang"), sambung TCP paling lama
//!   [`CONNECT_TIMEOUT`] dan seluruh panggilan paling lama [`MAX_TIMEOUT`] (di bawah batas Keycloak → relay 7 detik).

use crate::sender::{CODE_LEN, DemoEnv, OtpSender, SendOutcome, SenderMode, random_code};
use bytes::Bytes;
use crypto::{SecretBytes, secret_bytes};
use foundation::Sensitive;
use http::{Request, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use phone_id::LoginPhone;
use rustls::RootCertStore;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName};
use serde::Deserialize;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Endpoint bawaan (server WABLAS langganan owner) `[SRC-1992]`.
pub const DEFAULT_ENDPOINT: &str = "https://smg.wablas.com";
/// Domain WABLAS: di staging host endpoint wajib domain ini atau subdomainnya.
pub const WABLAS_DOMAIN: &str = "wablas.com";
/// Path kirim pesan teks tunggal `[SRC-1992]`.
pub const SEND_PATH: &str = "/api/send-message";
/// Batas seluruh panggilan (sambung, TLS, permintaan, jawaban): ADR-032 butir 3 "total 5 detik".
pub const MAX_TIMEOUT: Duration = Duration::from_secs(5);
/// Batas sambung TCP.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Badan jawaban paling besar yang dibaca (byte).
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024;
/// Panjang paling besar token atau secret key dari konfigurasi.
pub const MAX_CREDENTIAL_LEN: usize = 256;

/// Teks pesan. **DRAF** (TD-2881, terkait TD-452: teks final belum ada di dokumen desain); pendek, berbahasa Indonesia, memuat kode,
/// masa berlaku, dan larangan membagikan kode. `{kode}` diganti kode.
pub const MESSAGE_TEMPLATE: &str = "Kode masuk Ruang Sehat: {kode}. Berlaku 5 menit. Jangan berikan kode ini \
kepada siapa pun, termasuk petugas Ruang Sehat.";

/// Galat menyusun adaptor (tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WablasSetupError {
    /// Endpoint bukan `https://host[:port]`, atau di staging bukan domain WABLAS.
    Endpoint,
    /// Token atau secret key kosong, terlalu panjang, atau memuat karakter di luar ASCII tampak.
    Credentials,
    /// Berkas CA tidak terbaca atau tanpa sertifikat.
    CaBundle,
    /// Konfigurasi TLS gagal disusun.
    Tls,
}

impl fmt::Display for WablasSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Endpoint => "endpoint WABLAS tidak valid",
            Self::Credentials => "kredensial WABLAS tidak valid",
            Self::CaBundle => "berkas CA WABLAS tidak valid",
            Self::Tls => "konfigurasi TLS WABLAS gagal",
        })
    }
}

impl std::error::Error for WablasSetupError {}

/// Kelas kegagalan kirim (daftar tertutup, untuk log operasional). Tidak memuat isi jawaban.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Perangkat WhatsApp di WABLAS terputus; operator memindai ulang kode QR di dasbor WABLAS.
    DeviceDisconnected,
    /// Kuota WABLAS habis; operator mengisi ulang kuota.
    Quota,
    /// Token/secret key ditolak, perangkat kedaluwarsa, atau paket tidak mendukung (401, atau galat 500 lama).
    Credentials,
    /// IP server tidak diizinkan di WABLAS (403).
    IpDenied,
    /// Nomor ditolak WABLAS sebagai tidak valid (permanen).
    PhoneInvalid,
    /// Batas laju WABLAS (429).
    Throttled,
    /// 5xx lain.
    ServerError,
    /// 4xx lain, atau 2xx dengan `status` bukan `true` tanpa kelas yang dikenali.
    Rejected,
    /// Jawaban tidak dapat diurai atau status HTTP di luar yang didokumentasikan.
    InvalidResponse,
    /// Batas waktu habis.
    Timeout,
    /// Sambungan TCP gagal atau terputus.
    Unavailable,
    /// Jabat tangan TLS gagal.
    Tls,
}

impl Failure {
    /// Nilai untuk log (`reason`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DeviceDisconnected => "device_disconnected",
            Self::Quota => "quota",
            Self::Credentials => "credentials",
            Self::IpDenied => "ip_denied",
            Self::PhoneInvalid => "phone_invalid",
            Self::Throttled => "throttled",
            Self::ServerError => "server_error",
            Self::Rejected => "rejected",
            Self::InvalidResponse => "invalid_response",
            Self::Timeout => "timeout",
            Self::Unavailable => "unavailable",
            Self::Tls => "tls",
        }
    }

    /// Hasil untuk relay: hanya nomor tidak valid yang permanen (422 ke Keycloak); selebihnya sementara (503).
    pub fn outcome(self) -> SendOutcome {
        match self {
            Self::PhoneInvalid => SendOutcome::Permanent,
            _ => SendOutcome::Temporary,
        }
    }
}

/// Endpoint yang sudah divalidasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    host: String,
    port: u16,
}

impl Endpoint {
    /// `https://<host>[:port]` tanpa path, query, atau userinfo (garis miring penutup boleh). Di
    /// [`DemoEnv::Staging`] host wajib [`WABLAS_DOMAIN`] atau subdomainnya; host lain (tiruan lokal) hanya
    /// [`DemoEnv::Local`].
    pub fn parse(raw: &str, env: DemoEnv) -> Result<Self, WablasSetupError> {
        let rest = raw
            .strip_prefix("https://")
            .ok_or(WablasSetupError::Endpoint)?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) => (
                h,
                p.parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0)
                    .ok_or(WablasSetupError::Endpoint)?,
            ),
            None => (rest, 443),
        };
        if !valid_host(host) {
            return Err(WablasSetupError::Endpoint);
        }
        let wablas = host == WABLAS_DOMAIN || host.ends_with(".wablas.com");
        if env == DemoEnv::Staging && !(wablas && port == 443) {
            return Err(WablasSetupError::Endpoint);
        }
        Ok(Self {
            host: host.to_string(),
            port,
        })
    }

    fn host_header(&self) -> String {
        if self.port == 443 {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Kredensial WABLAS dari KV OpenBao. Sengaja tanpa `Debug` turunan.
pub struct WablasCredentials {
    /// Token perangkat.
    pub token: Sensitive<String>,
    /// Secret key.
    pub secret_key: Sensitive<String>,
}

impl fmt::Debug for WablasCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WablasCredentials([REDACTED])")
    }
}

fn valid_credential(v: &str) -> bool {
    (1..=MAX_CREDENTIAL_LEN).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_graphic())
}

/// Pengaturan adaptor.
#[derive(Debug)]
pub struct WablasSettings<'a> {
    /// Endpoint (lihat [`Endpoint::parse`]).
    pub endpoint: &'a str,
    /// Berkas PEM CA tepercaya (production-like: bundel CA sistem).
    pub ca_file: &'a Path,
    /// Batas seluruh panggilan, `1 ms ..= MAX_TIMEOUT`.
    pub timeout: Duration,
    /// Kredensial.
    pub credentials: WablasCredentials,
}

/// Pengirim kode lewat WABLAS.
pub struct WablasSender {
    env: DemoEnv,
    endpoint: Endpoint,
    server_name: ServerName<'static>,
    connector: TlsConnector,
    timeout: Duration,
    authorization: Sensitive<String>,
}

impl fmt::Debug for WablasSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WablasSender")
            .field("env", &self.env)
            .field("endpoint", &self.endpoint.host_header())
            .finish_non_exhaustive()
    }
}

impl WablasSender {
    /// Memvalidasi pengaturan dan memuat CA; tidak membuka koneksi. Hanya dengan [`DemoEnv`] (tanpa production).
    pub fn new(env: DemoEnv, settings: WablasSettings<'_>) -> Result<Self, WablasSetupError> {
        let endpoint = Endpoint::parse(settings.endpoint, env)?;
        if settings.timeout.is_zero() || settings.timeout > MAX_TIMEOUT {
            return Err(WablasSetupError::Endpoint);
        }
        let (token, secret) = (
            settings.credentials.token.expose(),
            settings.credentials.secret_key.expose(),
        );
        if !valid_credential(token) || !valid_credential(secret) {
            return Err(WablasSetupError::Credentials);
        }
        let roots = load_roots(settings.ca_file)?;
        let tls = rustls::ClientConfig::builder_with_provider(crypto::tls_crypto_provider())
            .with_safe_default_protocol_versions()
            .map_err(|_| WablasSetupError::Tls)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server_name =
            ServerName::try_from(endpoint.host.clone()).map_err(|_| WablasSetupError::Endpoint)?;
        Ok(Self {
            env,
            endpoint,
            server_name,
            connector: TlsConnector::from(Arc::new(tls)),
            timeout: settings.timeout,
            authorization: Sensitive::new(format!("{token}.{secret}")),
        })
    }

    /// Satu kiriman; galat sudah berupa kelas tertutup.
    async fn deliver(&self, recipient: &LoginPhone, code: &SecretBytes) -> Result<(), Failure> {
        let body = form_body(recipient, code).ok_or(Failure::Rejected)?;
        match tokio::time::timeout(self.timeout, self.post(body)).await {
            Ok(r) => r,
            Err(_) => Err(Failure::Timeout),
        }
    }

    async fn post(&self, body: SecretBytes) -> Result<(), Failure> {
        let tcp = match tokio::time::timeout(
            CONNECT_TIMEOUT,
            TcpStream::connect((self.endpoint.host.as_str(), self.endpoint.port)),
        )
        .await
        {
            Ok(Ok(s)) => s,
            Ok(Err(_)) => return Err(Failure::Unavailable),
            Err(_) => return Err(Failure::Timeout),
        };
        let tls = self
            .connector
            .connect(self.server_name.clone(), tcp)
            .await
            .map_err(|_| Failure::Tls)?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|_| Failure::Unavailable)?;
        // Task koneksi dihentikan saat future ini dibuang (batas waktu atau galat), pola crate ses.
        let _driver = AbortOnDrop(tokio::spawn(conn));
        let mut authorization = http::HeaderValue::from_str(self.authorization.expose())
            .map_err(|_| Failure::Rejected)?;
        authorization.set_sensitive(true);
        let request = Request::builder()
            .method(http::Method::POST)
            .uri(SEND_PATH)
            .header(header::HOST, self.endpoint.host_header())
            .header(header::AUTHORIZATION, authorization)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_LENGTH, body.expose().len())
            .header(header::CONNECTION, "close")
            // Salinan di `Bytes` hyper tidak dapat dinolkan (sama dengan crate ses); penyangga asal dinolkan.
            .body(Full::new(Bytes::copy_from_slice(body.expose())))
            .map_err(|_| Failure::Rejected)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let status = response.status().as_u16();
        // Badan dibaca untuk klasifikasi saja; tidak pernah dicatat (memantulkan nomor dan teks berkode).
        let raw = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map(|c| c.to_bytes())
            .ok();
        classify(status, raw.as_deref())
    }
}

impl OtpSender for WablasSender {
    fn mode(&self) -> SenderMode {
        SenderMode::Whatsapp
    }

    fn new_code(&self) -> Option<SecretBytes> {
        random_code()
    }

    async fn send(&self, recipient: &LoginPhone, code: &SecretBytes) -> SendOutcome {
        match self.deliver(recipient, code).await {
            Ok(()) => {
                tracing::info!(provider = "wablas", "otp_sender_accepted");
                SendOutcome::Accepted
            }
            Err(f) => {
                tracing::warn!(
                    provider = "wablas",
                    reason = f.as_str(),
                    "otp_sender_failed"
                );
                f.outcome()
            }
        }
    }
}

/// Menghentikan task saat dibuang.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `phone=<62...>&message=<teks>&flag=instant` (percent-encoding form), dalam penyangga yang dinolkan saat dibuang.
/// `None` bila nomor atau kode tidak sah.
fn form_body(recipient: &LoginPhone, code: &SecretBytes) -> Option<SecretBytes> {
    let phone = recipient.expose().strip_prefix('+')?;
    if !phone.bytes().all(|b| b.is_ascii_digit()) || code.expose().len() != CODE_LEN {
        return None;
    }
    let code = std::str::from_utf8(code.expose()).ok()?;
    let (head, tail) = MESSAGE_TEMPLATE.split_once("{kode}")?;
    // Kapasitas cukup untuk seluruh badan, jadi tidak ada realokasi yang meninggalkan salinan kode.
    let mut out = Vec::with_capacity(1024);
    out.extend_from_slice(b"phone=");
    out.extend_from_slice(phone.as_bytes());
    out.extend_from_slice(b"&message=");
    for part in [head, code, tail] {
        percent_encode(part.as_bytes(), &mut out);
    }
    out.extend_from_slice(b"&flag=instant");
    Some(secret_bytes(out))
}

/// Percent-encoding: hanya `A-Za-z0-9-._~` yang dibiarkan.
fn percent_encode(input: &[u8], out: &mut Vec<u8>) {
    fn hex(n: u8) -> u8 {
        if n < 10 { b'0' + n } else { b'A' + (n - 10) }
    }
    for &b in input {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b);
        } else {
            out.extend_from_slice(&[b'%', hex(b >> 4), hex(b & 0x0f)]);
        }
    }
}

/// Bagian jawaban yang dipakai untuk klasifikasi (bidang lain, termasuk `data`, diabaikan).
#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    status: Option<serde_json::Value>,
    #[serde(default)]
    message: Option<serde_json::Value>,
    #[serde(default)]
    errors: Option<serde_json::Value>,
}

/// Status HTTP dan badan jawaban → hasil. Sukses hanya 2xx dengan `"status": true` (boolean).
pub fn classify(status: u16, raw: Option<&[u8]>) -> Result<(), Failure> {
    let reply = raw.and_then(|r| serde_json::from_slice::<Reply>(r).ok());
    if (200..=299).contains(&status) {
        let Some(reply) = reply else {
            return Err(Failure::InvalidResponse);
        };
        if reply.status == Some(serde_json::Value::Bool(true)) {
            return Ok(());
        }
        return Err(by_message(&reply).unwrap_or(Failure::Rejected));
    }
    let known = reply.as_ref().and_then(by_message);
    match status {
        429 => Err(Failure::Throttled),
        401 => Err(known.unwrap_or(Failure::Credentials)),
        403 => Err(known.unwrap_or(Failure::IpDenied)),
        422 => Err(known
            .or_else(|| reply.as_ref().and_then(phone_validation_error))
            .unwrap_or(Failure::Rejected)),
        400..=499 => Err(known.unwrap_or(Failure::Rejected)),
        500..=599 => Err(known.unwrap_or(Failure::ServerError)),
        _ => Err(Failure::InvalidResponse),
    }
}

/// Galat bisnis WABLAS dikenali dari teks `message` (sebagian dijawab HTTP 500 walau penyebabnya di klien,
/// `[SRC-1992]`). Perangkat dan kuota diperiksa lebih dulu supaya tidak pernah dianggap permanen.
fn by_message(reply: &Reply) -> Option<Failure> {
    let m = reply.message.as_ref()?.as_str()?.to_ascii_lowercase();
    if m.contains("device disconnected") || m.contains("scan qr") {
        Some(Failure::DeviceDisconnected)
    } else if m.contains("quota") {
        Some(Failure::Quota)
    } else if m.contains("phone") && m.contains("invalid") {
        Some(Failure::PhoneInvalid)
    } else if m.contains("token") || m.contains("secret key") || m.contains("package") {
        Some(Failure::Credentials)
    } else if m.contains("not authorized") {
        Some(Failure::IpDenied)
    } else {
        None
    }
}

/// 422 "Validation failed." dengan objek `errors` `[SRC-1992]`: kunci `phone` = nomor ditolak. Bentuk isi `errors`
/// tidak didokumentasikan `[TIDAK DIKETAHUI]`; hanya keberadaan kunci `phone` yang dibaca.
fn phone_validation_error(reply: &Reply) -> Option<Failure> {
    reply
        .errors
        .as_ref()?
        .as_object()?
        .contains_key("phone")
        .then_some(Failure::PhoneInvalid)
}

fn load_roots(path: &Path) -> Result<RootCertStore, WablasSetupError> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path)
        .map_err(|_| WablasSetupError::CaBundle)?
        .collect::<Result<_, _>>()
        .map_err(|_| WablasSetupError::CaBundle)?;
    let mut roots = RootCertStore::empty();
    let (added, _ignored) = roots.add_parsable_certificates(certs);
    if added == 0 {
        return Err(WablasSetupError::CaBundle);
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto::secret_bytes;

    fn reply(v: &str) -> Option<Vec<u8>> {
        Some(v.as_bytes().to_vec())
    }

    // trace: A32-T10, bentuk jawaban sukses SRC-1992 + uji langsung owner 2026-12-31 (nilai sintetis)
    #[test]
    fn success_requires_2xx_and_boolean_status_true() {
        let ok = r#"{"status":true,"message":"Message is pending and waiting to be processed","data":{"device_id":"ABC123","quota":10,"messages":[{"id":"00000000-0000-4000-8000-000000000000","phone":"6281200000000","message":"x","status":"pending","ref_id":""}]}}"#;
        assert_eq!(classify(200, reply(ok).as_deref()), Ok(()));
        assert_eq!(classify(201, reply(ok).as_deref()), Ok(()));
        assert_eq!(
            classify(200, reply(r#"{"status":"true"}"#).as_deref()),
            Err(Failure::Rejected)
        );
        assert_eq!(
            classify(
                200,
                reply(r#"{"status":false,"message":"lain"}"#).as_deref()
            ),
            Err(Failure::Rejected)
        );
        assert_eq!(
            classify(200, reply("<html>").as_deref()),
            Err(Failure::InvalidResponse)
        );
        assert_eq!(classify(200, None), Err(Failure::InvalidResponse));
        assert_eq!(
            classify(302, reply(ok).as_deref()),
            Err(Failure::InvalidResponse)
        );
    }

    // trace: A32-T10 pemetaan galat SRC-1992 (400/401/403/404/419/422/429/500)
    #[test]
    fn errors_map_conservatively() {
        let cases: &[(u16, &str, Failure)] = &[
            (
                401,
                r#"{"message":"Unauthenticated."}"#,
                Failure::Credentials,
            ),
            (
                403,
                r#"{"message":"Access denied: Your IP (x) is not authorized"}"#,
                Failure::IpDenied,
            ),
            (404, "", Failure::Rejected),
            (
                419,
                r#"{"message":"CSRF token mismatch."}"#,
                Failure::Credentials,
            ),
            (
                400,
                r#"{"status":false,"message":"maximum 50 data allowed per request"}"#,
                Failure::Rejected,
            ),
            (
                422,
                r#"{"message":"Validation failed.","errors":{"phone":["x"]}}"#,
                Failure::PhoneInvalid,
            ),
            (
                422,
                r#"{"message":"Validation failed.","errors":{"message":["x"]}}"#,
                Failure::Rejected,
            ),
            (
                429,
                r#"{"message":"Send rate limit exceeded","retry_after":30}"#,
                Failure::Throttled,
            ),
            (
                500,
                r#"{"status":false,"message":"device disconnected, need to scan qr code again"}"#,
                Failure::DeviceDisconnected,
            ),
            (
                500,
                r#"{"status":false,"message":"quota is not enough, please top up your quota"}"#,
                Failure::Quota,
            ),
            (
                500,
                r#"{"status":false,"message":"token invalid or device expired"}"#,
                Failure::Credentials,
            ),
            (
                500,
                r#"{"status":false,"message":"secret key invalid"}"#,
                Failure::Credentials,
            ),
            (
                500,
                r#"{"status":false,"message":"your package not support"}"#,
                Failure::Credentials,
            ),
            (
                500,
                r#"{"status":false,"message":"phone number param 0 invalid"}"#,
                Failure::PhoneInvalid,
            ),
            (
                500,
                r#"{"status":false,"message":"message param invalid"}"#,
                Failure::ServerError,
            ),
            (502, "bad gateway", Failure::ServerError),
            (500, r#"{"message":["bukan teks"]}"#, Failure::ServerError),
        ];
        for (status, body, want) in cases {
            assert_eq!(
                classify(*status, reply(body).as_deref()),
                Err(*want),
                "{status} {body}"
            );
        }
        // Hanya nomor tidak valid yang permanen; perangkat terputus dan kuota sementara.
        assert_eq!(Failure::PhoneInvalid.outcome(), SendOutcome::Permanent);
        for f in [
            Failure::DeviceDisconnected,
            Failure::Quota,
            Failure::Credentials,
            Failure::Throttled,
            Failure::Timeout,
            Failure::InvalidResponse,
        ] {
            assert_eq!(f.outcome(), SendOutcome::Temporary, "{}", f.as_str());
        }
    }

    // trace: A32-T10 lapis 1 (staging hanya domain WABLAS; tiruan lokal hanya Local)
    #[test]
    fn endpoint_rules() {
        let e = Endpoint::parse(DEFAULT_ENDPOINT, DemoEnv::Staging).unwrap();
        assert_eq!(e.host_header(), "smg.wablas.com");
        assert!(Endpoint::parse("https://smg.wablas.com/", DemoEnv::Staging).is_ok());
        for bad in [
            "http://smg.wablas.com",
            "https://smg.wablas.com/api",
            "https://user@smg.wablas.com",
            "https://smg.wablas.com?x=1",
            "https://SMG.wablas.com",
            "https://evilwablas.com",
            "https://smg.wablas.com.evil.test",
            "https://smg.wablas.com:8443",
            "https://localhost:8443",
            "",
        ] {
            assert_eq!(
                Endpoint::parse(bad, DemoEnv::Staging),
                Err(WablasSetupError::Endpoint),
                "{bad}"
            );
        }
        assert!(Endpoint::parse("https://localhost:8443", DemoEnv::Local).is_ok());
        assert!(Endpoint::parse("https://localhost:0", DemoEnv::Local).is_err());
    }

    // trace: A32-T10 bentuk badan; nomor tanpa `+`, kode di teks, tanpa kredensial
    #[test]
    fn form_body_shape() {
        let phone = LoginPhone::from_stored("+6281200000000").unwrap();
        let body = form_body(&phone, &secret_bytes(b"ZZ9ZZ9".to_vec())).unwrap();
        let text = String::from_utf8(body.expose().to_vec()).unwrap();
        assert!(text.starts_with(
            "phone=6281200000000&message=Kode%20masuk%20Ruang%20Sehat%3A%20ZZ9ZZ9.%20"
        ));
        assert!(text.ends_with("&flag=instant"));
        assert!(!text.contains('+') && !text.contains(' '));
        assert!(MESSAGE_TEMPLATE.len() < 1024);
        assert!(form_body(&phone, &secret_bytes(b"ZZ9".to_vec())).is_none());
    }

    #[test]
    fn credentials_and_errors_do_not_leak() {
        let c = WablasCredentials {
            token: Sensitive::new("tokenuji".to_string()),
            secret_key: Sensitive::new("rahasiauji".to_string()),
        };
        assert!(!format!("{c:?}").contains("uji"));
        assert!(valid_credential("abc"));
        assert!(!valid_credential(""));
        assert!(!valid_credential("a b"));
        assert!(!valid_credential(&"a".repeat(MAX_CREDENTIAL_LEN + 1)));
    }
}
