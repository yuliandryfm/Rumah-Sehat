//! Klien SMTP submission (CR-059; usulan amandemen ADR-026): penyerahan MIME mentah ke server SMTP kotak surat
//! (Hostinger Mail milik owner) dengan AUTH username/password.
//!
//! - TLS hanya [`TlsMode::Implicit`] (port 465) atau [`TlsMode::StartTls`] wajib (port 587); STARTTLS yang tidak
//!   ditawarkan server = galat, bukan jatuh ke teks polos. Tidak ada mode teks polos atau oportunistik.
//! - TLS rustls 0.23 dengan penyedia aws-lc-rs (sama dengan `crypto::tls_crypto_provider` [SRC-582]); root CA dari
//!   berkas PEM ([`SmtpConfig::ca_file`], production: bundel CA sistem kontainer, pola `SES_CA_FILE`).
//! - Satu koneksi per pesan, tanpa coba ulang; batas waktu satu pengiriman maksimum [`MAX_TIMEOUT`] (< batas tulis
//!   Keycloak 10 detik, sama dengan `ses::MAX_TIMEOUT`).
//! - Balasan 4xx = sementara, 5xx = permanen, kecuali penolakan autentikasi (530/534/535/538) yang dianggap
//!   sementara (masalah konfigurasi, bukan pesan; sama dengan SES 401/403).
//! - Kredensial dari OpenBao KV v2 ([`load_from_openbao`]).
//!
//! Kredensial, alamat, isi pesan, dan teks balasan server tidak pernah ditulis ke `Debug`, galat, atau log; crate
//! ini tidak menulis log.

mod client;
mod config;
mod credentials;
mod error;

pub use client::{Accepted, MAX_RAW_BYTES, RawEmail, SmtpClient};
pub use config::{MAX_TIMEOUT, SmtpConfig, SmtpCredentials, TlsMode, valid_host};
pub use credentials::{CredentialsError, FIELD_PASSWORD, FIELD_USERNAME, load_from_openbao};
pub use error::SmtpError;
