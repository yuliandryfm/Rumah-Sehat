//! Penjaga Q-10 (KEPUTUSAN-930, A32-T13b): `corporate_client.office_phone` hanya berubah bersama baris riwayat yang
//! dibaca aturan J3 "nomor kantor yang diubah < 30 hari tidak dipakai" (3118, KEPUTUSAN-918). Pemindaian statis kode
//! non-test: `UPDATE app.corporate_client` yang menyentuh `office_phone` hanya ada di `repo::resubmit_client` (koreksi
//! saat Ditolak, baris `corporate_client_correction`) dan `company_profile::repo::update_contact` (CR-054 P2, ubah
//! kontak oleh Super Admin HR, baris `corporate_client_contact_change`), dan setiap pemanggilnya juga memanggil
//! penyisip riwayatnya sesudahnya di fungsi yang sama. Penulis baru tanpa baris riwayat = merah.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Teks huruf kecil dengan spasi dirapatkan (SQL di kode Rust dipecah per baris dengan `\`).
fn flat(text: &str) -> String {
    text.split_whitespace()
        .filter(|t| *t != "\\")
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Isi fungsi yang dimulai pada `start` sampai fungsi tingkat atas berikutnya.
fn function_body(text: &str, start: usize) -> &str {
    let rest = &text[start + 1..];
    let end = ["\npub", "\nasync fn", "\nfn ", "\n#[cfg(test)]"]
        .iter()
        .filter_map(|m| rest.find(m))
        .min()
        .map_or(text.len(), |n| start + 1 + n);
    &text[start..end]
}

/// Penulis `office_phone` yang sah: (berkas relatif `src/`, nama fungsi penulis, penyisip riwayat yang wajib dipanggil
/// sesudahnya oleh setiap pemanggil).
const WRITERS: &[(&str, &str, &str)] = &[
    (
        "modules/corporate/company_profile/repo.rs",
        "update_contact",
        "insert_contact_change(",
    ),
    (
        "modules/corporate/repo.rs",
        "resubmit_client",
        "insert_correction(",
    ),
];

// trace: KEPUTUSAN-930 (Q-10), KEPUTUSAN-918, CR-054 P2: nomor kantor hanya berubah bersama baris riwayat
#[test]
fn office_phone_changes_only_together_with_a_history_row() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 50, "pemindaian menemukan kode sumber");

    let mut writers = Vec::new();
    for f in &files {
        let text = flat(&std::fs::read_to_string(f).unwrap());
        for (i, _) in text.match_indices("update app.corporate_client ") {
            let stmt = &text[i..];
            let stmt = &stmt[..stmt.find('"').unwrap_or(stmt.len())];
            if stmt.contains("office_phone") {
                writers.push(f.strip_prefix(&src).unwrap().to_path_buf());
            }
        }
    }
    writers.sort();
    let expected: Vec<PathBuf> = WRITERS.iter().map(|(f, _, _)| PathBuf::from(f)).collect();
    assert_eq!(
        writers, expected,
        "office_phone hanya boleh diubah repo::resubmit_client dan company_profile::repo::update_contact"
    );

    for (file, writer, history) in WRITERS {
        let repo = std::fs::read_to_string(src.join(file)).unwrap();
        let def = repo
            .find(&format!("pub(super) async fn {writer}("))
            .unwrap_or_else(|| panic!("{file}: {writer} ada"));
        assert!(
            flat(function_body(&repo, def)).contains("office_phone"),
            "UPDATE office_phone berada di {writer}"
        );

        let mut callers = 0;
        let needle = format!("{writer}(");
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            for (i, _) in text.match_indices(&needle) {
                if text[..i].ends_with("async fn ") {
                    continue;
                }
                callers += 1;
                let fn_start = ["\npub", "\nasync fn ", "\nfn "]
                    .iter()
                    .filter_map(|m| text[..i].rfind(m))
                    .max()
                    .unwrap();
                let body = function_body(&text, fn_start);
                let call = i - fn_start;
                assert!(
                    body[call..].contains(history),
                    "{}: pemanggil {writer} wajib memanggil {history} sesudahnya",
                    f.display()
                );
            }
        }
        assert!(callers >= 1, "pemanggil {writer} ditemukan");
    }
}
