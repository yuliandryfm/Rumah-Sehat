//! Sel CSV aman untuk spreadsheet; murni, tanpa I/O dan tanpa dependensi.
//!
//! Dua lapis (OWASP CSV Injection, SRC-407; ADR-028 butir 6):
//! - penetralan formula: sel yang karakter pertamanya, setelah melewati spasi di awal, adalah `=`, `+`, `-`,
//!   `@`, tab, CR, atau LF (juga varian lebar penuh `＝ ＋ － ＠`) diberi awalan `'` supaya dibaca sebagai teks;
//! - kutip RFC 4180: sel dibungkus tanda kutip ganda dan tanda kutip di dalamnya digandakan.
//!
//! Batas yang diketahui (SRC-407): halaman OWASP memperingatkan bahwa penetralan berbasis kutip dapat gagal
//! setelah Excel menyimpan dan membuka ulang berkas, dan awalan `'` terlihat di aplikasi yang tidak
//! menyembunyikannya. Ekspor berisi teks bebas dari pengguna (mis. rekap peserta, US-1907) harus
//! mempertimbangkannya; ekspor berisi nilai yang sudah disaring kode atau UUID (Audit Log) berisiko kecil.

/// Karakter yang, di awal sel (setelah spasi), dapat dijalankan spreadsheet sebagai rumus.
fn is_formula_lead(c: char) -> bool {
    matches!(
        c,
        '=' | '+'
            | '-'
            | '@'
            | '\t'
            | '\r'
            | '\n'
            | '\u{FF1D}'
            | '\u{FF0B}'
            | '\u{FF0D}'
            | '\u{FF20}'
    )
}

/// Apakah sel akan dinetralkan [`cell`]: diawali karakter rumus setelah spasi. Tab, CR, dan LF juga penanda
/// formula, jadi hanya spasi biasa yang dilewati saat mencari karakter awal.
pub fn is_formula(raw: &str) -> bool {
    raw.trim_start_matches(' ')
        .chars()
        .next()
        .is_some_and(is_formula_lead)
}

/// Satu sel CSV: formula dinetralkan, dibungkus kutip, kutip digandakan.
pub fn cell(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 3);
    out.push('"');
    if is_formula(raw) {
        out.push('\'');
    }
    for c in raw.chars() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Satu baris: sel digabung koma dan diakhiri CRLF.
pub fn line(cells: &[String]) -> String {
    let mut s = cells.join(",");
    s.push_str("\r\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1503 AC1, SRC-407
    #[test]
    fn formula_leads_are_neutralised_including_full_width_and_control_characters() {
        for lead in [
            "=1+1",
            "+1",
            "-1",
            "@SUM(A1)",
            "\tx",
            "\rx",
            "\nx",
            "\u{FF1D}1",
            "\u{FF0B}1",
            "\u{FF0D}1",
            "\u{FF20}x",
            "  =1+1",
            "   @x",
        ] {
            let c = cell(lead);
            assert!(c.starts_with("\"'"), "{lead:?} -> {c}");
        }
        assert_eq!(cell("aman=1"), "\"aman=1\"");
        assert_eq!(cell("  aman"), "\"  aman\"");
        assert_eq!(cell(""), "\"\"");
        assert_eq!(cell("   "), "\"   \"");
    }

    #[test]
    fn quotes_are_doubled_and_separators_stay_inside_the_cell() {
        assert_eq!(cell("a\"b,c\r\nd"), "\"a\"\"b,c\r\nd\"");
        assert_eq!(cell("=\"x\""), "\"'=\"\"x\"\"\"");
    }

    #[test]
    fn line_ends_with_crlf() {
        assert_eq!(line(&[cell("a"), cell("b")]), "\"a\",\"b\"\r\n");
    }
}
