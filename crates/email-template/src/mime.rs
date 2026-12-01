//! Pesan MIME `multipart/alternative` (teks + HTML) untuk SES `SendEmail` Raw. Badan di-base64 (aman untuk
//! non-ASCII), subjek RFC 2047 `B`. Batas multipart memuat `_` yang tidak ada di alfabet base64, sehingga tidak
//! mungkin muncul di badan.

use crate::base64::{encode, encode_mime};
use crate::render::RenderedEmail;

const BOUNDARY: &str = "rs_alt_5b1d";

/// Nilai header: ASCII tanpa karakter kontrol apa pun (termasuk CR, LF, tab, NUL, DEL).
fn header_ok(s: &str) -> bool {
    s.is_ascii() && !s.chars().any(|c| c.is_ascii_control())
}

fn address_ok(s: &str) -> bool {
    header_ok(s)
        && !s.is_empty()
        && !s.contains(['<', '>', '(', ')', '[', ']', ',', ';', ':', ' ', '"', '\\'])
}

/// Panjang maksimal satu encoded-word (RFC 2047 §2) dan batas baris header (RFC 2047 §2).
const WORD_MAX: usize = 75;
const LINE_MAX: usize = 76;
/// `=?UTF-8?B?` + `?=`.
const WORD_OVERHEAD: usize = 12;
/// Awalan baris pertama `Subject: `.
const SUBJECT_PREFIX_LEN: usize = 9;

/// Byte masukan maksimal per encoded-word bila baris sudah memuat `used` karakter sebelum kata (base64 menambah
/// 4 karakter per 3 byte).
fn max_bytes(used: usize) -> usize {
    let room = WORD_MAX.min(LINE_MAX.saturating_sub(used));
    room.saturating_sub(WORD_OVERHEAD) / 4 * 3
}

/// Subjek sebagai satu atau beberapa encoded-word `B` (RFC 2047 §2, §5): tiap kata <= 75 karakter, tiap baris
/// <= 76 karakter (termasuk `Subject: ` di baris pertama), dipisah CRLF + spasi, dan karakter multibyte UTF-8
/// tidak pernah terbelah antar-kata.
fn subject_header(subject: &str) -> String {
    let mut out = String::from("Subject: ");
    let mut rest = subject;
    let mut first = true;
    loop {
        let used = if first { SUBJECT_PREFIX_LEN } else { 1 };
        let limit = max_bytes(used);
        let mut end = 0;
        for (i, c) in rest.char_indices() {
            let next = i + c.len_utf8();
            if next > limit {
                break;
            }
            end = next;
        }
        let (chunk, tail) = rest.split_at(end);
        if !first {
            out.push_str("\r\n ");
        }
        out.push_str(&format!("=?UTF-8?B?{}?=", encode(chunk.as_bytes())));
        if tail.is_empty() || end == 0 {
            break;
        }
        rest = tail;
        first = false;
    }
    out.push_str("\r\n");
    out
}

/// Menyusun pesan; `None` bila `from_header`, `to`, atau `date_rfc2822` bukan ASCII satu baris (anti injeksi
/// header) atau `to` bukan bentuk alamat sederhana.
pub fn mime_message(
    from_header: &str,
    to: &str,
    date_rfc2822: &str,
    mail: &RenderedEmail,
) -> Option<Vec<u8>> {
    if !(header_ok(from_header) && header_ok(date_rfc2822) && address_ok(to)) {
        return None;
    }
    let mut m = String::new();
    m.push_str(&format!("From: {from_header}\r\n"));
    m.push_str(&format!("To: <{to}>\r\n"));
    m.push_str(&subject_header(&mail.subject));
    m.push_str(&format!("Date: {date_rfc2822}\r\n"));
    m.push_str("MIME-Version: 1.0\r\n");
    m.push_str(&format!(
        "Content-Type: multipart/alternative; boundary=\"{BOUNDARY}\"\r\n\r\n"
    ));
    for (ctype, body) in [("text/plain", &mail.text), ("text/html", &mail.html)] {
        m.push_str(&format!("--{BOUNDARY}\r\n"));
        m.push_str(&format!("Content-Type: {ctype}; charset=UTF-8\r\n"));
        m.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
        m.push_str(&encode_mime(body.as_bytes()));
        m.push_str("\r\n");
    }
    m.push_str(&format!("--{BOUNDARY}--\r\n"));
    Some(m.into_bytes())
}
