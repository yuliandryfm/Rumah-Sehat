//! Pemeriksaan registry `response_code` (F1-T09; registry §5 butir 6, KEPUTUSAN-82).
//!
//! Berjalan lewat `cargo test --workspace` di `scripts/verify.sh`. Memeriksa:
//! 1. dokumen `docs/05-response-codes.md` dapat diurai, tanpa kode ganda, kolom HTTP konsisten;
//! 2. `codes::ALL` + `codes::MODULE` sama persis (dua arah, termasuk status HTTP dan pesan) dengan dokumen;
//! 3. daftar `rc` dan status HTTP-nya sama dengan tabel ADR-034 (dua arah);
//! 4. konstruktor `ResponseCode` hanya dipanggil di `crates/envelope` (kode didefinisikan satu kali).

// Berkas test: unwrap/panic di helper diperbolehkan (coding-standards §3.4); clippy.toml hanya
// membebaskan fungsi #[test], bukan helper.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use envelope::codes;
use envelope::registry::{RegistryEntry, parse};
use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap()
}

fn load_registry() -> Vec<RegistryEntry> {
    let path = workspace_root().join("docs/05-response-codes.md");
    let text = fs::read_to_string(&path).unwrap();
    parse(&text).unwrap()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Mengambil argumen pertama dari setiap pemanggilan konstruktor `ResponseCode`; `None` bila bukan literal.
fn constructed_codes(source: &str) -> Vec<Option<String>> {
    // concat! agar pola tidak muncul utuh di berkas ini dan tidak dipindai sebagai pemakaian.
    const PAT: &str = concat!("ResponseCode", "::new(");
    let mut found = Vec::new();
    let mut rest = source;
    while let Some(i) = rest.find(PAT) {
        rest = &rest[i + PAT.len()..];
        found.push(
            rest.trim_start()
                .strip_prefix('"')
                .and_then(|a| a.split_once('"'))
                .map(|(rc, _)| rc.to_string()),
        );
    }
    found
}

#[test]
fn registry_document_is_parseable_and_non_empty() {
    let reg = load_registry();
    // Tiga kode sukses berbagi satu baris `0000`.
    assert_eq!(reg.len(), codes::ALL.len() + codes::MODULE.len() - 2);
}

#[test]
fn codes_match_registry_both_ways() {
    let reg = load_registry();
    let all: Vec<_> = codes::ALL.iter().chain(&codes::MODULE).collect();
    for c in &all {
        let e = reg
            .iter()
            .find(|e| e.rc == c.as_str())
            .unwrap_or_else(|| panic!("{} tidak ada di registry", c.as_str()));
        assert_eq!(e.message, c.message(), "{}", c.as_str());
    }
    for e in &reg {
        let mut used: Vec<u16> = all
            .iter()
            .filter(|c| c.as_str() == e.rc)
            .map(|c| c.http_status().as_u16())
            .collect();
        used.sort_unstable();
        assert_eq!(used, e.http, "status HTTP {} (atau kode tidak ada)", e.rc);
    }
}

#[test]
fn rc_matches_adr_034_table_both_ways() {
    let text = fs::read_to_string(workspace_root().join("docs/adr/ADR-034-format-respons-api.md"))
        .unwrap();
    // Baris tabel: | `rc` ... | Arti | `kode lama`[, `kode lama` ...][–rentang] |. Tiga digit
    // pertama kode lama adalah status HTTP-nya, jadi tabel ini juga mengunci bahwa status tidak berubah (ADR-034).
    let http = |old: u32| u16::try_from(old / 10_000).unwrap();
    let mut table: Vec<(String, u16)> = Vec::new();
    for line in text.lines() {
        let cells: Vec<&str> = line.trim().trim_matches('|').split('|').collect();
        let [first, _, last] = cells.as_slice() else {
            continue;
        };
        let nums = |s: &str, n: usize| -> Vec<u32> {
            s.split('`')
                .filter(|p| p.len() == n && p.bytes().all(|b| b.is_ascii_digit()))
                .map(|p| p.parse().unwrap())
                .collect()
        };
        let (rcs, olds) = (nums(first, 4), nums(last, 7));
        match (rcs.as_slice(), olds.as_slice()) {
            ([rc], olds) => olds
                .iter()
                .for_each(|o| table.push((format!("{rc:04}"), http(*o)))),
            ([rc_a, rc_b], [old_a, old_b]) => {
                assert_eq!(rc_b - rc_a, old_b - old_a, "rentang ADR tidak sama panjang");
                for i in 0..=(rc_b - rc_a) {
                    table.push((format!("{:04}", rc_a + i), http(old_a + i)));
                }
            }
            _ => {}
        }
    }
    let mut used: Vec<(String, u16)> = codes::ALL
        .iter()
        .chain(&codes::MODULE)
        .map(|c| (c.as_str().to_string(), c.http_status().as_u16()))
        .collect();
    table.sort();
    used.sort();
    assert_eq!(table, used);
}

#[test]
fn every_response_code_is_constructed_in_the_envelope_crate_and_registered() {
    let reg = load_registry();
    let root = workspace_root();
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    rust_files(&root.join("apps"), &mut files);
    assert!(!files.is_empty());
    let mut checked = 0;
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy();
        // Dikecualikan: pemeriksa ini dan test negatif arch-check (memuat polanya sebagai data uji). Literal kode di code.rs
        // dibandingkan dengan dokumen; `#[should_panic]` di sana sengaja memakai kode tidak sah.
        if rel == "crates/envelope/src/code.rs" {
            // Modul test harus bagian terakhir berkas, supaya tidak ada kode setelahnya yang lolos dari pemeriksaan.
            let (text, tests) = text.split_once("#[cfg(test)]\nmod tests {\n").unwrap();
            assert!(
                tests.ends_with("\n}\n") && !tests.trim_end_matches("\n}\n").contains("\n}"),
                "kode setelah modul test di {rel}"
            );
            for rc in constructed_codes(text) {
                let rc = rc.unwrap_or_else(|| panic!("kode bukan literal di {rel}"));
                assert!(reg.iter().any(|e| e.rc == rc), "{rc} tidak terdaftar");
                checked += 1;
            }
        } else if rel != "crates/envelope/tests/registry.rs"
            && rel != "crates/arch-check/tests/negative_sources.rs"
        {
            let found = constructed_codes(&text);
            assert!(found.is_empty(), "kode dibuat di {rel}: {found:?}");
        }
    }
    assert_eq!(checked, codes::ALL.len() + codes::MODULE.len());
}

#[test]
fn scanner_extracts_literals_across_lines() {
    let src = "const A: X = ResponseCode::new(\n    \"3006\",\n    S,\n    \"Kunci\",\n);\nResponseCode::new(var, S, \"x\")";
    assert_eq!(constructed_codes(src), vec![Some("3006".to_string()), None]);
}

#[test]
fn unregistered_code_is_detected() {
    let reg = load_registry();
    // 9999 belum dipakai (ADR-034 butir 8): pemeriksa harus menganggapnya tidak terdaftar.
    let used = constructed_codes("ResponseCode::new(\"9999\", S, \"Contoh\")");
    assert_eq!(used, vec![Some("9999".to_string())]);
    assert!(reg.iter().all(|e| e.rc != "9999"));
}
