//! Pengukuran kasar puncak memori penguraian terhadap ukuran berkas (TD-143, US-1907 AC11). Berkas test tersendiri supaya
//! prosesnya hanya menjalankan satu test: puncak RSS (`VmHWM`) di Linux dibaca dari `/proc/self/status` setelah direset
//! lewat `/proc/self/clear_refs` (nilai `5`), tanpa dependensi atau kode `unsafe`. Angka ini perkiraan proses, bukan
//! alokasi persis; batas assert sengaja longgar dan hanya menjaga orde besaran (regresi kuadratik atau salinan berulang).
//! Data sintetis saja (ADR-019).

#![allow(clippy::unwrap_used, clippy::panic)] // berkas test
#![cfg(target_os = "linux")]

use participant_import::*;
use std::io::{Cursor, Write};
use std::num::{NonZeroU16, NonZeroUsize};
use time::{Date, Month};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const MIB: usize = 1024 * 1024;

fn n(v: usize) -> NonZeroUsize {
    NonZeroUsize::new(v).unwrap()
}

/// Batas yang sama dengan backend (`import_domain::import_limits`).
fn backend_limits() -> Limits {
    Limits {
        max_bytes: n(2_097_152),
        max_rows: n(2_000),
        max_columns: n(32),
        max_cell_bytes: n(1_024),
        archive: ArchiveLimits {
            max_entries: n(256),
            max_unpacked_bytes: n(33_554_432),
            max_ratio: n(100),
            max_entry_bytes: n(16_777_216),
            max_shared_strings_bytes: n(8_388_608),
            max_styles_bytes: n(1_048_576),
            max_style_attribute_bytes: n(255),
            max_style_records: n(4_096),
            max_style_copy_bytes: n(8_388_608),
            max_cell_text_bytes: n(8_388_608),
        },
    }
}

fn rules() -> Rules<'static> {
    Rules {
        headers: HeaderNames {
            name: &["nama"],
            email: &["email"],
            phone: &["nomor_hp"],
            birth_date: &["tanggal_lahir"],
            nik: &["nik"],
            employee_number: &["nomor_induk_karyawan"],
        },
        delimiters: &[Delimiter::Comma, Delimiter::Semicolon],
        date_format: DateFormat::YearMonthDay,
        today: Date::from_calendar_date(2026, Month::December, 16).unwrap(),
        max_age_years: NonZeroU16::new(120),
        min_age_years: NonZeroU16::new(18),
        nik: NikPolicy::Discard,
    }
}

/// Nilai KiB dari baris `/proc/self/status`.
fn status_kib(key: &str) -> usize {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = s
        .lines()
        .find(|l| l.starts_with(key))
        .unwrap_or_else(|| panic!("{key} tidak ada"));
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Puncak RSS tambahan (byte) selama `f`, relatif terhadap RSS sebelum `f`.
fn peak_extra<T>(f: impl FnOnce() -> T) -> (T, usize) {
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = status_kib("VmRSS:");
    let out = f();
    let peak = status_kib("VmHWM:");
    (out, peak.saturating_sub(before) * 1024)
}

/// Huruf acak deterministik (LCG) supaya isi tidak termampatkan berlebihan (rasio arsip tetap wajar).
fn noise(seed: &mut u64, len: usize) -> String {
    (0..len)
        .map(|_| {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            char::from(b'a' + u8::try_from((*seed >> 33) % 26).unwrap())
        })
        .collect()
}

fn csv_at_limit() -> Vec<u8> {
    let mut seed = 7;
    let mut s = String::from("nama,email,nomor_hp,tanggal_lahir,nomor_induk_karyawan,catatan\n");
    for i in 0..2_000 {
        s.push_str(&format!(
            "Peserta Uji,p{i}@contoh.test,0812{i:08},1990-01-01,KRY-{i},{}\n",
            noise(&mut seed, 960)
        ));
    }
    let mut b = s.into_bytes();
    b.truncate(2_097_152);
    b
}

fn xlsx_near_limit() -> Vec<u8> {
    let mut seed = 11;
    let inline = |r: &str, t: &str| format!(r#"<c r="{r}" t="inlineStr"><is><t>{t}</t></is></c>"#);
    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1">"#,
    );
    for (i, h) in [
        "nama",
        "email",
        "nomor_hp",
        "tanggal_lahir",
        "nomor_induk_karyawan",
        "catatan",
        "catatan2",
    ]
    .iter()
    .enumerate()
    {
        let col = char::from(b'A' + u8::try_from(i).unwrap());
        sheet.push_str(&inline(&format!("{col}1"), h));
    }
    sheet.push_str("</row>");
    for r in 2..=2_001 {
        sheet.push_str(&format!(r#"<row r="{r}">"#));
        sheet.push_str(&inline(&format!("A{r}"), "Peserta Uji"));
        sheet.push_str(&inline(&format!("B{r}"), &format!("p{r}@contoh.test")));
        sheet.push_str(&format!(r#"<c r="C{r}"><v>812{r:08}</v></c>"#));
        sheet.push_str(&inline(&format!("D{r}"), "1990-01-01"));
        sheet.push_str(&inline(&format!("E{r}"), &format!("KRY-{r}")));
        sheet.push_str(&inline(&format!("F{r}"), &noise(&mut seed, 400)));
        sheet.push_str(&inline(&format!("G{r}"), &noise(&mut seed, 400)));
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    let opt = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let parts: [(&str, &[u8]); 5] = [
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Peserta" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ];
    for (name, data) in parts {
        z.start_file(name, opt).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

// trace: TD-143 (pengukuran memori terhadap ukuran berkas), US-1907 AC11 (penguraian berbatas memori)
#[test]
fn parsing_at_the_backend_limits_stays_within_a_bounded_multiple_of_the_file() {
    let limits = backend_limits();
    let csv = csv_at_limit();
    let (out, csv_peak) = peak_extra(|| parse(&csv, &limits, &rules()));
    let out = out.unwrap();
    assert_eq!(out.rows.len(), 2_000);
    drop(out);

    let xlsx = xlsx_near_limit();
    assert!(xlsx.len() <= 2_097_152, "{}", xlsx.len());
    let (out, xlsx_peak) = peak_extra(|| parse(&xlsx, &limits, &rules()));
    let out = out.unwrap();
    assert_eq!(out.rows.len(), 2_000);
    // Nomor HP sebagai angka ditolak per field (jebakan Excel), bukan seluruh berkas.
    assert_eq!(out.counts.valid, 0);

    // Dicetak untuk kalibrasi (TD-623); jalankan dengan `--nocapture`.
    println!(
        "csv {} B -> puncak tambahan {} KiB; xlsx {} B -> puncak tambahan {} KiB",
        csv.len(),
        csv_peak / 1024,
        xlsx.len(),
        xlsx_peak / 1024
    );
    assert!(csv_peak < 32 * MIB, "csv {csv_peak}");
    assert!(xlsx_peak < 96 * MIB, "xlsx {xlsx_peak}");
}
