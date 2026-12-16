//! Pemeriksaan berkas, pengenalan header, validasi baris, dan duplikat dalam berkas.

use crate::scan::Scanner;
use crate::xlsx::{self, CellKind};
use crate::{
    Counts, Field, FileError, Issue, Limits, NikPolicy, Outcome, ParsedUpload, Participant,
    ParticipantNik, Reason, Row, Rules, ceiling, fields,
};
use crypto::BLIND_INDEX_LEN;
use foundation::Sensitive;
use std::borrow::Cow;
use std::collections::HashMap;

/// Indeks kolom per field yang dikenali.
#[derive(Default)]
struct Columns {
    name: Option<usize>,
    email: Option<usize>,
    phone: Option<usize>,
    birth_date: Option<usize>,
    nik: Option<usize>,
    employee_number: Option<usize>,
    discarded: Vec<usize>,
    nik_discarded: bool,
    count: usize,
}

/// Kunci yang sudah terlihat di berkas ini dan nomor baris pertamanya.
#[derive(Default)]
struct Seen {
    email: HashMap<String, usize>,
    phone: HashMap<String, usize>,
    nik: HashMap<[u8; BLIND_INDEX_LEN], usize>,
    /// Huruf kecil (keunikan tanpa beda huruf, KEPUTUSAN-1420).
    employee_number: HashMap<String, usize>,
}

/// Mengurai dan memvalidasi satu berkas CSV atau XLSX (US-1907 AC3, AC4, AC5 dalam berkas, AC6, AC10, AC11, AC12).
pub fn parse(bytes: &[u8], limits: &Limits, rules: &Rules<'_>) -> Result<ParsedUpload, FileError> {
    if !rules_ok(rules) || !limits_ok(limits) {
        return Err(FileError::InvalidRules);
    }
    if bytes.len() > limits.max_bytes.get() {
        return Err(FileError::TooLarge);
    }
    if xlsx::is_zip(bytes) {
        let sheet = xlsx::read(bytes, limits, rules.date_format)?;
        let columns = recognize(&sheet.header, rules)?;
        let mut rows = sheet.rows.into_iter();
        return collect(columns, limits, rules, |cells, kinds| {
            Ok(rows.next().map(|row| {
                *cells = row.cells;
                *kinds = row.kinds;
                row.number
            }))
        });
    }
    let text = checked_text(bytes)?;
    let (mut scanner, columns) = open(text, limits, rules)?;
    collect(columns, limits, rules, |cells, _| {
        Ok(scanner.read(cells)?.then_some(scanner.row))
    })
}

/// Semua batas dari pemanggil di bawah plafon keras (TD-143).
fn limits_ok(l: &Limits) -> bool {
    let a = &l.archive;
    let bytes = ceiling::MAX_UNPACKED_BYTES;
    l.max_bytes.get() <= ceiling::MAX_BYTES
        && l.max_rows.get() <= ceiling::MAX_ROWS
        && l.max_columns.get() <= ceiling::MAX_COLUMNS
        && l.max_cell_bytes.get() <= ceiling::MAX_CELL_BYTES
        && a.max_entries.get() <= ceiling::MAX_ENTRIES
        && a.max_ratio.get() <= ceiling::MAX_RATIO
        && a.max_style_attribute_bytes.get() <= ceiling::MAX_STYLE_ATTRIBUTE_BYTES
        && a.max_style_records.get() <= ceiling::MAX_STYLE_RECORDS
        && [
            a.max_unpacked_bytes,
            a.max_entry_bytes,
            a.max_shared_strings_bytes,
            a.max_styles_bytes,
            a.max_style_copy_bytes,
            a.max_cell_text_bytes,
        ]
        .iter()
        .all(|v| v.get() <= bytes)
}

