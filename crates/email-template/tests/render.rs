//! Test templat email: escape HTML, anti kebocoran (AB-73), tanpa jarak jauh/pelacak, MIME aman header.

use email_template::{
    AppLink, Branding, GrantParty, PaymentReceipt, ReceiptAmounts, ReceiptTime, Recipient,
    Reference, RoleGrantNotice, ScheduleTime, ScheduleZone, SensitiveSubRole, ServiceSchedule,
    SupportContact, TemplateError, catalog, mime_message, render,
};

fn branding() -> Branding {
    Branding {
        app_link: AppLink::new("https://app.example.test/buka").unwrap_or_else(|_| unreachable!()),
        support: SupportContact::new("bantuan@example.test").unwrap_or_else(|_| unreachable!()),
    }
}

// trace: US-1001 AC1 (templat dasar D-F02, UI-04; penyerahan ke SES menyusul slice 2)
#[test]
fn renders_base_layout_for_every_catalog_entry() {
    for n in catalog::all() {
        let r = render(&n, &Recipient::named("Sari"), &branding());
        assert!(r.html.contains("Halo Sari,"));
        assert!(r.text.starts_with("Halo Sari,"));
        assert!(r.html.contains(n.button_label()));
        assert!(r.text.contains(&format!(
            "{}: https://app.example.test/buka",
            n.button_label()
        )));
        assert!(r.html.contains("lang=\"id\""));
        assert!(r.html.contains("platform"));
        assert!(r.text.contains("Layanan pelanggan: bantuan@example.test"));
        assert_eq!(r.subject, n.subject());
    }
}

// trace: US-1909 AC7 (email invoice tanpa lampiran, mengarah ke member area; teks DRAF TD-420)
#[test]
fn corporate_invoice_template_points_to_member_area_without_figures() {
    let n = catalog::corporate_invoice_issued();
    assert!(catalog::all().contains(&n));
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert_eq!(r.subject, "Invoice pesanan layanan korporat sudah terbit");
    assert_eq!(n.button_label(), "Buka member area korporat");
    assert!(r.html.contains("Buka member area korporat"));
    assert!(
        r.text
            .contains("Buka member area korporat: https://app.example.test/buka")
    );
    // Bukan email pasien: tombol aplikasi pasien tidak muncul.
    assert!(!r.html.contains("Buka aplikasi Ruang Sehat"));
    assert!(!r.text.contains("Buka aplikasi Ruang Sehat"));
    // Tanpa nominal, jatuh tempo, atau data rekening di email (semuanya di member area).
    let hay = r.text.to_lowercase();
    for banned in [
        "rp ",
        "rp.",
        "idr",
        "jatuh tempo",
        "rekening",
        "lampiran",
        "transfer ke",
    ] {
        assert!(!hay.contains(banned), "{banned}");
    }
    // Templat pasien tetap memakai tombol aplikasi.
    assert_eq!(
        catalog::identity_decision(true).button_label(),
        "Buka aplikasi Ruang Sehat"
    );
}

// trace: UI-04 (escape HTML dan anti injeksi, KEPUTUSAN-175)
#[test]
fn name_is_escaped_in_html_and_stripped_of_controls() {
    let r = render(
        &catalog::identity_decision(true),
        &Recipient::named("<script>alert(1)</script>\r\nBcc: x"),
        &branding(),
    );
    assert!(!r.html.contains("<script>"));
    assert!(r.html.contains("&lt;script&gt;"));
    assert!(!r.html.contains("\r\nBcc"));
    assert!(!r.text.contains("\r\nBcc"));
}

#[test]
fn overlong_or_blank_name_falls_back_to_anonymous() {
    let long = "a".repeat(Recipient::MAX_NAME_CHARS + 1);
    for nm in [long.as_str(), "  \r\n ", ""] {
        let r = render(
            &catalog::identity_decision(false),
            &Recipient::named(nm),
            &branding(),
        );
        assert!(r.text.starts_with("Halo,"));
    }
}

#[test]
fn reference_is_rendered_and_validated() {
    let n = catalog::identity_decision(true).with_reference(
        Reference::new(catalog::ORDER_NUMBER_LABEL, "RS-2026/0001")
            .unwrap_or_else(|_| unreachable!()),
    );
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert!(r.html.contains("Nomor pesanan: <strong"));
    assert!(r.text.contains("Nomor pesanan: RS-2026/0001"));
    let too_long = "1".repeat(Reference::MAX_LEN + 1);
    for bad in ["", "<b>", "a b", "x\r\ny", "a;b", too_long.as_str()] {
        assert_eq!(
            Reference::new(catalog::ORDER_NUMBER_LABEL, bad),
            Err(TemplateError::InvalidReference)
        );
    }
}

