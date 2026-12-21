//! Unduhan invoice B2B sebagai PDF oleh HR (CR-047 Paket 5b, US-1909 AC3; KEPUTUSAN-1370, KEPUTUSAN-1372).
//!
//! - Isi berkas hanya dari invoice perusahaan pemanggil yang sudah diputuskan [`super::read::resolve`] (perusahaan lain
//!   atau tidak ada = `404`, tanpa berkas dan tanpa event audit).
//! - Isi sama dengan detail di layar (US-1909 AC1): nomor, status, tanggal terbit, jatuh tempo, klinik penerbit
//!   (nama badan, alamat, NPWP bila ada; salinan saat terbit), Ruang Sehat sebagai platform dan penagih lewat payment
//!   gateway, data perusahaan (salinan saat terbit), baris harga layanan klinik dan "Biaya platform Ruang Sehat"
//!   (pengecualian korporat AB-13) tanpa peserta (AB-87), PPN per pihak, total, keterangan "Dokumen ini bukan Faktur
//!   Pajak", rujukan invoice yang digantikan atau penggantinya, dan nomor serta tanggal faktur pajak klinik yang berlaku
//!   bila sudah dicatat Keuangan (US-1926 AC4). Tanpa rekening tujuan (US-1909 AC7): pembayaran hanya lewat menu
//!   Tagihan. Invoice lama tanpa salinan penerbit dicetak dengan baris paket dan satu baris pajak seperti semula.
//! - Berkas dibentuk di memori lewat crate `pdf-text` (tanpa dependensi, keputusan orkestrator Q1 = B). Karakter di luar
//!   Latin-1 diganti `?`.
//! - E-12 `b2b_invoice_downloaded` (PRD §7.1 E-12 "Ekspor atau unduh data") bertenant perusahaan dicatat di transaksi
//!   audit SEBELUM berkas dikirim; gagal mencatat = galat, berkas tidak dikirim (ADR-009 butir 2). Event hanya merujuk ID
//!   invoice: tanpa nomor, NPWP, nama, alamat, atau rekening.

use super::domain::InvoiceStatus;
use super::read::{self, DOCUMENT_ROUTE, InvoiceBreakdownView, InvoiceDetailView};
use super::service::INVOICE_POLICY;
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectRef, Outcome, Source,
    SourceComponent, in_audited_tx,
};
use authz::CorporateScope;
use foundation::{Clock, Uuid};
use pdf_text::{Document, Font, PAGE_HEIGHT, Page};
use sqlx::PgPool;
use std::convert::Infallible;
use time::{Date, OffsetDateTime, UtcOffset};

/// Nama aksi audit unduhan.
const DOWNLOADED_ACTION: &str = "b2b_invoice_downloaded";

/// Berkas invoice siap kirim.
pub(super) struct InvoiceFile {
    pub(super) filename: String,
    pub(super) bytes: Vec<u8>,
}

const BULAN: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

/// `2026-12-20` menjadi `20 Desember 2026` (sama dengan tampilan web korporat).
fn tanggal(d: Date) -> String {
    let bulan = BULAN
        .get(usize::from(u8::from(d.month())).saturating_sub(1))
        .copied()
        .unwrap_or("?");
    format!("{} {} {}", d.day(), bulan, d.year())
}

/// Waktu WIB `20 Desember 2026 13.05 WIB`.
fn waktu_wib(t: OffsetDateTime) -> String {
    let w = t.to_offset(UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC));
    format!(
        "{} {:02}.{:02} WIB",
        tanggal(w.date()),
        w.hour(),
        w.minute()
    )
}

/// Rupiah dengan pemisah ribuan titik, misalnya `Rp46.248` (sama dengan tampilan web korporat).
pub(super) fn rupiah(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-Rp{out}")
    } else {
        format!("Rp{out}")
    }
}

/// Tarif dari basis poin (100 = 1%): `11%`, `11,5%`, `12,25%`.
fn tarif(bp: i32) -> String {
    let utuh = bp / 100;
    let sisa = bp % 100;
    if sisa == 0 {
        format!("{utuh}%")
    } else {
        let frac = format!("{sisa:02}");
        format!("{utuh},{}%", frac.trim_end_matches('0'))
    }
}

