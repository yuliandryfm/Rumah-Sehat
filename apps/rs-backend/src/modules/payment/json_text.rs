//! Pembacaan teks mentah anggota objek JSON (US-802 slice 1, review B-1). Nominal uang harus diurai dari teks
//! angka aslinya: `serde_json::Value` menyimpan `20000.0000000000001` sebagai `f64` yang dibulatkan menjadi
//! bilangan bulat. Fitur `raw_value`/`arbitrary_precision` serde_json tidak dipakai, karena penyatuan fitur
//! Cargo mengubah penguraian `Value` di crate lain (KEPUTUSAN-698).
//!
//! Prasyarat: teks sudah dinyatakan JSON sah oleh serde_json. Modul ini hanya memotong, tidak memvalidasi.

fn trim(text: &str) -> &str {
    text.trim_matches([' ', '\t', '\n', '\r'])
}

/// Anggota objek tingkat pertama: kunci (sudah didekode) dan teks mentah nilainya. `None` bila bukan objek.
/// Kunci ganda dipertahankan supaya pemanggil dapat menolaknya.
pub(super) fn object_members(text: &str) -> Option<Vec<(String, &str)>> {
    let inner = trim(trim(text).strip_prefix('{')?.strip_suffix('}')?);
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut members = Vec::new();
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    let (mut start, mut colon) = (0_usize, None);
    for (i, c) in inner.char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '[' => depth = depth.saturating_add(1),
            '}' | ']' => depth = depth.saturating_sub(1),
            ':' if depth == 0 && colon.is_none() => colon = Some(i),
            ',' if depth == 0 => {
                members.push(member(inner, start, colon?, i)?);
                start = i.saturating_add(1);
                colon = None;
            }
            _ => {}
        }
    }
    members.push(member(inner, start, colon?, inner.len())?);
    Some(members)
}

fn member(inner: &str, start: usize, colon: usize, end: usize) -> Option<(String, &str)> {
    let key = serde_json::from_str::<String>(trim(inner.get(start..colon)?)).ok()?;
    Some((key, trim(inner.get(colon.saturating_add(1)..end)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_text_is_kept_and_separators_inside_values_are_ignored() {
        let m = object_members(
            " {\"a\" : 20000.00 ,\n \"b\":{\"x\":[1,{\"y\":2}]}, \"c\":\"},:\\\"{\\\\\", \"\\u0061\":1e2} ",
        )
        .unwrap();
        let got: Vec<(&str, &str)> = m.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(
            got,
            [
                ("a", "20000.00"),
                ("b", "{\"x\":[1,{\"y\":2}]}"),
                ("c", "\"},:\\\"{\\\\\""),
                // Kunci yang di-escape terdekode menjadi `a`, sehingga terlihat sebagai kunci ganda.
                ("a", "1e2"),
            ]
        );
    }

    #[test]
    fn non_objects_yield_none_and_empty_object_yields_nothing() {
        for t in ["[1]", "null", "1", "\"x\"", ""] {
            assert!(object_members(t).is_none(), "{t}");
        }
        assert_eq!(object_members("{ }").unwrap().len(), 0);
    }
}