#[test]
fn app_link_rejects_tokens_and_unsafe_forms() {
    for bad in [
        "http://a.test/x",
        "https://a.test/x?token=abc",
        "https://a.test/x#frag",
        "https://a.test/x;jsessionid=abc",
        "https://a.test/x%2Ftoken",
        "https://u:p@a.test/x",
        "https://a.test/\"onmouseover=1",
        "https://a.test/a b",
        "javascript:alert(1)",
        "https://",
        "",
    ] {
        assert_eq!(AppLink::new(bad), Err(TemplateError::InvalidLink), "{bad}");
    }
    assert!(AppLink::new("https://a.test/x").is_ok());
}

#[test]
fn support_contact_is_escaped_and_required() {
    assert_eq!(
        SupportContact::new(" \r\n "),
        Err(TemplateError::InvalidContact)
    );
    let b = Branding {
        app_link: branding().app_link,
        support: SupportContact::new("<i>x</i> & y").unwrap_or_else(|_| unreachable!()),
    };
    let r = render(
        &catalog::identity_decision(true),
        &Recipient::anonymous(),
        &b,
    );
    assert!(r.html.contains("&lt;i&gt;x&lt;/i&gt; &amp; y"));
}

// trace: UI-04 (tanpa gambar jarak jauh dan piksel pelacak, KEPUTUSAN-175)
#[test]
fn no_remote_images_trackers_or_extra_links() {
    for n in catalog::all() {
        let r = render(&n, &Recipient::anonymous(), &branding());
        let h = r.html.to_ascii_lowercase();
        for banned in [
            "<img", "src=", "<script", "<link", "@import", "url(", "<iframe", "http://", "<form",
        ] {
            assert!(!h.contains(banned), "{banned}");
        }
        assert_eq!(h.matches("https://").count(), 1, "hanya tautan aplikasi");
        assert!(!r.text.to_ascii_lowercase().contains("http://"));
    }
}

// trace: US-1001 AC2 (tanpa diagnosis, nama obat, nilai hasil lab, isi chat; AB-73, ADR-005)
#[test]
fn catalog_text_has_no_clinical_or_secret_terms() {
    // AB-73 (diagnosis, nama obat, nilai hasil lab, isi chat) dan ADR-005 (kredensial). Penjaga utama adalah
    // tipe (judul dan kalimat hanya konstanta katalog); daftar ini menjaga agar konstanta baru tidak menyimpang.
    let banned = [
        "diagnosis",
        "diagnosa",
        "obat",
        "resep",
        "mg/",
        "mmol",
        "positif",
        "negatif",
        "pesan chat",
        "otp",
        "password",
        "kata sandi",
        "pin ",
        "token",
        "nomor kartu",
        "rekening",
    ];
    for n in catalog::all() {
        let r = render(&n, &Recipient::anonymous(), &branding());
        let hay = format!("{} {}", r.text, n.subject()).to_lowercase();
        for b in banned {
            assert!(!hay.contains(b), "{b}");
        }
        assert!(
            !hay.chars().any(|c| c.is_ascii_digit()),
            "tanpa angka tanpa rujukan"
        );
    }
}

#[test]
fn debug_never_prints_content() {
    let r = render(
        &catalog::identity_decision(true),
        &Recipient::named("Sari"),
        &branding(),
    );
    for dbg in [
        format!("{r:?}"),
        format!("{:?}", Recipient::named("Sari")),
        format!("{:?}", branding()),
    ] {
        assert!(
            !dbg.contains("Sari") && !dbg.contains("example.test") && !dbg.contains("Verifikasi")
        );
    }
}

fn decode_b64(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if let Some(v) = val(c) {
            acc = (acc << 6) | u32::from(v);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push(((acc >> bits) & 0xFF) as u8);
            }
        }
    }
    out
}

#[test]
fn mime_roundtrips_both_parts_and_encodes_subject() {
    let r = render(
        &catalog::identity_decision(true),
        &Recipient::named("Sari Ünal"),
        &branding(),
    );
    let raw = mime_message(
        "Ruang Sehat <noreply@example.test>",
        "pasien@example.test",
        "Tue, 01 Dec 2026 10:00:00 +0000",
        &r,
    )
    .unwrap_or_default();
    let s = String::from_utf8(raw).unwrap_or_default();
    assert!(s.contains("To: <pasien@example.test>\r\n"));
    assert!(s.contains("multipart/alternative"));
    assert!(s.is_ascii());
    assert_eq!(decoded_subject(&s), r.subject);
    let parts: Vec<&str> = s.split("--rs_alt_5b1d").collect();
    assert_eq!(parts.len(), 4, "preamble, teks, html, penutup");
    let body = |p: &str| {
        p.split("\r\n\r\n")
            .nth(1)
            .map(decode_b64)
            .unwrap_or_default()
    };
    assert_eq!(body(parts.get(1).copied().unwrap_or("")), r.text.as_bytes());
    assert_eq!(body(parts.get(2).copied().unwrap_or("")), r.html.as_bytes());
}

