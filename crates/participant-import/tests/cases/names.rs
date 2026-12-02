// Kasus bersama aturan nama US-105 AC1a (KEPUTUSAN-775). Disisipkan lewat `include!` ke test
// `crates/participant-import/src/fields.rs` dan `apps/rs-backend/src/modules/profile/profile_rules.rs`, supaya kedua
// salinan tidak dapat berbeda tanpa salah satu test gagal (TD-141). Data sintetis. Alasan memakai kode galat profil.

/// (masukan, hasil yang diharapkan).
const NAME_CASES: &[(&str, Result<&str, &str>)] = &[
    ("Siti Uji", Ok("Siti Uji")),
    ("A", Ok("A")),
    ("  Siti  Uji  ", Ok("Siti  Uji")),
    ("O'Brien-Smith, Jr.", Ok("O'Brien-Smith, Jr.")),
    ("\t\r\n Siti\u{A0}", Ok("Siti")),
    ("\u{2028}Siti\u{3000}", Ok("Siti")),
    ("-Siti", Ok("-Siti")),
    ("\t-Siti", Ok("-Siti")),
    ("-", Ok("-")),
    // Tidak ada normalisasi Unicode: bentuk komposisi diterima, bentuk terurai memakai U+0301 yang bukan huruf.
    ("Jos\u{E9}", Ok("Jos\u{E9}")),
    ("Jose\u{301}", Err("invalid_format")),
    // Tanda gabung yang alfabetik diterima.
    ("\u{939}\u{93F}\u{928}", Ok("\u{939}\u{93F}\u{928}")),
    ("\u{645}\u{64E}", Ok("\u{645}\u{64E}")),
    ("\u{5D0}\u{5B8}", Ok("\u{5D0}\u{5B8}")),
    // Tanda gabung yang tidak alfabetik (virama) ditolak.
    ("\u{928}\u{94D}", Err("invalid_format")),
    ("王小明", Ok("王小明")),
    ("Мария", Ok("Мария")),
    // Hanya apostrof dan tanda hubung ASCII.
    ("O\u{2019}Brien", Err("invalid_format")),
    ("O\u{2BC}Brien", Ok("O\u{2BC}Brien")),
    ("A\u{2010}B", Err("invalid_format")),
    ("\u{FF0D}Siti", Err("invalid_format")),
    ("=Siti", Err("invalid_format")),
    ("+Siti", Err("invalid_format")),
    ("@Siti", Err("invalid_format")),
    ("\u{FF1D}Siti", Err("invalid_format")),
    ("\u{FF0B}Siti", Err("invalid_format")),
    ("\u{FF20}Siti", Err("invalid_format")),
    ("\t=Siti", Err("invalid_format")),
    ("Siti\tUji", Err("invalid_format")),
    ("Siti\nUji", Err("invalid_format")),
    ("Siti\rUji", Err("invalid_format")),
    ("Siti\u{A0}Uji", Err("invalid_format")),
    ("Siti\u{200B}", Err("invalid_format")),
    ("Siti1", Err("invalid_format")),
    ("\u{2800}", Err("invalid_format")),
    ("\u{AD}", Err("invalid_format")),
    // Pengisi Hangul termasuk huruf bagi `char::is_alphabetic`, jadi aturan profil menerimanya.
    ("\u{115F}", Ok("\u{115F}")),
    ("\u{1160}", Ok("\u{1160}")),
    ("\u{3164}", Ok("\u{3164}")),
    ("\u{FFA0}", Ok("\u{FFA0}")),
    ("", Err("required")),
    (" ", Err("required")),
    ("\t", Err("required")),
    ("\r\n", Err("required")),
    ("\u{A0}\u{85}\u{2029}", Err("required")),
];

fn check_name_rule<R>(rule: R)
where
    R: Fn(&str) -> Result<String, &'static str>,
{
    for (input, expected) in NAME_CASES {
        assert_eq!(
            rule(input).as_deref().map_err(|e| *e),
            *expected,
            "{input:?}"
        );
    }
    // Batas 100 dihitung per karakter setelah dipangkas, dan diperiksa sebelum isi.
    for unit in ["a", "\u{E9}", "王"] {
        let max = unit.repeat(100);
        assert_eq!(rule(&format!(" {max}\n")), Ok(max.clone()));
        assert_eq!(rule(&format!("{max}{unit}")), Err("out_of_range"));
    }
    assert_eq!(rule(&"=".repeat(101)), Err("out_of_range"));
    // Setiap karakter Unicode, di tengah nama.
    for c in '\0'..=char::MAX {
        let raw = format!("A{c}B");
        let accepted = c.is_alphabetic() || " .,'-".contains(c);
        let expected = if accepted {
            Ok(raw.clone())
        } else {
            Err("invalid_format")
        };
        assert_eq!(rule(&raw), expected, "{c:?}");
    }
}
