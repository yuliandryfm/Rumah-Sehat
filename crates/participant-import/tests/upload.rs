//! Perilaku unggahan peserta (US-1907), termasuk berkas berbahaya. Data sintetis saja (ADR-019).

#![allow(clippy::unwrap_used, clippy::panic)] // berkas test

use crypto::{NikBlindIndexKeyring, SecretBytes};
use participant_import::*;
use std::num::{NonZeroU16, NonZeroUsize};
use time::{Date, Month};

const NIK_A: &str = "3200000000000001";
const NIK_B: &str = "3200000000000002";
const HEADERS: HeaderNames<'static> = HeaderNames {
    name: &["nama"],
    email: &["email"],
    phone: &["nomor_hp"],
    birth_date: &["tanggal_lahir"],
    nik: &["nik"],
    employee_number: &["nomor_induk_karyawan"],
};
const HEAD: &str = "nama,email,nomor_hp,tanggal_lahir\r\n";

fn n(v: usize) -> NonZeroUsize {
    NonZeroUsize::new(v).unwrap()
}

fn limits() -> Limits {
    Limits {
        max_bytes: n(10_000),
        max_rows: n(5),
        max_columns: n(8),
        max_cell_bytes: n(100),
        archive: ArchiveLimits {
            max_entries: n(64),
            max_unpacked_bytes: n(1_000_000),
            max_ratio: n(100),
            max_entry_bytes: n(1_000_000),
            max_shared_strings_bytes: n(1_000_000),
            max_styles_bytes: n(100_000),
            max_style_attribute_bytes: n(255),
            max_style_records: n(1_000),
            max_style_copy_bytes: n(1_000_000),
            max_cell_text_bytes: n(1_000_000),
        },
    }
}

fn rules() -> Rules<'static> {
    Rules {
        headers: HEADERS,
        delimiters: &[Delimiter::Comma, Delimiter::Semicolon],
        date_format: DateFormat::YearMonthDay,
        today: Date::from_calendar_date(2026, Month::December, 1).unwrap(),
        max_age_years: NonZeroU16::new(120),
        min_age_years: None,
        nik: NikPolicy::Discard,
    }
}

fn keyring() -> NikBlindIndexKeyring {
    let key = |b: u8| SecretBytes::new(vec![b; 32].into());
    NikBlindIndexKeyring::new(vec![(1, key(7)), (2, key(9))]).unwrap()
}

fn run(bytes: impl AsRef<[u8]>) -> Result<ParsedUpload, FileError> {
    parse(bytes.as_ref(), &limits(), &rules())
}

fn fail(bytes: impl AsRef<[u8]>) -> FileError {
    run(bytes).unwrap_err()
}