#[test]
fn mime_rejects_header_injection() {
    let r = render(
        &catalog::identity_decision(true),
        &Recipient::anonymous(),
        &branding(),
    );
    let d = "Tue, 01 Dec 2026 10:00:00 +0000";
    assert!(mime_message("a@b.test", "x@y.test", d, &r).is_some());
    for (f, t, dt) in [
        ("a@b.test\r\nBcc: z@z.test", "x@y.test", d),
        ("a@b.test", "x@y.test\r\nBcc: z@z.test", d),
        ("a@b.test", "x@y.test,z@z.test", d),
        ("a@b.test", "<x@y.test>", d),
        ("a@b.test", "", d),
        ("a@b.test", "x@y.test", "d\nX: y"),
        ("Rüang <a@b.test>", "x@y.test", d),
        ("a@b.test\0", "x@y.test", d),
        ("a@b.test\x7f", "x@y.test", d),
        ("a@b.test", "x@y.test", "d\te"),
        ("a@b.test", "(x)@y.test", d),
        ("a@b.test", "x@[1.2.3.4]", d),
        ("a@b.test", "x\\@y.test", d),
    ] {
        assert!(mime_message(f, t, dt, &r).is_none());
    }
}

/// Header `Subject` (termasuk baris lanjutan) dari pesan mentah, sebagai daftar baris.
fn subject_lines(raw: &str) -> Vec<&str> {
    let mut lines = raw.split("\r\n");
    let mut out = Vec::new();
    for l in lines.by_ref() {
        if l.starts_with("Subject: ") {
            out.push(l);
            break;
        }
    }
    for l in lines {
        if l.starts_with(' ') {
            out.push(l);
        } else {
            break;
        }
    }
    out
}

/// Menguraikan encoded-word `B` dan menyatukannya; memeriksa batas RFC 2047 §2 (kata <= 75, baris <= 76).
fn decoded_subject(raw: &str) -> String {
    let mut bytes = Vec::new();
    for line in subject_lines(raw) {
        assert!(line.len() <= 76, "baris {} karakter", line.len());
        let body = line.strip_prefix("Subject: ").unwrap_or(line).trim_start();
        let word = body
            .strip_prefix("=?UTF-8?B?")
            .and_then(|x| x.strip_suffix("?="))
            .unwrap_or("");
        assert!(!word.is_empty(), "bukan encoded-word");
        assert!(body.len() <= 75, "kata {} karakter", body.len());
        let part = decode_b64(word);
        assert!(String::from_utf8(part.clone()).is_ok(), "karakter terbelah");
        bytes.extend(part);
    }
    String::from_utf8(bytes).unwrap_or_default()
}

fn mail_with_subject(subject: &str) -> email_template::RenderedEmail {
    let mut r = render(
        &catalog::identity_decision(true),
        &Recipient::anonymous(),
        &branding(),
    );
    r.subject = subject.to_owned();
    r
}

#[test]
fn long_and_multibyte_subjects_respect_rfc2047_limits() {
    let d = "Tue, 01 Dec 2026 10:00:00 +0000";
    let mut cases = vec![
        "Verifikasi identitas Anda belum dapat disetujui".to_owned(),
        "a".repeat(300),
        "é".repeat(120),
        "日本語のテスト".repeat(15),
        "😀".repeat(60),
        "x".to_owned(),
    ];
    for n in 1..=60 {
        cases.push(format!("{}é", "a".repeat(n)));
        cases.push(format!("{}😀", "b".repeat(n)));
    }
    for subject in cases {
        let raw = mime_message("a@b.test", "x@y.test", d, &mail_with_subject(&subject))
            .unwrap_or_default();
        let s = String::from_utf8(raw).unwrap_or_default();
        assert_eq!(decoded_subject(&s), subject);
    }
}

#[test]
fn catalog_subjects_fit_in_encoded_words() {
    for n in catalog::all() {
        let r = render(&n, &Recipient::anonymous(), &branding());
        let s = String::from_utf8(
            mime_message(
                "a@b.test",
                "x@y.test",
                "Tue, 01 Dec 2026 10:00:00 +0000",
                &r,
            )
            .unwrap_or_default(),
        )
        .unwrap_or_default();
        assert_eq!(decoded_subject(&s), n.subject());
    }
}