/// Label baris pajak (sama dengan web korporat, KEPUTUSAN-675).
fn label_pajak(treatment: &str, bp: i32) -> String {
    if treatment == "exempt" {
        "Pajak PPN (bebas PPN)".to_string()
    } else {
        format!("Pajak PPN ({})", tarif(bp))
    }
}

/// Label PPN satu pihak, sama dengan web korporat (`labelPpnPihak`): alasan tidak dikenakan tidak ditampilkan.
fn label_ppn_pihak(nama: &str, charged: bool, bp: i32) -> String {
    if charged {
        format!("{nama} ({})", tarif(bp))
    } else {
        format!("{nama} (tidak dikenakan)")
    }
}

/// Nama status UP-80 untuk berkas.
fn label_status(s: InvoiceStatus) -> &'static str {
    match s {
        InvoiceStatus::Issued => "Terbit",
        InvoiceStatus::Paid => "Lunas",
        InvoiceStatus::Overdue => "Lewat jatuh tempo",
        InvoiceStatus::Cancelled => "Dibatalkan",
    }
}

/// Memecah teks per kata menjadi baris paling banyak `max` karakter; kata yang lebih panjang dipotong.
fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while word.len() > max {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            let rest = word.split_off(max);
            lines.push(word.into_iter().collect());
            word = rest;
        }
        let w: String = word.into_iter().collect();
        let len = cur.chars().count();
        if len > 0 && len + 1 + w.chars().count() > max {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&w);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Penulis halaman berurutan dari atas; halaman baru otomatis saat ruang habis.
struct Writer {
    doc: Document,
    page: Page,
    y: u16,
}

const TOP: u16 = PAGE_HEIGHT - 60;
const BOTTOM: u16 = 60;
const LEFT: u16 = 50;
const RIGHT: u16 = 545;

impl Writer {
    fn new() -> Self {
        Self {
            doc: Document::new(),
            page: Page::new(),
            y: TOP,
        }
    }

    fn need(&mut self, height: u16) {
        if self.y < BOTTOM + height {
            let full = std::mem::take(&mut self.page);
            self.doc.push(full);
            self.y = TOP;
        }
    }

    fn row(&mut self, size: u8, cells: &[(u16, Font, &str)]) {
        let height = u16::from(size) + 6;
        self.need(height);
        for (x, font, text) in cells {
            self.page.text(*x, self.y, size, *font, text);
        }
        self.y = self.y.saturating_sub(height);
    }

    fn text(&mut self, size: u8, font: Font, text: &str) {
        self.row(size, &[(LEFT, font, text)]);
    }

    fn pair(&mut self, label: &str, value: &str) {
        self.row(
            10,
            &[(LEFT, Font::Regular, label), (200, Font::Bold, value)],
        );
    }

    fn gap(&mut self, h: u16) {
        self.y = self.y.saturating_sub(h);
    }

    fn rule(&mut self) {
        self.need(8);
        self.page.line(LEFT, self.y + 8, RIGHT, self.y + 8);
        self.gap(6);
    }

    fn finish(mut self) -> Document {
        let last = std::mem::take(&mut self.page);
        self.doc.push(last);
        self.doc
    }
}

/// Baris paket dan satu baris pajak (invoice lama tanpa salinan penerbit).
fn legacy_rows(w: &mut Writer, v: &InvoiceDetailView) {
    w.row(
        10,
        &[
            (LEFT, Font::Bold, "Paket"),
            (300, Font::Bold, "Jumlah"),
            (360, Font::Bold, "Harga per peserta"),
            (470, Font::Bold, "Jumlah harga"),
        ],
    );
    w.rule();
    for line in &v.lines {
        let desc = wrap(&line.description, 45);
        let qty = format!("{} orang", line.quantity);
        let unit = rupiah(line.unit_price_idr);
        let amount = rupiah(line.amount_idr);
        for (i, d) in desc.iter().enumerate() {
            if i == 0 {
                w.row(
                    10,
                    &[
                        (LEFT, Font::Regular, d),
                        (300, Font::Regular, &qty),
                        (360, Font::Regular, &unit),
                        (470, Font::Regular, &amount),
                    ],
                );
            } else {
                w.text(10, Font::Regular, d);
            }
        }
    }
    w.rule();
    let pajak = label_pajak(&v.tax_treatment, v.tax_rate_bp);
    let subtotal = rupiah(v.subtotal_idr);
    let tax = rupiah(v.tax_idr);
    w.row(
        10,
        &[
            (300, Font::Regular, "Subtotal"),
            (470, Font::Regular, &subtotal),
        ],
    );
    w.row(
        10,
        &[(300, Font::Regular, &pajak), (470, Font::Regular, &tax)],
    );
}

