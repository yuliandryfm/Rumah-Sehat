//! Test templat email: escape HTML, anti kebocoran (AB-73), tanpa jarak jauh/pelacak, MIME aman header.

use email_template::{
    AppLink, Branding, Recipient, Reference, SupportContact, TemplateError, catalog, mime_message,
    render,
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