// trace: CR-054 P2 Bagian B (Q3/Q4 KEPUTUSAN-1599/1600: email ke semua HR aktif tanpa NPWP)
#[test]
fn company_data_emails_never_mention_tax_or_business_numbers() {
    for n in [
        catalog::corporate_legal_change_decision(true),
        catalog::corporate_legal_change_decision(false),
        catalog::corporate_super_admin_assigned(),
        catalog::corporate_office_contact_changed(),
        catalog::corporate_member_role_changed(),
    ] {
        let r = render(&n, &Recipient::anonymous(), &branding());
        let hay = format!("{} {} {}", n.subject(), r.text, r.html).to_lowercase();
        for banned in ["npwp", "nib", "nomor induk"] {
            assert!(!hay.contains(banned), "{banned}");
        }
        assert_eq!(n.button_label(), catalog::CORPORATE_BUTTON_LABEL);
    }
}

// trace: CR-054 P2 Bagian A (KEPUTUSAN-1618, TD-605: email ubah kontak kantor ke semua HR aktif tanpa alamat, telepon,
// nama perusahaan, NIB, NPWP; arahan ke Layanan Pelanggan bila bukan perubahan sah)
#[test]
fn office_contact_email_is_static_and_points_to_customer_service() {
    let n = catalog::corporate_office_contact_changed();
    assert!(catalog::all().contains(&n));
    let r = render(&n, &Recipient::anonymous(), &branding());
    let hay = format!("{} {} {}", n.subject(), r.text, r.html).to_lowercase();
    assert!(hay.contains("super admin"));
    assert!(hay.contains("layanan pelanggan"));
    assert!(hay.contains("bukan perubahan yang sah"));
    // Tanpa nilai kontak atau identitas perusahaan: tidak ada angka (telepon), penanda alamat, atau nama badan usaha.
    let plain = format!("{} {}", n.subject(), r.text).to_lowercase();
    assert!(!plain.chars().any(|c| c.is_ascii_digit()));
    for banned in ["jl.", "jalan ", "pt ", "cv ", "npwp", "nib"] {
        assert!(!plain.contains(banned), "{banned}");
    }
    assert_eq!(n.button_label(), catalog::CORPORATE_BUTTON_LABEL);
}

// trace: CR-054 (TD-605 sisa, KEPUTUSAN-1970: email ubah peran Super Admin HR ke semua HR aktif tanpa nama,
// email, arah perubahan, atau identitas perusahaan; arahan ke Tim HR dan Layanan Pelanggan)
#[test]
fn member_role_email_is_static_and_names_nobody() {
    let n = catalog::corporate_member_role_changed();
    assert!(catalog::all().contains(&n));
    assert_ne!(n, catalog::corporate_super_admin_assigned());
    let r = render(&n, &Recipient::anonymous(), &branding());
    let hay = format!("{} {} {}", n.subject(), r.text, r.html).to_lowercase();
    assert!(hay.contains("super admin hr"));
    assert!(hay.contains("tim hr"));
    assert!(hay.contains("layanan pelanggan"));
    assert!(hay.contains("bukan perubahan yang sah"));
    // Tanpa arah perubahan (siapa naik/turun/mundur) dan tanpa nilai: tidak ada angka atau identitas perusahaan.
    let plain = format!("{} {}", n.subject(), r.text).to_lowercase();
    assert!(!plain.chars().any(|c| c.is_ascii_digit()));
    for banned in [
        "dicabut",
        "mundur",
        "dijadikan",
        "pt ",
        "cv ",
        "npwp",
        "nib",
    ] {
        assert!(!plain.contains(banned), "{banned}");
    }
    assert_eq!(n.button_label(), catalog::CORPORATE_BUTTON_LABEL);
}

// trace: US-1603 AC3 (tanggapan lewat email dan aplikasi), US-1001 AC2 (isi email tanpa rincian permintaan; teks DRAF
// TD-135)
#[test]
fn data_subject_request_templates_point_to_app_without_request_details() {
    let done = catalog::data_subject_request_decision(true);
    let rejected = catalog::data_subject_request_decision(false);
    assert!(catalog::all().contains(&done) && catalog::all().contains(&rejected));
    assert_ne!(done.subject(), rejected.subject());
    for n in [done, rejected] {
        let r = render(&n, &Recipient::anonymous(), &branding());
        assert_eq!(
            n.button_label(),
            catalog::identity_decision(true).button_label()
        );
        let hay = format!("{} {}", r.text, n.subject()).to_lowercase();
        // Jenis permintaan, nomor permintaan, dan isi tanggapan hanya dibaca di aplikasi.
        for banned in [
            "penghapusan",
            "perbaikan",
            "keberatan",
            "portabilitas",
            "pembatasan",
            "ds-",
            "unduh",
        ] {
            assert!(!hay.contains(banned), "{banned}");
        }
    }
}

fn amounts(service: i64, fee: i64, shipping: i64) -> ReceiptAmounts {
    ReceiptAmounts {
        service_price_idr: service,
        tax_idr: 0,
        shipping_fee_idr: shipping,
        transaction_fee_idr: fee,
        total_paid_idr: service + fee + shipping,
    }
}

