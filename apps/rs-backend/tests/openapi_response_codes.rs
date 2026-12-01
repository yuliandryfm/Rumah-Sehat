//! Setiap `rc` di spesifikasi `openapi/` terdaftar di `docs/05-response-codes.md`, pesannya sama, status HTTP
//! respons tempatnya berada ada di kolom HTTP baris itu, dan setiap respons didokumentasikan dengan envelope
//! `{metadata, data}` (ADR-034; docs/05-response-codes.md §5, KEPUTUSAN-82). Diurai dengan `envelope::registry::parse`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use envelope::registry::{RegistryEntry, parse};
use serde_json::{Value, json};
use std::fs;

fn registry() -> Vec<RegistryEntry> {
    let path = common::workspace_root().join("docs/05-response-codes.md");
    parse(&fs::read_to_string(path).unwrap()).unwrap()
}

/// Mengumpulkan semua kode di `v`: nilai string pada kunci `rc`, serta `example`/`enum` pada definisi skema
/// properti `rc`. Sekaligus mengumpulkan (kode, pesan) dari objek contoh yang memuat keduanya.
fn collect(v: &Value, codes: &mut Vec<String>, pairs: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) => {
            if let (Some(Value::String(c)), Some(Value::String(d))) =
                (m.get("rc"), m.get("message"))
            {
                pairs.push((c.clone(), d.clone()));
            }
            for (k, child) in m {
                if k == "rc" {
                    match child {
                        Value::String(s) => codes.push(s.clone()),
                        Value::Object(def) => {
                            if let Some(Value::String(s)) = def.get("example") {
                                codes.push(s.clone());
                            }
                            if let Some(Value::Array(a)) = def.get("enum") {
                                codes.extend(a.iter().filter_map(|x| x.as_str()).map(String::from));
                            }
                        }
                        _ => {}
                    }
                }
                collect(child, codes, pairs);
            }
        }
        Value::Array(a) => a.iter().for_each(|c| collect(c, codes, pairs)),
        _ => {}
    }
}

/// Mengikuti `$ref` lokal.
fn resolve<'a>(spec: &'a Value, v: &'a Value) -> &'a Value {
    match v.get("$ref").and_then(Value::as_str) {
        Some(r) => resolve(
            spec,
            spec.pointer(r.trim_start_matches('#'))
                .unwrap_or_else(|| panic!("$ref {r} tidak ada")),
        ),
        None => v,
    }
}

fn keys(v: &Value) -> Vec<&str> {
    let mut k: Vec<&str> = v["properties"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys().map(String::as_str))
        .collect();
    k.sort_unstable();
    k
}

/// Benar bila skema (setelah `$ref`) selalu berupa objek.
fn is_object(spec: &Value, v: &Value) -> bool {
    let v = resolve(spec, v);
    for combinator in ["oneOf", "anyOf"] {
        if let Some(a) = v[combinator].as_array() {
            return !a.is_empty() && a.iter().all(|x| is_object(spec, x));
        }
    }
    match v["allOf"].as_array() {
        Some(a) => a.iter().any(|x| is_object(spec, x)),
        None => v["type"] == "object",
    }
}

/// Memeriksa satu respons: media type dan bentuk envelope.
fn envelope_violation(spec: &Value, status: u16, resp: &Value) -> Option<String> {
    let Some(content) = resp["content"].as_object().filter(|c| !c.is_empty()) else {
        return Some("respons tanpa isi".into());
    };
    for (media, c) in content {
        if media != "application/json" {
            // Hanya berkas sukses (CSV, gambar) yang bukan JSON (ADR-034 butir 4).
            if status >= 300 || media.ends_with("json") {
                return Some(format!("media type {media}"));
            }
            continue;
        }
        let schema = resolve(spec, &c["schema"]);
        if keys(schema) != ["data", "metadata"] {
            return Some(format!(
                "properti {:?}, bukan metadata dan data",
                keys(schema)
            ));
        }
        let required = schema["required"].as_array().map_or(0, Vec::len);
        if required != 2 {
            return Some("metadata dan data harus wajib".into());
        }
        let metadata = resolve(spec, &schema["properties"]["metadata"]);
        let expected: &[&str] = if status < 300 {
            &["message", "rc"]
        } else {
            &["errors", "message", "rc"]
        };
        if keys(metadata) != expected || metadata["properties"]["rc"]["pattern"] != "^[0-9]{4}$" {
            return Some(format!("bentuk metadata {:?}", keys(metadata)));
        }
        if (metadata["properties"]["rc"]["example"] == "0000") != (status < 300) {
            return Some("contoh rc tidak cocok dengan status".into());
        }
        let data = &schema["properties"]["data"];
        if !is_object(spec, data) {
            return Some("data bukan objek".into());
        }
        if status >= 300 && !keys(resolve(spec, data)).is_empty() {
            return Some("data galat harus objek kosong".into());
        }
    }
    None
}

