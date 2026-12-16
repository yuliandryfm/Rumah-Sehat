//! Unggahan peserta XLSX (US-1907 AC1, AC3, AC11, AC12), termasuk berkas berbahaya. Data sintetis saja (ADR-019).
//! Buku kerja dibangun di test dengan `zip::ZipWriter`, tanpa berkas biner di repo.

#![allow(clippy::unwrap_used, clippy::panic)] // berkas test

use crypto::{NikBlindIndexKeyring, SecretBytes};
use participant_import::*;
use std::io::{Cursor, Write};
use std::num::{NonZeroU16, NonZeroUsize};
use time::{Date, Month};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const HEADERS: HeaderNames<'static> = HeaderNames {
    name: &["nama"],
    email: &["email"],
    phone: &["nomor_hp"],
    birth_date: &["tanggal_lahir"],
    nik: &["nik"],
    employee_number: &["nomor_induk_karyawan"],
};

const SHEET_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
const MACRO_TYPE: &str = "application/vnd.ms-excel.sheet.macroEnabled.main+xml";
const BINARY_TYPE: &str = "application/vnd.ms-excel.sheet.binary.macroEnabled.main";

fn n(v: usize) -> NonZeroUsize {
    NonZeroUsize::new(v).unwrap()
}

fn limits() -> Limits {
    Limits {
        max_bytes: n(2_097_152),
        max_rows: n(5),
        max_columns: n(8),
        max_cell_bytes: n(100),
        archive: ArchiveLimits {
            max_entries: n(16),
            max_unpacked_bytes: n(1_000_000),
            max_ratio: n(100),
            max_entry_bytes: n(600_000),
            max_shared_strings_bytes: n(200_000),
            max_styles_bytes: n(100_000),
            max_style_attribute_bytes: n(255),
            max_style_records: n(1_000),
            max_style_copy_bytes: n(1_000_000),
            max_cell_text_bytes: n(100_000),
        },
    }
}

fn rules() -> Rules<'static> {
    Rules {
        headers: HEADERS,
        delimiters: &[Delimiter::Comma],
        date_format: DateFormat::YearMonthDay,
        today: Date::from_calendar_date(2026, Month::December, 1).unwrap(),
        max_age_years: NonZeroU16::new(120),
        min_age_years: None,
        nik: NikPolicy::Discard,
    }
}

