//! Perlengkapan test klien SMTP: CA uji dibangkitkan saat test (openssl CLI, pola crate email-relay) dan server SMTP
//! tiruan ber-TLS (TLS implisit atau STARTTLS) dengan perilaku yang dapat diatur. Tanpa jaringan luar: semua di
//! 127.0.0.1, alamat berdomain `.invalid`, kredensial sintetis. openssl wajib ada di PATH: bila tidak, test GAGAL.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

pub const USERNAME: &str = "noreply@uji.invalid";
pub const PASSWORD: &str = "sandi-uji-SINTETIS-123";
pub const FROM: &str = "noreply@uji.invalid";
pub const RCPT: &str = "pasien.uji@uji.invalid";

// ------------------------------------------------------------------------------------------- PKI uji

pub struct TestPki {
    pub dir: PathBuf,
    pub ca: PathBuf,
    pub cert: PathBuf,
    pub key: PathBuf,
}

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("openssl tidak dapat dijalankan (wajib untuk test TLS): {e}"));
    assert!(
        out.status.success(),
        "openssl {args:?} gagal: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

impl TestPki {
    /// CA uji + sertifikat server dengan SAN `san` (mis. `DNS:localhost,IP:127.0.0.1`), EC P-256, berlaku 1 hari.
    pub fn generate(san: &str) -> Self {
        let mut rnd = [0u8; 8];
        crypto::fill_random(&mut rnd).unwrap();
        let tag: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("rs-smtp-submit-uji-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        openssl(
            &dir,
            &[
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-keyout",
                "ca.key",
                "-out",
                "ca.pem",
                "-days",
                "1",
                "-subj",
                "/CN=rs-uji-ca",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign,cRLSign",
            ],
        );
        openssl(
            &dir,
            &[
                "req",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-keyout",
                "server.key",
                "-out",
                "server.csr",
                "-subj",
                "/CN=smtp-tiruan",
            ],
        );
        std::fs::write(
            dir.join("ext.cnf"),
            format!(
                "subjectAltName={san}\n\
                 basicConstraints=critical,CA:FALSE\n\
                 keyUsage=critical,digitalSignature\n\
                 extendedKeyUsage=serverAuth\n"
            ),
        )
        .unwrap();
        openssl(
            &dir,
            &[
                "x509",
                "-req",
                "-in",
                "server.csr",
                "-CA",
                "ca.pem",
                "-CAkey",
                "ca.key",
                "-CAcreateserial",
                "-out",
                "server.pem",
                "-days",
                "1",
                "-extfile",
                "ext.cnf",
            ],
        );
        Self {
            ca: dir.join("ca.pem"),
            cert: dir.join("server.pem"),
            key: dir.join("server.key"),
            dir,
        }
    }

    pub fn acceptor(&self) -> TlsAcceptor {
        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&self.cert)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let key = PrivateKeyDer::from_pem_file(&self.key).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(crypto::tls_crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }
}

impl Drop for TestPki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ------------------------------------------------------------------------------------------- server tiruan

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// TLS sejak awal.
    Implicit,
    /// Teks polos + STARTTLS.
    StartTls,
    /// Teks polos saja di port yang seharusnya TLS implisit (klien harus gagal TLS).
    PlainOnly,
}

/// Perilaku server tiruan.
#[derive(Clone, Debug)]
pub struct Behavior {
    pub mode: Mode,
    /// STARTTLS ditawarkan di EHLO teks polos.
    pub offer_starttls: bool,
    /// AUTH PLAIN ditawarkan di EHLO terenkripsi.
    pub offer_auth: bool,
    /// Balasan AUTH (235 = diterima).
    pub auth_reply: &'static str,
    /// Balasan RCPT.
    pub rcpt_reply: &'static str,
    /// Balasan akhir DATA.
    pub data_reply: &'static str,
    /// Jeda sebelum salam (untuk uji batas waktu).
    pub greeting_delay: Duration,
    /// Byte tambahan dikirim bersama balasan 220 STARTTLS (uji injeksi).
    pub inject_after_starttls: &'static str,
}

impl Behavior {
    pub fn ok(mode: Mode) -> Self {
        Self {
            mode,
            offer_starttls: true,
            offer_auth: true,
            auth_reply: "235 2.7.0 Authentication successful",
            rcpt_reply: "250 2.1.5 Ok",
            data_reply: "250 2.0.0 Ok: queued as 4QUEUE42",
            greeting_delay: Duration::ZERO,
            inject_after_starttls: "",
        }
    }
}

/// Catatan satu sesi.
#[derive(Clone, Debug, Default)]
pub struct Record {
    /// Perintah yang diterima beserta status TLS saat itu (`true` = di dalam TLS). Baris AUTH disamarkan.
    pub commands: Vec<(String, bool)>,
    /// (username, password) dari AUTH PLAIN, beserta status TLS.
    pub auth: Option<(String, String, bool)>,
    pub mail_from: Option<String>,
    pub rcpt_to: Vec<String>,
    /// Isi DATA sesudah dot-unstuffing, tanpa penanda akhir.
    pub data: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct FakeSmtp {
    pub port: u16,
    pub records: Arc<Mutex<Vec<Record>>>,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

impl FakeSmtp {
    pub async fn start(pki: &TestPki, behavior: Behavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let records = Arc::new(Mutex::new(Vec::new()));
        let acceptor = pki.acceptor();
        let rec = Arc::clone(&records);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                let behavior = behavior.clone();
                let rec = Arc::clone(&rec);
                tokio::spawn(async move {
                    let mut record = Record::default();
                    let _ = session(tcp, acceptor, &behavior, &mut record).await;
                    rec.lock().unwrap().push(record);
                });
            }
        });
        Self { port, records }
    }

    pub fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }
}

