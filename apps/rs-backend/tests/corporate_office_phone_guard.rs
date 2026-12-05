//! Penjaga Q-10 (KEPUTUSAN-930, A32-T13b): `corporate_client.office_phone` hanya berubah bersama baris
//! `corporate_client_correction`, karena aturan J3 "nomor kantor yang dikoreksi < 30 hari tidak dipakai" (3118,
//! KEPUTUSAN-918) membaca riwayat koreksi itu. Pemindaian statis kode non-test: satu-satunya `UPDATE
//! app.corporate_client` yang menyentuh `office_phone` adalah `repo::resubmit_client`, dan setiap pemanggilnya juga
//! memanggil `repo::insert_correction` sesudahnya di fungsi yang sama. Penulis baru tanpa baris koreksi = merah.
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

// trace: KEPUTUSAN-930 (Q-10), KEPUTUSAN-918: nomor kantor hanya berubah bersama baris koreksi
#[test]
fn office_phone_changes_only_together_with_a_correction_row() {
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
    assert_eq!(
        writers,
        [PathBuf::from("modules/corporate/repo.rs")],
        "office_phone hanya boleh diubah repo::resubmit_client"
    );

    let repo = std::fs::read_to_string(src.join("modules/corporate/repo.rs")).unwrap();
    let def = repo
        .find("pub(super) async fn resubmit_client(")
        .expect("repo::resubmit_client ada");
    assert!(
        flat(function_body(&repo, def)).contains("office_phone"),
        "UPDATE office_phone berada di resubmit_client"
    );

    let mut callers = 0;
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for (i, _) in text.match_indices("resubmit_client(") {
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
                body[call..].contains("insert_correction("),
                "{}: pemanggil resubmit_client wajib memanggil insert_correction sesudahnya",
                f.display()
            );
        }
    }
    assert!(callers >= 1, "pemanggil resubmit_client ditemukan");
}