/// Isi sel untuk lembar uji.
enum V<'a> {
    /// Teks bersama (`t="s"`, indeks ke `sharedStrings.xml`).
    S(usize),
    /// Teks sebaris (`t="inlineStr"`).
    Inline(&'a str),
    /// Angka tanpa gaya.
    Num(&'a str),
    /// Serial tanggal bergaya tanggal (gaya 1 = numFmt 14).
    Date(&'a str),
    /// Sel `t="d"` (ISO 8601).
    Iso(&'a str),
    /// Rumus dengan nilai tersimpan teks.
    Formula(&'a str, &'a str),
}

fn cell(r: &str, v: &V<'_>) -> String {
    match v {
        V::S(i) => format!(r#"<c r="{r}" t="s"><v>{i}</v></c>"#),
        V::Inline(t) => format!(r#"<c r="{r}" t="inlineStr"><is><t>{t}</t></is></c>"#),
        V::Num(x) => format!(r#"<c r="{r}"><v>{x}</v></c>"#),
        V::Date(x) => format!(r#"<c r="{r}" s="1"><v>{x}</v></c>"#),
        V::Iso(x) => format!(r#"<c r="{r}" t="d"><v>{x}</v></c>"#),
        V::Formula(f, x) => format!(r#"<c r="{r}" t="str"><f>{f}</f><v>{x}</v></c>"#),
    }
}

/// `rows`: (nomor baris lembar, sel per kolom mulai A; `None` = sel tidak ada).
fn sheet_xml(rows: &[(usize, Vec<Option<V<'_>>>)]) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (row, cells) in rows {
        out.push_str(&format!(r#"<row r="{row}">"#));
        for (i, v) in cells.iter().enumerate() {
            if let Some(v) = v {
                let col = char::from(b'A' + u8::try_from(i).unwrap());
                out.push_str(&cell(&format!("{col}{row}"), v));
            }
        }
        out.push_str("</row>");
    }
    out.push_str("</sheetData></worksheet>");
    out
}

/// Buku kerja dengan header standar di baris 1 lalu `rows`.
struct Book {
    strings: Vec<String>,
    sheet: String,
    content_type: &'static str,
    date1904: bool,
    extra: Vec<(String, Vec<u8>, CompressionMethod)>,
    with_content_types: bool,
    /// Nama entri dan isi `styles.xml`.
    styles: (String, Vec<u8>),
}

/// Lembar gaya seperti buatan Excel untuk buku kerja HR biasa: format tanggal kustom, dua font, dua fill, satu border,
/// gaya sel dan dxf. Indeks `cellXfs` 1 = tanggal (numFmt 14).
const EXCEL_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x14ac" xmlns:x14ac="http://schemas.microsoft.com/office/spreadsheetml/2009/9/ac"><numFmts count="2"><numFmt numFmtId="164" formatCode="dd/mm/yyyy;@"/><numFmt numFmtId="165" formatCode="[$-421]dddd, dd mmmm yyyy;@"/></numFmts><fonts count="2" x14ac:knownFonts="1"><font><sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/></font><font><b/><sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="49" fontId="1" fillId="0" borderId="0" xfId="0" applyNumberFormat="1" applyFont="1"><alignment horizontal="center"/></xf></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles><dxfs count="0"/><tableStyles count="0" defaultTableStyle="TableStyleMedium2" defaultPivotStyle="PivotStyleLight16"/></styleSheet>"#;

fn header() -> Vec<Option<V<'static>>> {
    [
        "nama",
        "email",
        "nomor_hp",
        "tanggal_lahir",
        "nomor_induk_karyawan",
    ]
    .iter()
    .map(|h| Some(V::Inline(h)))
    .collect()
}

impl Book {
    fn new(strings: &[&str], data: Vec<(usize, Vec<Option<V<'_>>>)>) -> Self {
        let mut rows = vec![(1, header())];
        rows.extend(data);
        Self::raw(strings, sheet_xml(&rows))
    }

    fn raw(strings: &[&str], sheet: String) -> Self {
        Self {
            strings: strings.iter().map(|s| (*s).to_owned()).collect(),
            sheet,
            content_type: SHEET_TYPE,
            date1904: false,
            extra: Vec::new(),
            with_content_types: true,
            styles: ("xl/styles.xml".into(), EXCEL_STYLES.as_bytes().to_vec()),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut z = ZipWriter::new(Cursor::new(Vec::new()));
        let deflate = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let put = |z: &mut ZipWriter<_>, name: &str, data: &[u8], method| {
            z.start_file(name, deflate.compression_method(method))
                .unwrap();
            z.write_all(data).unwrap();
        };
        if self.with_content_types {
            let types = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{}"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
                self.content_type
            );
            put(
                &mut z,
                "[Content_Types].xml",
                types.as_bytes(),
                CompressionMethod::Deflated,
            );
        }
        put(
            &mut z,
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            CompressionMethod::Deflated,
        );
        let pr = if self.date1904 {
            r#"<workbookPr date1904="1"/>"#
        } else {
            ""
        };
        let wb = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{pr}<sheets><sheet name="Peserta" sheetId="1" r:id="rId1"/><sheet name="Lain" sheetId="2" r:id="rId2"/></sheets></workbook>"#
        );
        put(
            &mut z,
            "xl/workbook.xml",
            wb.as_bytes(),
            CompressionMethod::Deflated,
        );
        put(
            &mut z,
            "xl/_rels/workbook.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
            CompressionMethod::Deflated,
        );
        put(
            &mut z,
            &self.styles.0,
            &self.styles.1,
            CompressionMethod::Deflated,
        );
        let si: String = self
            .strings
            .iter()
            .map(|s| format!("<si><t>{s}</t></si>"))
            .collect();
        let sst = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{si}</sst>"#
        );
        put(
            &mut z,
            "xl/sharedStrings.xml",
            sst.as_bytes(),
            CompressionMethod::Deflated,
        );
        put(
            &mut z,
            "xl/worksheets/sheet1.xml",
            self.sheet.as_bytes(),
            CompressionMethod::Deflated,
        );
        // Lembar kedua berisi baris yang akan sah bila (keliru) dibaca: hanya lembar pertama yang dipakai.
        let other = sheet_xml(&[
            (1, header()),
            (
                2,
                vec![
                    Some(V::Inline("Lembar Kedua")),
                    Some(V::Inline("dua@x.test")),
                    None,
                    Some(V::Inline("1990-01-01")),
                ],
            ),
        ]);
        put(
            &mut z,
            "xl/worksheets/sheet2.xml",
            other.as_bytes(),
            CompressionMethod::Deflated,
        );
        for (name, data, method) in &self.extra {
            put(&mut z, name, data, *method);
        }
        z.finish().unwrap().into_inner()
    }
}

fn run(bytes: &[u8]) -> Result<ParsedUpload, FileError> {
    parse(bytes, &limits(), &rules())
}

fn fail(bytes: &[u8]) -> FileError {
    run(bytes).unwrap_err()
}

fn issues(row: &Row) -> Vec<(Field, Reason)> {
    match &row.outcome {
        Outcome::Valid(_) => vec![],
        Outcome::Invalid(v) | Outcome::Duplicate(v) => {
            v.iter().map(|i| (i.field, i.reason)).collect()
        }
    }
}

fn valid(row: &Row) -> &Participant {
    match &row.outcome {
        Outcome::Valid(p) => p,
        other => panic!("{other:?}"),
    }
}

fn date(y: i32, m: Month, d: u8) -> Date {
    Date::from_calendar_date(y, m, d).unwrap()
}

fn good_book() -> Book {
    Book::new(
        &["Siti Uji", "081234567801"],
        vec![
            (
                2,
                vec![
                    Some(V::S(0)),
                    Some(V::Formula(
                        "LOWER(&quot;SITI@EXAMPLE.TEST&quot;)",
                        "siti@example.test",
                    )),
                    Some(V::S(1)),
                    Some(V::Date("32874")),
                    Some(V::Num("12345")),
                ],
            ),
            (
                5,
                vec![
                    Some(V::Inline("Budi Uji")),
                    None,
                    Some(V::Inline("0812-3456-789")),
                    Some(V::Iso("1991-02-03T00:00:00")),
                    Some(V::Inline("KRY-002")),
                ],
            ),
        ],
    )
}

// trace: US-1907 AC1, AC4
#[test]
fn first_sheet_is_read_with_stored_formula_values_dates_and_sheet_row_numbers() {
    let out = run(&good_book().bytes()).unwrap();
    assert_eq!(
        out.counts,
        Counts {
            valid: 2,
            invalid: 0,
            duplicate: 0
        }
    );
    let p = valid(&out.rows[0]);
    assert_eq!(out.rows[0].number, 2);
    assert_eq!(p.name.expose(), "Siti Uji");
    // Nilai tersimpan rumus dipakai apa adanya; rumus tidak dievaluasi.
    assert_eq!(p.email.as_ref().unwrap().expose(), "siti@example.test");
    assert_eq!(p.phone.as_ref().unwrap().expose(), "+6281234567801");
    // Serial 32874 bergaya tanggal (sistem 1900) = 1990-01-01.
    assert_eq!(*p.birth_date.expose(), date(1990, Month::January, 1));
    assert_eq!(p.employee_number.as_ref().unwrap().expose(), "12345");
    let p = valid(&out.rows[1]);
    // Baris lembar 5 (baris 3 dan 4 kosong), sel `t="d"`.
    assert_eq!(out.rows[1].number, 5);
    assert_eq!(*p.birth_date.expose(), date(1991, Month::February, 3));
    assert_eq!(p.phone.as_ref().unwrap().expose(), "+628123456789");
}

#[test]
fn date_systems_and_date_formats_are_honoured() {
    let one = |v: V<'static>| {
        vec![(
            2,
            vec![
                Some(V::Inline("Siti Uji")),
                Some(V::Inline("s@x.test")),
                None,
                Some(v),
            ],
        )]
    };
    // Sistem 1904: serial 31412 = 1990-01-01.
    let mut book = Book::new(&[], one(V::Date("31412")));
    book.date1904 = true;
    let out = run(&book.bytes()).unwrap();
    assert_eq!(
        *valid(&out.rows[0]).birth_date.expose(),
        date(1990, Month::January, 1)
    );
    // Bagian jam diabaikan (serial pecahan).
    let out = run(&Book::new(&[], one(V::Date("32874.75"))).bytes()).unwrap();
    assert_eq!(
        *valid(&out.rows[0]).birth_date.expose(),
        date(1990, Month::January, 1)
    );
    // Format DD/MM/YYYY dari pemanggil berlaku juga untuk tanggal Excel.
    let dmy = Rules {
        date_format: DateFormat::DayMonthYear,
        ..rules()
    };
    let out = parse(
        &Book::new(&[], one(V::Date("32874"))).bytes(),
        &limits(),
        &dmy,
    )
    .unwrap();
    assert_eq!(
        *valid(&out.rows[0]).birth_date.expose(),
        date(1990, Month::January, 1)
    );
    // Angka tanpa gaya tanggal bukan tanggal (jebakan Excel, TD-589); serial masa depan dan tanggal sebelum batas umur
    // ditolak per field.
    for (v, reason) in [
        (V::Num("32874"), Reason::NumberCell),
        (V::Date("73051"), Reason::InFuture),
        (V::Date("1"), Reason::TooOld),
        (V::Iso("1990-13-01"), Reason::InvalidFormat),
    ] {
        let out = run(&Book::new(&[], one(v)).bytes()).unwrap();
        assert_eq!(issues(&out.rows[0]), [(Field::BirthDate, reason)]);
    }
}

// trace: TD-589, TD-622 (jebakan Excel: nomor HP dan tanggal sebagai angka, angka 16 digit atau lebih ditolak per sel,
// tidak diperbaiki diam-diam)
#[test]
fn numeric_phones_dates_and_long_numbers_are_rejected_not_repaired() {
    let key = |b: u8| SecretBytes::new(vec![b; 32].into());
    let keyring = NikBlindIndexKeyring::new(vec![(1, key(7))]).unwrap();
    let with_nik = Rules {
        nik: NikPolicy::Required(&keyring),
        ..rules()
    };
    let mut head = header();
    head.push(Some(V::Inline("nik")));
    let row = |email: &'static str,
               phone: V<'static>,
               birth: V<'static>,
               emp: V<'static>,
               nik: V<'static>| {
        vec![
            Some(V::Inline("Siti Uji")),
            Some(V::Inline(email)),
            Some(phone),
            Some(birth),
            Some(emp),
            Some(nik),
        ]
    };
    let rows = vec![
        (1, head),
        // Nol depan hilang (0812... diketik sebagai angka) dan NIK 16 digit sebagai angka (digit ke-16 jadi 0 di Excel).
        (
            2,
            row(
                "a@x.test",
                V::Num("81234567890"),
                V::Iso("1990-01-01"),
                V::Num("9876543210"),
                V::Num("3201234567890120"),
            ),
        ),
        // `+62...` diketik tanpa format teks menjadi angka; serial tanggal tanpa gaya tanggal.
        (
            3,
            row(
                "b@x.test",
                V::Num("6281234567891"),
                V::Num("32874"),
                V::Inline("KRY-3"),
                V::Inline("3201234567890124"),
            ),
        ),
        // Nomor HP dan nomor induk karyawan 16 digit sebagai angka.
        (
            4,
            row(
                "c@x.test",
                V::Num("1234567890123456"),
                V::Date("32874"),
                V::Num("1000000000000000"),
                V::Inline("3201234567890125"),
            ),
        ),
        // Nomor HP teks, tanggal bergaya tanggal, nomor induk 15 digit sebagai angka: sah, digit utuh.
        (
            5,
            row(
                "d@x.test",
                V::Inline("081234567893"),
                V::Date("32874"),
                V::Num("999999999999999"),
                V::Inline("3201234567890123"),
            ),
        ),
    ];
    let out = parse(
        &Book::raw(&[], sheet_xml(&rows)).bytes(),
        &limits(),
        &with_nik,
    )
    .unwrap();
    assert_eq!(
        issues(&out.rows[0]),
        [
            (Field::Phone, Reason::NumberCell),
            (Field::Nik, Reason::ImpreciseNumber)
        ]
    );
    assert_eq!(
        issues(&out.rows[1]),
        [
            (Field::Phone, Reason::NumberCell),
            (Field::BirthDate, Reason::NumberCell)
        ]
    );
    assert_eq!(
        issues(&out.rows[2]),
        [
            (Field::Phone, Reason::ImpreciseNumber),
            (Field::EmployeeNumber, Reason::ImpreciseNumber)
        ]
    );
    let p = valid(&out.rows[3]);
    assert_eq!(p.phone.as_ref().unwrap().expose(), "+6281234567893");
    assert_eq!(
        p.employee_number.as_ref().unwrap().expose(),
        "999999999999999"
    );
    assert_eq!(*p.birth_date.expose(), date(1990, Month::January, 1));
    assert_eq!(Reason::NumberCell.code(), "number_cell");
    assert_eq!(Reason::ImpreciseNumber.code(), "number_precision");
    // Debug tanpa isi sel.
    let all = format!("{out:?}");
    assert!(!all.contains("81234567890") && !all.contains("3201234567890120"));
}

// trace: US-1907 AC3, AC4, AC5, AC10
#[test]
fn csv_rules_apply_to_xlsx_rows() {
    let book = Book::raw(
        &[],
        sheet_xml(&[
            (
                1,
                vec![
                    Some(V::Inline("gaji")),
                    Some(V::Inline("NAMA")),
                    Some(V::Inline("Email")),
                    Some(V::Inline("tanggal_lahir")),
                ],
            ),
            (
                2,
                vec![
                    Some(V::Inline("RAHASIA")),
                    Some(V::Inline("A Uji")),
                    Some(V::Inline("a@x.test")),
                    Some(V::Iso("1990-01-01")),
                ],
            ),
            (
                3,
                vec![
                    None,
                    Some(V::Inline("B Uji")),
                    Some(V::Inline("A@X.TEST")),
                    Some(V::Iso("1990-01-01")),
                ],
            ),
            (
                4,
                vec![
                    None,
                    Some(V::Inline("=HYPERLINK(1)")),
                    Some(V::Inline("c@x.test")),
                    None,
                ],
            ),
            (
                6,
                vec![
                    None,
                    Some(V::Inline("D Uji")),
                    Some(V::Inline("d@x.test")),
                    Some(V::Iso("1990-01-01")),
                    Some(V::Inline("lebih")),
                ],
            ),
            (7, vec![Some(V::Inline("   "))]),
        ]),
    );
    let out = run(&book.bytes()).unwrap();
    assert_eq!(out.discarded_columns, [1]);
    assert_eq!(out.rows.len(), 4);
    assert_eq!(
        issues(&out.rows[1]),
        [(Field::Email, Reason::Duplicate { first_row: 2 })]
    );
    assert_eq!(
        issues(&out.rows[2]),
        [
            (Field::Name, Reason::InvalidFormat),
            (Field::BirthDate, Reason::Required)
        ]
    );
    assert_eq!(out.rows[3].number, 6);
    assert_eq!(issues(&out.rows[3]), [(Field::Row, Reason::ColumnCount)]);
    // AC12: tidak ada isi sel di Debug hasil.
    let shown = format!("{out:?}");
    for secret in ["RAHASIA", "gaji", "A Uji", "a@x.test", "HYPERLINK", "lebih"] {
        assert!(!shown.contains(secret), "{secret}");
    }
}

#[test]
fn header_must_be_on_sheet_row_one() {
    let mut rows = vec![(2, header())];
    rows.push((
        3,
        vec![
            Some(V::Inline("A Uji")),
            Some(V::Inline("a@x.test")),
            None,
            Some(V::Iso("1990-01-01")),
        ],
    ));
    assert_eq!(
        fail(&Book::raw(&[], sheet_xml(&rows)).bytes()),
        FileError::HeaderNotRecognized
    );
    assert_eq!(fail(&Book::new(&[], vec![]).bytes()), FileError::NoRows);
}

#[test]
fn row_column_and_cell_limits_apply() {
    let person = |i: usize| {
        let email = Box::leak(format!("a{i}@x.test").into_boxed_str());
        (
            i,
            vec![
                Some(V::Inline("A Uji")),
                Some(V::Inline(email)),
                None,
                Some(V::Iso("1990-01-01")),
            ],
        )
    };
    assert_eq!(
        run(&Book::new(&[], (2..7).map(person).collect()).bytes())
            .unwrap()
            .rows
            .len(),
        5
    );
    assert_eq!(
        fail(&Book::new(&[], (2..8).map(person).collect()).bytes()),
        FileError::TooManyRows
    );
    // Baris kosong di antara tidak dihitung, nomor baris lembar tetap.
    let sparse: Vec<_> = [2, 100, 1000, 50_000, 1_048_576]
        .into_iter()
        .map(person)
        .collect();
    let out = run(&Book::new(&[], sparse).bytes()).unwrap();
    assert_eq!(out.rows.last().unwrap().number, 1_048_576);

    let mut wide = person(2);
    wide.1.resize_with(8, || None);
    wide.1.push(Some(V::Inline("x")));
    assert_eq!(
        fail(&Book::new(&[], vec![wide]).bytes()),
        FileError::TooManyColumns { row: 2 }
    );
    let long = "a".repeat(101);
    let book = Book::new(&[&long], vec![(3, vec![Some(V::S(0))])]);
    assert_eq!(fail(&book.bytes()), FileError::CellTooLong { row: 3 });
    // Ukuran berkas diperiksa sebelum isi.
    let bytes = good_book().bytes();
    let small = Limits {
        max_bytes: n(bytes.len() - 1),
        ..limits()
    };
    assert_eq!(
        parse(&bytes, &small, &rules()).unwrap_err(),
        FileError::TooLarge
    );
}

// trace: US-1907 AC11
#[test]
fn zip_bombs_and_entry_floods_are_rejected_before_parsing() {
    // 2 MB nol terkompresi menjadi beberapa KB: melebihi total terurai 1 MB.
    let mut book = good_book();
    book.extra.push((
        "xl/media/bom.bin".into(),
        vec![0; 2_000_000],
        CompressionMethod::Deflated,
    ));
    let bytes = book.bytes();
    assert!(bytes.len() < 20_000);
    assert_eq!(fail(&bytes), FileError::ArchiveLimit);
    // Di bawah total, tetapi rasio entri > 100.
    let mut book = good_book();
    book.extra.push((
        "xl/media/rasio.bin".into(),
        vec![0; 500_000],
        CompressionMethod::Deflated,
    ));
    assert_eq!(fail(&book.bytes()), FileError::ArchiveLimit);
    // Tanpa kompresi (stored), rasio 1: lolos bila total cukup.
    let mut book = good_book();
    book.extra.push((
        "xl/media/polos.bin".into(),
        vec![0; 500_000],
        CompressionMethod::Stored,
    ));
    assert!(run(&book.bytes()).is_ok());
    // Lembar raksasa yang mengklaim sedikit baris tetap dibatasi total terurai.
    let filler = "<row r=\"9\"><c r=\"A9\" s=\"1\"/></row>".repeat(40_000);
    let sheet =
        sheet_xml(&[(1, header())]).replace("</sheetData>", &format!("{filler}</sheetData>"));
    assert_eq!(
        fail(&Book::raw(&[], sheet).bytes()),
        FileError::ArchiveLimit
    );
    // Jumlah entri: 8 bagian dasar + 9 = 17 > 16.
    let mut book = good_book();
    for i in 0..9 {
        book.extra.push((
            format!("xl/media/{i}.bin"),
            vec![1],
            CompressionMethod::Stored,
        ));
    }
    assert_eq!(fail(&book.bytes()), FileError::ArchiveLimit);
    book.extra.pop();
    assert!(run(&book.bytes()).is_ok());
}

// trace: US-1907 AC11
#[test]
fn dtd_and_entities_are_rejected_in_any_part() {
    let dtd = r#"<?xml version="1.0"?><!DOCTYPE sst [<!ENTITY x SYSTEM "file:///etc/passwd">]><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>&x;</t></si></sst>"#;
    let mut book = good_book();
    book.extra.push((
        "xl/lain.xml".into(),
        dtd.as_bytes().to_vec(),
        CompressionMethod::Deflated,
    ));
    assert_eq!(fail(&book.bytes()), FileError::XmlDtd);
    // UTF-16 tidak lolos dari pemeriksaan.
    let utf16: Vec<u8> = dtd.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut book = good_book();
    book.extra
        .push(("xl/lain.xml".into(), utf16, CompressionMethod::Deflated));
    assert_eq!(fail(&book.bytes()), FileError::XmlDtd);
    let sheet = good_book()
        .sheet
        .replacen("<worksheet", "<!DOCTYPE worksheet><worksheet", 1);
    assert_eq!(fail(&Book::raw(&[], sheet).bytes()), FileError::XmlDtd);
}

// trace: US-1907 AC3, AC11
#[test]
fn macros_and_non_xlsx_packages_are_rejected() {
    let mut book = good_book();
    book.extra.push((
        "xl/vbaProject.bin".into(),
        vec![1, 2, 3],
        CompressionMethod::Deflated,
    ));
    assert_eq!(fail(&book.bytes()), FileError::XlsxMacro);
    let mut book = good_book();
    book.content_type = MACRO_TYPE;
    assert_eq!(fail(&book.bytes()), FileError::XlsxMacro);
    let mut book = good_book();
    book.content_type = BINARY_TYPE;
    assert_eq!(fail(&book.bytes()), FileError::XlsxUnsupported);
    let mut book = good_book();
    book.content_type =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
    assert_eq!(fail(&book.bytes()), FileError::XlsxUnsupported);
    let mut book = good_book();
    book.with_content_types = false;
    assert_eq!(fail(&book.bytes()), FileError::XlsxUnsupported);
    // Templat XLSX (.xltx) adalah buku kerja biasa.
    let mut book = good_book();
    book.content_type =
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml";
    assert!(run(&book.bytes()).is_ok());
}

/// Menyalakan bit di setiap header ZIP (lokal `PK\3\4` dan pusat `PK\1\2`) pada offset relatif tanda tangan.
fn patch_headers(bytes: &mut [u8], local: usize, central: usize, f: impl Fn(&mut [u8])) {
    for i in 0..bytes.len() {
        let off = match bytes.get(i..i + 4) {
            Some(b"PK\x03\x04") => local,
            Some(b"PK\x01\x02") => central,
            _ => continue,
        };
        if let Some(field) = bytes.get_mut(i + off..i + off + 2) {
            f(field);
        }
    }
}

#[test]
fn encrypted_entries_other_methods_and_corrupt_files_are_rejected() {
    let good = good_book().bytes();
    let mut enc = good.clone();
    patch_headers(&mut enc, 6, 8, |flags| flags[0] |= 1);
    assert_eq!(fail(&enc), FileError::XlsxUnsupported);
    let mut bzip = good.clone();
    patch_headers(&mut bzip, 8, 10, |m| {
        m.copy_from_slice(&12u16.to_le_bytes())
    });
    assert!(matches!(
        fail(&bzip),
        FileError::XlsxUnsupported | FileError::XlsxMalformed
    ));
    assert_eq!(fail(&good[..good.len() / 2]), FileError::XlsxMalformed);
    let broken = good_book().sheet.replace("</sheetData>", "");
    assert_eq!(
        fail(&Book::raw(&[], broken).bytes()),
        FileError::XlsxMalformed
    );
    // Sel mundur atau ganda.
    let back = sheet_xml(&[(1, header())]).replace(
        "</sheetData>",
        r#"<row r="3"><c r="B3" t="inlineStr"><is><t>x</t></is></c><c r="A3" t="inlineStr"><is><t>y</t></is></c></row></sheetData>"#,
    );
    assert_eq!(
        fail(&Book::raw(&[], back).bytes()),
        FileError::XlsxMalformed
    );
    // Indeks teks bersama di luar tabel.
    let book = Book::new(&[], vec![(2, vec![Some(V::S(7))])]);
    assert_eq!(fail(&book.bytes()), FileError::XlsxMalformed);
    // XLS lama atau XLSX terkunci password = wadah OLE.
    assert_eq!(
        fail(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest"),
        FileError::OleContainer
    );
}

/// Mutasi acak deterministik (LCG) dan pemotongan di setiap panjang: tidak pernah panik, selalu galat bertipe atau
/// hasil sah.
#[test]
fn mutated_and_truncated_workbooks_never_panic() {
    let good = good_book().bytes();
    for len in 0..good.len() {
        let _ = run(&good[..len]);
    }
    let mut state: u64 = 0x5EED_1907;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap()
    };
    for _ in 0..3_000 {
        let mut b = good.clone();
        for _ in 0..1 + next() % 4 {
            let i = next() % b.len();
            b[i] = u8::try_from(next() % 256).unwrap();
        }
        if let Err(e) = run(&b) {
            // Kode stabil, tanpa isi.
            assert!(!e.code().is_empty());
        }
    }
}

/// Batas yang sama dengan backend (`import_domain::import_limits`), untuk regresi amplifikasi gaya.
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

fn styled(body: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">{body}</styleSheet>"#
    )
    .into_bytes()
}

fn with_styles(name: &str, styles: Vec<u8>) -> Vec<u8> {
    let mut book = good_book();
    book.styles = (name.into(), styles);
    book.bytes()
}

fn backend(bytes: &[u8]) -> Result<ParsedUpload, FileError> {
    parse(bytes, &backend_limits(), &rules())
}

fn xfs(n: usize, attrs: &str) -> String {
    format!("<cellXfs>{}</cellXfs>", format!("<xf {attrs}/>").repeat(n))
}

fn children(tag: &str) -> String {
    format!("<{tag} val=\"1\"/>").repeat(40_000)
}

// trace: US-1907 AC11; review keamanan (PoC c.xlsx: formatCode 256 KiB x 100.000 xf, berkas ±206 KB, proses abort)
#[test]
fn style_amplification_is_rejected_before_calamine_opens_the_workbook() {
    // Normal: gaya Excel biasa dan buku kerja HR lolos dengan batas backend.
    assert_eq!(backend(&good_book().bytes()).unwrap().counts.valid, 2);
    // Bentuk PoC c.xlsx: ditolak (ukuran styles.xml) tanpa calamine dipanggil.
    let poc = styled(&format!(
        r#"<numFmts count="1"><numFmt numFmtId="164" formatCode="{}"/></numFmts>{}"#,
        "Ab9".repeat(87_382),
        xfs(100_000, r#"numFmtId="164""#)
    ));
    let bytes = with_styles("xl/styles.xml", poc);
    assert!(bytes.len() < 400_000);
    assert_eq!(backend(&bytes).unwrap_err(), FileError::ArchiveLimit);
    // Varian kecil di bawah batas ukuran: nilai atribut terlalu panjang (formatCode, nama font, fill).
    for body in [
        format!(
            r#"<numFmts><numFmt numFmtId="164" formatCode="{}"/></numFmts>{}"#,
            "0".repeat(256),
            xfs(2, "")
        ),
        format!(
            r#"<fonts><font><name val="{}"/></font></fonts>{}"#,
            "F".repeat(256),
            xfs(2, r#"fontId="0""#)
        ),
        format!(
            r#"<fills><fill><patternFill patternType="{}"/></fill></fills>"#,
            "p".repeat(256)
        ),
    ] {
        let bytes = with_styles("xl/styles.xml", styled(&body));
        assert_eq!(backend(&bytes).unwrap_err(), FileError::ArchiveLimit);
    }
    // Atribut tepat 255 byte diterima.
    let edge = format!(
        r#"<numFmts><numFmt numFmtId="164" formatCode="{}"/></numFmts>{}"#,
        "0".repeat(255),
        xfs(2, "")
    );
    assert!(backend(&with_styles("xl/styles.xml", styled(&edge))).is_ok());
    // Jumlah rekaman: 4.097 xf kecil ditolak, 4.096 diterima.
    let many = with_styles("xl/styles.xml", styled(&xfs(4_097, "")));
    assert_eq!(backend(&many).unwrap_err(), FileError::ArchiveLimit);
    assert!(backend(&with_styles("xl/styles.xml", styled(&xfs(4_096, "")))).is_ok());
    // Salinan font/fill/border besar (atribut pendek, banyak anak) x banyak xf melebihi perkiraan 8 MiB.
    let stops = "<stop position=\"0\"><color rgb=\"FF000000\"/></stop>".repeat(8_000);
    for (wrap, item, inner, id) in [
        ("fonts", "font", children("sz"), "fontId"),
        (
            "fills",
            "fill",
            format!("<gradientFill>{stops}</gradientFill>"),
            "fillId",
        ),
        ("borders", "border", children("left"), "borderId"),
    ] {
        let body = format!(
            "<{wrap}><{item}>{inner}</{item}></{wrap}>{}",
            xfs(1_000, &format!(r#"{id}="0""#))
        );
        let bytes = with_styles("xl/styles.xml", styled(&body));
        assert_eq!(
            backend(&bytes).unwrap_err(),
            FileError::ArchiveLimit,
            "{item}"
        );
    }
    // Rekaman bersarang atau tidak ditutup tetap diukur dari awal terluar.
    let nested = format!(
        "<fonts><font><font></font>{}</font></fonts>{}",
        children("sz"),
        xfs(1_000, r#"fontId="0""#)
    );
    let bytes = with_styles("xl/styles.xml", styled(&nested));
    assert_eq!(backend(&bytes).unwrap_err(), FileError::ArchiveLimit);
    let unclosed = format!(
        "{}<fonts><font>{}",
        xfs(1_000, r#"fontId="0""#),
        children("sz")
    );
    let bytes = with_styles("xl/styles.xml", styled(&unclosed));
    assert_eq!(backend(&bytes).unwrap_err(), FileError::ArchiveLimit);
    // Awalan namespace dan nama entri berhuruf lain atau di folder lain tidak melewati pemeriksaan.
    let prefixed = format!(
        r#"<x:numFmts><x:numFmt numFmtId="164" formatCode="{}"/></x:numFmts>"#,
        "0".repeat(300)
    );
    let bytes = with_styles("xl/styles.xml", styled(&prefixed));
    assert_eq!(backend(&bytes).unwrap_err(), FileError::ArchiveLimit);
    let long = format!(
        r#"<numFmts><numFmt numFmtId="164" formatCode="{}"/></numFmts>"#,
        "0".repeat(300)
    );
    for name in ["XL/STYLES.XML", "lain/styles.xml", "xl\\styles.xml"] {
        let bytes = with_styles(name, styled(&long));
        assert_eq!(
            backend(&bytes).unwrap_err(),
            FileError::ArchiveLimit,
            "{name}"
        );
    }
    // UTF-16 membutakan pemindaian byte: ditolak.
    let utf16: Vec<u8> = String::from_utf8(styled(&xfs(2, "")))
        .unwrap()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let bytes = with_styles("xl/styles.xml", utf16);
    assert_eq!(backend(&bytes).unwrap_err(), FileError::XlsxMalformed);
}

#[test]
fn shared_strings_entries_and_cell_text_have_their_own_budgets() {
    // Teks bersama lebih dari batasnya (test: 200.000 byte) walau total arsip masih cukup.
    let big = "x".repeat(250_000);
    assert_eq!(
        fail(&Book::new(&[&big], vec![]).bytes()),
        FileError::ArchiveLimit
    );
    // Satu entri lain (lembar) lebih dari batas per entri (600.000 byte).
    let filler = r#"<row r="9"></row>"#.repeat(40_000);
    let sheet =
        sheet_xml(&[(1, header())]).replace("</sheetData>", &format!("{filler}</sheetData>"));
    assert_eq!(
        fail(&Book::raw(&[], sheet).bytes()),
        FileError::ArchiveLimit
    );
    // Teks bersama yang dirujuk banyak sel dihitung per sel.
    let tight = Limits {
        archive: ArchiveLimits {
            max_cell_text_bytes: n(150),
            ..limits().archive
        },
        ..limits()
    };
    let rows = (2..6)
        .map(|r| {
            (
                r,
                vec![
                    Some(V::S(0)),
                    Some(V::Inline("a@x.test")),
                    None,
                    Some(V::Iso("1990-01-01")),
                ],
            )
        })
        .collect();
    let bytes = Book::new(&["Nama Uji Panjang Sekali"], rows).bytes();
    assert_eq!(
        parse(&bytes, &tight, &rules()).unwrap_err(),
        FileError::ArchiveLimit
    );
}

#[test]
fn overstated_compressed_sizes_are_rejected() {
    let mut bytes = good_book().bytes();
    // Ukuran terkompresi di direktori pusat entri pertama dinaikkan: jumlahnya melebihi ukuran berkas.
    let at = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    bytes[at + 20..at + 24].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        fail(&bytes),
        FileError::ArchiveLimit | FileError::XlsxMalformed
    ));
}
