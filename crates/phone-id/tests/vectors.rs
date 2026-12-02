//! Vektor uji bersama `vectors/phone_id.json` dan kesetaraan dengan aturan profil sebelum ekstraksi (A32-T12).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use phone_id::{
    LoginPhone, LoginPhoneError, ProfilePhoneError, is_login_stored_form, normalize_login,
    normalize_profile,
};

fn error_class(name: &str) -> Option<LoginPhoneError> {
    match name {
        "Prefix" => Some(LoginPhoneError::Prefix),
        "Digits" => Some(LoginPhoneError::Digits),
        "TrunkZero" => Some(LoginPhoneError::TrunkZero),
        "TooLong" => Some(LoginPhoneError::TooLong),
        _ => None,
    }
}

fn vectors() -> Vec<serde_json::Value> {
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../vectors/phone_id.json")).unwrap();
    v.as_array().unwrap().clone()
}

/// Salinan apa adanya dari badan `profile_rules::normalize_phone` sebelum ekstraksi (kelas galat saja).
fn before_extraction(input: &str) -> Result<String, ProfilePhoneError> {
    let cleaned: String = input.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
    let rest = cleaned
        .strip_prefix("+62")
        .or_else(|| cleaned.strip_prefix('0'))
        .ok_or(ProfilePhoneError::Prefix)?;
    if !rest.chars().all(|c| c.is_ascii_digit()) || !(8..=13).contains(&rest.len()) {
        return Err(ProfilePhoneError::Digits);
    }
    Ok(format!("+62{rest}"))
}

/// Semua untai sampai 5 karakter dari alfabet batas, disambung sisa digit di sekitar batas 8 dan 13.
fn exhaustive(mut check: impl FnMut(&str)) {
    let alphabet = ['+', '6', '2', '0', ' ', '-', '.', 'a', '٣'];
    let mut heads = vec![String::new()];
    let mut layer = heads.clone();
    for _ in 0..5 {
        layer = layer
            .iter()
            .flat_map(|h| alphabet.iter().map(move |c| format!("{h}{c}")))
            .collect();
        heads.extend(layer.iter().cloned());
    }
    for h in &heads {
        for tail in [
            "",
            "81234",
            "8123456",
            "81234567",
            "812345678901",
            "8123456789012",
        ] {
            check(&format!("{h}{tail}"));
        }
    }
}

// trace: ADR-032 butir 6, KEPUTUSAN-194
#[test]
fn shared_vectors() {
    let all = vectors();
    assert!(all.len() >= 40, "berkas vektor terpotong");
    for v in &all {
        let input = v["input"].as_str().unwrap();
        assert_eq!(
            normalize_profile(input).ok().as_deref(),
            v["profile"].as_str(),
            "profil {input:?}"
        );
        let login = normalize_login(input);
        assert_eq!(
            login.as_ref().ok().map(LoginPhone::expose),
            v["login"].as_str(),
            "kode masuk {input:?}"
        );
        // Kelas galat dikunci untuk vektor batas: panjang dihitung per code point, bukan unit UTF-16 (temuan 2).
        if let Some(e) = v.get("login_error").and_then(|e| e.as_str()) {
            let want = error_class(e).expect("kelas galat di vektor tidak dikenal");
            assert_eq!(login, Err(want), "kelas galat {input:?}");
        }
    }
}

// trace: ADR-032 butir 6 (vektor Unicode dan di luar BMP di batas 20 karakter, temuan review keamanan 2)
#[test]
fn shared_vectors_cover_unicode_boundary() {
    let all = vectors();
    let has = |cp: char| {
        all.iter()
            .any(|v| v.get("login_error").is_some() && v["input"].as_str().unwrap().contains(cp))
    };
    for cp in ['\u{00A0}', '\u{200B}', '\u{FF0B}', '\u{2212}', '\u{1D7CE}'] {
        assert!(has(cp), "vektor U+{:04X} hilang", cp as u32);
    }
    let astral_at_limit = all.iter().any(|v| {
        let i = v["input"].as_str().unwrap();
        i.chars().count() == 20 && i.encode_utf16().count() == 21
    });
    assert!(
        astral_at_limit,
        "vektor 20 code point / 21 unit UTF-16 hilang"
    );
}

