//! Uji negatif aturan `alert-contract` (TD-2220): nama event di kontrak aturan peringatan yang hilang dari kode,
//! hanya tersisa di test, tercantum ganda, atau bagian kontrak yang hilang/kosong ditolak; baris `tertunda` dilewati.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)] // berkas test

use arch_check::alert_contract::{check, check_contract, non_test_literals, parse};
use std::collections::BTreeSet;
use std::path::Path;

fn doc(rows: &str) -> String {
    format!(
        "## 4. Observability\n\n### 4.5 Kontrak aturan peringatan event log\n\n\
         | Event | Level | Arti | Kondisi | Status |\n| --- | --- | --- | --- | --- |\n{rows}\n\
         Bukan baris: `alpha_failed` di paragraf.\n\n## 5. Lain\n\n| `outside_section` | warn | x | y | aktif |\n"
    )
}

fn lits(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(ToString::to_string).collect()
}

#[test]
fn parse_reads_only_named_rows_inside_the_section() {
    let d = doc(
        "| `alpha_failed` | error | a | b | aktif |\n| `beta_scan` | info | a | b | tertunda |",
    );
    let e = parse(&d).unwrap();
    let names: Vec<(&str, bool)> = e.iter().map(|x| (x.name.as_str(), x.pending)).collect();
    assert_eq!(names, vec![("alpha_failed", false), ("beta_scan", true)]);
    assert_eq!(e[0].line, 7);
}

#[test]
fn present_names_pass_and_pending_rows_are_skipped() {
    let d = doc(
        "| `alpha_failed` | error | a | b | aktif |\n| `beta_scan` | info | a | b | tertunda |",
    );
    assert!(check_contract(&d, &lits(&["alpha_failed"])).is_empty());
}

#[test]
fn renamed_event_is_reported() {
    let d = doc(
        "| `alpha_failed` | error | a | b | aktif |\n| `gamma_stalled` | warn | a | b | aktif |",
    );
    let f = check_contract(&d, &lits(&["alpha_failed", "gamma_stall"]));
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].rule, "alert-contract");
    assert_eq!(f[0].detail, "gamma_stalled");
    assert_eq!(f[0].line, 8);
}

#[test]
fn duplicate_row_is_reported() {
    let d = doc(
        "| `alpha_failed` | error | a | b | aktif |\n| `alpha_failed` | warn | a | b | aktif |",
    );
    let f = check_contract(&d, &lits(&["alpha_failed"]));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].msg.contains("lebih dari sekali"));
}

#[test]
fn missing_or_empty_section_is_reported() {
    let f = check_contract("## 4. Observability\n\n### 4.4 Lain\n", &lits(&[]));
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].detail, "missing");
    let f = check_contract(&doc(""), &lits(&["alpha_failed"]));
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].detail, "empty");
}

#[test]
fn literal_left_only_in_test_code_does_not_count() {
    let src = "fn live() { tracing::warn!(\"alpha_failed\"); let _ = r#\"raw_name\"#; }\n\
               #[cfg(test)]\nmod tests { #[test] fn t() { assert!(s.contains(\"gamma_stalled\")); } }\n";
    let got: BTreeSet<String> = non_test_literals(src).into_iter().collect();
    assert!(got.contains("alpha_failed"));
    assert!(got.contains("raw_name"));
    assert!(!got.contains("gamma_stalled"));
    let d = doc("| `gamma_stalled` | warn | a | b | aktif |");
    assert_eq!(check_contract(&d, &got).len(), 1);
}

#[test]
fn check_reports_missing_name_in_a_repository_tree() {
    let root = std::env::temp_dir().join(format!("arch-alert-contract-{}", std::process::id()));
    let src_dir = root.join("apps/rs-backend/src/modules/m");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::create_dir_all(root.join("apps/rs-backend/src/modules/m/tests")).unwrap();
    std::fs::write(
        src_dir.join("worker.rs"),
        "fn f() { tracing::warn!(\"alpha_failed\"); }\n",
    )
    .unwrap();
    // Berkas test di bawah `src` tidak dihitung.
    std::fs::write(
        src_dir.join("tests.rs"),
        "const N: &str = \"gamma_stalled\";\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/05-stack.md"),
        doc("| `alpha_failed` | error | a | b | aktif |\n| `gamma_stalled` | warn | a | b | aktif |"),
    )
    .unwrap();
    let f = check(Path::new(&root));
    std::fs::remove_dir_all(&root).ok();
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].detail, "gamma_stalled");
}