/// Baris harga layanan klinik dan biaya platform Ruang Sehat, subtotal, dan PPN per pihak (US-1909 AC1, CR-057).
fn breakdown_rows(w: &mut Writer, v: &InvoiceDetailView, b: &InvoiceBreakdownView) {
    w.row(
        10,
        &[
            (LEFT, Font::Bold, "Uraian"),
            (300, Font::Bold, "Jumlah"),
            (360, Font::Bold, "Harga per peserta"),
            (470, Font::Bold, "Jumlah harga"),
        ],
    );
    w.rule();
    let qty = format!("{} orang", b.billed_participants);
    let service = v
        .lines
        .first()
        .map_or("Layanan klinik", |l| l.description.as_str());
    let rows = [
        (
            format!("Harga layanan klinik: {service}"),
            b.partner_unit_price_idr,
            b.partner_amount_idr(),
        ),
        (
            "Biaya platform Ruang Sehat".to_string(),
            b.platform_fee_unit_idr,
            b.platform_fee_amount_idr(),
        ),
    ];
    for (desc, unit, amount) in rows {
        let unit = rupiah(unit);
        let amount = rupiah(amount);
        for (i, d) in wrap(&desc, 45).iter().enumerate() {
            if i == 0 {
                w.row(
                    10,
                    &[
                        (LEFT, Font::Regular, d),
                        (300, Font::Regular, &qty),
                        (360, Font::Regular, &unit),
                        (470, Font::Regular, &amount),
                    ],
                );
            } else {
                w.text(10, Font::Regular, d);
            }
        }
    }
    w.rule();
    let subtotal = rupiah(v.subtotal_idr);
    w.row(
        10,
        &[
            (300, Font::Regular, "Subtotal"),
            (470, Font::Regular, &subtotal),
        ],
    );
    for (nama, p) in [
        ("PPN klinik", &b.partner_tax),
        ("PPN Ruang Sehat", &b.platform_tax),
    ] {
        let label = label_ppn_pihak(nama, p.charged, v.tax_rate_bp);
        let tax = rupiah(p.tax_idr);
        w.row(
            10,
            &[(300, Font::Regular, &label), (470, Font::Regular, &tax)],
        );
    }
}

/// Isi PDF invoice (US-1909 AC1). `made_at` = jam server saat berkas dibuat (dicetak di kaki dokumen).
pub(super) fn render(v: &InvoiceDetailView, made_at: OffsetDateTime) -> Vec<u8> {
    let mut w = Writer::new();
    w.text(18, Font::Bold, "Invoice");
    w.gap(4);
    w.pair("Nomor invoice", &v.number);
    w.pair("Status", label_status(v.status));
    w.pair("Tanggal terbit", &tanggal(v.issue_date));
    w.pair(
        "Jatuh tempo",
        &format!(
            "{} ({} hari kalender)",
            tanggal(v.due_date),
            v.payment_term_days
        ),
    );
    if let Some(old) = &v.replaces {
        w.pair("Menggantikan invoice", &old.number);
    }
    if let Some(new) = &v.replaced_by {
        w.pair("Digantikan oleh invoice", &new.number);
    }
    // US-1926 AC4: rujukan faktur pajak yang diterbitkan klinik di luar aplikasi, bila sudah dicatat Keuangan.
    if let Some(t) = &v.tax_invoice {
        w.pair("Nomor faktur pajak klinik", &t.number);
        w.pair("Tanggal faktur pajak", &tanggal(t.date));
    }
    w.gap(8);
    if let Some(issuer) = &v.issuer {
        w.text(12, Font::Bold, "Diterbitkan oleh");
        for l in wrap(&issuer.legal_name, 80) {
            w.text(10, Font::Regular, &l);
        }
        for l in wrap(&issuer.address, 90) {
            w.text(10, Font::Regular, &l);
        }
        if let Some(npwp) = &issuer.npwp {
            w.text(10, Font::Regular, &format!("NPWP: {npwp}"));
        }
        w.text(
            9,
            Font::Regular,
            "Ruang Sehat bertindak sebagai platform dan penagih lewat payment gateway.",
        );
        w.gap(8);
    }
    w.text(12, Font::Bold, "Ditagihkan kepada");
    for l in wrap(&v.company_legal_name, 80) {
        w.text(10, Font::Regular, &l);
    }
    w.text(10, Font::Regular, &format!("NPWP: {}", v.company_npwp));
    for l in wrap(&v.company_office_address, 90) {
        w.text(10, Font::Regular, &l);
    }
    w.gap(8);
    w.text(12, Font::Bold, "Rincian tagihan");
    match &v.breakdown {
        Some(b) => breakdown_rows(&mut w, v, b),
        None => legacy_rows(&mut w, v),
    }
    let total = rupiah(v.total_idr);
    w.row(11, &[(300, Font::Bold, "Total"), (470, Font::Bold, &total)]);
    w.gap(8);
    w.text(10, Font::Bold, "Dokumen ini bukan Faktur Pajak.");
    // Tanpa rekening tujuan (US-1909 AC7): pembayaran hanya lewat menu Tagihan; invoice Dibatalkan tidak dibayar.
    if v.status == InvoiceStatus::Cancelled {
        w.text(
            10,
            Font::Bold,
            "Invoice ini sudah dibatalkan dan tidak perlu dibayar.",
        );
    } else if v.status != InvoiceStatus::Paid {
        w.text(
            10,
            Font::Regular,
            "Pembayaran hanya lewat menu Tagihan di akun perusahaan Anda di Ruang Sehat.",
        );
    }
    w.gap(12);
    w.text(
        8,
        Font::Regular,
        &format!(
            "Dokumen dibuat sistem Ruang Sehat pada {}.",
            waktu_wib(made_at)
        ),
    );
    w.finish().to_bytes()
}

