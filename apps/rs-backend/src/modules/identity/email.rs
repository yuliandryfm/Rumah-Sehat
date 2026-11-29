//! Tata bahasa email pendaftaran pasien (US-101 AC1, AC2b): subset sempit email yang diterima Keycloak 26.8.2 untuk
//! username dan email (EmailValidationUtil, UsernameProhibitedCharactersValidator; SRC-645), sehingga email yang
//! lolos di sini tidak ditolak worker IdP karena bentuknya. Pola yang sama dipakai skema OpenAPI isian `email`.

/// Batas panjang email (RFC 5321 jalur: 254) dan bagian lokal (64, sama dengan Keycloak, SRC-645).
pub const MAX_EMAIL_LEN: usize = 254;
const MAX_LOCAL_LEN: usize = 64;

fn local_ok(local: &str, limits: bool) -> bool {
    !local.is_empty()
        && (!limits || local.len() <= MAX_LOCAL_LEN)
        && local.split('.').all(|atom| {
            !atom.is_empty()
                && atom
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
        })
}

fn domain_ok(domain: &str, limits: bool) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && (!limits || l.len() <= 63)
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

/// Normalisasi dan validasi email pendaftaran: huruf kecil (tanpa memangkas spasi), lalu tata bahasa
/// sempit `lokal@domain` (lokal: atom `[A-Za-z0-9_+-]` dipisah titik; domain: minimal dua label alfanumerik
/// dengan tanda hubung di tengah). Tata bahasa ini subset email yang diterima Keycloak 26.8.2 untuk username
/// dan email (EmailValidationUtil, UsernameProhibitedCharactersValidator; SRC-645), sehingga email yang lolos di
/// sini tidak ditolak Keycloak karena bentuknya. Sama dengan `pattern` skema OpenAPI isian `email`.
pub fn normalize_email(raw: &str) -> Option<String> {
    grammar(raw, true)
}

/// Apakah `raw` cocok dengan pola skema [`EMAIL_PATTERN`] (tata bahasa tanpa batas panjang bagian lokal dan
/// label). Kirim ulang verifikasi memakai ini: email yang cocok pola tetapi melewati batas panjang tidak mungkin
/// milik akun, sehingga dijawab sama dengan email tak terdaftar (US-101 AC2b), bukan 422.
pub fn matches_email_pattern(raw: &str) -> bool {
    grammar(raw, false).is_some()
}

fn grammar(raw: &str, limits: bool) -> Option<String> {
    let e = raw.to_ascii_lowercase();
    if e.is_empty() || e.len() > MAX_EMAIL_LEN || !e.is_ascii() {
        return None;
    }
    let (local, domain) = e.split_once('@')?;
    (local_ok(local, limits) && domain_ok(domain, limits)).then_some(e)
}

/// Pola isian email di skema OpenAPI (padanan [`normalize_email`]; batas panjang bagian lokal 64 dan label 63
/// diperiksa di kode, tidak di pola).
pub const EMAIL_PATTERN: &str = r"^[A-Za-z0-9_+-]+(\.[A-Za-z0-9_+-]+)*@[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$";

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-101 AC1
    #[test]
    fn email_is_lowercased_and_limited_to_keycloak_compatible_grammar() {
        assert_eq!(
            normalize_email("Pasien.Uji+1@Example.COM").as_deref(),
            Some("pasien.uji+1@example.com")
        );
        for bad in [
            "",
            " a@example.com",
            "a@example",
            "a..b@example.com",
            "a.@example.com",
            "a@-x.example.com",
            "a@x-.example.com",
            "a%b@example.com",
            "\"a\"@example.com",
            "a@[127.0.0.1]",
            "ä@example.com",
        ] {
            assert_eq!(normalize_email(bad), None, "{bad}");
        }
        let long_local = format!("{}@example.com", "a".repeat(65));
        assert_eq!(normalize_email(&long_local), None);
        let long_label = format!("a@{}.com", "b".repeat(64));
        assert_eq!(normalize_email(&long_label), None);
        // Cocok pola skema walau melewati batas panjang (kirim ulang menjawab seperti email tak terdaftar).
        assert!(matches_email_pattern(&long_label) && matches_email_pattern(&long_local));
        assert!(!matches_email_pattern("a..b@example.com"));
    }
}
