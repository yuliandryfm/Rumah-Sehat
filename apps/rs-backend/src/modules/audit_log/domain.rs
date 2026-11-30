//! Aturan murni halaman Audit Log (US-1502): validasi filter, kursor, dan masking tampilan PRD §7.3. Tanpa I/O.
//!
//! Masking di sini adalah **lapis kedua**: pustaka audit sudah menolak atau menyamarkan data terlarang saat
//! menulis (`audit::check_payload`, ADR-009 butir 7). Event yang sudah tersimpan tetap disaring saat dibaca,
//! sehingga data terlarang yang lolos (cacat penulis lama, atau perubahan langsung di database) tidak sampai
//! ke layar auditor (PRD §7.3, ADR-005): nilai di bawah nama field terlarang diganti [`MASK`], nilai di bawah
//! nama field nomor identitas/kartu/rekening hanya 4 digit terakhir, dan teks bebas disaring pola terlarang.

use audit_store::query::{DescCursor, EventFilter};
use envelope::FieldError;
use foundation::Uuid;
use serde_json::{Map, Value as Json};
use std::net::IpAddr;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Pengganti nilai yang tidak boleh tampil.
pub(super) const MASK: &str = "[DISAMARKAN]";

/// Kode event PRD §7.1 (`ck_audit_event_event_code`): E-01..E-18.
const EVENT_CODES: [&str; 18] = [
    "e_01", "e_02", "e_03", "e_04", "e_05", "e_06", "e_07", "e_08", "e_09", "e_10", "e_11", "e_12",
    "e_13", "e_14", "e_15", "e_16", "e_17", "e_18",
];

/// Batas halaman (bawaan dan maksimum).
pub(super) const DEFAULT_LIMIT: i64 = 20;
pub(super) const MAX_LIMIT: i64 = 100;

/// Kedalaman maksimum penelusuran JSON before/after; lebih dalam dari ini diganti [`MASK`].
const MAX_JSON_DEPTH: usize = 6;

/// Masukan filter mentah dari query string.
#[derive(Debug, Default, Clone)]
pub(super) struct RawFilter {
    pub(super) occurred_from: Option<String>,
    pub(super) occurred_to: Option<String>,
    pub(super) actor_account_id: Option<String>,
    pub(super) actor_role: Option<String>,
    pub(super) event_code: Option<String>,
    pub(super) object_type: Option<String>,
    pub(super) object_id: Option<String>,
    pub(super) subject_id: Option<String>,
    pub(super) outcome: Option<String>,
    pub(super) source_ip: Option<String>,
}

fn bad(field: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(field, code, message)
}

fn is_code(s: &str) -> bool {
    let mut b = s.bytes();
    s.len() <= 64
        && b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn is_object_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':'))
}

fn time_of(
    field: &str,
    raw: &Option<String>,
    errors: &mut Vec<FieldError>,
) -> Option<OffsetDateTime> {
    let text = raw.as_deref()?;
    if text.len() > 40 {
        errors.push(bad(
            field,
            "invalid_format",
            "Waktu harus berformat RFC 3339",
        ));
        return None;
    }
    match OffsetDateTime::parse(text, &Rfc3339) {
        Ok(t) => Some(t),
        Err(_) => {
            errors.push(bad(
                field,
                "invalid_format",
                "Waktu harus berformat RFC 3339",
            ));
            None
        }
    }
}

fn uuid_of(field: &str, raw: &Option<String>, errors: &mut Vec<FieldError>) -> Option<Uuid> {
    let text = raw.as_deref()?;
    match Uuid::parse_str(text) {
        Ok(u) if text.len() == 36 => Some(u),
        _ => {
            errors.push(bad(field, "invalid_format", "ID harus berupa UUID"));
            None
        }
    }
}