fn paid_at() -> ReceiptTime {
    ReceiptTime::wib(2027, 3, 1, 11, 11).unwrap_or_else(|_| unreachable!())
}

fn receipt(provider: &str, a: ReceiptAmounts) -> PaymentReceipt {
    PaymentReceipt::new(
        "RS-270301-01Z0ZH",
        paid_at(),
        provider,
        "Virtual Account Uji",
        a,
    )
    .unwrap_or_else(|_| unreachable!())
}

// trace: US-804 AC1 (bukti dikirim ke email: nomor transaksi, tanggal, rincian harga, metode, nama rekanan, pernyataan
// platform), US-804 AC2 (baris pajak), matriks EP-10 "Pembayaran berhasil dan bukti bayar"; KEPUTUSAN-1806
#[test]
fn payment_receipt_email_carries_every_receipt_line() {
    let n = catalog::payment_succeeded()
        .with_receipt(receipt("Klinik Uji Sehat", amounts(110_000, 4_000, 0)));
    assert!(catalog::all().contains(&catalog::payment_succeeded()));
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert_eq!(r.subject, "Pembayaran Anda berhasil");
    for line in [
        "Bukti pembayaran\r\n",
        "Nomor transaksi: RS-270301-01Z0ZH\r\n",
        "Tanggal: 1 Maret 2027 11.11 WIB\r\n",
        "Pemberi layanan: Klinik Uji Sehat\r\n",
        "Metode: Virtual Account Uji\r\n",
        "Harga layanan: Rp110.000\r\n",
        "Pajak: Rp0\r\n",
        "Biaya transaksi: Rp4.000\r\n",
        "Total dibayar: Rp114.000\r\n",
        "Ruang Sehat berperan sebagai platform yang menghubungkan Anda dengan rekanan pemberi layanan.",
        "Buka aplikasi Ruang Sehat: https://app.example.test/buka",
    ] {
        assert!(r.text.contains(line), "{line}");
    }
    for cell in [
        "RS-270301-01Z0ZH",
        "1 Maret 2027 11.11 WIB",
        "Klinik Uji Sehat",
        "Rp114.000",
        "Total dibayar",
        "berperan sebagai platform",
    ] {
        assert!(r.html.contains(cell), "{cell}");
    }
    // Pendaftaran klinik/lab tanpa ongkos kirim: barisnya tidak tampil (wireframe A07 layar 5).
    assert!(!r.text.contains("Ongkos kirim") && !r.html.contains("Ongkos kirim"));
    // Urutan wireframe: transaksi, tanggal, pemberi layanan, metode, harga, pajak, biaya, total.
    let pos = |s: &str| r.text.find(s).unwrap_or(usize::MAX);
    let order = [
        "Nomor transaksi",
        "Tanggal",
        "Pemberi layanan",
        "Metode",
        "Harga layanan",
        "Pajak",
        "Biaya transaksi",
        "Total dibayar",
    ];
    assert!(order.windows(2).all(|w| pos(w[0]) < pos(w[1])));
    // Satu-satunya tautan tetap tombol aplikasi; tanpa gambar atau skrip.
    let h = r.html.to_ascii_lowercase();
    assert_eq!(h.matches("https://").count(), 1);
    for banned in ["<img", "src=", "<script", "url("] {
        assert!(!h.contains(banned), "{banned}");
    }
    // Ongkos kirim tampil bila ada (pesanan produk).
    let with_shipping = render(
        &catalog::payment_succeeded()
            .with_receipt(receipt("Outlet Uji", amounts(50_000, 0, 15_000))),
        &Recipient::anonymous(),
        &branding(),
    );
    assert!(with_shipping.text.contains("Ongkos kirim: Rp15.000\r\n"));
    assert!(with_shipping.text.contains("Total dibayar: Rp65.000\r\n"));
    // Templat tanpa bukti (tidak pernah dikirim pekerja) tidak memuat baris bukti.
    let bare = render(
        &catalog::payment_succeeded(),
        &Recipient::anonymous(),
        &branding(),
    );
    assert!(!bare.text.contains("Nomor transaksi"));
}

// trace: UI-04 (escape HTML dan anti injeksi pada nilai dinamis bukti; KEPUTUSAN-175)
#[test]
fn receipt_names_are_escaped_and_stripped_of_controls() {
    let n = catalog::payment_succeeded().with_receipt(receipt(
        "<script>alert(1)</script>\r\nBcc: x & Co",
        amounts(1_000, 0, 0),
    ));
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert!(!r.html.contains("<script>"));
    assert!(
        r.html
            .contains("&lt;script&gt;alert(1)&lt;/script&gt;Bcc: x &amp; Co")
    );
    assert!(!r.text.contains("\r\nBcc") && !r.html.contains("\r\nBcc"));
}

