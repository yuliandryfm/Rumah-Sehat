//! Setiap endpoint di `openapi/*.json` teruji memakai envelope ADR-034 pada satu jalur sukses dan satu jalur gagal
//! (docs/API-STANDARD.md §5). Daftar endpoint hanya dari spesifikasi, jadi endpoint baru tanpa bukti membuat test ini
//! merah.
//!
//! - Sukses: ada `common::assert_sukses("METODE", "/jalur")` di sebuah test. Panggilan itu sendiri gagal bila test
//!   tersebut tidak menerima respons itu lewat `assert_envelope`. Dikecualikan hanya endpoint yang suksesnya bukan
//!   JSON menurut spesifikasi (ADR-034 butir 5).
//! - Gagal, endpoint dengan login: disapu tanpa token di sini.
//! - Gagal, endpoint tanpa login: `common::assert_gagal`; bila spesifikasinya tidak punya galat,
//!   `common::assert_metode_salah`.
//!
//! Penanda dihitung hanya sebagai pernyataan langsung di fungsi `#[tokio::test]` tingkat berkas, tanpa `ignore` dan
//! `cfg`; komentar dan teks tidak dihitung. Isolasi penanda
//! mengandaikan satu thread per test (bawaan libtest); dengan `--test-threads=1` catatan respons terbagi antartest.
//!
//! Di luar `assert_envelope` hanya soket mentah di identity_session, identity_password_reset_sessions,
//! identity_support, authz_care_recipient, platform_files_download (router uji `PolicyRouter` sendiri dengan rute
//! khusus test, bukan `build_router`, jadi bukan bukti endpoint mana pun), dan response_guard (memeriksa envelope
//! sendiri, termasuk respons yang sengaja dibuat rusak).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

type Endpoint = (String, String);

struct Spec {
    endpoint: Endpoint,
    login: bool,
    json_success: bool,
    documents_failure: bool,
}

fn specs() -> Vec<Spec> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../openapi");
    let mut out = Vec::new();
    for file in std::fs::read_dir(dir).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        for (path, methods) in doc["paths"].as_object().unwrap() {
            for (method, op) in methods.as_object().unwrap() {
                let responses = op["responses"].as_object().unwrap();
                let success = |s: &str| s.starts_with('2');
                out.push(Spec {
                    endpoint: (method.to_uppercase(), path.clone()),
                    login: op["security"].as_array().is_some_and(|s| !s.is_empty()),
                    json_success: responses
                        .iter()
                        .filter(|(s, _)| success(s))
                        .all(|(_, r)| r["content"].get("application/json").is_some()),
                    documents_failure: responses.keys().any(|s| !success(s)),
                });
            }
        }
    }
    assert!(!out.is_empty());
    out
}

// ----- pembaca penanda -----

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Mark(char),
}

/// Memecah sumber Rust menjadi token; komentar dibuang, isi teks menjadi satu token.
fn tokens(source: &str) -> Vec<Token> {
    let c: Vec<char> = source.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if at(i) == '/' && at(i + 1) == '/' {
            while i < c.len() && at(i) != '\n' {
                i += 1;
            }
        } else if at(i) == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            loop {
                if at(i) == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if at(i) == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
                if depth == 0 || i >= c.len() {
                    break;
                }
            }
        } else if at(i) == '"' {
            let mut text = String::new();
            i += 1;
            while i < c.len() && at(i) != '"' {
                if at(i) == '\\' {
                    text.push(at(i));
                    i += 1;
                }
                text.push(at(i));
                i += 1;
            }
            i += 1;
            out.push(Token::Text(text));
        } else if at(i) == 'r' && (at(i + 1) == '"' || (at(i + 1) == '#' && raw_text(&c, i + 1))) {
            let hashes = c[i + 1..].iter().take_while(|x| **x == '#').count();
            i += hashes + 2;
            let close: String = std::iter::once('"')
                .chain(std::iter::repeat_n('#', hashes))
                .collect();
            let mut text = String::new();
            while i < c.len() && !c[i..].starts_with(&close.chars().collect::<Vec<_>>()) {
                text.push(at(i));
                i += 1;
            }
            i += hashes + 1;
            out.push(Token::Text(text));
        } else if at(i) == '\'' && (at(i + 1) == '\\' || at(i + 2) == '\'') {
            // Literal karakter (bukan lifetime).
            i += if at(i + 1) == '\\' { 3 } else { 2 };
            while i < c.len() && at(i) != '\'' {
                i += 1;
            }
            i += 1;
            out.push(Token::Text(String::new()));
        } else if at(i).is_alphanumeric() || at(i) == '_' {
            let mut word = String::new();
            while at(i).is_alphanumeric() || at(i) == '_' {
                word.push(at(i));
                i += 1;
                // Awalan b/c/br: teksnya dibaca di putaran berikut; `r` ditangani sebagai teks mentah.
                if (word == "b" || word == "c") && at(i) == 'r' && at(i + 1) == '"' {
                    break;
                }
            }
            out.push(Token::Word(word));
        } else {
            if !at(i).is_whitespace() {
                out.push(Token::Mark(at(i)));
            }
            i += 1;
        }
    }
    out
}