/// Memvalidasi filter (US-1502 AC1). Semua galat dikumpulkan; nilai yang salah tidak pernah dicari.
pub(super) fn parse_filter(raw: &RawFilter) -> Result<EventFilter, Vec<FieldError>> {
    let mut errors = Vec::new();
    let occurred_from = time_of("occurred_from", &raw.occurred_from, &mut errors);
    let occurred_to = time_of("occurred_to", &raw.occurred_to, &mut errors);
    if let (Some(from), Some(to)) = (occurred_from, occurred_to)
        && from > to
    {
        errors.push(bad(
            "occurred_to",
            "out_of_range",
            "Akhir rentang waktu tidak boleh sebelum awal",
        ));
    }
    let actor_account_id = uuid_of("actor_account_id", &raw.actor_account_id, &mut errors);
    let subject_id = uuid_of("subject_id", &raw.subject_id, &mut errors);
    let actor_role = raw.actor_role.clone();
    if actor_role.as_deref().is_some_and(|v| !is_code(v)) {
        errors.push(bad("actor_role", "invalid_format", "Peran tidak valid"));
    }
    let event_code = raw.event_code.clone();
    if event_code
        .as_deref()
        .is_some_and(|v| !EVENT_CODES.contains(&v))
    {
        errors.push(bad(
            "event_code",
            "invalid_value",
            "Kode event harus e_01 sampai e_18",
        ));
    }
    let object_type = raw.object_type.clone();
    if object_type.as_deref().is_some_and(|v| !is_code(v)) {
        errors.push(bad(
            "object_type",
            "invalid_format",
            "Jenis objek tidak valid",
        ));
    }
    let object_id = raw.object_id.clone();
    if object_id.as_deref().is_some_and(|v| !is_object_id(v)) {
        errors.push(bad("object_id", "invalid_format", "ID objek tidak valid"));
    }
    let outcome = raw.outcome.clone();
    if outcome
        .as_deref()
        .is_some_and(|v| v != "success" && v != "failure")
    {
        errors.push(bad(
            "outcome",
            "invalid_value",
            "Hasil harus success atau failure",
        ));
    }
    let source_ip = match raw.source_ip.as_deref() {
        None => None,
        Some(t) => match t.parse::<IpAddr>() {
            Ok(ip) => Some(ip),
            Err(_) => {
                errors.push(bad("source_ip", "invalid_format", "Alamat IP tidak valid"));
                None
            }
        },
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(EventFilter {
        occurred_from,
        occurred_to,
        actor_account_id,
        actor_role,
        event_code,
        object_type,
        object_id,
        subject_id,
        outcome,
        source_ip,
    })
}

/// Teks kursor untuk `meta.next_cursor`: `<seq>.<event_id>`.
pub(super) fn encode_cursor(c: &DescCursor) -> String {
    format!("{}.{}", c.seq, c.event_id.hyphenated())
}

/// Membaca kursor dari klien; `None` bila bentuknya tidak sah.
pub(super) fn parse_cursor(text: &str) -> Option<DescCursor> {
    let (seq, id) = text.split_once('.')?;
    if seq.is_empty()
        || seq.len() > 19
        || !seq.bytes().all(|b| b.is_ascii_digit())
        || id.len() != 36
    {
        return None;
    }
    let seq: i64 = seq.parse().ok()?;
    if seq < 1 {
        return None;
    }
    Some(DescCursor {
        seq,
        event_id: Uuid::parse_str(id).ok()?,
    })
}

/// Teks bebas disaring pola terlarang (token, kartu, nomor panjang) dan dipotong; UUID tetap utuh.
pub(super) fn scrub(text: &str) -> String {
    observability::redact::scrub_text(text)
}

/// Nama field yang menandai data yang tidak pernah boleh tampil (PRD §7.3 baris 1). Nama nomor identitas, kartu,
/// atau rekening (NIK, nomor kartu) bukan termasuk: nilainya tampil sebagai 4 digit terakhir (PRD §7.3 baris 2-3),
/// kecuali nama itu juga terlarang menurut daftar pustaka audit (misalnya `card_cvv`).
fn forbidden_name(name: &str) -> bool {
    audit::is_forbidden_field_name(name)
        || (observability::redact::is_sensitive_key(name) && !audit::is_number_field_name(name))
}

fn tail4(digits: &str) -> Option<String> {
    let d: Vec<char> = digits.chars().filter(char::is_ascii_digit).collect();
    let tail = d.get(d.len().checked_sub(4)?..)?;
    Some(format!("****{}", tail.iter().collect::<String>()))
}

/// Nilai di bawah nama nomor identitas/kartu/rekening: hanya 4 digit terakhir (PRD §7.3 baris 2-3).
fn mask_number(v: &Json) -> Json {
    match v {
        Json::Null => Json::Null,
        Json::Object(m) if m.len() == 1 => match m.get("last4") {
            Some(Json::String(t)) if t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()) => {
                v.clone()
            }
            _ => Json::String(MASK.to_string()),
        },
        Json::String(s) => tail4(s).map_or_else(|| Json::String(MASK.to_string()), Json::String),
        Json::Number(n) => {
            tail4(&n.to_string()).map_or_else(|| Json::String(MASK.to_string()), Json::String)
        }
        _ => Json::String(MASK.to_string()),
    }
}