/// Memeriksa satu dokumen spesifikasi terhadap registry; mengembalikan daftar pelanggaran.
fn violations(spec: &Value, reg: &[RegistryEntry]) -> Vec<String> {
    let mut out = Vec::new();
    let (mut codes, mut pairs) = (Vec::new(), Vec::new());
    collect(spec, &mut codes, &mut pairs);
    for c in &codes {
        if !reg.iter().any(|e| &e.rc == c) {
            out.push(format!("kode {c} tidak terdaftar di registry"));
        }
    }
    for (c, d) in &pairs {
        if let Some(e) = reg.iter().find(|e| &e.rc == c)
            && &e.message != d
        {
            out.push(format!("pesan kode {c} berbeda dari registry: {d:?}"));
        }
    }
    if let Some(paths) = spec.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            for (method, op) in item.as_object().into_iter().flatten() {
                for (status, resp) in op["responses"].as_object().into_iter().flatten() {
                    let http: u16 = status.parse().unwrap();
                    // Status HTTP respons ada di kolom HTTP registry untuk setiap kode di dalamnya.
                    let (mut cs, mut ps) = (Vec::new(), Vec::new());
                    collect(resp, &mut cs, &mut ps);
                    for c in cs {
                        if !reg.iter().any(|e| e.rc == c && e.http.contains(&http)) {
                            out.push(format!(
                                "{method} {path}: kode {c} di respons HTTP {status}"
                            ));
                        }
                    }
                    if let Some(v) = envelope_violation(spec, http, resp) {
                        out.push(format!("{method} {path} {status}: {v}"));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn all_generated_and_committed_specs_use_registered_codes() {
    let reg = registry();
    assert!(!reg.is_empty());
    let mut total = 0;
    for (name, json) in rs_backend::openapi::generate().unwrap() {
        let spec: Value = serde_json::from_str(&json).unwrap();
        let (mut codes, mut pairs) = (Vec::new(), Vec::new());
        collect(&spec, &mut codes, &mut pairs);
        total += codes.len();
        let v = violations(&spec, &reg);
        assert!(v.is_empty(), "{name}: {v:#?}");
        // Berkas yang di-commit juga diperiksa langsung (bukan hanya hasil generate).
        let committed =
            fs::read_to_string(common::workspace_root().join("openapi").join(name)).unwrap();
        assert!(!committed.contains("problem+json"), "openapi/{name}");
        let spec: Value = serde_json::from_str(&committed).unwrap();
        let v = violations(&spec, &reg);
        assert!(v.is_empty(), "openapi/{name}: {v:#?}");
    }
    assert!(total > 0, "tidak ada rc yang diperiksa (test kosong)");
}

fn spec_with(status: &str, content: Value) -> Value {
    json!({
        "paths": {"/x": {"get": {"responses": {status: {"content": content}}}}},
        "components": {"schemas": {
            "Rc0": {"properties": {"rc": {"pattern": "^[0-9]{4}$", "example": "0000"}, "message": {}}},
            "RcE": {"properties": {"rc": {"pattern": "^[0-9]{4}$", "example": "3001"}, "message": {}, "errors": {}}}
        }}
    })
}

fn schema(metadata: &str, data: Value) -> Value {
    json!({"required": ["metadata", "data"], "properties": {
        "metadata": {"$ref": format!("#/components/schemas/{metadata}")}, "data": data}})
}

#[test]
fn checker_detects_unregistered_code() {
    let spec = spec_with(
        "200",
        json!({"application/json": {"example": {"metadata": {"rc": "9999", "message": "Berhasil"}}}}),
    );
    let v = violations(&spec, &registry());
    assert!(
        v.iter().any(|m| m.contains("9999 tidak terdaftar")),
        "{v:?}"
    );
}

#[test]
fn checker_detects_http_mismatch() {
    let spec = spec_with(
        "200",
        json!({"application/json": {"example": {"metadata": {"rc": "3001", "message": "Data tidak ditemukan"}}}}),
    );
    let v = violations(&spec, &registry());
    assert!(v.iter().any(|m| m.contains("HTTP 200")), "{v:?}");
}

#[test]
fn checker_detects_message_drift_and_schema_example() {
    let spec = json!({"components": {"schemas": {"E": {"properties": {
        "rc": {"type": "string", "example": "1230", "enum": ["0000", "7770"]}}}}},
        "x": {"rc": "0000", "message": "Salah"}});
    let v = violations(&spec, &registry());
    assert!(v.iter().any(|m| m.contains("1230")), "{v:?}");
    assert!(v.iter().any(|m| m.contains("7770")), "{v:?}");
    assert!(v.iter().any(|m| m.contains("pesan")), "{v:?}");
}

#[test]
fn checker_accepts_envelope_and_success_files() {
    let reg = registry();
    let object = json!({"type": "object"});
    for (status, content) in [
        (
            "201",
            json!({"application/json": {"schema": schema("Rc0", object.clone())}}),
        ),
        (
            "404",
            json!({"application/json": {"schema": schema("RcE", object.clone())}}),
        ),
        ("200", json!({"text/csv": {}})),
    ] {
        let v = violations(&spec_with(status, content), &reg);
        assert!(v.is_empty(), "{status}: {v:?}");
    }
}

#[test]
fn checker_detects_responses_without_the_envelope() {
    let reg = registry();
    let object = json!({"type": "object"});
    let filled = json!({"type": "object", "properties": {"id": {}}});
    let body = |s: Value| json!({"application/json": {"schema": s}});
    for (label, status, content) in [
        ("tanpa isi", "401", json!({})),
        (
            "problem+json",
            "404",
            json!({"application/problem+json": {"schema": schema("RcE", object.clone())}}),
        ),
        ("berkas galat", "400", json!({"text/csv": {}})),
        (
            "bentuk lama",
            "200",
            body(json!({"properties": {"response_code": {}, "data": {}}})),
        ),
        (
            "data array",
            "200",
            body(schema("Rc0", json!({"type": "array"}))),
        ),
        ("data galat terisi", "409", body(schema("RcE", filled))),
        (
            "metadata galat pada sukses",
            "200",
            body(schema("RcE", object.clone())),
        ),
        (
            "metadata sukses pada galat",
            "500",
            body(schema("Rc0", object)),
        ),
    ] {
        let v = violations(&spec_with(status, content), &reg);
        assert!(!v.is_empty(), "{label} lolos");
    }
}
