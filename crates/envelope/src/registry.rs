//! Pembaca registry `rc` dari `docs/05-response-codes.md` (§3 dan §4).
//!
//! Dokumen itu sumber kebenaran daftar kode (ADR-034 butir 8). Pembaca ini mengurai baris tabel yang kolom
//! pertamanya kode 4 digit dalam backtick, kolom kedua status HTTP (untuk `0000`: `200/201/202`), kolom ketiga pesan.
//! Baris yang kolom pertamanya angka dengan panjang lain ditolak, bukan dilewati. Dipakai test `tests/registry.rs`
//! dan boleh dipakai test modul lain.

use crate::code::{is_success_rc, is_valid_shape};
use std::fmt;

/// Satu baris registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryEntry {
    pub rc: String,
    /// Status HTTP yang boleh membawa kode ini (tepat satu, kecuali `0000`).
    pub http: Vec<u16>,
    pub message: String,
}

/// Galat isi registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// Baris kode dengan bentuk kode, kolom HTTP, atau pesan tidak sah.
    MalformedRow(String),
    /// Status HTTP tidak cocok dengan kode: `0000` hanya 2xx, kode lain tepat satu status 4xx/5xx.
    HttpMismatch(String),
    /// Kode muncul lebih dari sekali (satu kode satu arti).
    Duplicate(String),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedRow(c) => write!(f, "baris registry tidak sah untuk kode {c}"),
            Self::HttpMismatch(c) => write!(f, "kolom HTTP tidak cocok untuk kode {c}"),
            Self::Duplicate(c) => write!(f, "kode {c} terdaftar lebih dari sekali"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// Mengurai teks Markdown registry. Gagal bila ada baris kode yang rusak, HTTP tidak konsisten, atau kode ganda.
pub fn parse(markdown: &str) -> Result<Vec<RegistryEntry>, RegistryError> {
    let mut entries: Vec<RegistryEntry> = Vec::new();
    for line in markdown.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let mut cells = line.trim_matches('|').split('|').map(str::trim);
        let first = cells.next().unwrap_or_default();
        let Some(rc) = first
            .strip_prefix('`')
            .and_then(|s| s.strip_suffix('`'))
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        let malformed = || RegistryError::MalformedRow(rc.to_string());
        if !is_valid_shape(rc) {
            return Err(malformed());
        }
        let http: Vec<u16> = cells
            .next()
            .unwrap_or_default()
            .split('/')
            .map(|c| c.trim().parse::<u16>())
            .collect::<Result<_, _>>()
            .map_err(|_| malformed())?;
        let message = cells
            .next()
            .filter(|m| !m.is_empty())
            .ok_or_else(malformed)?;
        let consistent = if is_success_rc(rc) {
            http.iter().all(|h| (200..300).contains(h))
        } else {
            matches!(http.as_slice(), [h] if (400..600).contains(h))
        };
        if !consistent {
            return Err(RegistryError::HttpMismatch(rc.to_string()));
        }
        if entries.iter().any(|e| e.rc == rc) {
            return Err(RegistryError::Duplicate(rc.to_string()));
        }
        entries.push(RegistryEntry {
            rc: rc.to_string(),
            http,
            message: message.to_string(),
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
| `rc` | HTTP | `message` |
| --- | --- | --- |
| `0000` | 200/201/202 | Berhasil | Sukses |
| `3001` | 404 | Data tidak ditemukan | x |
| — | — | — | — |
";

    #[test]
    fn parses_code_rows_only() {
        let e = parse(SAMPLE).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].rc, "0000");
        assert_eq!(e[0].http, [200, 201, 202]);
        assert_eq!(e[1].http, [404]);
        assert_eq!(e[1].message, "Data tidak ditemukan");
    }

    #[test]
    fn rejects_http_mismatch_duplicate_and_malformed() {
        let mismatch = |c: &str| Err(RegistryError::HttpMismatch(c.into()));
        let malformed = |c: &str| Err(RegistryError::MalformedRow(c.into()));
        assert_eq!(parse("| `0000` | 200/404 | X |"), mismatch("0000"));
        assert_eq!(parse("| `3001` | 200 | X |"), mismatch("3001"));
        assert_eq!(parse("| `3001` | 404/409 | X |"), mismatch("3001"));
        assert_eq!(parse("| `3001` | 302 | X |"), mismatch("3001"));
        assert_eq!(
            parse("| `3001` | 404 | A |\n| `3001` | 404 | B |"),
            Err(RegistryError::Duplicate("3001".into()))
        );
        assert_eq!(parse("| `3001` | empat | A |"), malformed("3001"));
        assert_eq!(parse("| `3001` | 404 |  |"), malformed("3001"));
        assert_eq!(parse("| `3001` |"), malformed("3001"));
        assert_eq!(parse("| `4040001` | 404 | A |"), malformed("4040001"));
        assert_eq!(parse("| `301` | 404 | A |"), malformed("301"));
    }
}