// Bukti tidak sah tidak dapat dibentuk (gagal-tertutup: email tidak dikirim dengan bukti salah).
#[test]
fn invalid_receipts_are_rejected() {
    let ok = amounts(110_000, 4_000, 0);
    let make = |number: &str, provider: &str, method: &str, a: ReceiptAmounts| {
        PaymentReceipt::new(number, paid_at(), provider, method, a)
    };
    assert!(make("RS-270301-01Z0ZH", "Klinik", "QRIS", ok).is_ok());
    let long_number = "R".repeat(PaymentReceipt::MAX_TRANSACTION_LEN + 1);
    let long_provider = "k".repeat(PaymentReceipt::MAX_PROVIDER_CHARS + 1);
    let long_method = "m".repeat(PaymentReceipt::MAX_METHOD_CHARS + 1);
    let mut wrong_total = ok;
    wrong_total.total_paid_idr += 1;
    let mut negative_fee = ok;
    negative_fee.transaction_fee_idr = -4_000;
    negative_fee.total_paid_idr = 106_000;
    let zero = amounts(0, 0, 0);
    let overflow = ReceiptAmounts {
        service_price_idr: i64::MAX,
        tax_idr: 1,
        shipping_fee_idr: 0,
        transaction_fee_idr: 0,
        total_paid_idr: i64::MIN,
    };
    for (number, provider, method, a) in [
        ("", "Klinik", "QRIS", ok),
        ("RS 1", "Klinik", "QRIS", ok),
        ("RS-1<b>", "Klinik", "QRIS", ok),
        (long_number.as_str(), "Klinik", "QRIS", ok),
        ("RS-1", " \r\n ", "QRIS", ok),
        ("RS-1", long_provider.as_str(), "QRIS", ok),
        ("RS-1", "Klinik", "", ok),
        ("RS-1", "Klinik", long_method.as_str(), ok),
        ("RS-1", "Klinik", "QRIS", wrong_total),
        ("RS-1", "Klinik", "QRIS", negative_fee),
        ("RS-1", "Klinik", "QRIS", zero),
        ("RS-1", "Klinik", "QRIS", overflow),
    ] {
        assert_eq!(
            make(number, provider, method, a),
            Err(TemplateError::InvalidReceipt),
            "{number} {provider} {method}"
        );
    }
    assert_eq!(TemplateError::InvalidReceipt.to_string(), "invalid_receipt");
}

// trace: ADR-005 (Debug bukti tanpa isi)
#[test]
fn receipt_debug_never_prints_content() {
    let r = receipt("Klinik Uji Sehat", amounts(110_000, 4_000, 0));
    let n = catalog::payment_succeeded().with_receipt(r.clone());
    for dbg in [
        format!("{r:?}"),
        format!("{n:?}"),
        format!("{paid_at:?}", paid_at = paid_at()),
    ] {
        for leaked in ["Klinik", "110000", "RS-270301", "2027", "Virtual"] {
            assert!(!dbg.contains(leaked), "{leaked}: {dbg}");
        }
    }
}

fn schedule_at() -> ScheduleTime {
    ScheduleTime::new(2027, 1, 20, 9, 0, ScheduleZone::Wita).unwrap_or_else(|_| unreachable!())
}

fn schedule(service: &str) -> ServiceSchedule {
    ServiceSchedule::new(service, schedule_at()).unwrap_or_else(|_| unreachable!())
}