fn actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
    let principal = scope.principal();
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

fn downloaded_event(
    scope: &CorporateScope,
    client_id: Uuid,
    invoice_id: Uuid,
) -> Result<AuditEvent, CorporateError> {
    let ip = scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = DOCUMENT_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    let context = AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let action =
        Code::new(DOWNLOADED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        EventCode::E12,
        action,
        actor(scope)?,
        ObjectRef::with_uuid(&INVOICE_POLICY, invoice_id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(&context))
}

/// Berkas PDF invoice perusahaan pemanggil (ID atau nomor), dengan E-12 tercatat sebelum dikirim.
pub(super) async fn download(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    raw: &str,
) -> Result<InvoiceFile, CorporateError> {
    let (id, client_id) = read::resolve(pool, scope, raw, DOCUMENT_ROUTE).await?;
    let view = read::load_detail(pool, clock, client_id, id).await?;
    let bytes = render(&view, clock.now());
    let event = downloaded_event(scope, client_id, id)?;
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Database { .. } => CorporateError::Database,
        AuditedTxError::Audit(_) | AuditedTxError::Work(_) => {
            CorporateError::Internal("invoice_download_audit")
        }
    })?;
    Ok(InvoiceFile {
        filename: format!("invoice-{}.pdf", view.number),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::corporate::billing::read::{
        InvoiceIssuerView, InvoiceLineView, InvoiceLinkView, PartyTaxView,
    };
    use time::macros::{date, datetime};

    fn view() -> InvoiceDetailView {
        InvoiceDetailView {
            id: foundation::new_id(),
            number: "IV-261206-7K3QXP".into(),
            corporate_order_id: foundation::new_id(),
            status: InvoiceStatus::Overdue,
            issued_at: datetime!(2026-12-06 03:00:00 UTC),
            issue_date: date!(2026 - 12 - 06),
            payment_term_days: 14,
            due_date: date!(2026 - 12 - 20),
            company_legal_name: "PT Contoh (Uji) \\ Sintetis 漢字".into(),
            company_npwp: "0123456789012345".into(),
            company_office_address: "Jl. Contoh Sintetis No. 7, Jakarta ".repeat(10),
            issuer: Some(InvoiceIssuerView {
                legal_name: "PT Klinik Uji Sintetis".into(),
                address: "Jl. Klinik Uji No. 2, Jakarta Selatan, DKI Jakarta 12345".into(),
                npwp: Some("0000000000000016".into()),
            }),
            // Harga klinik 9.555 + biaya platform 956 = 10.511 per peserta; PPN 10%: klinik 3.822, Ruang Sehat 382.
            breakdown: Some(InvoiceBreakdownView {
                partner_unit_price_idr: 9_555,
                platform_fee_unit_idr: 956,
                billed_participants: 4,
                partner_tax: PartyTaxView {
                    charged: true,
                    tax_idr: 3_822,
                },
                platform_tax: PartyTaxView {
                    charged: true,
                    tax_idr: 382,
                },
            }),
            lines: vec![InvoiceLineView {
                line_no: 1,
                description: "Paket MCU Karyawan".into(),
                quantity: 4,
                unit_price_idr: 10_511,
                amount_idr: 42_044,
            }],
            subtotal_idr: 42_044,
            tax_treatment: "taxable".into(),
            tax_rate_bp: 1_000,
            tax_idr: 4_204,
            total_idr: 46_248,
            replaces: Some(InvoiceLinkView {
                id: foundation::new_id(),
                number: "IV-261205-AAAAAA".into(),
            }),
            replaced_by: None,
            tax_invoice: None,
        }
    }

    fn contains(hay: &[u8], needle: &str) -> bool {
        let n = pdf_text::literal(&pdf_text::encode_win_ansi(needle));
        hay.windows(n.len()).any(|w| w == n.as_slice())
    }

    // trace: US-1909 AC1 (semua isian invoice di berkas), AC3, AC5 (status Lewat jatuh tempo), KEPUTUSAN-1370
    #[test]
    fn invoice_pdf_holds_every_ac1_field() {
        let v = view();
        let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
        assert!(pdf.starts_with(b"%PDF-1.4"));
        for s in [
            "Invoice",
            "IV-261206-7K3QXP",
            "Lewat jatuh tempo",
            "6 Desember 2026",
            "20 Desember 2026 (14 hari kalender)",
            "Menggantikan invoice",
            "IV-261205-AAAAAA",
            "PT Contoh (Uji) \\ Sintetis ??",
            "NPWP: 0123456789012345",
            "Diterbitkan oleh",
            "PT Klinik Uji Sintetis",
            "Jl. Klinik Uji No. 2, Jakarta Selatan, DKI Jakarta 12345",
            "NPWP: 0000000000000016",
            "Ruang Sehat bertindak sebagai platform dan penagih lewat payment gateway.",
            "Harga layanan klinik: Paket MCU Karyawan",
            "4 orang",
            "Rp9.555",
            "Rp38.220",
            "Biaya platform Ruang Sehat",
            "Rp956",
            "Rp3.824",
            "Rp42.044",
            "PPN klinik (10%)",
            "Rp3.822",
            "PPN Ruang Sehat (10%)",
            "Rp382",
            "Rp46.248",
            "Dokumen ini bukan Faktur Pajak.",
            "Pembayaran hanya lewat menu Tagihan di akun perusahaan Anda di Ruang Sehat.",
            "Dokumen dibuat sistem Ruang Sehat pada 21 Desember 2026 13.05 WIB.",
        ] {
            assert!(contains(&pdf, s), "{s}");
        }
        // Escape literal: nama perusahaan dengan ( ) \ tidak merusak string.
        let raw = b"(PT Contoh \\(Uji\\) \\\\ Sintetis ??)";
        assert!(pdf.windows(raw.len()).any(|w| w == raw));
    }

    // trace: US-1926 AC4 (nomor faktur pajak klinik tampil di unduhan bila sudah dicatat; tanpa nomor = tanpa baris)
    #[test]
    fn invoice_pdf_prints_the_clinic_tax_invoice_number_only_when_recorded() {
        let without = render(&view(), datetime!(2026-12-21 06:05:00 UTC));
        assert!(!contains(&without, "Nomor faktur pajak klinik"));
        let mut v = view();
        v.status = InvoiceStatus::Paid;
        v.tax_invoice = Some(super::super::tax_invoice_ref::ActiveTaxInvoiceRef {
            number: "010.000-26.12345678".into(),
            date: date!(2026 - 12 - 15),
        });
        let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
        for s in [
            "Nomor faktur pajak klinik",
            "010.000-26.12345678",
            "Tanggal faktur pajak",
            "15 Desember 2026",
        ] {
            assert!(contains(&pdf, s), "{s}");
        }
    }

    // trace: US-1909 AC6 (AB-87: baris invoice tanpa peserta), AB-13 (istilah margin tidak dipakai; rincian sebagai
    // "Biaya platform Ruang Sehat"), review B-1 CR-057 (alasan PPN tidak dikenakan tidak dicetak)
    #[test]
    fn invoice_pdf_mentions_no_participant_margin_or_tax_status_reason() {
        let mut v = view();
        if let Some(b) = v.breakdown.as_mut() {
            b.platform_tax = PartyTaxView {
                charged: false,
                tax_idr: 0,
            };
        }
        let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
        assert!(contains(&pdf, "PPN Ruang Sehat (tidak dikenakan)"));
        let text = String::from_utf8_lossy(&pdf).to_lowercase();
        for banned in [
            "peserta:",
            "(nik:",
            " nik:",
            "nomor induk",
            "margin",
            "rekanan",
            "partner",
            "pkp",
            "dibebaskan",
        ] {
            assert!(!text.contains(banned), "{banned}");
        }
    }

    // trace: US-1909 AC7 (tanpa rekening tujuan di berkas, baik invoice baru maupun lama), skenario negatif
    #[test]
    fn invoice_pdf_never_prints_a_destination_account() {
        let mut legacy = view();
        legacy.issuer = None;
        legacy.breakdown = None;
        for v in [view(), legacy] {
            let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
            let text = String::from_utf8_lossy(&pdf).to_lowercase();
            for banned in ["rekening", "atas nama", "transfer"] {
                assert!(!text.contains(banned), "{banned}");
            }
        }
    }

    // trace: US-1909 AC1 (invoice lama tanpa salinan penerbit tetap dapat diunduh dengan baris paket dan satu pajak)
    #[test]
    fn legacy_invoice_pdf_keeps_the_package_line_and_single_tax_row() {
        let mut v = view();
        v.issuer = None;
        v.breakdown = None;
        let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
        for s in [
            "Paket MCU Karyawan",
            "Rp10.511",
            "Rp42.044",
            "Pajak PPN (10%)",
            "Rp4.204",
            "Rp46.248",
        ] {
            assert!(contains(&pdf, s), "{s}");
        }
        for s in [
            "Diterbitkan oleh",
            "Biaya platform Ruang Sehat",
            "PPN klinik",
        ] {
            assert!(!contains(&pdf, s), "{s}");
        }
    }

    // trace: US-1920 AC9 (invoice Dibatalkan tidak perlu dibayar, juga di berkas), skenario negatif
    #[test]
    fn cancelled_invoice_pdf_says_no_payment_is_needed() {
        let mut v = view();
        v.status = InvoiceStatus::Cancelled;
        let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
        assert!(contains(&pdf, "Dibatalkan"));
        assert!(contains(
            &pdf,
            "Invoice ini sudah dibatalkan dan tidak perlu dibayar."
        ));
        assert!(!contains(&pdf, "Pembayaran hanya lewat menu Tagihan"));
        let pdf = render(&view(), datetime!(2026-12-21 06:05:00 UTC));
        assert!(!contains(&pdf, "tidak perlu dibayar"));
    }

    // trace: KEPUTUSAN-1370 (alamat panjang dibungkus dan halaman bertambah, tanpa teks hilang)
    #[test]
    fn long_content_wraps_and_continues_on_a_new_page() {
        let mut v = view();
        v.company_office_address = "Alamat ".repeat(500);
        let pdf = render(&v, datetime!(2026-12-21 06:05:00 UTC));
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/Count 2") || text.contains("/Count 3"),
            "{}",
            text.len()
        );
        assert!(contains(&pdf, "Rp46.248"));
        assert_eq!(wrap("a bb ccc", 4), ["a bb", "ccc"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4), [""]);
    }

    // trace: KEPUTUSAN-675 (label pajak), tampilan Rupiah sama dengan web korporat
    #[test]
    fn amounts_rates_and_dates_are_formatted_like_the_web() {
        assert_eq!(rupiah(0), "Rp0");
        assert_eq!(rupiah(999), "Rp999");
        assert_eq!(rupiah(1_000), "Rp1.000");
        assert_eq!(rupiah(3_052_500), "Rp3.052.500");
        assert_eq!(tarif(1_100), "11%");
        assert_eq!(tarif(1_150), "11,5%");
        assert_eq!(tarif(1_225), "12,25%");
        assert_eq!(label_pajak("exempt", 1_100), "Pajak PPN (bebas PPN)");
        assert_eq!(tanggal(date!(2027 - 01 - 03)), "3 Januari 2027");
    }
}
