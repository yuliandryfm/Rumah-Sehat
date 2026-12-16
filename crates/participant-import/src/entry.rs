//! Validasi satu peserta dari formulir menu Peserta (CR-051 US-1918 AC4) dengan aturan field yang SAMA dengan baris
//! unggahan (US-1907 AC4, AC6; nama US-105 AC1a sesudah pemangkasan tepi, KEPUTUSAN-774, KEPUTUSAN-775), ditambah nomor
//! induk karyawan (KEPUTUSAN-1429). Murni: tanpa I/O dan jam; tanggal "hari ini" dari pemanggil.
//!
//! NIK tidak divalidasi di sini: nonaktif sampai PT-66 (KEPUTUSAN-1428); pemanggil menolak NIK yang dikirim.
//! Galat dan `Debug` tidak pernah memuat isi masukan (AC4 "pesan tidak menggemakan isi").

use crate::{DateFormat, Field, Issue, Reason, fields};
use foundation::Sensitive;
use std::fmt;
use std::num::NonZeroU16;
use time::Date;

/// Panjang maksimum nomor induk karyawan setelah dipangkas (KEPUTUSAN-1429).
pub const EMPLOYEE_NUMBER_MAX_CHARS: usize = 50;

/// Isian mentah satu peserta. `None` atau teks kosong = tidak diisi.
pub struct EntryInput<'a> {
    pub name: &'a str,
    pub email: Option<&'a str>,
    pub phone: Option<&'a str>,
    /// `YYYY-MM-DD`.
    pub birth_date: &'a str,
    pub employee_number: Option<&'a str>,
}

impl fmt::Debug for EntryInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntryInput").finish_non_exhaustive()
    }
}

/// Peserta sah dalam bentuk normal: nama dipangkas, email huruf kecil, nomor HP `+62...`, nomor induk karyawan
/// dipangkas. `Debug` tersamar; sengaja tanpa `Serialize`.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: Sensitive<String>,
    pub email: Option<Sensitive<String>>,
    pub phone: Option<Sensitive<String>>,
    pub birth_date: Sensitive<Date>,
    pub employee_number: Option<Sensitive<String>>,
}

/// Nomor induk karyawan (KEPUTUSAN-1429, KEPUTUSAN-1454): 1-50 karakter setelah spasi tepi dibuang; hanya huruf dan
/// angka ASCII, `-`, `.`, `/`, `_`. Awalan tanda hubung diterima sebagai teks dan dinetralkan saat ekspor (US-1907 AC6).
pub fn employee_number(s: &str) -> Result<String, Reason> {
    let t = s.trim();
    if t.is_empty() {
        return Err(Reason::Required);
    }
    if t.chars().count() > EMPLOYEE_NUMBER_MAX_CHARS {
        return Err(Reason::TooLong);
    }
    if !t
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'/' | b'_'))
    {
        return Err(Reason::InvalidFormat);
    }
    Ok(t.to_owned())
}

fn optional(
    s: Option<&str>,
    rule: impl FnOnce(&str) -> Result<String, Reason>,
) -> Result<Option<String>, Reason> {
    match s.map(fields::trim) {
        None => Ok(None),
        Some(t) if fields::blank(t) => Ok(None),
        Some(t) => rule(t).map(Some),
    }
}

fn take<T>(issues: &mut Vec<Issue>, field: Field, r: Result<T, Reason>) -> Option<T> {
    r.map_err(|reason| issues.push(Issue { field, reason }))
        .ok()
}