/// `#`-nya milik teks mentah `r#"…"#`, bukan pengenal mentah `r#nama`.
fn raw_text(c: &[char], from: usize) -> bool {
    c[from..].iter().find(|x| **x != '#') == Some(&'"')
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Marker {
    kind: String,
    args: Vec<String>,
}

/// Penanda yang benar-benar dijalankan: pernyataan langsung di badan fungsi `#[tokio::test]` tingkat berkas.
fn markers(source: &str) -> BTreeSet<Marker> {
    let t = tokens(source);
    let mark = |i: usize, c: char| t.get(i) == Some(&Token::Mark(c));
    let word = |i: usize, w: &str| matches!(t.get(i), Some(Token::Word(x)) if x == w);
    let mut found = BTreeSet::new();
    let mut depth = 0_i32;
    // Keadaan butir tingkat berkas yang sedang dibaca.
    let (mut test, mut skipped, mut is_fn, mut counted) = (false, false, false, false);
    let mut i = 0;
    while i < t.len() {
        if depth == 0 && mark(i, '#') && (mark(i + 1, '[') || mark(i + 1, '!')) {
            let inner = mark(i + 1, '!');
            let mut j = i + if inner { 2 } else { 1 };
            let start = j;
            let mut brackets = 0;
            loop {
                if mark(j, '[') {
                    brackets += 1;
                } else if mark(j, ']') {
                    brackets -= 1;
                }
                j += 1;
                if brackets == 0 || j >= t.len() {
                    break;
                }
            }
            let has = |w: &str| (start..j).any(|k| word(k, w));
            if inner && has("cfg") {
                return BTreeSet::new(); // seluruh berkas bersyarat
            }
            if !inner {
                test |= has("tokio") && has("test");
                skipped |= ["ignore", "cfg", "cfg_attr", "should_panic"]
                    .into_iter()
                    .any(has);
            }
            i = j;
            continue;
        }
        if depth == 0 && word(i, "fn") {
            is_fn = true;
        }
        match t[i] {
            Token::Mark('{' | '(' | '[') => {
                if depth == 0 && mark(i, '{') {
                    counted = is_fn && test && !skipped;
                }
                depth += 1;
            }
            Token::Mark('}' | ')' | ']') => {
                depth -= 1;
                if depth == 0 && mark(i, '}') {
                    (test, skipped, is_fn, counted) = (false, false, false, false);
                }
            }
            Token::Mark(';') if depth == 0 => {
                (test, skipped, is_fn, counted) = (false, false, false, false);
            }
            _ => {}
        }
        let statement = i > 0 && (mark(i - 1, ';') || mark(i - 1, '}') || mark(i - 1, '{'));
        let called = counted
            && depth == 1
            && statement
            && word(i, "common")
            && mark(i + 1, ':')
            && mark(i + 2, ':')
            && mark(i + 4, '(');
        if let (true, Some(Token::Word(kind))) = (called, t.get(i + 3)) {
            let args: Vec<String> = t[i + 5..]
                .iter()
                .take_while(|x| **x != Token::Mark(')'))
                .filter_map(|x| match x {
                    Token::Text(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            if args.len() >= 2 {
                found.insert(Marker {
                    kind: kind.clone(),
                    args,
                });
            }
        }
        i += 1;
    }
    found
}

fn all_markers() -> BTreeSet<Marker> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut out = BTreeSet::new();
    for file in std::fs::read_dir(dir).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_some_and(|e| e == "rs") {
            out.append(&mut markers(&std::fs::read_to_string(file).unwrap()));
        }
    }
    out
}

/// Pelanggaran: endpoint tanpa bukti, atau bukti untuk endpoint yang tidak ada.
fn violations(specs: &[Spec], markers: &BTreeSet<Marker>) -> Vec<String> {
    let has = |kind: &str, (method, path): &Endpoint| {
        markers.iter().any(|m| {
            m.kind == kind && m.args.len() >= 2 && m.args[0] == *method && m.args[1] == *path
        })
    };
    let mut v = Vec::new();
    for s in specs {
        let (method, path) = &s.endpoint;
        if s.json_success && !has("assert_sukses", &s.endpoint) {
            v.push(format!("{method} {path}: tanpa bukti jalur sukses"));
        }
        let failure = if s.login {
            true // disapu `every_login_endpoint_...`
        } else if s.documents_failure {
            has("assert_gagal", &s.endpoint)
        } else {
            has("assert_metode_salah", &s.endpoint)
        };
        if !failure {
            v.push(format!("{method} {path}: tanpa bukti jalur gagal"));
        }
    }
    for m in markers {
        let known = ["assert_sukses", "assert_gagal", "assert_metode_salah"];
        if known.contains(&m.kind.as_str())
            && !specs.iter().any(|s| {
                m.args.len() >= 2 && (&s.endpoint.0, &s.endpoint.1) == (&m.args[0], &m.args[1])
            })
        {
            v.push(format!("penanda untuk endpoint yang tidak ada: {m:?}"));
        }
    }
    v
}

// trace: docs/API-STANDARD.md §5, ADR-034 butir 1
#[test]
fn every_endpoint_has_a_success_and_a_failure_proof() {
    let v = violations(&specs(), &all_markers());
    assert!(v.is_empty(), "{v:#?}");
}

// trace: ADR-034 butir 5 (berkas); daftar ini berubah hanya dengan persetujuan user
#[test]
fn only_file_endpoints_are_exempt_from_the_success_envelope() {
    let specs = specs();
    let files: BTreeSet<_> = specs
        .iter()
        .filter(|s| !s.json_success)
        .map(|s| format!("{} {}", s.endpoint.0, s.endpoint.1))
        .collect();
    assert_eq!(
        files,
        BTreeSet::from([
            "GET /backoffice/v1/audit-export".to_string(),
            // CR-047 Paket 5b (US-1909 AC3): PDF invoice B2B HR. Persetujuan [USER] terminal 2026-12-06 "setuju endpoint
            // unduh invoice PDF dikecualikan dari amplop JSON" (diteruskan orkestrator), KEPUTUSAN-1376.
            "GET /v1/corporate/invoices/{b2b_invoice_id}/document".to_string(),
            "GET /v1/public/content/images/{image_id}".to_string(),
            // TD-580 (KEPUTUSAN-1471): isi gambar paket jenis layanan (JPG/PNG). Persetujuan [USER] terminal 2026-12-26
            // "boleh" atas pertanyaan menambah dua endpoint gambar paket ke daftar ini, KEPUTUSAN-3340.
            "GET /backoffice/v1/service-types/{service_type_id}/image".to_string(),
            "GET /v1/corporate/service-type-images/{image_id}".to_string(),
        ])
    );
    let without_failure: Vec<_> = specs
        .iter()
        .filter(|s| !s.documents_failure)
        .map(|s| s.endpoint.1.as_str())
        .collect();
    assert_eq!(without_failure, ["/health/live"]);
}

/// Status, header (tanpa ID korelasi dan tanggal, diurutkan), dan isi respons.
type Comparable = (u16, Vec<(String, String)>, String);

/// [`Comparable`] dari `r`, untuk dibandingkan antarendpoint.
fn comparable(r: &common::Resp) -> Comparable {
    let mut headers: Vec<(String, String)> = r
        .headers
        .iter()
        .map(|(k, v)| (k.to_lowercase(), v.clone()))
        .filter(|(k, _)| k != "x-correlation-id" && k != "date")
        .collect();
    headers.sort();
    (r.status, headers, r.body.clone())
}

// trace: docs/API-STANDARD.md §5, KU-03. Endpoint ber-`security` di OpenAPI, tanpa token dan dengan token rusak:
// status, header, dan isi sama persis di semua endpoint itu. Bahwa `security` cocok dengan kebijakan penegak tidak
// diuji di sini (TD-154 e); penegakan per kebijakan diuji authz_policy.
#[tokio::test(flavor = "current_thread")]
async fn every_login_endpoint_answers_the_same_401_envelope_without_a_valid_token() {
    let addr = common::spawn(vec![]).await;
    let mut first: Option<Comparable> = None;
    for s in specs().iter().filter(|s| s.login) {
        let (method, template) = &s.endpoint;
        let path: Vec<&str> = template
            .split('/')
            .map(|p| {
                if p.starts_with('{') {
                    "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b"
                } else {
                    p
                }
            })
            .collect();
        for token in [None, Some("Authorization: Bearer bukan.token.sah")] {
            let r = common::request(addr, method, &path.join("/"), token.as_slice()).await;
            common::assert_gagal(method, template);
            assert_eq!(r.status, 401, "{method} {template}: {}", r.body);
            assert_eq!(r.json()["metadata"]["rc"], "2001", "{method} {template}");
            let seen = comparable(&r);
            let expected = first.get_or_insert_with(|| seen.clone());
            assert_eq!(*expected, seen, "{method} {template} {token:?}");
        }
    }
    assert!(first.is_some());
}

// ----- test diri pembaca penanda dan pemeriksa -----

const CALL: &str = r#"common::assert_sukses("GET", "/a");"#;

fn count(source: &str) -> usize {
    markers(source).len()
}

#[test]
fn a_marker_in_a_live_test_is_counted_also_when_wrapped() {
    assert_eq!(
        count(&format!("#[tokio::test]\nasync fn a() {{ x(); {CALL} }}")),
        1
    );
    let wrapped = "// t\n#[tokio::test(flavor = \"multi_thread\")]\nasync fn a() {\n  if x { y('}', b\"{\", r#\"\"}\"#); }\n  \
                   common::assert_sukses(\n    \"GET\",\n    \"/a\",\n  );\n}";
    assert_eq!(
        markers(wrapped),
        BTreeSet::from([Marker {
            kind: "assert_sukses".into(),
            args: vec!["GET".into(), "/a".into()],
        }])
    );
}

#[test]
fn markers_in_comments_and_texts_are_not_counted() {
    for body in [
        format!("// {CALL}\n"),
        format!("/// {CALL}\n"),
        format!("/* {CALL} */"),
        format!("/* /* */ ; {CALL} */"),
        format!("let s = r#\"; {CALL}\"#;"),
        "let s = \"; common::assert_sukses(\\\"GET\\\", \\\"/a\\\");\";".to_string(),
    ] {
        let src = format!("#[tokio::test]\nasync fn a() {{ {body} }}");
        assert_eq!(count(&src), 0, "{src}");
    }
}

#[test]
fn markers_in_ignored_or_conditional_tests_are_not_counted() {
    for attrs in [
        "#[tokio::test]\n#[ignore]",
        "#[ignore = \"lambat\"]\n#[tokio::test]",
        "#[tokio::test]\n#[cfg(any())]",
        "#[cfg(feature = \"x\")]\n#[tokio::test]",
        "#[tokio::test]\n#[cfg_attr(all(), ignore)]",
        "#[tokio::test]\n#[should_panic]",
        "#![cfg(any())]\n#[tokio::test]",
    ] {
        let src = format!("{attrs}\nasync fn a() {{ {CALL} }}");
        assert_eq!(count(&src), 0, "{src}");
    }
    // Atribut test sebelumnya tidak menempel ke test berikutnya.
    let src = format!(
        "#[tokio::test]\n#[ignore]\nasync fn a() {{}}\n#[tokio::test]\nasync fn b() {{ {CALL} }}"
    );
    assert_eq!(count(&src), 1);
}

#[test]
fn markers_outside_a_direct_statement_of_a_test_are_not_counted() {
    for src in [
        format!("async fn helper() {{ {CALL} }}"),
        format!("#[tokio::test]\nasync fn a() {{}}\nasync fn helper() {{ {CALL} }}"),
        format!("#[tokio::test]\nasync fn a() {{ if false {{ {CALL} }} }}"),
        format!("#[tokio::test]\nasync fn a() {{ let f = || {{ {CALL} }}; }}"),
        format!("#[tokio::test]\nasync fn a() {{ x(); #[cfg(any())] {CALL} }}"),
        format!("#[cfg(any())]\nmod m {{ #[tokio::test]\nasync fn a() {{ {CALL} }} }}"),
        "#[tokio::test]\nasync fn a() { assert_sukses(\"GET\", \"/a\"); }".to_string(),
    ] {
        assert_eq!(count(&src), 0, "{src}");
    }
}

#[test]
fn endpoints_without_proof_and_stale_markers_are_reported() {
    let spec = |path: &str, login: bool, json_success: bool, documents_failure: bool| Spec {
        endpoint: ("GET".into(), path.into()),
        login,
        json_success,
        documents_failure,
    };
    let specs = [
        spec("/login", true, true, true),
        spec("/publik", false, true, true),
        spec("/berkas", false, false, true),
        spec("/hidup", false, true, false),
    ];
    assert_eq!(violations(&specs, &BTreeSet::new()).len(), 6);
    let m = |kind: &str, path: &str| Marker {
        kind: kind.into(),
        args: vec!["GET".into(), path.into()],
    };
    let full = || {
        BTreeSet::from([
            m("assert_sukses", "/login"),
            m("assert_sukses", "/publik"),
            m("assert_sukses", "/hidup"),
            m("assert_gagal", "/publik"),
            m("assert_gagal", "/berkas"),
            m("assert_metode_salah", "/hidup"),
        ])
    };
    assert!(violations(&specs, &full()).is_empty());
    for missing in full() {
        let mut part = full();
        part.remove(&missing);
        assert_eq!(violations(&specs, &part).len(), 1, "{missing:?}");
    }
    let mut stale = full();
    stale.insert(m("assert_sukses", "/lama"));
    assert_eq!(violations(&specs, &stale).len(), 1);
}

fn resp(status: u16, media: &str, body: &str) -> common::Resp {
    common::Resp {
        status,
        headers: vec![("content-type".into(), media.into())],
        body: body.into(),
    }
}

// Parameter media type tidak melewati pemeriksaan isi.
#[test]
#[should_panic(expected = "GET /health/live 200")]
fn json_with_a_charset_is_still_checked() {
    let r = resp(
        200,
        "application/json; charset=utf-8",
        r#"{"data":{},"lain":1}"#,
    );
    common::assert_envelope("GET", "/health/live", &r);
}

#[test]
#[should_panic(expected = "respons tanpa envelope")]
fn a_text_success_outside_the_file_endpoints_fails() {
    common::assert_envelope("GET", "/health/live", &resp(200, "text/csv", "a,b"));
}

#[test]
#[should_panic(expected = "respons tanpa envelope")]
fn a_text_failure_of_a_file_endpoint_fails() {
    common::assert_envelope(
        "GET",
        "/backoffice/v1/audit-export",
        &resp(500, "text/csv", "a,b"),
    );
}

#[test]
#[should_panic(expected = "respons tanpa envelope")]
fn a_file_success_with_an_undocumented_media_type_fails() {
    common::assert_envelope(
        "GET",
        "/backoffice/v1/audit-export",
        &resp(200, "text/html", "a,b"),
    );
}

#[test]
fn a_file_success_of_a_file_endpoint_passes() {
    common::assert_envelope(
        "GET",
        "/backoffice/v1/audit-export?x=1",
        &resp(200, "text/csv; charset=utf-8", "a,b"),
    );
}

// Panggilan penanda sendiri gagal bila test itu tidak pernah menerima respons tersebut.
#[tokio::test(flavor = "current_thread")]
#[should_panic(expected = "tidak menerima respons")]
async fn a_marker_without_a_response_fails() {
    let addr = common::spawn(vec![]).await;
    common::request(addr, "GET", "/health/live", &[]).await;
    let (method, path) = ("GET", "/health/ready");
    common::assert_sukses(method, path);
}

#[tokio::test(flavor = "current_thread")]
#[should_panic(expected = "tidak menerima respons")]
async fn a_failed_response_does_not_count_as_success() {
    let addr = common::spawn(vec![]).await;
    common::request(addr, "POST", "/health/live", &[]).await;
    let (method, path) = ("POST", "/health/live");
    common::assert_sukses(method, path);
}