async fn write(s: &mut BufReader<Box<dyn Io>>, line: &str) -> std::io::Result<()> {
    s.get_mut().write_all(line.as_bytes()).await?;
    s.get_mut().write_all(b"\r\n").await?;
    s.get_mut().flush().await
}

async fn session(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    b: &Behavior,
    rec: &mut Record,
) -> std::io::Result<()> {
    tokio::time::sleep(b.greeting_delay).await;
    let (stream, mut secure): (Box<dyn Io>, bool) = match b.mode {
        Mode::Implicit => (Box::new(acceptor.accept(tcp).await?), true),
        Mode::StartTls | Mode::PlainOnly => (Box::new(tcp), false),
    };
    let mut s = BufReader::new(stream);
    write(&mut s, "220 smtp-tiruan.uji.invalid ESMTP").await?;
    let mut authed = false;
    loop {
        let mut line = String::new();
        if s.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let cmd = line.trim_end().to_string();
        let upper = cmd.to_ascii_uppercase();
        let logged = if upper.starts_with("AUTH ") {
            "AUTH ***".to_string()
        } else {
            cmd.clone()
        };
        rec.commands.push((logged, secure));
        if upper.starts_with("EHLO") {
            s.get_mut()
                .write_all(b"250-smtp-tiruan.uji.invalid\r\n")
                .await?;
            if !secure && b.offer_starttls && b.mode == Mode::StartTls {
                s.get_mut().write_all(b"250-STARTTLS\r\n").await?;
            }
            if b.offer_auth {
                // Server ini menawarkan AUTH juga di teks polos: klien tetap wajib tidak memakainya sebelum TLS.
                s.get_mut().write_all(b"250-AUTH PLAIN\r\n").await?;
            }
            write(&mut s, "250 8BITMIME").await?;
        } else if upper == "STARTTLS" {
            if secure || !b.offer_starttls {
                write(&mut s, "502 5.5.1 Not supported").await?;
                continue;
            }
            s.get_mut()
                .write_all(format!("220 2.0.0 Ready\r\n{}", b.inject_after_starttls).as_bytes())
                .await?;
            s.get_mut().flush().await?;
            if !b.inject_after_starttls.is_empty() {
                // Klien yang benar memutus koneksi; tunggu sebentar lalu selesai.
                let mut sink = Vec::new();
                let _ = tokio::time::timeout(Duration::from_millis(500), s.read_to_end(&mut sink))
                    .await;
                return Ok(());
            }
            let inner = s.into_inner();
            let tls = acceptor.accept(inner).await?;
            s = BufReader::new(Box::new(tls));
            secure = true;
        } else if let Some(arg) = cmd.strip_prefix("AUTH PLAIN ") {
            let decoded = STANDARD.decode(arg.trim()).unwrap_or_default();
            let parts: Vec<&[u8]> = decoded.split(|c| *c == 0).collect();
            if parts.len() == 3 {
                rec.auth = Some((
                    String::from_utf8_lossy(parts[1]).to_string(),
                    String::from_utf8_lossy(parts[2]).to_string(),
                    secure,
                ));
            }
            authed = b.auth_reply.starts_with("235");
            write(&mut s, b.auth_reply).await?;
        } else if upper.starts_with("MAIL FROM:") {
            if !authed {
                write(&mut s, "530 5.7.0 Authentication required").await?;
                continue;
            }
            rec.mail_from = Some(cmd["MAIL FROM:".len()..].to_string());
            write(&mut s, "250 2.1.0 Ok").await?;
        } else if upper.starts_with("RCPT TO:") {
            rec.rcpt_to.push(cmd["RCPT TO:".len()..].to_string());
            write(&mut s, b.rcpt_reply).await?;
        } else if upper == "DATA" {
            write(&mut s, "354 End data with <CR><LF>.<CR><LF>").await?;
            let mut data = Vec::new();
            loop {
                let mut l = Vec::new();
                if s.read_until(b'\n', &mut l).await? == 0 {
                    return Ok(());
                }
                if l == b".\r\n" {
                    break;
                }
                if l.first() == Some(&b'.') {
                    l.remove(0);
                }
                data.extend_from_slice(&l);
            }
            rec.data = Some(data);
            write(&mut s, b.data_reply).await?;
        } else if upper == "QUIT" {
            write(&mut s, "221 2.0.0 Bye").await?;
            return Ok(());
        } else if upper == "RSET" || upper == "NOOP" {
            write(&mut s, "250 2.0.0 Ok").await?;
        } else {
            write(&mut s, "500 5.5.2 Unknown command").await?;
        }
    }
}

/// Server yang menerima koneksi tetapi tidak pernah mengirim apa pun (uji batas waktu).
pub async fn silent_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((tcp, _)) = listener.accept().await {
            held.push(tcp);
        }
    });
    port
}