fn mask_at(v: &Json, depth: usize) -> Json {
    if depth > MAX_JSON_DEPTH {
        return Json::String(MASK.to_string());
    }
    match v {
        Json::Object(m) => {
            let mut out = Map::new();
            let mut cut_keys = 0usize;
            for (k, val) in m {
                let masked = if forbidden_name(k) {
                    Json::String(MASK.to_string())
                } else if audit::is_number_field_name(k) {
                    mask_number(val)
                } else {
                    mask_at(val, depth + 1)
                };
                // Kunci objek juga teks bebas: kunci yang berubah setelah disaring diganti placeholder unik
                // (nomor urut per objek, supaya dua kunci terlarang tidak saling menimpa; review keamanan L-2).
                let clean = scrub(k);
                let key = if clean == *k {
                    clean
                } else {
                    cut_keys += 1;
                    format!("[KUNCI-DISAMARKAN-{cut_keys}]")
                };
                out.insert(key, masked);
            }
            Json::Object(out)
        }
        Json::Array(a) => Json::Array(a.iter().map(|x| mask_at(x, depth + 1)).collect()),
        Json::String(s) => Json::String(scrub(s)),
        // Angka lain di luar nama nomor (mis. nomor HP sebagai angka) disaring seperti teks; bila berubah = MASK.
        Json::Number(n) => {
            let t = n.to_string();
            if scrub(&t) == t {
                v.clone()
            } else {
                Json::String(MASK.to_string())
            }
        }
        other => other.clone(),
    }
}

/// Masking nilai before/after untuk tampilan (PRD §7.3).
pub(super) fn mask_values(v: &Json) -> Json {
    mask_at(v, 0)
}

/// Nama field yang berubah; nama terlarang diganti [`MASK`] (hanya nama yang tampil, tidak pernah nilainya).
pub(super) fn mask_field_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|n| {
            if forbidden_name(n) {
                MASK.to_string()
            } else {
                scrub(n)
            }
        })
        .collect()
}

