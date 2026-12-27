//! Penjaga kontrak aturan peringatan event log (TD-2220, TD-240; aturan `alert-contract`).
//!
//! Sumber tunggal kontrak ada di `docs/05-stack.md` §4.5: tabel yang kolom pertamanya satu nama event dalam
//! backtick (pesan `tracing` application log atau `event_type` security log). Setiap nama berstatus selain
//! `tertunda` (kolom terakhir) wajib masih ada sebagai literal string di kode non-test `apps/rs-backend/src`
//! atau `crates/observability/src`, supaya mengganti atau menghapus nama event di kode tidak diam-diam
//! mematikan aturan peringatan. Temuan juga dilaporkan bila bagian kontrak hilang, tabelnya kosong, atau
//! satu nama tercantum dua kali.
//!
//! Literal di blok `#[cfg(test)]`, berkas `tests.rs`, dan direktori `tests/` di bawah `src` tidak dihitung:
//! nama yang tinggal di test saja berarti kode sudah tidak memancarkannya. Batas yang diketahui: pemeriksa
//! ini membuktikan literal masih ada, bukan bahwa literal itu dipakai sebagai pesan log.

use crate::audit_coverage::strip_cfg_test;
use crate::lexer::scan;
use crate::{Finding, fs};
use std::collections::BTreeSet;
use std::path::Path;

/// Berkas dokumen yang memuat kontrak.
pub const DOC: &str = "docs/05-stack.md";
/// Awalan judul bagian kontrak.
pub const HEADING: &str = "### 4.5 Kontrak aturan peringatan";
/// Direktori kode (relatif root) yang dicari literalnya.
pub const SOURCE_DIRS: &[&str] = &["apps/rs-backend/src", "crates/observability/src"];
/// Status baris yang belum diperiksa (nama belum ada di kode).
pub const PENDING: &str = "tertunda";
const RULE: &str = "alert-contract";

/// Satu baris kontrak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractEntry {
    /// Nama event.
    pub name: String,
    /// Nomor baris di dokumen (1-based).
    pub line: usize,
    /// Benar bila status baris `tertunda`.
    pub pending: bool,
}

fn finding(line: usize, detail: &str, msg: impl Into<String>) -> Finding {
    Finding::new(RULE, DOC, line, detail, msg)
}

fn is_event_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// Mengurai baris kontrak dari isi dokumen. Galat bila judul bagian tidak ada.
pub fn parse(doc: &str) -> Result<Vec<ContractEntry>, String> {
    let mut lines = doc.lines().enumerate();
    if !lines.any(|(_, l)| l.starts_with(HEADING)) {
        return Err(format!("bagian `{HEADING}` tidak ada"));
    }
    let mut out = Vec::new();
    for (idx, line) in lines {
        if line.starts_with("## ") || line.starts_with("### ") {
            break;
        }
        let Some(row) = line.trim().strip_prefix('|') else {
            continue;
        };
        let cells: Vec<&str> = row
            .trim_end()
            .trim_end_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        let Some(first) = cells.first() else {
            continue;
        };
        let Some(name) = first
            .strip_prefix('`')
            .and_then(|s| s.strip_suffix('`'))
            .filter(|s| is_event_name(s))
        else {
            continue;
        };
        let pending = cells.last().is_some_and(|s| *s == PENDING);
        out.push(ContractEntry {
            name: name.to_string(),
            line: idx + 1,
            pending,
        });
    }
    Ok(out)
}

/// Isi literal string di luar kode test pada satu berkas sumber.
pub fn non_test_literals(src: &str) -> Vec<String> {
    let scanned = scan(src);
    let stripped = strip_cfg_test(&scanned.code);
    let code = scanned.code.as_bytes();
    let kept = stripped.as_bytes();
    scanned
        .literals
        .into_iter()
        .filter(|(off, _)| {
            // Tanda kutip pembuka tetap ada di kode hasil pindai; `strip_cfg_test` mengosongkannya bila literal
            // berada di item `#[cfg(test)]`. Prefiks `r`/`b` sudah dikosongkan pemindai, jadi cari kutipnya.
            let quote = code
                .get(*off..)
                .and_then(|rest| rest.iter().position(|c| *c == b'"'))
                .map(|p| off + p);
            quote.is_some_and(|q| kept.get(q) == Some(&b'"'))
        })
        .map(|(_, body)| body)
        .collect()
}

/// Inti pemeriksaan (murni): `doc` = isi dokumen kontrak, `literals` = literal string kode non-test.
pub fn check_contract(doc: &str, literals: &BTreeSet<String>) -> Vec<Finding> {
    let entries = match parse(doc) {
        Ok(e) => e,
        Err(e) => return vec![finding(0, "missing", e)],
    };
    if entries.is_empty() {
        return vec![finding(
            0,
            "empty",
            "tabel kontrak aturan peringatan tidak memuat nama event",
        )];
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for e in &entries {
        if !seen.insert(e.name.as_str()) {
            out.push(finding(
                e.line,
                &e.name,
                format!("nama event `{}` tercantum lebih dari sekali", e.name),
            ));
        }
        if !e.pending && !literals.contains(&e.name) {
            out.push(finding(
                e.line,
                &e.name,
                format!(
                    "nama event `{}` di kontrak aturan peringatan tidak ada lagi sebagai literal di {}; \
                     perbarui kontrak bersama perubahan nama log, atau tandai `{PENDING}`",
                    e.name,
                    SOURCE_DIRS.join(", ")
                ),
            ));
        }
    }
    out
}

fn is_test_file(rel: &str) -> bool {
    rel.ends_with("/tests.rs") || rel.contains("/tests/")
}

/// Memeriksa kontrak di `root`.
pub fn check(root: &Path) -> Vec<Finding> {
    let Ok(doc) = std::fs::read_to_string(root.join(DOC)) else {
        return vec![finding(0, "missing", format!("{DOC} tidak ada"))];
    };
    let mut literals = BTreeSet::new();
    for dir in SOURCE_DIRS {
        for p in fs::files_with_ext(&root.join(dir), "rs") {
            let rel = fs::rel(root, &p);
            if is_test_file(&rel) {
                continue;
            }
            if let Ok(src) = std::fs::read_to_string(&p) {
                literals.extend(non_test_literals(&src));
            }
        }
    }
    check_contract(&doc, &literals)
}
