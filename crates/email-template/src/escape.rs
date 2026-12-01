//! Escape teks untuk konteks HTML (isi elemen dan nilai atribut berkutip ganda) dan pembersihan karakter kontrol.

/// Membuang karakter kontrol (termasuk CR, LF, tab) dan karakter pemformat dua arah/tak terlihat, lalu memangkas.
pub(crate) fn clean_text(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{2060}'
                        | '\u{061C}'
                        | '\u{180E}'
                )
        })
        .collect();
    kept.trim().to_owned()
}

/// Escape HTML: `& < > " '` menjadi entitas.
pub(crate) fn html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_all_five() {
        assert_eq!(
            html("<a href=\"x\">&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;"
        );
    }

    #[test]
    fn cleans_controls_and_bidi() {
        assert_eq!(
            clean_text("  Ani\r\nBudi\t\u{202E}x\u{200B}\u{2028}\u{2029}\u{2060}\u{061C}\u{180E} "),
            "AniBudix"
        );
    }
}