fn rows(body: &str) -> ParsedUpload {
    run(format!("{HEAD}{body}")).unwrap()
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

fn counts(valid: usize, invalid: usize, duplicate: usize) -> Counts {
    Counts {
        valid,
        invalid,
        duplicate,
    }
}

// trace: US-1907 AC1, AC4
#[test]
fn valid_rows_are_normalized() {
    let out =
        rows("  Siti Uji ,Siti@Example.test,,1990-01-02\r\nBudi Uji,,0812-3456-789,1991-02-03");
    assert_eq!(out.counts, counts(2, 0, 0));
    let p = valid(&out.rows[0]);
    assert_eq!(p.name.expose(), "Siti Uji");
    assert_eq!(p.email.as_ref().unwrap().expose(), "siti@example.test");
    assert_eq!(
        *p.birth_date.expose(),
        Date::from_calendar_date(1990, Month::January, 2).unwrap()
    );
    assert!(p.phone.is_none() && p.nik.is_none());
    let p = valid(&out.rows[1]);
    assert_eq!(p.phone.as_ref().unwrap().expose(), "+628123456789");
    assert_eq!(out.rows[1].number, 3);
}

#[test]
fn bom_separator_header_case_and_mixed_line_ends_are_accepted() {
    let out = run(
        "\u{FEFF}NAMA; Email ;tanggal_lahir;lain\nA, B;a@x.test;1990-01-01;\"x;y\"\r\n\nC;c@x.test;1990-01-01;\n",
    )
    .unwrap();
    assert_eq!(valid(&out.rows[0]).name.expose(), "A, B");
    // Record kosong tetap dihitung di penomoran baris.
    assert_eq!(out.rows[1].number, 4);
    // Pemisah yang tidak diizinkan pemanggil tidak dicoba.
    let only = Rules {
        delimiters: &[Delimiter::Comma],
        ..rules()
    };
    let file = b"nama;email;tanggal_lahir\nA;a@x.test;1990-01-01";
    assert_eq!(
        parse(file, &limits(), &only).unwrap_err(),
        FileError::HeaderNotRecognized
    );
}

// trace: US-1907 AC4
#[test]
fn each_bad_field_is_reported_with_field_and_reason() {
    let out = rows(concat!(
        ",,,\r\n",
        " ,x,y,z\r\n",
        "A,,,2026-12-02\r\n",
        "A,a@x.test,,1906-11-30\r\n",
        "A,a2@x.test,,\r\n",
        "A,b@x.test\r\n",
    ));
    use {Field as F, Reason as R};
    let got: Vec<_> = out.rows.iter().map(issues).collect();
    assert_eq!(
        got[0],
        [
            (F::Name, R::Required),
            (F::Email, R::InvalidFormat),
            (F::Phone, R::InvalidFormat),
            (F::BirthDate, R::InvalidFormat)
        ]
    );
    assert_eq!(
        got[1],
        [(F::Contact, R::Required), (F::BirthDate, R::InFuture)]
    );
    assert_eq!(got[2], [(F::BirthDate, R::TooOld)]);
    assert_eq!(got[3], [(F::BirthDate, R::Required)]);
    assert_eq!(got[4], [(F::Row, R::ColumnCount)]);
    assert_eq!(out.rows[0].number, 3);
    assert_eq!(out.counts, counts(0, 5, 0));
}

#[test]
fn one_invalid_contact_is_an_error_even_if_the_other_is_valid() {
    let out = rows("A,a@x.test,812345678,1990-01-01");
    assert_eq!(
        issues(&out.rows[0]),
        [(Field::Phone, Reason::InvalidFormat)]
    );
}

#[test]
fn age_limit_is_only_applied_when_the_caller_gives_one() {
    let r = Rules {
        max_age_years: None,
        ..rules()
    };
    let file = format!("{HEAD}A,a@x.test,,1800-01-01");
    let out = parse(file.as_bytes(), &limits(), &r).unwrap();
    assert_eq!(out.counts.valid, 1);
}

// trace: US-1907 AC5
#[test]
fn second_row_with_the_same_email_or_phone_is_a_duplicate() {
    let out = rows(concat!(
        "A,a@x.test,081234567890,1990-01-01\n",
        "B,A@X.test,,1990-01-01\n",
        "C,,+62 812-3456-7890,1990-01-01\n",
        "D,a@x.test,,salah\n",
    ));
    let dup = Reason::Duplicate { first_row: 2 };
    assert_eq!(issues(&out.rows[1]), [(Field::Email, dup)]);
    assert!(matches!(out.rows[1].outcome, Outcome::Duplicate(_)));
    assert_eq!(issues(&out.rows[2]), [(Field::Phone, dup)]);
    // Galat field dan ganda: dihitung galat.
    assert!(matches!(out.rows[3].outcome, Outcome::Invalid(_)));
    assert!(issues(&out.rows[3]).contains(&(Field::Email, dup)));
    assert_eq!(out.counts, counts(1, 1, 2));
}

#[test]
fn a_row_with_another_error_still_claims_its_contact() {
    let out = rows("A,a@x.test,,salah\nB,a@x.test,,1990-01-01\n");
    assert_eq!(
        issues(&out.rows[1]),
        [(Field::Email, Reason::Duplicate { first_row: 2 })]
    );
}

#[test]
fn a_row_with_the_wrong_column_count_claims_nothing() {
    let out = rows("A,a@x.test,,1990-01-01,x\nB,a@x.test,,1990-01-01\n");
    assert_eq!(out.counts, counts(1, 1, 0));
}

// trace: US-1907 AC4, AC5 (NIK)
#[test]
fn nik_is_required_indexed_and_deduplicated_only_when_the_package_asks() {
    let k = keyring();
    let r = Rules {
        nik: NikPolicy::Required(&k),
        ..rules()
    };
    let head = "nama,email,tanggal_lahir,nik\n";
    let file = format!(
        "{head}A,a@x.test,1990-01-01,{NIK_A}\nB,b@x.test,1990-01-01,32 0000 0000 0000 01\n\
         C,c@x.test,1990-01-01,123\nD,d@x.test,1990-01-01,\nE,e@x.test,1990-01-01,={NIK_B}\n"
    );
    let out = parse(file.as_bytes(), &limits(), &r).unwrap();
    let nik = valid(&out.rows[0]).nik.as_ref().unwrap();
    assert_eq!(nik.nik.expose(), NIK_A);
    assert_eq!(nik.blind_index.key_version, 2);
    assert!(k.matches(&nik.nik, &nik.blind_index.value, 2));
    assert_eq!(
        issues(&out.rows[1]),
        [(Field::Nik, Reason::Duplicate { first_row: 2 })]
    );
    assert_eq!(issues(&out.rows[2]), [(Field::Nik, Reason::InvalidFormat)]);
    assert_eq!(issues(&out.rows[3]), [(Field::Nik, Reason::Required)]);
    assert_eq!(issues(&out.rows[4]), [(Field::Nik, Reason::InvalidFormat)]);
    // Header NIK tidak ada padahal wajib.
    let no_nik = format!("{HEAD}A,a@x.test,,1990-01-01");
    assert_eq!(
        parse(no_nik.as_bytes(), &limits(), &r).unwrap_err(),
        FileError::HeaderNotRecognized
    );
    // Tidak wajib: dibuang, walau isinya tidak sah.
    let out = run(format!(
        "{head}A,a@x.test,1990-01-01,{NIK_A}\nB,b@x.test,1990-01-01,x\n"
    ))
    .unwrap();
    assert!(out.nik_discarded);
    assert_eq!(out.discarded_columns, [4]);
    assert_eq!(out.counts.valid, 2);
    assert!(valid(&out.rows[0]).nik.is_none());
}

// trace: US-1907 AC6
#[test]
fn only_a_leading_hyphen_survives_in_names_and_it_is_neutralized_on_export() {
    // Pemangkasan lebih dulu (KEPUTUSAN-774), lalu aturan nama US-105 (KEPUTUSAN-775).
    for before in ["", " ", "\t", "\r", "\n", "\r\n", "\u{00A0}", " \t\r\n "] {
        let body = |raw: &str| rows(&format!("\"{before}{raw}\",a@x.test,,1990-01-01"));
        let out = body("-Siti");
        let p = valid(&out.rows[0]);
        assert_eq!(p.name.expose(), "-Siti", "{before:?}");
        assert_eq!(csv_safe::cell(p.name.expose()), "\"'-Siti\"");
        for lead in [
            "=", "+", "@", "\u{FF1D}", "\u{FF0B}", "\u{FF0D}", "\u{FF20}",
        ] {
            assert_eq!(
                issues(&body(&format!("{lead}Siti")).rows[0]),
                [(Field::Name, Reason::InvalidFormat)],
                "{before:?}{lead:?}"
            );
        }
    }
    // Baris lain tetap diproses.
    let out = rows("=A,a@x.test,,1990-01-01\nB,b@x.test,,1990-01-01");
    assert_eq!(out.counts, counts(1, 1, 0));
    let out = rows("A,,+628123456789,1990-01-01");
    let phone = valid(&out.rows[0]).phone.as_ref().unwrap();
    assert_eq!(csv_safe::cell(phone.expose()), "\"'+628123456789\"");
}

#[test]
fn names_with_hidden_content_or_control_characters_are_rejected() {
    let hidden = [
        '\t',
        '\r',
        '\n',
        '\u{1B}',
        '\u{7F}',
        '\u{85}',
        '\u{2028}',
        '\u{2029}',
        '\u{00AD}',
        '\u{034F}',
        '\u{0600}',
        '\u{061C}',
        '\u{17B4}',
        '\u{180B}',
        '\u{180E}',
        '\u{200B}',
        '\u{200D}',
        '\u{200F}',
        '\u{202E}',
        '\u{2060}',
        '\u{2066}',
        '\u{2800}',
        '\u{FE0F}',
        '\u{FEFF}',
        '\u{FFF9}',
        '\u{E0001}',
        '\u{E0041}',
        '\u{E007F}',
        '\u{E0100}',
    ];
    let reason = |raw: &str| issues(&rows(&format!("\"{raw}\",a@x.test,,1990-01-01")).rows[0]);
    for c in hidden {
        let inside = match c {
            '\t' | '\r' | '\n' | '\u{1B}' | '\u{7F}' | '\u{85}' => Reason::ControlCharacter,
            _ => Reason::InvalidFormat,
        };
        assert_eq!(
            reason(&format!("A{c}B")),
            [(Field::Name, inside)],
            "{c:?} di tengah"
        );
        // Di tepi: spasi putih dipangkas (test tersendiri), sisanya ditolak, juga di balik spasi putih.
        let trimmed = ['\t', '\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'].contains(&c);
        for raw in [format!("{c}AB"), format!("\t{c}AB"), format!("AB{c}\n")] {
            let expected = if trimmed {
                vec![]
            } else {
                vec![(Field::Name, inside)]
            };
            assert_eq!(reason(&raw), expected, "{raw:?}");
        }
        let alone = if trimmed { Reason::Required } else { inside };
        assert_eq!(reason(&c.to_string()), [(Field::Name, alone)], "{c:?}");
    }
    // Batas 100 karakter (KEPUTUSAN-775).
    assert!(reason(&"a".repeat(100)).is_empty());
    let wide = Limits {
        max_cell_bytes: n(1_000),
        ..limits()
    };
    let file = format!("{HEAD}{},a@x.test,,1990-01-01", "a".repeat(101));
    let out = parse(file.as_bytes(), &wide, &rules()).unwrap();
    assert_eq!(issues(&out.rows[0]), [(Field::Name, Reason::TooLong)]);
    // Nama biasa beraksara lain tetap diterima.
    for ok in ["Nur 'Aini-Uji, S.T.", "José", "王小明", "محمد"] {
        assert!(reason(ok).is_empty(), "{ok}");
    }
}

// trace: US-1907 AC6 (KEPUTUSAN-774)
#[test]
fn whitespace_is_trimmed_at_the_edges_of_a_name_and_controls_inside_reject_the_row() {
    let row = |raw: &str| rows(&format!("\"{raw}\",a@x.test,,1990-01-01"));
    for ws in [
        " ", "\t", "\r", "\n", "\r\n", "\t\t", " \t\r\n ", "\u{0B}", "\u{0C}", "\u{00A0}",
        "\u{2028}", "\u{3000}",
    ] {
        for raw in [
            format!("{ws}Siti Uji"),
            format!("Siti Uji{ws}"),
            format!("{ws}Siti Uji{ws}"),
        ] {
            let out = row(&raw);
            assert_eq!(valid(&out.rows[0]).name.expose(), "Siti Uji", "{raw:?}");
        }
        assert_eq!(
            issues(&row(ws).rows[0]),
            [(Field::Name, Reason::Required)],
            "{ws:?} saja"
        );
    }
    let control = [(Field::Name, Reason::ControlCharacter)];
    for c in ["\t", "\r", "\n", "\r\n"] {
        for raw in [
            format!("Siti{c}Uji"),
            format!("S{c}iti Uji"),
            format!("Siti Uj{c}i"),
            format!("={c}1"),
            format!("\tSiti{c}Uji\n"),
        ] {
            assert_eq!(issues(&row(&raw).rows[0]), control, "{raw:?}");
        }
    }
    assert_eq!(Reason::ControlCharacter.code(), "control_character");
    // Spasi biasa di dalam nama bukan karakter kontrol dan tidak diubah.
    let out = row("Siti  Uji");
    assert_eq!(valid(&out.rows[0]).name.expose(), "Siti  Uji");
}

// trace: US-1907 AC5 (KEPUTUSAN-722 b): baris ganda juga memegang kunci barunya sendiri (duplikat berantai).
#[test]
fn a_duplicate_row_claims_its_own_new_keys() {
    let out = rows(concat!(
        "A,a@x.test,,1990-01-01\n",
        "B,a@x.test,081234567890,1990-01-01\n",
        "C,c@x.test,081234567890,1990-01-01\n",
    ));
    assert_eq!(
        issues(&out.rows[1]),
        [(Field::Email, Reason::Duplicate { first_row: 2 })]
    );
    assert_eq!(
        issues(&out.rows[2]),
        [(Field::Phone, Reason::Duplicate { first_row: 3 })]
    );
    assert_eq!(out.counts, counts(1, 0, 2));
}

// trace: US-1907 AC10
#[test]
fn unknown_columns_are_dropped_and_reported_by_position() {
    let out =
        run("gaji,nama,email,tanggal_lahir,gaji\nRAHASIA,A,a@x.test,1990-01-01,RAHASIA\n").unwrap();
    assert_eq!(out.discarded_columns, [1, 5]);
    assert!(!out.nik_discarded);
    let shown = format!("{out:?}");
    assert!(!shown.contains("gaji") && !shown.contains("RAHASIA"));
}

// trace: US-1907 AC3
#[test]
fn binary_containers_are_rejected_by_content() {
    // ZIP dikenali dari isi lalu diperiksa sebagai XLSX: potongan tanda tangan saja = rusak.
    for zip in [&b"PK\x03\x04xx"[..], b"PK\x05\x06", b"PK\x07\x08"] {
        assert_eq!(fail(zip), FileError::XlsxMalformed);
    }
    assert_eq!(
        fail(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest"),
        FileError::OleContainer
    );
    assert_eq!(fail(b"%PDF-1.7\n"), FileError::HeaderNotRecognized);
    assert_eq!(
        fail("<html><script>x</script></html>"),
        FileError::HeaderNotRecognized
    );
}

#[test]
fn bad_encodings_and_nul_are_rejected() {
    assert_eq!(fail(b"\xFF\xFEn\0a\0"), FileError::InvalidEncoding);
    let with = |tail: &[u8]| [HEAD.as_bytes(), tail].concat();
    for bad in [
        &b"\xE9"[..],
        b"\xC0\xAF",
        b"\xED\xA0\x80",
        b"\xF4\x90\x80\x80",
        b"\xE2\x82",
    ] {
        assert_eq!(fail(with(bad)), FileError::InvalidEncoding);
    }
    assert_eq!(fail(with(b"A\0,a@x.test,,1990-01-01")), FileError::NulByte);
    assert_eq!(fail(with(b"\"\0\"")), FileError::NulByte);
    // BOM ganda menjadi bagian header.
    assert_eq!(
        fail(format!("\u{FEFF}\u{FEFF}{HEAD}")),
        FileError::HeaderNotRecognized
    );
}

#[test]
fn empty_files_and_zero_rows_are_rejected() {
    assert_eq!(fail(""), FileError::Empty);
    assert_eq!(fail("\u{FEFF}"), FileError::Empty);
    assert_eq!(fail("\r\n\r\n"), FileError::HeaderNotRecognized);
    assert_eq!(fail(HEAD.trim_end()), FileError::NoRows);
    assert_eq!(fail(format!("{HEAD}\r\n,,,\r\n  \n")), FileError::NoRows);
    // Baris kosong memakai aturan kosong yang sama dengan field: semua spasi putih.
    assert_eq!(
        fail(format!("{HEAD}\t,\u{A0},\"\r\n\",\u{3000}\n\t\n")),
        FileError::NoRows
    );
}

#[test]
fn headers_must_be_complete_and_unique() {
    for bad in [
        "email,tanggal_lahir\nx",
        "nama,tanggal_lahir\nx",
        "nama,email\nx",
        "nama lengkap,email,tanggal_lahir\nx",
        "A,a@x.test,,1990-01-01\n",
        "sep=;\nnama;email;tanggal_lahir\n",
    ] {
        assert_eq!(fail(bad), FileError::HeaderNotRecognized, "{bad}");
    }
    assert_eq!(
        fail("nama,email,tanggal_lahir, EMAIL\nx"),
        FileError::DuplicateHeader(Field::Email)
    );
    assert_eq!(
        fail("nama;nama;email;tanggal_lahir\nx"),
        FileError::DuplicateHeader(Field::Name)
    );
}

#[test]
fn malformed_quoting_and_line_ends_reject_the_whole_file() {
    for body in [
        "\"A,a@x.test,,1990-01-01\r\n",
        "\"A\"x,a@x.test,,1990-01-01",
        "A\"B,a@x.test,,1990-01-01",
        "\"A\" ,a@x.test,,1990-01-01",
        "A,a@x.test,,1990-01-01\rB",
        "A,a@x.test,,1990-01-01\r\r\n",
        "\"A\"\r,a@x.test,,1990-01-01",
        "A,a@x.test,,1990-01-01\r",
    ] {
        assert_eq!(
            fail(format!("{HEAD}{body}")),
            FileError::Malformed { row: 2 },
            "{body:?}"
        );
    }
    // Baris sah sebelum baris rusak tidak lolos.
    assert_eq!(
        fail(format!("{HEAD}A,a@x.test,,1990-01-01\nB\"")),
        FileError::Malformed { row: 3 }
    );
}

#[test]
fn quotes_are_unescaped_and_deep_quoting_terminates() {
    // Isi yang dilepas kutipnya diperiksa di test unit `scan.rs`; nama berkutip ganda ditolak US-105 AC1a.
    let out = rows("\"A \"\"B\"\" C\",a@x.test,,1990-01-01\n\"A, B\",b@x.test,,1990-01-01");
    assert_eq!(issues(&out.rows[0]), [(Field::Name, Reason::InvalidFormat)]);
    assert_eq!(valid(&out.rows[1]).name.expose(), "A, B");
    // Tanda kutip sebanyak plafon sel (TD-143): genap = sel sah, ganjil = kutip tidak ditutup.
    let big = Limits {
        max_bytes: n(ceiling::MAX_BYTES),
        max_cell_bytes: n(ceiling::MAX_CELL_BYTES),
        ..limits()
    };
    for (count, expect) in [
        (4_000, None),
        (4_001, Some(FileError::Malformed { row: 2 })),
    ] {
        let f = format!("{HEAD}{},a@x.test,,1990-01-01", "\"".repeat(count));
        assert_eq!(parse(f.as_bytes(), &big, &rules()).err(), expect);
    }
}

#[test]
fn every_limit_is_enforced_at_its_exact_boundary() {
    let row = |i: usize| format!("A,a{i}@x.test,,1990-01-01\n");
    let body = |k: usize| format!("{HEAD}{}", (0..k).map(row).collect::<String>());
    assert_eq!(run(body(5)).unwrap().rows.len(), 5);
    assert_eq!(fail(body(6)), FileError::TooManyRows);

    let file = body(1);
    let sized = |max| Limits {
        max_bytes: n(max),
        ..limits()
    };
    assert!(parse(file.as_bytes(), &sized(file.len()), &rules()).is_ok());
    let r = parse(file.as_bytes(), &sized(file.len() - 1), &rules());
    assert_eq!(r.unwrap_err(), FileError::TooLarge);
    // Ukuran diperiksa sebelum isi apa pun.
    let r = parse(&[0xFF; 10], &sized(9), &rules());
    assert_eq!(r.unwrap_err(), FileError::TooLarge);

    for q in ["", "\""] {
        let cell = |k: usize| format!("{HEAD}{q}{}{q},a@x.test,,1990-01-01", "A".repeat(k));
        assert_eq!(run(cell(100)).unwrap().counts.valid, 1);
        assert_eq!(fail(cell(101)), FileError::CellTooLong { row: 2 });
    }
    let wide = |k: usize| format!("{}{}\nx", HEAD.trim_end(), ",k".repeat(k));
    assert!(run(wide(4)).is_ok());
    assert_eq!(fail(wide(5)), FileError::TooManyColumns { row: 1 });
    assert_eq!(
        fail(format!("{HEAD}{}", ",".repeat(8))),
        FileError::TooManyColumns { row: 2 }
    );
}

#[test]
fn an_unclosed_quote_stops_at_the_cell_limit() {
    let f = format!("{HEAD}\"{}", "A\n".repeat(3000));
    assert_eq!(fail(f), FileError::CellTooLong { row: 2 });
}

// trace: TD-143 (plafon keras untuk batas dan umur dari pemanggil; ditolak sebelum berkas dibaca)
#[test]
fn limits_and_ages_above_the_hard_ceilings_are_refused() {
    let file = format!("{HEAD}A,a@x.test,,1990-01-01");
    let refused = |l: Limits, r: Rules<'_>| parse(file.as_bytes(), &l, &r).unwrap_err();
    let at_ceiling = Limits {
        max_bytes: n(ceiling::MAX_BYTES),
        max_rows: n(ceiling::MAX_ROWS),
        max_columns: n(ceiling::MAX_COLUMNS),
        max_cell_bytes: n(ceiling::MAX_CELL_BYTES),
        archive: ArchiveLimits {
            max_entries: n(ceiling::MAX_ENTRIES),
            max_unpacked_bytes: n(ceiling::MAX_UNPACKED_BYTES),
            max_ratio: n(ceiling::MAX_RATIO),
            max_entry_bytes: n(ceiling::MAX_UNPACKED_BYTES),
            max_shared_strings_bytes: n(ceiling::MAX_UNPACKED_BYTES),
            max_styles_bytes: n(ceiling::MAX_UNPACKED_BYTES),
            max_style_attribute_bytes: n(ceiling::MAX_STYLE_ATTRIBUTE_BYTES),
            max_style_records: n(ceiling::MAX_STYLE_RECORDS),
            max_style_copy_bytes: n(ceiling::MAX_UNPACKED_BYTES),
            max_cell_text_bytes: n(ceiling::MAX_UNPACKED_BYTES),
        },
    };
    assert!(parse(file.as_bytes(), &at_ceiling, &rules()).is_ok());
    let a = at_ceiling.archive;
    let arc = |archive: ArchiveLimits| Limits {
        archive,
        ..at_ceiling
    };
    let bytes = n(ceiling::MAX_UNPACKED_BYTES + 1);
    let over: Vec<Limits> = vec![
        Limits {
            max_bytes: n(ceiling::MAX_BYTES + 1),
            ..at_ceiling
        },
        Limits {
            max_rows: n(ceiling::MAX_ROWS + 1),
            ..at_ceiling
        },
        Limits {
            max_columns: n(ceiling::MAX_COLUMNS + 1),
            ..at_ceiling
        },
        Limits {
            max_cell_bytes: n(ceiling::MAX_CELL_BYTES + 1),
            ..at_ceiling
        },
        arc(ArchiveLimits {
            max_entries: n(ceiling::MAX_ENTRIES + 1),
            ..a
        }),
        arc(ArchiveLimits {
            max_ratio: n(ceiling::MAX_RATIO + 1),
            ..a
        }),
        arc(ArchiveLimits {
            max_style_attribute_bytes: n(ceiling::MAX_STYLE_ATTRIBUTE_BYTES + 1),
            ..a
        }),
        arc(ArchiveLimits {
            max_style_records: n(ceiling::MAX_STYLE_RECORDS + 1),
            ..a
        }),
        arc(ArchiveLimits {
            max_unpacked_bytes: bytes,
            ..a
        }),
        arc(ArchiveLimits {
            max_entry_bytes: bytes,
            ..a
        }),
        arc(ArchiveLimits {
            max_shared_strings_bytes: bytes,
            ..a
        }),
        arc(ArchiveLimits {
            max_styles_bytes: bytes,
            ..a
        }),
        arc(ArchiveLimits {
            max_style_copy_bytes: bytes,
            ..a
        }),
        arc(ArchiveLimits {
            max_cell_text_bytes: bytes,
            ..a
        }),
    ];
    for l in over {
        assert_eq!(refused(l, rules()), FileError::InvalidRules, "{l:?}");
    }
    let age = |max: Option<u16>, min: Option<u16>| Rules {
        max_age_years: max.and_then(NonZeroU16::new),
        min_age_years: min.and_then(NonZeroU16::new),
        ..rules()
    };
    let ok = |r: Rules<'_>| parse(file.as_bytes(), &limits(), &r).is_ok();
    assert!(ok(age(Some(ceiling::MAX_AGE_YEARS), Some(18))));
    assert!(ok(age(None, Some(ceiling::MAX_AGE_YEARS))));
    for (max, min) in [
        (Some(ceiling::MAX_AGE_YEARS + 1), None),
        (None, Some(ceiling::MAX_AGE_YEARS + 1)),
        (Some(18), Some(18)),
        (Some(17), Some(18)),
    ] {
        assert_eq!(
            refused(limits(), age(max, min)),
            FileError::InvalidRules,
            "{max:?} {min:?}"
        );
    }
}

// trace: US-1907 AC13 (batas usia anak dari pemanggil; usulan tolak di bawah 18 tahun menunggu owner, PT-77)
#[test]
fn rows_below_the_minimum_age_are_rejected_per_field() {
    // Hari ini 2026-12-01: lahir 2008-12-01 tepat 18 tahun.
    let r = Rules {
        min_age_years: NonZeroU16::new(18),
        ..rules()
    };
    let file = format!(
        "{HEAD}Dewasa,a@x.test,,2008-12-01\nAnak,b@x.test,,2008-12-02\nBayi,c@x.test,,2026-12-01\nLama,d@x.test,,1800-01-01\n"
    );
    let out = parse(file.as_bytes(), &limits(), &r).unwrap();
    assert!(matches!(out.rows[0].outcome, Outcome::Valid(_)));
    assert_eq!(issues(&out.rows[1]), [(Field::BirthDate, Reason::Underage)]);
    assert_eq!(issues(&out.rows[2]), [(Field::BirthDate, Reason::Underage)]);
    assert_eq!(issues(&out.rows[3]), [(Field::BirthDate, Reason::TooOld)]);
    assert_eq!(Reason::Underage.code(), "underage");
    // Baris anak tetap memegang emailnya (AC5, KEPUTUSAN-722 b): baris berikut dengan email sama ganda.
    let file = format!("{HEAD}Anak,b@x.test,,2010-01-01\nAnak Dua,b@x.test,,1990-01-01\n");
    let out = parse(file.as_bytes(), &limits(), &r).unwrap();
    assert_eq!(
        issues(&out.rows[1]),
        [(Field::Email, Reason::Duplicate { first_row: 2 })]
    );
    // Tanpa batas dari pemanggil, umur minimum tidak diperiksa.
    assert_eq!(rows("Anak,b@x.test,,2026-11-30").counts.valid, 1);
}

// trace: TD-589 (alias header: huruf besar, spasi putih tepi, spasi atau garis bawah di dalam nama kolom)
#[test]
fn header_spacing_case_and_aliases_are_recognized() {
    let r = Rules {
        headers: HeaderNames {
            name: &["nama", "nama_lengkap"],
            ..HEADERS
        },
        ..rules()
    };
    for head in [
        "Nama,Email,Nomor HP,Tanggal Lahir,Nomor Induk Karyawan",
        " NAMA LENGKAP ,\u{a0}email\t,nomor   hp,tanggal__lahir,nomor_induk karyawan",
        "\"Nama Lengkap\",EMAIL,Nomor_HP,TANGGAL LAHIR,nomor induk karyawan",
    ] {
        let file = format!("{head}\nSiti Uji,s@x.test,081234567890,1990-01-01,KRY-1\n");
        let out = parse(file.as_bytes(), &limits(), &r).unwrap_or_else(|e| panic!("{head}: {e}"));
        let p = valid(&out.rows[0]);
        assert_eq!(p.phone.as_ref().unwrap().expose(), "+6281234567890");
        assert_eq!(p.employee_number.as_ref().unwrap().expose(), "KRY-1");
        assert!(out.discarded_columns.is_empty(), "{head}");
    }
    // Ejaan lain tidak ditebak; "nama" dan "nama lengkap" sekaligus = kolom ganda.
    for (head, err) in [
        (
            "namalengkap,email,tanggal_lahir",
            FileError::HeaderNotRecognized,
        ),
        ("nama,e-mail,tanggal_lahir", FileError::HeaderNotRecognized),
        ("nama,email,tgl_lahir", FileError::HeaderNotRecognized),
        (
            "nama,Nama Lengkap,email,tanggal_lahir",
            FileError::DuplicateHeader(Field::Name),
        ),
        (
            "nama,nomor hp,Nomor_HP,tanggal_lahir",
            FileError::DuplicateHeader(Field::Phone),
        ),
    ] {
        let file = format!("{head}\nA,a@x.test,1990-01-01,x\n");
        assert_eq!(
            parse(file.as_bytes(), &limits(), &r).unwrap_err(),
            err,
            "{head}"
        );
    }
    // Nama dari pemanggil yang menjadi sama setelah dinormalkan ditolak.
    let clash = Rules {
        headers: HeaderNames {
            name: &["nama lengkap", "Nama_Lengkap"],
            ..HEADERS
        },
        ..rules()
    };
    assert_eq!(
        parse(HEAD.as_bytes(), &limits(), &clash).unwrap_err(),
        FileError::InvalidRules
    );
}

#[test]
fn invalid_rules_are_refused_instead_of_guessed() {
    for name in [&[][..], &[" "], &["EMAIL"]] {
        let r = Rules {
            headers: HeaderNames { name, ..HEADERS },
            ..rules()
        };
        assert_eq!(
            parse(HEAD.as_bytes(), &limits(), &r).unwrap_err(),
            FileError::InvalidRules
        );
    }
    let r = Rules {
        delimiters: &[],
        ..rules()
    };
    assert_eq!(
        parse(HEAD.as_bytes(), &limits(), &r).unwrap_err(),
        FileError::InvalidRules
    );
}

// trace: US-1907 AC7, AC12
#[test]
fn debug_and_errors_never_contain_cell_content() {
    let k = keyring();
    let r = Rules {
        nik: NikPolicy::Required(&k),
        ..rules()
    };
    let head = "nama,email,nomor_hp,tanggal_lahir,nik,kolomrahasia\n";
    let body = format!(
        "Zulaikha,zul@x.test,08177766655,1987-06-05,{NIK_A},isirahasia\n\
         Zulaikha,zul@x.test,08177766655,1987-06-05,{NIK_A},isirahasia\n\
         Zulaikha,zul@@x.test,817776665,05-06-1987,999888,isirahasia\n"
    );
    let file = format!("{head}{body}");
    let out = parse(file.as_bytes(), &limits(), &r).unwrap();
    assert_eq!(out.counts, counts(1, 1, 1));
    let mut shown = format!("{out:?} {out:#?}");
    for row in &out.rows {
        for (_, reason) in issues(row) {
            shown.push_str(reason.code());
        }
    }
    let broken = parse(format!("{file}Zulaikha\"").as_bytes(), &limits(), &r).unwrap_err();
    shown.push_str(&format!("{broken:?} {broken}"));
    for secret in [
        "Zulaikha",
        "zul@",
        "817776665",
        "1987",
        NIK_A,
        "0001",
        "999888",
        "rahasia",
    ] {
        assert!(!shown.contains(secret), "{secret}");
    }
}

// Semua potongan berkas sah (termasuk di tengah karakter dan kutip) selesai tanpa panic.
#[test]
fn every_truncation_and_single_byte_change_returns_without_panic() {
    let file =
        format!("\u{FEFF}{HEAD}\"Ä \"\"B\"\"\",a@x.test,,1990-01-01\r\nC,c@x.test,,1990-01-01");
    let bytes = file.as_bytes();
    for end in 0..bytes.len() {
        let _ = run(&bytes[..end]);
    }
    for i in 0..bytes.len() {
        for b in [0, b'"', b',', b'\r', b'\n', b'=', 0x80, 0xFF] {
            let mut m = bytes.to_vec();
            m[i] = b;
            let _ = run(m);
        }
    }
}

// trace: CR-051 US-1907 AC15, KEPUTUSAN-1429/1454 (kolom nomor induk karyawan opsional; ganda tanpa beda huruf)
#[test]
fn employee_number_column_is_optional_validated_and_deduplicated() {
    let head = "nama,email,tanggal_lahir,nomor_induk_karyawan\r\n";
    let p = run(format!(
        "{head}Ani,ani@contoh.co.id,1990-01-01, KRY-1 \r\n\
         Budi,budi@contoh.co.id,1990-01-01,\r\n\
         Citra,citra@contoh.co.id,1990-01-01,kry-1\r\n\
         Dodi,dodi@contoh.co.id,1990-01-01,KRY 2\r\n"
    ))
    .unwrap();
    assert_eq!(
        valid(&p.rows[0])
            .employee_number
            .as_ref()
            .map(|e| e.expose().as_str()),
        Some("KRY-1")
    );
    assert!(valid(&p.rows[1]).employee_number.is_none());
    assert_eq!(
        issues(&p.rows[2]),
        vec![(Field::EmployeeNumber, Reason::Duplicate { first_row: 2 })]
    );
    assert!(matches!(p.rows[2].outcome, Outcome::Duplicate(_)));
    assert_eq!(
        issues(&p.rows[3]),
        vec![(Field::EmployeeNumber, Reason::InvalidFormat)]
    );
    assert_eq!(p.counts, counts(2, 1, 1));
    // Tanpa kolom: header tetap dikenali, nilainya kosong.
    assert!(
        valid(&rows("Ani,ani@contoh.co.id,,1990-01-01\r\n").rows[0])
            .employee_number
            .is_none()
    );
}
