//! `is_formula` dan `cell` selalu sepakat, untuk setiap karakter awal di BMP (US-1907 AC6, SRC-407).

use csv_safe::{cell, is_formula};

const LEADS: &str = "=+-@\t\r\n\u{FF1D}\u{FF0B}\u{FF0D}\u{FF20}";

#[test]
fn cell_is_neutralized_exactly_when_is_formula_says_so() {
    for c in (0..=0xFFFF_u32).filter_map(char::from_u32) {
        for spaces in ["", "  "] {
            let raw = format!("{spaces}{c}x");
            let mark = if is_formula(&raw) { "'" } else { "" };
            assert_eq!(is_formula(&raw), LEADS.contains(c), "{c:?}");
            assert_eq!(
                cell(&raw),
                format!("\"{mark}{}\"", raw.replace('"', "\"\""))
            );
        }
    }
    for raw in ["", "   ", "aman=1"] {
        assert!(!is_formula(raw));
        assert_eq!(cell(raw), format!("\"{raw}\""));
    }
}