/// Memeriksa satu peserta. Semua galat field dikumpulkan (KU-01); email dan nomor HP sama-sama kosong =
/// [`Field::Contact`] [`Reason::Required`]. `max_age_years` = umur maksimum (US-105 AC1a: 120); `min_age_years` = batas
/// usia anak (US-1918 AC4 "sama dengan US-1907 AC13"; `None` = tidak diperiksa), aturan yang sama dengan
/// [`crate::Rules::min_age_years`].
pub fn validate_entry(
    input: &EntryInput<'_>,
    today: Date,
    max_age_years: Option<NonZeroU16>,
    min_age_years: Option<NonZeroU16>,
) -> Result<Entry, Vec<Issue>> {
    let mut issues = Vec::new();
    let name = take(&mut issues, Field::Name, fields::name(input.name));
    let email = take(
        &mut issues,
        Field::Email,
        optional(input.email, fields::email),
    )
    .flatten();
    let phone = take(
        &mut issues,
        Field::Phone,
        optional(input.phone, fields::phone),
    )
    .flatten();
    let contact_given = [input.email, input.phone]
        .into_iter()
        .flatten()
        .any(|s| !fields::blank(s));
    if !contact_given {
        issues.push(Issue {
            field: Field::Contact,
            reason: Reason::Required,
        });
    }
    let raw_birth = fields::trim(input.birth_date);
    let birth = if fields::blank(raw_birth) {
        Err(Reason::Required)
    } else {
        fields::birth_date(
            raw_birth,
            DateFormat::YearMonthDay,
            today,
            max_age_years,
            min_age_years,
        )
    };
    let birth_date = take(&mut issues, Field::BirthDate, birth);
    let employee = take(
        &mut issues,
        Field::EmployeeNumber,
        optional(input.employee_number, employee_number),
    )
    .flatten();
    match (name, birth_date) {
        (Some(name), Some(birth_date)) if issues.is_empty() => Ok(Entry {
            name: Sensitive::new(name),
            email: email.map(Sensitive::new),
            phone: phone.map(Sensitive::new),
            birth_date: Sensitive::new(birth_date),
            employee_number: employee.map(Sensitive::new),
        }),
        _ => Err(issues),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    fn today() -> Date {
        Date::from_calendar_date(2026, Month::December, 7).unwrap_or(Date::MIN)
    }

    fn input<'a>(
        name: &'a str,
        email: Option<&'a str>,
        phone: Option<&'a str>,
        birth: &'a str,
        employee: Option<&'a str>,
    ) -> EntryInput<'a> {
        EntryInput {
            name,
            email,
            phone,
            birth_date: birth,
            employee_number: employee,
        }
    }

    fn fields_of(r: Result<Entry, Vec<Issue>>) -> Vec<(Field, &'static str)> {
        match r {
            Ok(_) => Vec::new(),
            Err(v) => v.into_iter().map(|i| (i.field, i.reason.code())).collect(),
        }
    }

    // trace: US-1918 AC3 (bentuk normal), US-1907 AC4 (email huruf kecil, HP +62), KEPUTUSAN-1429
    #[test]
    fn valid_entry_is_normalized() {
        let e = validate_entry(
            &input(
                "  Budi Santoso\t",
                Some(" Budi.S@Contoh.CO.ID "),
                Some("0812-3456 7788"),
                "1990-05-17",
                Some(" KRY-001/A "),
            ),
            today(),
            NonZeroU16::new(120),
            None,
        );
        let Ok(e) = e else {
            panic!("harus sah");
        };
        assert_eq!(e.name.expose(), "Budi Santoso");
        assert_eq!(
            e.email.as_ref().map(|v| v.expose().as_str()),
            Some("budi.s@contoh.co.id")
        );
        assert_eq!(
            e.phone.as_ref().map(|v| v.expose().as_str()),
            Some("+6281234567788")
        );
        assert_eq!(
            e.employee_number.as_ref().map(|v| v.expose().as_str()),
            Some("KRY-001/A")
        );
        assert!(!format!("{e:?}").contains("Budi"));
    }

    // trace: US-1918 AC4 (negatif: semua galat per field sekaligus, tanpa isi)
    #[test]
    fn every_invalid_field_is_reported_once() {
        let r = validate_entry(
            &input(
                "=Budi",
                Some("bukan-email"),
                Some("12345"),
                "2027-01-01",
                Some("KRY 001"),
            ),
            today(),
            NonZeroU16::new(120),
            None,
        );
        assert_eq!(
            fields_of(r),
            vec![
                (Field::Name, "invalid_format"),
                (Field::Email, "invalid_format"),
                (Field::Phone, "invalid_format"),
                (Field::BirthDate, "in_future"),
                (Field::EmployeeNumber, "invalid_format"),
            ]
        );
    }

    // trace: US-1918 AC4 (email dan HP kosong; tanggal lahir > 120 tahun; nama kosong/kontrol)
    #[test]
    fn contact_birth_date_and_name_limits() {
        assert_eq!(
            fields_of(validate_entry(
                &input("Budi", Some("  "), None, "1990-01-01", None),
                today(),
                NonZeroU16::new(120),
                None
            )),
            vec![(Field::Contact, "required")]
        );
        assert_eq!(
            fields_of(validate_entry(
                &input("Budi", Some("a@b.co"), None, "1906-12-06", None),
                today(),
                NonZeroU16::new(120),
                None
            )),
            vec![(Field::BirthDate, "too_old")]
        );
        assert!(
            validate_entry(
                &input("Budi", Some("a@b.co"), None, "1906-12-07", None),
                today(),
                NonZeroU16::new(120),
                None
            )
            .is_ok()
        );
        assert_eq!(
            fields_of(validate_entry(
                &input(" ", None, Some("081234567890"), "", None),
                today(),
                NonZeroU16::new(120),
                None
            )),
            vec![(Field::Name, "required"), (Field::BirthDate, "required")]
        );
        assert_eq!(
            fields_of(validate_entry(
                &input("Bu\u{7}di", None, Some("081234567890"), "1990-02-30", None),
                today(),
                NonZeroU16::new(120),
                None
            )),
            vec![
                (Field::Name, "control_character"),
                (Field::BirthDate, "invalid_format")
            ]
        );
    }

    // trace: US-1918 AC4 = US-1907 AC13 (`[USER]` owner 2026-12-16: di bawah 18 tahun ditolak; tepat 18 tahun diterima)
    #[test]
    fn minimum_age_applies_to_the_form_too() {
        let check = |birth: &str| {
            fields_of(validate_entry(
                &input("Budi", Some("a@b.co"), None, birth, None),
                today(),
                NonZeroU16::new(120),
                NonZeroU16::new(18),
            ))
        };
        assert!(check("2008-12-07").is_empty());
        assert_eq!(check("2008-12-08"), vec![(Field::BirthDate, "underage")]);
        assert!(
            validate_entry(
                &input("Budi", Some("a@b.co"), None, "2020-01-01", None),
                today(),
                NonZeroU16::new(120),
                None
            )
            .is_ok()
        );
    }

    // trace: KEPUTUSAN-1429, KEPUTUSAN-1454 (1-50 karakter ASCII, -./_)
    #[test]
    fn employee_number_rule() {
        assert_eq!(employee_number(" A-1.b/2_c ").as_deref(), Ok("A-1.b/2_c"));
        assert_eq!(employee_number(&"9".repeat(50)).map(|s| s.len()), Ok(50));
        assert_eq!(employee_number(&"9".repeat(51)), Err(Reason::TooLong));
        assert_eq!(employee_number("   "), Err(Reason::Required));
        for bad in ["A 1", "A#1", "Ä1", "=1+2", "１２", "a\u{0}"] {
            assert_eq!(employee_number(bad), Err(Reason::InvalidFormat), "{bad:?}");
        }
        assert!(
            validate_entry(
                &input("Budi", Some("a@b.co"), None, "1990-01-01", Some("  ")),
                today(),
                None,
                None
            )
            .is_ok_and(|e| e.employee_number.is_none())
        );
    }
}
