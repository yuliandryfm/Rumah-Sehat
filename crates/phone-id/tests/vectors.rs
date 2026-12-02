//! Vektor uji bersama `vectors/phone_id.json` dan kesetaraan dengan aturan profil sebelum ekstraksi (A32-T12).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use phone_id::{
    LoginPhoneError, ProfilePhoneError, is_login_stored_form, normalize_login, normalize_profile,
};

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
        assert_eq!(
            normalize_login(input).ok().as_deref(),
            v["login"].as_str(),
            "kode masuk {input:?}"
        );
    }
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
            assert!(is_login_stored_form(l), "{i:?}");
            assert_eq!(normalize_login(l).as_ref(), Ok(l), "idempoten {i:?}");
            assert_eq!(normalize_profile(l).as_ref(), Ok(l), "{i:?}");
        }
        if let (Ok(p), Ok(l)) = (normalize_profile(i), login) {
            assert_eq!(p, l, "{i:?}");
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
}