// trace: US-1911 AC1 (tanggal, jam dalam zona waktu lokasi AB-40), KEPUTUSAN-1809 (HR email dengan layanan dan waktu;
// peserta tertaut email + di dalam aplikasi dengan waktu saja, preseden US-1908; tanpa sebab internal dan nominal)
#[test]
fn first_schedule_emails_carry_local_time_and_only_hr_sees_the_service() {
    let hr = catalog::corporate_order_scheduled();
    let patient = catalog::corporate_service_scheduled();
    assert!(catalog::all().contains(&hr) && catalog::all().contains(&patient));
    assert_eq!(hr.button_label(), "Buka member area korporat");
    assert_eq!(patient.button_label(), "Buka aplikasi Ruang Sehat");
    let service = "Pemeriksaan Kesehatan Karyawan Paket Dasar";
    let hr_mail = render(
        &hr.with_schedule(schedule(service)),
        &Recipient::anonymous(),
        &branding(),
    );
    assert!(hr_mail.text.contains(&format!("Layanan: {service}\r\n")));
    assert!(hr_mail.html.contains(service));
    // Email peserta: waktu saja, tanpa nama layanan (preseden US-1908).
    let patient_mail = render(
        &patient.with_schedule(ServiceSchedule::time_only(schedule_at())),
        &Recipient::anonymous(),
        &branding(),
    );
    assert!(!patient_mail.text.contains("Layanan:") && !patient_mail.html.contains(">Layanan<"));
    for word in ["Pemeriksaan", "Paket", "MCU", "vaksin"] {
        assert!(!patient_mail.text.contains(word), "{word}");
        assert!(!patient_mail.html.contains(word), "{word}");
    }
    for r in [hr_mail, patient_mail] {
        for line in [
            "Jadwal layanan\r\n",
            "Waktu: 20 Januari 2027 09.00 WITA\r\n",
        ] {
            assert!(r.text.contains(line), "{line}");
        }
        assert!(r.html.contains("20 Januari 2027 09.00 WITA"));
        let hay = r.text.to_lowercase();
        for banned in [
            "rp ",
            "rp.",
            "idr",
            "invoice",
            "sebab",
            "clinic_declined",
            "company_request",
        ] {
            assert!(!hay.contains(banned), "{banned}");
        }
        assert!(
            !hay.as_bytes()
                .windows(3)
                .any(|w| w[0] == b'r' && w[1] == b'p' && w[2].is_ascii_digit()),
            "tanpa nominal"
        );
        let h = r.html.to_ascii_lowercase();
        assert_eq!(h.matches("https://").count(), 1);
    }
    // Templat tanpa blok (tidak pernah dikirim pekerja) tidak memuat baris jadwal.
    let bare = render(
        &catalog::corporate_order_scheduled(),
        &Recipient::anonymous(),
        &branding(),
    );
    assert!(!bare.text.contains("Jadwal layanan"));
}

// trace: UI-04 (escape HTML pada nilai dinamis jadwal; KEPUTUSAN-175), ADR-005 (Debug tanpa isi)
#[test]
fn schedule_service_name_is_escaped_and_debug_is_opaque() {
    let s = schedule("<b>MCU</b>\r\nBcc: x & Co");
    let n = catalog::corporate_order_scheduled().with_schedule(s.clone());
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert!(!r.html.contains("<b>MCU"));
    assert!(r.html.contains("&lt;b&gt;MCU&lt;/b&gt;Bcc: x &amp; Co"));
    assert!(!r.text.contains("\r\nBcc"));
    for dbg in [format!("{s:?}"), format!("{n:?}")] {
        assert!(!dbg.contains("MCU") && !dbg.contains("2027"), "{dbg}");
    }
    assert_eq!(
        TemplateError::InvalidSchedule.to_string(),
        "invalid_schedule"
    );
}

fn party(name: &str, email: &str) -> GrantParty {
    GrantParty::new(name, email).unwrap_or_else(|_| unreachable!())
}

// trace: US-807 AC5, AB-33 (klaim tereskalasi ke Super Admin), TD-2894 (kanal email admin US-1003, tombol ke Back
// Office; tanpa nomor pesanan, nominal, atau rincian klaim)
#[test]
fn admin_refund_claim_escalated_email_points_to_back_office_without_claim_details() {
    let n = catalog::admin_refund_claim_escalated();
    assert!(catalog::all().contains(&n));
    assert_eq!(n.button_label(), catalog::ADMIN_BUTTON_LABEL);
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert_eq!(
        r.subject,
        "Klaim refund terlambat diputuskan dan dieskalasi ke Super Admin"
    );
    assert!(
        r.text
            .contains("Buka Back Office: https://app.example.test/buka")
    );
    assert!(r.text.contains("hanya dapat diputuskan oleh Super Admin"));
    let hay = r.text.to_lowercase();
    for banned in [
        "rp ",
        "idr",
        "rs-",
        "pesanan",
        "alasan",
        "rincian pemberian",
    ] {
        assert!(!hay.contains(banned), "{banned}");
    }
}

fn grant_at() -> ScheduleTime {
    ScheduleTime::new(2026, 12, 22, 7, 30, ScheduleZone::Wib).unwrap_or_else(|_| unreachable!())
}

