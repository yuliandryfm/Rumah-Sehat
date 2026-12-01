//! Perenderan satu templat dasar D-F02: judul kejadian, satu kalimat, nomor rujukan, tombol, kaki email.
//! Satu kolom, CSS inline, logo teks, warna dari token `docs/06-design-guideline.md` §3.1 (KEPUTUSAN-175).

use crate::escape::html;
use crate::types::{Branding, Notification, Recipient};
use std::fmt;

const BUTTON_LABEL: &str = "Buka aplikasi Ruang Sehat";
/// DRAF `[TIDAK DIKETAHUI]`: PRD hanya mewajibkan pernyataan peran platform di kaki email.
const PLATFORM_NOTE: &str =
    "Ruang Sehat adalah platform yang menghubungkan Anda dengan layanan rekanan.";
const SUPPORT_LABEL: &str = "Layanan pelanggan:";
const AUTOMATIC_NOTE: &str = "Email ini dikirim otomatis. Jangan membalas email ini.";

/// Email siap kirim: subjek, HTML, dan teks biasa. Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct RenderedEmail {
    /// Subjek (konstanta katalog).
    pub subject: String,
    /// Bagian HTML (CSS inline).
    pub html: String,
    /// Bagian teks biasa.
    pub text: String,
}

impl fmt::Debug for RenderedEmail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RenderedEmail(..)")
    }
}

/// Merender `n` untuk `to` dengan `branding`.
pub fn render(n: &Notification, to: &Recipient, branding: &Branding) -> RenderedEmail {
    let greeting = to
        .name()
        .map_or_else(|| "Halo,".to_owned(), |nm| format!("Halo {nm},"));
    let link = branding.app_link.as_str();
    let support = branding.support.as_str();

    let mut text = String::new();
    text.push_str(&format!(
        "{greeting}\r\n\r\n{}\r\n\r\n{}\r\n",
        n.title, n.sentence
    ));
    if let Some(r) = &n.reference {
        text.push_str(&format!("\r\n{}: {}\r\n", r.label, r.value));
    }
    text.push_str(&format!("\r\n{BUTTON_LABEL}: {link}\r\n"));
    text.push_str(&format!(
        "\r\n--\r\n{PLATFORM_NOTE}\r\n{SUPPORT_LABEL} {support}\r\n{AUTOMATIC_NOTE}\r\n"
    ));

    let reference = n.reference.as_ref().map_or_else(String::new, |r| {
        format!(
            "<p style=\"margin:0 0 16px;font-size:14px;color:#5C6B6F\">{}: <strong style=\"color:#1A2B2E\">{}</strong></p>",
            html(r.label),
            html(&r.value)
        )
    });
    let page = format!(
        "<!DOCTYPE html><html lang=\"id\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title></head>\
<body style=\"margin:0;padding:0;background:#FAFBF7;font-family:Arial,Helvetica,sans-serif;color:#1A2B2E\">\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"background:#FAFBF7\"><tr><td align=\"center\" style=\"padding:24px 12px\">\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"max-width:480px;background:#FFFFFF\"><tr><td style=\"padding:24px\">\
<p style=\"margin:0 0 24px;font-size:20px;font-weight:bold;color:#087F78\">Ruang Sehat</p>\
<p style=\"margin:0 0 16px;font-size:16px\">{greeting}</p>\
<h1 style=\"margin:0 0 12px;font-size:20px;line-height:1.3;color:#1A2B2E\">{title}</h1>\
<p style=\"margin:0 0 16px;font-size:16px;line-height:1.5\">{sentence}</p>\
{reference}\
<p style=\"margin:0 0 24px\"><a href=\"{link}\" style=\"display:inline-block;padding:14px 24px;background:#087F78;color:#FFFFFF;text-decoration:none;font-size:16px;font-weight:bold\">{button}</a></p>\
<hr style=\"border:0;border-top:1px solid #DCE3E1;margin:0 0 16px\">\
<p style=\"margin:0 0 8px;font-size:13px;line-height:1.5;color:#5C6B6F\">{platform}</p>\
<p style=\"margin:0 0 8px;font-size:13px;line-height:1.5;color:#5C6B6F\">{support_label} {support}</p>\
<p style=\"margin:0;font-size:13px;line-height:1.5;color:#5C6B6F\">{automatic}</p>\
</td></tr></table></td></tr></table></body></html>",
        title = html(n.title),
        greeting = html(&greeting),
        sentence = html(n.sentence),
        link = html(link),
        button = html(BUTTON_LABEL),
        platform = html(PLATFORM_NOTE),
        support_label = html(SUPPORT_LABEL),
        support = html(support),
        automatic = html(AUTOMATIC_NOTE),
    );

    RenderedEmail {
        subject: n.subject.to_owned(),
        html: page,
        text,
    }
}