// trace: US-105 AC1a (ekstraksi tidak mengubah perilaku, termasuk kelas galat)
#[test]
fn profile_rule_is_equivalent_to_the_rule_before_extraction() {
    for v in vectors() {
        let i = v["input"].as_str().unwrap();
        assert_eq!(normalize_profile(i), before_extraction(i), "{i:?}");
    }
    exhaustive(|i| assert_eq!(normalize_profile(i), before_extraction(i), "{i:?}"));
}

// trace: ADR-032 butir 6, KEPUTUSAN-756 (bentuk simpan tunggal, sama dengan profil bila keduanya menerima)
#[test]
fn login_rule_only_emits_one_stored_form() {
    let check = |i: &str| {
        let login = normalize_login(i);
        if let Ok(l) = &login {
            let e = l.expose();
            assert!(is_login_stored_form(e), "{i:?}");
            assert_eq!(normalize_login(e).as_ref(), Ok(l), "idempoten {i:?}");
            assert_eq!(LoginPhone::from_stored(e).as_ref(), Some(l), "{i:?}");
            assert_eq!(normalize_profile(e).as_deref(), Ok(e), "{i:?}");
        }
        if let (Ok(p), Ok(l)) = (normalize_profile(i), login) {
            assert_eq!(p, l.expose(), "{i:?}");
        }
    };
    for v in vectors() {
        check(v["input"].as_str().unwrap());
    }
    exhaustive(check);
}

// trace: ADR-032 butir 6, KEPUTUSAN-756 (negatif)
#[test]
fn login_rule_error_classes() {
    for (i, e) in [
        ("", LoginPhoneError::Prefix),
        ("+6512345678", LoginPhoneError::Prefix),
        ("006281234567", LoginPhoneError::Prefix),
        ("0 0 12345678", LoginPhoneError::Prefix),
        ("+62081234567", LoginPhoneError::TrunkZero),
        ("+62 (0)812-34567", LoginPhoneError::TrunkZero),
        ("62081234567", LoginPhoneError::TrunkZero),
        ("+62a2345678", LoginPhoneError::Digits),
        ("+621234567", LoginPhoneError::Digits),
        ("+6212345678901234", LoginPhoneError::Digits),
        ("000000000000000000000", LoginPhoneError::TooLong),
    ] {
        assert_eq!(normalize_login(i), Err(e), "{i:?}");
    }
}

// trace: ADR-005 (pesan galat tidak memuat nomor), KEPUTUSAN-756
#[test]
fn login_errors_are_indonesian_and_carry_no_input() {
    let e = normalize_login("+62081234567").unwrap_err();
    assert!(e.to_string().contains("Jangan tulis angka 0 setelah 62"));
    assert!(!format!("{e} {e:?}").contains("81234567"));
}

#[test]
fn stored_form_is_strict() {
    for bad in [
        "",
        "+62",
        "081234567890",
        "6281234567890",
        "+62 81234567",
        "+6281234567x",
        "+62081234567",
    ] {
        assert!(!is_login_stored_form(bad), "{bad:?}");
    }
    assert!(is_login_stored_form("+6281234567890"));
    for bad in ["", "081234567890", "+62081234567", "+62 81234567"] {
        assert!(LoginPhone::from_stored(bad).is_none(), "{bad:?}");
    }
}

// trace: ADR-032 butir 5 baris "Log", ADR-005 (temuan review keamanan 1: nomor lengkap tidak keluar lewat format)
#[test]
fn login_phone_is_masked_in_debug_and_display() {
    let p = normalize_login("0812-3456-7890").unwrap();
    assert_eq!(p.expose(), "+6281234567890");
    assert_eq!(p.last4(), "7890");
    assert_eq!(p.to_string(), "***7890");
    assert_eq!(format!("{p:?}"), "LoginPhone(***7890)");
    let wrapped = format!("{:?} {:#?} {}", Some(&p), [&p], p);
    for leak in ["81234567890", "+62812", "0812"] {
        assert!(!wrapped.contains(leak), "{leak} bocor: {wrapped}");
    }
}
