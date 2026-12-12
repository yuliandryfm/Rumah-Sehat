//! Galat klien SMTP. Varian tidak pernah membawa kredensial, alamat, isi pesan, atau teks balasan server (teks
//! balasan dapat menggemakan alamat), sehingga aman dicatat sebagai jenis galat (ADR-005, ADR-010).

use std::fmt;

/// Galat pengiriman atau konfigurasi SMTP.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SmtpError {
    /// Konfigurasi tidak valid; isinya nama field, bukan nilai.
    InvalidConfig(&'static str),
    /// Berkas CA tidak dapat dibaca atau tidak memuat sertifikat yang dapat dipakai.
    CaBundle,
    /// Masukan pengiriman tidak valid (alamat, ukuran); isinya nama field.
    InvalidInput(&'static str),
    /// Koneksi TCP gagal atau terputus.
    Unavailable,
    /// Jabat tangan TLS gagal (sertifikat tidak dipercaya, nama tidak cocok, protokol).
    Tls,
    /// Server tidak menawarkan STARTTLS padahal mode STARTTLS wajib (tidak pernah jatuh ke teks polos).
    StartTlsUnavailable,
    /// Server tidak menawarkan mekanisme AUTH yang didukung (PLAIN/LOGIN).
    AuthUnavailable,
    /// Tidak ada jawaban dalam batas waktu.
    Timeout,
    /// Server menolak autentikasi atau mewajibkannya (530/534/535/538): masalah konfigurasi, dicoba ulang.
    AuthRejected {
        /// Kode balasan SMTP.
        code: u16,
    },
    /// Balasan 4xx lain.
    Transient {
        /// Kode balasan SMTP.
        code: u16,
    },
    /// Balasan 5xx lain: pesan atau alamat ditolak permanen.
    Rejected {
        /// Kode balasan SMTP.
        code: u16,
    },
    /// Balasan server rusak atau galat protokol lain di sisi klien.
    InvalidResponse,
}

impl SmtpError {
    /// Galat sementara (pantas dicoba ulang): semua kecuali [`Self::Rejected`], [`Self::InvalidInput`],
    /// [`Self::InvalidConfig`], dan [`Self::CaBundle`].
    pub fn is_temporary(&self) -> bool {
        matches!(
            self,
            Self::Unavailable
                | Self::Tls
                | Self::StartTlsUnavailable
                | Self::AuthUnavailable
                | Self::Timeout
                | Self::AuthRejected { .. }
                | Self::Transient { .. }
                | Self::InvalidResponse
        )
    }

    /// Label pendek untuk log (tanpa nilai).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "invalid_config",
            Self::CaBundle => "ca_bundle",
            Self::InvalidInput(_) => "invalid_input",
            Self::Unavailable => "unavailable",
            Self::Tls => "tls",
            Self::StartTlsUnavailable => "starttls_unavailable",
            Self::AuthUnavailable => "auth_unavailable",
            Self::Timeout => "timeout",
            Self::AuthRejected { .. } => "auth_rejected",
            Self::Transient { .. } => "transient",
            Self::Rejected { .. } => "rejected",
            Self::InvalidResponse => "invalid_response",
        }
    }

    /// Kode balasan SMTP bila ada.
    pub fn code(&self) -> Option<u16> {
        match self {
            Self::AuthRejected { code } | Self::Transient { code } | Self::Rejected { code } => {
                Some(*code)
            }
            _ => None,
        }
    }

    /// Klasifikasi kode balasan negatif SMTP.
    pub(crate) fn from_code(code: u16) -> Self {
        match code {
            530 | 534 | 535 | 538 => Self::AuthRejected { code },
            400..=499 => Self::Transient { code },
            500..=599 => Self::Rejected { code },
            _ => Self::InvalidResponse,
        }
    }
}

impl fmt::Display for SmtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(name) => write!(f, "konfigurasi SMTP tidak valid: {name}"),
            Self::InvalidInput(name) => write!(f, "masukan SMTP tidak valid: {name}"),
            Self::AuthRejected { code } | Self::Transient { code } | Self::Rejected { code } => {
                write!(f, "server SMTP menjawab {code} ({})", self.kind())
            }
            other => write!(f, "galat SMTP: {}", other.kind()),
        }
    }
}

impl std::error::Error for SmtpError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_codes_map_to_temporary_or_permanent() {
        assert_eq!(
            SmtpError::from_code(421),
            SmtpError::Transient { code: 421 }
        );
        assert_eq!(
            SmtpError::from_code(452),
            SmtpError::Transient { code: 452 }
        );
        assert_eq!(
            SmtpError::from_code(454),
            SmtpError::Transient { code: 454 }
        );
        assert_eq!(SmtpError::from_code(550), SmtpError::Rejected { code: 550 });
        assert_eq!(SmtpError::from_code(554), SmtpError::Rejected { code: 554 });
        for c in [530, 534, 535, 538] {
            assert_eq!(SmtpError::from_code(c), SmtpError::AuthRejected { code: c });
            assert!(SmtpError::from_code(c).is_temporary());
        }
        assert!(SmtpError::from_code(451).is_temporary());
        assert!(!SmtpError::from_code(550).is_temporary());
        assert_eq!(SmtpError::from_code(250), SmtpError::InvalidResponse);
    }

    #[test]
    fn display_has_no_values() {
        assert_eq!(
            SmtpError::Rejected { code: 550 }.to_string(),
            "server SMTP menjawab 550 (rejected)"
        );
        assert_eq!(SmtpError::Tls.to_string(), "galat SMTP: tls");
        assert!(!SmtpError::InvalidInput("to").is_temporary());
        assert!(!SmtpError::CaBundle.is_temporary());
    }
}
