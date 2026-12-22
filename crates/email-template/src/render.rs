//! Perenderan satu templat dasar D-F02: judul kejadian, satu kalimat, blok bukti pembayaran (hanya kejadian pembayaran
//! berhasil, US-804 AC1), blok jadwal layanan (hanya penetapan jadwal korporat, US-1911 AC1), blok rincian pemberian
//! sub-peran sensitif (hanya email admin Ruang Sehat, US-208 AC8), nomor rujukan, tombol,
//! kaki email.
//! Satu kolom, CSS inline, logo teks, warna dari token `docs/06-design-guideline.md` §3.1 (KEPUTUSAN-175).

use crate::escape::html;
use crate::receipt::{PLATFORM_STATEMENT, PaymentReceipt, RECEIPT_HEADING};
use crate::role_grant::{ROLE_GRANT_HEADING, RoleGrantNotice};
use crate::schedule::{SCHEDULE_HEADING, ServiceSchedule};
use crate::types::{Branding, Notification, Recipient};
use std::fmt;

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

/// Bagian teks biasa blok bukti: judul, satu baris per nilai, lalu pernyataan platform.
fn receipt_text(r: &PaymentReceipt) -> String {
    let mut out = format!("\r\n{RECEIPT_HEADING}\r\n");
    for (label, value) in r.rows() {
        out.push_str(&format!("{label}: {value}\r\n"));
    }
    out.push_str(&format!("{PLATFORM_STATEMENT}\r\n"));
    out
}

/// Bagian HTML blok bukti: tabel dua kolom (label, nilai) tanpa gambar; nilai di-escape.
fn receipt_html(r: &PaymentReceipt) -> String {
    let rows: String = r
        .rows()
        .into_iter()
        .map(|(label, value)| {
            format!(
                "<tr><td style=\"padding:4px 8px 4px 0;font-size:14px;color:#5C6B6F\">{}</td>\
<td style=\"padding:4px 0;font-size:14px;color:#1A2B2E;text-align:right\">{}</td></tr>",
                html(label),
                html(&value)
            )
        })
        .collect();
    format!(
        "<h2 style=\"margin:0 0 8px;font-size:16px;color:#1A2B2E\">{heading}</h2>\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"margin:0 0 12px\">{rows}</table>\
<p style=\"margin:0 0 16px;font-size:13px;line-height:1.5;color:#5C6B6F\">{statement}</p>",
        heading = html(RECEIPT_HEADING),
        statement = html(PLATFORM_STATEMENT),
    )
}

/// Bagian teks biasa blok jadwal: judul lalu satu baris per nilai.
fn schedule_text(s: &ServiceSchedule) -> String {
    let mut out = format!("\r\n{SCHEDULE_HEADING}\r\n");
    for (label, value) in s.rows() {
        out.push_str(&format!("{label}: {value}\r\n"));
    }
    out
}

/// Bagian HTML blok jadwal: tabel dua kolom (label, nilai); nilai di-escape.
fn schedule_html(s: &ServiceSchedule) -> String {
    let rows: String = s
        .rows()
        .into_iter()
        .map(|(label, value)| {
            format!(
                "<tr><td style=\"padding:4px 8px 4px 0;font-size:14px;color:#5C6B6F\">{}</td>\
<td style=\"padding:4px 0;font-size:14px;color:#1A2B2E;text-align:right\">{}</td></tr>",
                html(label),
                html(&value)
            )
        })
        .collect();
    format!(
        "<h2 style=\"margin:0 0 8px;font-size:16px;color:#1A2B2E\">{heading}</h2>\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"margin:0 0 16px\">{rows}</table>",
        heading = html(SCHEDULE_HEADING),
    )
}

/// Bagian teks biasa blok rincian pemberian sub-peran: judul lalu satu baris per nilai.
fn role_grant_text(g: &RoleGrantNotice) -> String {
    let mut out = format!("\r\n{ROLE_GRANT_HEADING}\r\n");
    for (label, value) in g.rows() {
        out.push_str(&format!("{label}: {value}\r\n"));
    }
    out
}

/// Bagian HTML blok rincian pemberian sub-peran: tabel dua kolom (label, nilai); nilai di-escape. Nilai rata kiri dan
/// boleh terpotong baris karena memuat nama dan email.
fn role_grant_html(g: &RoleGrantNotice) -> String {
    let rows: String = g
        .rows()
        .into_iter()
        .map(|(label, value)| {
            format!(
                "<tr><td style=\"padding:4px 8px 4px 0;font-size:14px;color:#5C6B6F;vertical-align:top;white-space:nowrap\">{}</td>\
<td style=\"padding:4px 0;font-size:14px;color:#1A2B2E;word-break:break-word\">{}</td></tr>",
                html(label),
                html(&value)
            )
        })
        .collect();
    format!(
        "<h2 style=\"margin:0 0 8px;font-size:16px;color:#1A2B2E\">{heading}</h2>\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"margin:0 0 16px\">{rows}</table>",
        heading = html(ROLE_GRANT_HEADING),
    )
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
    if let Some(receipt) = &n.receipt {
        text.push_str(&receipt_text(receipt));
    }
    if let Some(schedule) = &n.schedule {
        text.push_str(&schedule_text(schedule));
    }
    if let Some(grant) = &n.role_grant {
        text.push_str(&role_grant_text(grant));
    }
    if let Some(r) = &n.reference {
        text.push_str(&format!("\r\n{}: {}\r\n", r.label, r.value));
    }
    text.push_str(&format!("\r\n{}: {link}\r\n", n.button));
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
    let receipt = n.receipt.as_ref().map_or_else(String::new, receipt_html);
    let schedule = n.schedule.as_ref().map_or_else(String::new, schedule_html);
    let role_grant = n
        .role_grant
        .as_ref()
        .map_or_else(String::new, role_grant_html);
    let page = format!(
        "<!DOCTYPE html><html lang=\"id\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title></head>\
<body style=\"margin:0;padding:0;background:#FAFBF7;font-family:Arial,Helvetica,sans-serif;color:#1A2B2E\">\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"background:#FAFBF7\"><tr><td align=\"center\" style=\"padding:24px 12px\">\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" style=\"max-width:480px;background:#FFFFFF\"><tr><td style=\"padding:24px\">\
<p style=\"margin:0 0 24px;font-size:20px;font-weight:bold;color:#087F78\">Ruang Sehat</p>\
<p style=\"margin:0 0 16px;font-size:16px\">{greeting}</p>\
<h1 style=\"margin:0 0 12px;font-size:20px;line-height:1.3;color:#1A2B2E\">{title}</h1>\
<p style=\"margin:0 0 16px;font-size:16px;line-height:1.5\">{sentence}</p>\
{receipt}\
{schedule}\
{role_grant}\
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
        button = html(n.button),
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
