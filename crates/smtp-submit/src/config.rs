//! Konfigurasi klien SMTP (CR-059).
//!
//! - Host: nama DNS huruf kecil atau alamat IPv4 literal; nama yang sama dipakai untuk SNI dan verifikasi
//!   sertifikat. Hostinger: `smtp.hostinger.com`, 465 TLS implisit atau 587 STARTTLS (SRC-1964).
//! - Batas waktu satu pengiriman `1 ms ..= MAX_TIMEOUT` (< batas tulis Keycloak 10000 ms [SRC-301]).

use crate::error::SmtpError;
use foundation::Sensitive;
use std::fmt;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

/// Batas waktu maksimum satu pengiriman (koneksi + TLS + AUTH + DATA); sama dengan `ses::MAX_TIMEOUT`.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(9);

/// Cara TLS dipasang. Tidak ada mode teks polos atau STARTTLS oportunistik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    /// TLS sejak awal koneksi (submissions, port 465).
    Implicit,
    /// Teks polos sampai STARTTLS yang WAJIB berhasil sebelum AUTH (submission, port 587).
    StartTls,
}

impl std::str::FromStr for TlsMode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "implicit" => Ok(Self::Implicit),
            "starttls" => Ok(Self::StartTls),
            _ => Err(()),
        }
    }
}

/// Kredensial AUTH kotak surat. Tidak pernah muncul di `Debug`.
#[derive(Clone)]
pub struct SmtpCredentials {
    /// Nama pengguna (Hostinger: alamat kotak surat lengkap); tidak dicatat di log.
    pub username: String,
    /// Kata sandi.
    pub password: Sensitive<String>,
}

impl fmt::Debug for SmtpCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SmtpCredentials([REDACTED])")
    }
}

impl SmtpCredentials {
    /// Memvalidasi bentuk: nama pengguna ASCII tercetak tanpa spasi 1-254 byte; kata sandi 1-256 byte tanpa
    /// karakter kontrol.
    pub fn validate(&self) -> Result<(), SmtpError> {
        let u = &self.username;
        if !(1..=254).contains(&u.len()) || !u.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(SmtpError::InvalidConfig("username"));
        }
        let p = self.password.expose();
        if !(1..=256).contains(&p.len()) || p.chars().any(char::is_control) {
            return Err(SmtpError::InvalidConfig("password"));
        }
        Ok(())
    }
}

/// Konfigurasi klien SMTP.
#[derive(Debug, Clone)]
pub struct SmtpConfig {
    /// Host server SMTP.
    pub host: String,
    /// Port (Hostinger: 465 untuk [`TlsMode::Implicit`], 587 untuk [`TlsMode::StartTls`]).
    pub port: u16,
    /// Cara TLS.
    pub tls_mode: TlsMode,
    /// Berkas PEM berisi CA tepercaya (production: bundel CA sistem kontainer).
    pub ca_file: PathBuf,
    /// Batas waktu satu pengiriman, `1 ms ..= MAX_TIMEOUT`.
    pub timeout: Duration,
    /// Kredensial AUTH.
    pub credentials: SmtpCredentials,
}

/// Nama DNS huruf kecil (label 1-63, tanpa `-` di tepi) atau IPv4 literal.
pub fn valid_host(host: &str) -> bool {
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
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
        // Label terakhir yang seluruhnya angka bukan nama DNS (cegah IPv4 setengah jadi seperti `10.0.0`).
        && !host
            .rsplit('.')
            .next()
            .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()))
}

impl SmtpConfig {
    pub(crate) fn validate(&self) -> Result<(), SmtpError> {
        if !valid_host(&self.host) {
            return Err(SmtpError::InvalidConfig("host"));
        }
        if self.port == 0 {
            return Err(SmtpError::InvalidConfig("port"));
        }
        if self.timeout.is_zero() || self.timeout > MAX_TIMEOUT {
            return Err(SmtpError::InvalidConfig("timeout"));
        }
        self.credentials.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SmtpConfig {
        SmtpConfig {
            host: "smtp.hostinger.com".to_string(),
            port: 465,
            tls_mode: TlsMode::Implicit,
            ca_file: PathBuf::from("/etc/ssl/certs/ca-certificates.crt"),
            timeout: Duration::from_secs(8),
            credentials: SmtpCredentials {
                username: "noreply@uji.invalid".to_string(),
                password: Sensitive::new("sandi-uji-RAHASIA".to_string()),
            },
        }
    }

    #[test]
    fn valid_config_passes() {
        assert!(cfg().validate().is_ok());
    }

    #[test]
    fn tls_mode_parses_only_safe_modes() {
        assert_eq!("implicit".parse::<TlsMode>(), Ok(TlsMode::Implicit));
        assert_eq!("starttls".parse::<TlsMode>(), Ok(TlsMode::StartTls));
        for bad in ["none", "plain", "opportunistic", "STARTTLS", "", "tls"] {
            assert!(bad.parse::<TlsMode>().is_err(), "{bad}");
        }
    }

    #[test]
    fn timeout_must_be_below_keycloak_write_timeout() {
        let mut c = cfg();
        c.timeout = Duration::from_millis(9_001);
        assert_eq!(c.validate(), Err(SmtpError::InvalidConfig("timeout")));
        c.timeout = Duration::ZERO;
        assert_eq!(c.validate(), Err(SmtpError::InvalidConfig("timeout")));
        c.timeout = MAX_TIMEOUT;
        assert!(c.validate().is_ok());
    }

    #[test]
    fn host_and_port_are_validated() {
        for ok in [
            "smtp.hostinger.com",
            "localhost",
            "127.0.0.1",
            "mail-1.uji.invalid",
        ] {
            assert!(valid_host(ok), "{ok}");
        }
        for bad in [
            "",
            "SMTP.hostinger.com",
            "smtp.hostinger.com:465",
            "u@smtp.hostinger.com",
            "-a.b",
            "a..b",
            "10.0.0",
            "[::1]",
            "smtp hostinger",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
        let mut c = cfg();
        c.port = 0;
        assert_eq!(c.validate(), Err(SmtpError::InvalidConfig("port")));
    }

    #[test]
    fn credentials_are_validated_and_redacted() {
        let mut c = cfg();
        c.credentials.username = "a b".to_string();
        assert_eq!(c.validate(), Err(SmtpError::InvalidConfig("username")));
        let mut c = cfg();
        c.credentials.password = Sensitive::new(String::new());
        assert_eq!(c.validate(), Err(SmtpError::InvalidConfig("password")));
        c.credentials.password = Sensitive::new("a\nb".to_string());
        assert_eq!(c.validate(), Err(SmtpError::InvalidConfig("password")));
        let out = format!("{:?}", cfg());
        assert!(
            !out.contains("RAHASIA") && !out.contains("noreply@uji.invalid"),
            "{out}"
        );
    }
}