// trace: US-208 AC8, TC-US-208-26 (isi pemberitahuan: pemberi, penerima, sub-peran, waktu), TC-US-208-27 (tanpa
// password, kode faktor kedua, atau tautan undangan), US-1003 bagian admin (kanal email admin, tombol ke Back Office)
#[test]
fn admin_role_grant_email_names_grantor_grantee_role_and_time_only() {
    let n = catalog::admin_sensitive_role_granted();
    assert!(catalog::all().contains(&n));
    assert_eq!(n.button_label(), catalog::ADMIN_BUTTON_LABEL);
    let block = RoleGrantNotice::new(
        Some(party("Sari Superadmin", "sari@example.test")),
        party("Budi Keuangan", "budi@example.test"),
        SensitiveSubRole::Finance,
        grant_at(),
    );
    let r = render(
        &n.clone().with_role_grant(block),
        &Recipient::anonymous(),
        &branding(),
    );
    for want in [
        "Rincian pemberian",
        "Diberikan oleh: Sari Superadmin (sari@example.test)",
        "Diberikan kepada: Budi Keuangan (budi@example.test)",
        "Sub-peran: Keuangan",
        "Waktu: 22 Desember 2026 07.30 WIB",
        "Buka Back Office: https://app.example.test/buka",
    ] {
        assert!(r.text.contains(want), "{want}");
    }
    assert!(r.html.contains("Sari Superadmin (sari@example.test)"));
    let hay = format!("{} {}", r.text, r.html).to_lowercase();
    for banned in [
        "password",
        "kata sandi",
        "otp",
        "totp",
        "token",
        "kode pemulihan",
        "nik",
        "undangan",
    ] {
        assert!(!hay.contains(banned), "{banned}");
    }
    assert_eq!(r.html.to_ascii_lowercase().matches("https://").count(), 1);
    // Bootstrap: pemberi = sistem; templat tanpa blok tidak memuat baris rincian.
    let system = RoleGrantNotice::new(
        None,
        party("Ani Admin", "ani@example.test"),
        SensitiveSubRole::SuperAdmin,
        grant_at(),
    );
    let r = render(
        &n.clone().with_role_grant(system),
        &Recipient::anonymous(),
        &branding(),
    );
    assert!(r.text.contains("Diberikan oleh: Sistem (bootstrap)"));
    assert!(r.text.contains("Sub-peran: Super Admin"));
    let bare = render(&n, &Recipient::anonymous(), &branding());
    assert!(!bare.text.contains("Rincian pemberian"));
}

// trace: UI-04 (escape HTML nilai dinamis rincian pemberian; KEPUTUSAN-175), ADR-005 (Debug tanpa isi), US-208 AC8
// negatif (pihak tidak sah ditolak, gagal-tertutup)
#[test]
fn admin_role_grant_values_are_escaped_validated_and_opaque() {
    let block = RoleGrantNotice::new(
        Some(party("<b>Sari</b>\r\nBcc: x & Co", "sari@example.test")),
        party("Budi", "budi@example.test"),
        SensitiveSubRole::Auditor,
        grant_at(),
    );
    let n = catalog::admin_sensitive_role_granted().with_role_grant(block.clone());
    let r = render(&n, &Recipient::anonymous(), &branding());
    assert!(!r.html.contains("<b>Sari"));
    assert!(r.html.contains("&lt;b&gt;Sari&lt;/b&gt;Bcc: x &amp; Co"));
    assert!(!r.text.contains("\r\nBcc"));
    for dbg in [format!("{block:?}"), format!("{n:?}")] {
        assert!(!dbg.contains("Sari") && !dbg.contains("budi@"), "{dbg}");
    }
    for (name, email) in [
        ("", "a@example.test"),
        ("Budi", "bukan-email"),
        ("Budi", ""),
    ] {
        assert_eq!(
            GrantParty::new(name, email),
            Err(TemplateError::InvalidRoleGrant)
        );
    }
    assert_eq!(
        TemplateError::InvalidRoleGrant.to_string(),
        "invalid_role_grant"
    );
}

// trace: US-1003 AC1 (tenaga kesehatan menerima email), US-203 AC3 (alasan dibaca di aplikasi), US-304 AC2, ADR-038
// butir 11 (tanpa nama pasien, keluhan, atau waktu sesi), TD-1003 (tombol ke aplikasi tenaga kesehatan)
#[test]
fn practitioner_templates_point_to_practitioner_app_without_details() {
    let all = [
        catalog::practitioner_verification_decision(true),
        catalog::practitioner_verification_decision(false),
        catalog::practitioner_consultation_booked(false),
        catalog::practitioner_consultation_booked(true),
    ];
    for (i, n) in all.iter().enumerate() {
        assert!(catalog::all().contains(n));
        assert_eq!(n.button_label(), catalog::PRACTITIONER_BUTTON_LABEL);
        for other in all.iter().skip(i + 1) {
            assert_ne!(n.subject(), other.subject());
        }
        let r = render(n, &Recipient::anonymous(), &branding());
        assert!(
            r.text
                .contains("Buka aplikasi tenaga kesehatan: https://app.example.test/buka")
        );
        // Bukan email pasien: tombol aplikasi pasien tidak muncul.
        assert!(!r.html.contains("Buka aplikasi Ruang Sehat"));
        let hay = format!("{} {}", r.text, n.subject()).to_lowercase();
        // Kode/label alasan, nomor izin, keluhan, dan jenis konsultasi hanya dibaca di aplikasi.
        for banned in [
            "str ",
            "sip ",
            "keluhan",
            "chat",
            "video",
            "tidak valid",
            "_invalid",
            "wib",
            "pukul",
        ] {
            assert!(!hay.contains(banned), "{banned}");
        }
    }
}