/// Memvalidasi setiap baris data dari `next` (mengisi sel dan asal sel, mengembalikan nomor baris; `None` = habis).
/// CSV tidak mengisi asal sel: semua dianggap teks.
fn collect<'a>(
    columns: Columns,
    limits: &Limits,
    rules: &Rules<'_>,
    mut next: impl FnMut(&mut Vec<Cow<'a, str>>, &mut Vec<CellKind>) -> Result<Option<usize>, FileError>,
) -> Result<ParsedUpload, FileError> {
    let mut seen = Seen::default();
    let mut cells = Vec::new();
    let mut kinds = Vec::new();
    let mut rows = Vec::new();
    let mut counts = Counts::default();
    while let Some(number) = next(&mut cells, &mut kinds)? {
        if cells.iter().all(|c| fields::blank(c)) {
            continue;
        }
        if rows.len() >= limits.max_rows.get() {
            return Err(FileError::TooManyRows);
        }
        let outcome = validate(&cells, &kinds, &columns, rules, &mut seen, number)?;
        match outcome {
            Outcome::Valid(_) => counts.valid += 1,
            Outcome::Invalid(_) => counts.invalid += 1,
            Outcome::Duplicate(_) => counts.duplicate += 1,
        }
        rows.push(Row { number, outcome });
    }
    if rows.is_empty() {
        return Err(FileError::NoRows);
    }
    Ok(ParsedUpload {
        rows,
        counts,
        discarded_columns: columns.discarded,
        nik_discarded: columns.nik_discarded,
    })
}

/// Kunci header: spasi putih tepi dibuang, huruf ASCII dikecilkan, dan setiap deret spasi putih atau garis bawah di
/// dalamnya menjadi satu garis bawah (`" Nomor  HP "` = `nomor_hp`; TD-589 alias header).
fn header_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.chars() {
        if c.is_whitespace() || c == '_' {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push('_');
        }
        gap = false;
        out.push(c.to_ascii_lowercase());
    }
    out
}

fn header_table<'a>(rules: &Rules<'a>) -> [(Field, &'a [&'a str]); 6] {
    let h = rules.headers;
    [
        (Field::Name, h.name),
        (Field::Email, h.email),
        (Field::Phone, h.phone),
        (Field::BirthDate, h.birth_date),
        (Field::Nik, h.nik),
        (Field::EmployeeNumber, h.employee_number),
    ]
}

/// Setiap field punya minimal satu nama, tidak ada nama kosong atau dipakai dua kali, dan ada pemisah.
fn rules_ok(rules: &Rules<'_>) -> bool {
    let mut all = Vec::new();
    for (_, names) in header_table(rules) {
        if names.is_empty() {
            return false;
        }
        all.extend(names.iter().map(|n| header_key(n)));
    }
    let total = all.len();
    let has_empty = all.iter().any(String::is_empty);
    all.sort_unstable();
    all.dedup();
    let age_ok =
        |a: Option<std::num::NonZeroU16>| a.is_none_or(|y| y.get() <= ceiling::MAX_AGE_YEARS);
    let ages_ordered = match (rules.min_age_years, rules.max_age_years) {
        (Some(min), Some(max)) => min < max,
        _ => true,
    };
    all.len() == total
        && !has_empty
        && !rules.delimiters.is_empty()
        && age_ok(rules.max_age_years)
        && age_ok(rules.min_age_years)
        && ages_ordered
}

/// Teks CSV. Ukuran sudah diperiksa dan ZIP sudah dipisahkan; jenis ditentukan dari isi, bukan ekstensi (ADR-028
/// butir 6).
fn checked_text(bytes: &[u8]) -> Result<&str, FileError> {
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Err(FileError::OleContainer);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| FileError::InvalidEncoding)?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if text.contains('\0') {
        return Err(FileError::NulByte);
    }
    if text.is_empty() {
        return Err(FileError::Empty);
    }
    Ok(text)
}

/// Pemisah pertama yang membuat header dikenali. Bila tidak ada, galat pertama selain
/// [`FileError::HeaderNotRecognized`] yang dilaporkan.
fn open<'a>(
    text: &'a str,
    limits: &Limits,
    rules: &Rules<'_>,
) -> Result<(Scanner<'a>, Columns), FileError> {
    let mut error = FileError::HeaderNotRecognized;
    for d in rules.delimiters {
        let mut scanner = Scanner::new(text, *d, *limits);
        let mut cells = Vec::new();
        match scanner
            .read(&mut cells)
            .and_then(|_| recognize(&cells, rules))
        {
            Ok(columns) => return Ok((scanner, columns)),
            Err(e) if error == FileError::HeaderNotRecognized => error = e,
            Err(_) => {}
        }
    }
    Err(error)
}