/// Waktu RFC 3339 (UTC); tampilan WIB dilakukan klien (PRD §7.2, AB-42).
pub(super) fn rfc3339(t: OffsetDateTime) -> Option<String> {
    t.format(&Rfc3339).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn raw() -> RawFilter {
        RawFilter::default()
    }

    // trace: US-1502 AC1 (filter rentang waktu, aktor, peran, jenis event, objek, subjek, hasil, IP)
    #[test]
    fn a_complete_valid_filter_is_accepted() {
        let f = parse_filter(&RawFilter {
            occurred_from: Some("2027-03-01T00:00:00+07:00".into()),
            occurred_to: Some("2027-03-02T00:00:00Z".into()),
            actor_account_id: Some("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".into()),
            actor_role: Some("verifier".into()),
            event_code: Some("e_07".into()),
            object_type: Some("identity_verification_request".into()),
            object_id: Some("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5c".into()),
            subject_id: Some("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5d".into()),
            outcome: Some("failure".into()),
            source_ip: Some("2001:db8::1".into()),
        })
        .unwrap();
        assert_eq!(f.event_code.as_deref(), Some("e_07"));
        assert!(f.source_ip.is_some());
        assert!(parse_filter(&raw()).is_ok());
    }

    // trace: TC-US-1502-4 (karakter khusus/injeksi ditolak sebagai masukan tidak valid, tidak dicari)
    #[test]
    fn injection_shaped_values_are_rejected() {
        for (field, value) in [
            ("actor_role", "verifier' OR 1=1 --"),
            ("object_type", "a;drop table audit_event"),
            ("object_id", "x' OR '1'='1"),
            ("event_code", "e_07' OR 1=1"),
            ("event_code", "E-07"),
            ("outcome", "success OR 1=1"),
            ("source_ip", "10.0.0.1/8"),
            ("source_ip", "10.0.0.1; select 1"),
            ("actor_account_id", "bukan-uuid"),
            ("subject_id", "0193a1b2c3d47e5f8a9b0c1d2e3f4a5b"),
            ("occurred_from", "kemarin"),
        ] {
            let mut r = raw();
            match field {
                "actor_role" => r.actor_role = Some(value.into()),
                "object_type" => r.object_type = Some(value.into()),
                "object_id" => r.object_id = Some(value.into()),
                "event_code" => r.event_code = Some(value.into()),
                "outcome" => r.outcome = Some(value.into()),
                "source_ip" => r.source_ip = Some(value.into()),
                "actor_account_id" => r.actor_account_id = Some(value.into()),
                "subject_id" => r.subject_id = Some(value.into()),
                _ => r.occurred_from = Some(value.into()),
            }
            let e = parse_filter(&r).unwrap_err();
            assert_eq!(e.len(), 1, "{field}={value}");
        }
    }

    #[test]
    fn a_reversed_time_range_is_rejected() {
        let e = parse_filter(&RawFilter {
            occurred_from: Some("2027-03-02T00:00:00Z".into()),
            occurred_to: Some("2027-03-01T00:00:00Z".into()),
            ..raw()
        })
        .unwrap_err();
        assert_eq!(e.len(), 1);
    }

    // trace: US-1502 AC1 (urut terbaru, berhalaman keyset), TC-US-1502-5 (kursor tidak sah ditolak)
    #[test]
    fn cursor_round_trips_and_rejects_malformed_text() {
        let c = DescCursor {
            seq: 42,
            event_id: Uuid::parse_str("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b").unwrap(),
        };
        let text = encode_cursor(&c);
        assert_eq!(text, "42.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b");
        assert_eq!(parse_cursor(&text), Some(c));
        for bad in [
            "",
            "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            ".0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "0.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "-1.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "+1.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "99999999999999999999.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "9223372036854775808.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "1.0193a1b2c3d47e5f8a9b0c1d2e3f4a5b",
        ] {
            assert_eq!(parse_cursor(bad), None, "{bad:?}");
        }
    }

    // trace: US-1502 AC2 (nilai termasking sesuai §7.3)
    #[test]
    fn forbidden_names_and_numbers_are_masked_in_values() {
        let v = json!({
            "status": "approved",
            "password": "rahasia",
            "access_token": "eyJabc.def.ghi",
            "mfa_secret": "JBSWY3DPEHPK3PXP",
            "nik": "3174012345678901",
            "card_number": 4111111111111111u64,
            "bank_account_number": "1234567890",
            "nik_ok": {"last4": "8901"},
            "nested": {"api_key": "k", "note": "hubungi 081234567890 segera", "ids": [{"pin": "123456"}]},
        });
        let m = mask_values(&v);
        let t = m.to_string();
        for leak in [
            "rahasia",
            "eyJabc",
            "JBSWY3",
            "3174012345678901",
            "4111111111111111",
            "1234567890",
            "081234567890",
            "123456\"",
        ] {
            assert!(!t.contains(leak), "{leak} bocor: {t}");
        }
        assert_eq!(m["status"], "approved");
        assert_eq!(m["password"], MASK);
        assert_eq!(m["access_token"], MASK);
        assert_eq!(m["nik"], "****8901");
        assert_eq!(m["card_number"], "****1111");
        assert_eq!(m["bank_account_number"], "****7890");
        assert_eq!(m["nested"]["api_key"], MASK);
        assert_eq!(m["nested"]["ids"][0]["pin"], MASK);
    }

    #[test]
    fn last4_object_is_kept_but_a_malformed_one_is_masked() {
        assert_eq!(
            mask_values(&json!({"nik": {"last4": "8901"}})),
            json!({"nik": {"last4": "8901"}})
        );
        assert_eq!(
            mask_values(&json!({"nik": {"last4": "3174012345678901"}})),
            json!({"nik": MASK})
        );
        assert_eq!(
            mask_values(&json!({"nik": {"full": "3174012345678901", "last4": "8901"}})),
            json!({"nik": MASK})
        );
        assert_eq!(mask_values(&json!({"nik": "12"})), json!({"nik": MASK}));
    }

    // trace: US-1502 AC2 (review keamanan L-2: kunci objek dan angka ikut disaring)
    #[test]
    fn object_keys_and_bare_numbers_are_scrubbed_too() {
        let m = mask_values(&json!({
            "ok": 1,
            "Bearer abcdef0123456789abcdef0123456789": "x",
            "hubungi 081234567890": "y",
            "telp": 6281234567890u64,
            "jumlah": 12,
        }));
        let t = m.to_string();
        assert!(!t.contains("abcdef0123456789abcdef"), "{t}");
        assert!(!t.contains("081234567890"), "{t}");
        assert!(!t.contains("6281234567890"), "{t}");
        assert_eq!(m["telp"], MASK);
        assert_eq!(m["jumlah"], 12);
        assert_eq!(m["ok"], 1);
        // Dua kunci terlarang tidak saling menimpa.
        assert_eq!(
            m.as_object()
                .map(|o| o.keys().filter(|k| k.starts_with("[KUNCI-")).count()),
            Some(2)
        );
    }

    #[test]
    fn a_secret_name_that_also_looks_like_a_number_name_is_still_hidden() {
        let m = mask_values(&json!({"card_cvv": "123", "cvv": "999", "nik": "3174012345678901"}));
        assert_eq!(m["card_cvv"], MASK);
        assert_eq!(m["cvv"], MASK);
        assert_eq!(m["nik"], "****8901");
    }

    #[test]
    fn deeply_nested_values_are_cut_off() {
        let mut v = json!("rahasia-dalam");
        for _ in 0..12 {
            v = json!({ "a": v });
        }
        let t = mask_values(&v).to_string();
        assert!(!t.contains("rahasia-dalam"));
        assert!(t.contains(MASK));
    }

    #[test]
    fn forbidden_changed_field_names_are_masked() {
        let names = vec![
            "status".to_string(),
            "password_hash".to_string(),
            "otp_code".to_string(),
        ];
        assert_eq!(
            mask_field_names(&names),
            vec!["status".to_string(), MASK.to_string(), MASK.to_string()]
        );
    }

    #[test]
    fn uuids_in_free_text_survive_scrubbing() {
        let id = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
        assert_eq!(scrub(id), id);
        assert!(!scrub("Bearer abcdef0123456789abcdef").contains("abcdef0123456789abcdef"));
    }
}
