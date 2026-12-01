//! Pesan MIME `multipart/alternative` (teks + HTML) untuk SES `SendEmail` Raw. Badan di-base64 (aman untuk
//! non-ASCII), subjek RFC 2047 `B`. Batas multipart memuat `_` yang tidak ada di alfabet base64, sehingga tidak
//! mungkin muncul di badan.

use crate::base64::{encode, encode_mime};
use crate::render::RenderedEmail;

const BOUNDARY: &str = "rs_alt_5b1d";

fn header_ok(s: &str) -> bool {
    s.is_ascii() && !s.contains(['\r', '\n'])
}

fn address_ok(s: &str) -> bool {
    header_ok(s) && !s.is_empty() && !s.contains(['<', '>', ',', ';', ' ', '\t', '"'])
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
    m.push_str(&format!(
        "Subject: =?UTF-8?B?{}?=\r\n",
        encode(mail.subject.as_bytes())
    ));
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