fn recognize(cells: &[Cow<'_, str>], rules: &Rules<'_>) -> Result<Columns, FileError> {
    let table = header_table(rules);
    let nik_required = matches!(rules.nik, NikPolicy::Required(_));
    let mut c = Columns {
        count: cells.len(),
        ..Columns::default()
    };
    for (i, cell) in cells.iter().enumerate() {
        let key = header_key(cell);
        let field = table
            .iter()
            .find(|(_, names)| names.iter().any(|n| header_key(n) == key))
            .map(|(f, _)| *f);
        let slot = match field {
            Some(Field::Name) => &mut c.name,
            Some(Field::Email) => &mut c.email,
            Some(Field::Phone) => &mut c.phone,
            Some(Field::BirthDate) => &mut c.birth_date,
            Some(Field::EmployeeNumber) => &mut c.employee_number,
            Some(Field::Nik) if nik_required => &mut c.nik,
            other => {
                c.nik_discarded |= other == Some(Field::Nik);
                c.discarded.push(i + 1);
                continue;
            }
        };
        if slot.replace(i).is_some() {
            return Err(FileError::DuplicateHeader(field.unwrap_or(Field::Row)));
        }
    }
    let complete = c.name.is_some()
        && c.birth_date.is_some()
        && (c.email.is_some() || c.phone.is_some())
        && (!nik_required || c.nik.is_some());
    complete.then_some(c).ok_or(FileError::HeaderNotRecognized)
}

/// Mencatat galat dan mengembalikan nilai bila ada.
fn take<T>(issues: &mut Vec<Issue>, field: Field, r: Result<T, Reason>) -> Option<T> {
    r.map_err(|reason| issues.push(Issue { field, reason }))
        .ok()
}

/// Mencatat kunci; baris pertama dipertahankan. `Some(nomor)` bila sudah pernah terlihat.
fn first_seen<K: std::hash::Hash + Eq>(
    map: &mut HashMap<K, usize>,
    key: K,
    row: usize,
) -> Option<usize> {
    let first = *map.entry(key).or_insert(row);
    (first != row).then_some(first)
}

/// Field opsional: kosong = `None`.
fn optional(
    s: &str,
    rule: impl FnOnce(&str) -> Result<String, Reason>,
) -> Result<Option<String>, Reason> {
    if fields::blank(s) {
        Ok(None)
    } else {
        rule(s).map(Some)
    }
}

/// Field wajib: kosong = [`Reason::Required`].
fn required<T>(s: &str, rule: impl FnOnce(&str) -> Result<T, Reason>) -> Result<T, Reason> {
    if fields::blank(s) {
        Err(Reason::Required)
    } else {
        rule(s)
    }
}

/// Jebakan format Excel (TD-589, TD-622): angka 16 digit atau lebih di kolom mana pun yang dibaca; sel angka di kolom
/// nomor HP (nol depan atau `+` sudah hilang) atau tanggal lahir (serial tanpa gaya tanggal). Nilai tidak diperbaiki.
fn excel_trap(kind: CellKind, field: Field) -> Option<Reason> {
    match (kind, field) {
        (CellKind::ImpreciseNumber, _) => Some(Reason::ImpreciseNumber),
        (CellKind::Number, Field::Phone | Field::BirthDate) => Some(Reason::NumberCell),
        _ => None,
    }
}

/// Aturan field didahului pemeriksaan jebakan Excel sel itu.
fn guarded<T>(
    trap: Option<Reason>,
    rule: impl FnOnce(&str) -> Result<T, Reason>,
) -> impl FnOnce(&str) -> Result<T, Reason> {
    move |s| match trap {
        Some(reason) => Err(reason),
        None => rule(s),
    }
}

fn validate(
    cells: &[Cow<'_, str>],
    kinds: &[CellKind],
    columns: &Columns,
    rules: &Rules<'_>,
    seen: &mut Seen,
    row: usize,
) -> Result<Outcome, FileError> {
    let mut issues = Vec::new();
    if cells.len() != columns.count {
        // Posisi kolom tidak dapat dipercaya: tidak ada field yang dibaca atau dicatat.
        issues.push(Issue {
            field: Field::Row,
            reason: Reason::ColumnCount,
        });
        return Ok(Outcome::Invalid(issues));
    }
    let raw = |column: Option<usize>| {
        column
            .and_then(|i| cells.get(i))
            .map_or("", |c| fields::trim(c))
    };
    let trap = |column: Option<usize>, field: Field| {
        let kind = column
            .and_then(|i| kinds.get(i))
            .copied()
            .unwrap_or_default();
        excel_trap(kind, field)
    };
    let (raw_email, raw_phone) = (raw(columns.email), raw(columns.phone));
    let name = required(
        raw(columns.name),
        guarded(trap(columns.name, Field::Name), fields::name),
    );
    let name = take(&mut issues, Field::Name, name);
    if fields::blank(raw_email) && fields::blank(raw_phone) {
        issues.push(Issue {
            field: Field::Contact,
            reason: Reason::Required,
        });
    }
    let email = optional(
        raw_email,
        guarded(trap(columns.email, Field::Email), fields::email),
    );
    let email = take(&mut issues, Field::Email, email).flatten();
    let phone = optional(
        raw_phone,
        guarded(trap(columns.phone, Field::Phone), fields::phone),
    );
    let phone = take(&mut issues, Field::Phone, phone).flatten();
    let birth = required(
        raw(columns.birth_date),
        guarded(trap(columns.birth_date, Field::BirthDate), |s| {
            fields::birth_date(
                s,
                rules.date_format,
                rules.today,
                rules.max_age_years,
                rules.min_age_years,
            )
        }),
    );
    let birth_date = take(&mut issues, Field::BirthDate, birth);
    let employee = optional(
        raw(columns.employee_number),
        guarded(
            trap(columns.employee_number, Field::EmployeeNumber),
            crate::entry::employee_number,
        ),
    );
    let employee_number = take(&mut issues, Field::EmployeeNumber, employee).flatten();
    let mut nik = None;
    if let NikPolicy::Required(keyring) = rules.nik {
        let parsed = required(
            raw(columns.nik),
            guarded(trap(columns.nik, Field::Nik), fields::nik),
        );
        if let Some(value) = take(&mut issues, Field::Nik, parsed) {
            let blind_index = keyring.compute(&value).map_err(|_| FileError::NikIndex)?;
            nik = Some(ParticipantNik {
                nik: value,
                blind_index,
            });
        }
    }

    // AC5 menyebut "dua baris dalam satu berkas" tanpa syarat baris pertama sah (KEPUTUSAN-722): field yang sah
    // tetap dicatat walau field lain di baris itu galat.
    let field_errors = issues.len();
    let duplicates = [
        (
            Field::Email,
            email
                .as_ref()
                .and_then(|e| first_seen(&mut seen.email, e.clone(), row)),
        ),
        (
            Field::Phone,
            phone
                .as_ref()
                .and_then(|p| first_seen(&mut seen.phone, p.clone(), row)),
        ),
        (
            Field::Nik,
            nik.as_ref()
                .and_then(|n| first_seen(&mut seen.nik, n.blind_index.value, row)),
        ),
        (
            Field::EmployeeNumber,
            employee_number
                .as_ref()
                .and_then(|e| first_seen(&mut seen.employee_number, e.to_ascii_lowercase(), row)),
        ),
    ];
    for (field, first) in duplicates {
        if let Some(first_row) = first {
            issues.push(Issue {
                field,
                reason: Reason::Duplicate { first_row },
            });
        }
    }
    Ok(match (name, birth_date) {
        (Some(name), Some(birth_date)) if issues.is_empty() => {
            Outcome::Valid(Box::new(Participant {
                name: Sensitive::new(name),
                email: email.map(Sensitive::new),
                phone: phone.map(Sensitive::new),
                birth_date: Sensitive::new(birth_date),
                nik,
                employee_number: employee_number.map(Sensitive::new),
            }))
        }
        _ if field_errors == 0 => Outcome::Duplicate(issues),
        _ => Outcome::Invalid(issues),
    })
}
