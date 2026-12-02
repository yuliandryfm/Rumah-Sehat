//! Alat bersama test HTTPS relay: PKI swatanda tangan sementara dan klien HTTPS mentah.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Direktori sertifikat dan kunci sementara; dihapus saat drop.
pub struct Pki(PathBuf);

impl Pki {
    /// Sertifikat swatanda tangan EC P-256, SAN localhost, berlaku 1 hari.
    pub fn generate() -> Self {
        let mut rnd = [0u8; 8];
        crypto::fill_random(&mut rnd).unwrap();
        let tag: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("rs-otp-relay-uji-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let args = "req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout key.pem \
                    -out cert.pem -days 1 -subj /CN=localhost -addext subjectAltName=DNS:localhost \
                    -addext basicConstraints=critical,CA:FALSE";
        let out = Command::new("openssl")
            .current_dir(&dir)
            .args(args.split_whitespace())
            .output()
            .expect("openssl wajib ada");
        assert!(out.status.success());
        Self(dir)
    }
    pub fn path(&self, f: &str) -> PathBuf {
        Path::new(&self.0).join(f)
    }
}

impl Drop for Pki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Koneksi TLS ke relay yang sudah selesai jabat tangan; belum ada byte HTTP yang dikirim.
pub async fn connect(pki: &Pki, port: u16) -> tokio_rustls::client::TlsStream<TcpStream> {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_file(pki.path("cert.pem")).unwrap())
        .unwrap();
    let config = rustls::ClientConfig::builder_with_provider(crypto::tls_crypto_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap()
}

/// Satu permintaan HTTPS mentah; mengembalikan status dan seluruh jawaban.
pub async fn raw(pki: &Pki, port: u16, request: &str) -> (u16, String) {
    let mut s = connect(pki, port).await;
    s.write_all(request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    // Server boleh menutup tanpa close_notify; yang dinilai hanya isi yang sudah diterima.
    let _ = s.read_to_end(&mut out).await;
    let text = String::from_utf8(out).unwrap();
    let status = text.split(' ').nth(1).unwrap().parse().unwrap();
    (status, text)
}
