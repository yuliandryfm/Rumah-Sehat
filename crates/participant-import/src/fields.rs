//! Aturan field murni. Email dan nomor HP MENYALIN aturan yang berlaku (`identity/email.rs` US-101,
//! `profile/profile_rules.rs` US-105 AC1a) karena crate pustaka tidak dapat memakai rs-backend; penyatuan: TD-141.

use crate::{DateFormat, Reason};
use crypto::Nik;
use std::num::NonZeroU16;
use time::{Date, Month};

/// Hanya spasi ASCII di tepi yang dibuang.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(' ')
}

/// Kosong: hanya spasi putih.
pub(crate) fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Salinan `profile_rules::normalize_name` (US-105 AC1a, KEPUTUSAN-775): yang diterima dan hasilnya sama persis,
/// dijaga `tests/cases/names.rs` yang dipakai test kedua sisi (TD-141). Karakter kontrol di dalam nama hanya diberi
/// alasan tersendiri (KEPUTUSAN-774).
pub(crate) fn name(s: &str) -> Result<String, Reason> {
    let name = s.trim();
    if name.is_empty() {
        return Err(Reason::Required);
    }
    if name.chars().count() > 100 {
        return Err(Reason::TooLong);
    }
    if name.chars().any(char::is_control) {
        return Err(Reason::ControlCharacter);
    }
    if !name
        .chars()
        .all(|c| c.is_alphabetic() || matches!(c, ' ' | '.' | ',' | '\'' | '-'))
    {
        return Err(Reason::InvalidFormat);
    }
    Ok(name.to_owned())
}

/// Salinan `identity::email::normalize_email`.
pub(crate) fn email(s: &str) -> Result<String, Reason> {
    let e = s.to_ascii_lowercase();
    let local_ok = |l: &str| {
        l.len() <= 64
            && l.split('.').all(|a| {
                !a.is_empty()
                    && a.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
            })
    };
    let label_ok = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let ok = e.len() <= 254
        && e.split_once('@').is_some_and(|(local, domain)| {
            local_ok(local) && domain.contains('.') && domain.split('.').all(label_ok)
        });
    ok.then_some(e).ok_or(Reason::InvalidFormat)
}

/// Salinan `profile_rules::normalize_phone`; angka nol depan yang hilang tidak diperbaiki.
pub(crate) fn phone(s: &str) -> Result<String, Reason> {
    let cleaned: String = s.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
    let rest = cleaned
        .strip_prefix("+62")
        .or_else(|| cleaned.strip_prefix('0'))
        .ok_or(Reason::InvalidFormat)?;
    if !rest.bytes().all(|b| b.is_ascii_digit()) || !(8..=13).contains(&rest.len()) {
        return Err(Reason::InvalidFormat);
    }
    Ok(format!("+62{rest}"))
}

/// NIK lewat `crypto::Nik`. Karakter rumus di awal ditolak lebih dulu karena `Nik::parse` membuang tanda baca.
pub(crate) fn nik(s: &str) -> Result<Nik, Reason> {
    if csv_safe::is_formula(s) {
        return Err(Reason::InvalidFormat);
    }
    Nik::parse(s).map_err(|_| Reason::InvalidFormat)
}

/// Tanggal lahir: format, bukan masa depan, tidak lebih tua dari `max_age`, dan bila `min_age` ada, umurnya sudah
/// `min_age` tahun (lahir tepat `min_age` tahun lalu hari ini = cukup umur; US-1907 AC13).
pub(crate) fn birth_date(
    s: &str,
    format: DateFormat,
    today: Date,
    max_age: Option<NonZeroU16>,
    min_age: Option<NonZeroU16>,
) -> Result<Date, Reason> {
    let date = parse_date(s, format).ok_or(Reason::InvalidFormat)?;
    if date > today {
        return Err(Reason::InFuture);
    }
    if max_age.is_some_and(|y| date < years_before(today, i32::from(y.get()))) {
        return Err(Reason::TooOld);
    }
    if min_age.is_some_and(|y| date > years_before(today, i32::from(y.get()))) {
        return Err(Reason::Underage);
    }
    Ok(date)
}

fn parse_date(s: &str, format: DateFormat) -> Option<Date> {
    if s.len() != 10 {
        return None;
    }
    let (sep, seps, year, month, day) = match format {
        DateFormat::YearMonthDay => (b'-', [4, 7], 0..4, 5..7, 8..10),
        DateFormat::DayMonthYear => (b'/', [2, 5], 6..10, 3..5, 0..2),
    };
    if seps.iter().any(|i| s.as_bytes().get(*i) != Some(&sep)) {
        return None;
    }
    let part = |r| number(s.get(r)?);
    let month = Month::try_from(u8::try_from(part(month)?).ok()?).ok()?;
    let day = u8::try_from(part(day)?).ok()?;
    let year = i32::from(part(year)?);
    if year == 0 {
        return None;
    }
    Date::from_calendar_date(year, month, day).ok()
}

/// Hanya digit ASCII (`str::parse` sendiri menerima tanda `+`).
fn number(s: &str) -> Option<u16> {
    if s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

/// 29 Februari mundur ke 28 Februari di tahun bukan kabisat (sama dengan `profile_rules::years_before`).
fn years_before(d: Date, years: i32) -> Date {
    let year = d.year().saturating_sub(years);
    Date::from_calendar_date(year, d.month(), d.day())
        .or_else(|_| Date::from_calendar_date(year, Month::February, 28))
        .unwrap_or(Date::MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("../tests/cases/names.rs");

    // trace: US-1907 AC6 (KEPUTUSAN-775); test kembarannya ada di `profile_rules.rs` (TD-141)
    #[test]
    fn name_rule_matches_the_shared_cases() {
        check_name_rule(|s| {
            name(s).map_err(|e| match e {
                Reason::Required => "required",
                Reason::TooLong => "out_of_range",
                _ => "invalid_format",
            })
        });
    }

    // trace: US-1907 AC4; batas sama dengan test `identity/email.rs` (TD-141)
    #[test]
    fn email_mirrors_the_registration_grammar() {
        assert_eq!(
            email("Pasien.Uji+1@Example.COM").unwrap(),
            "pasien.uji+1@example.com"
        );
        for bad in [
            "",
            " a@example.com",
            "a@example",
            "a..b@example.com",
            "a.@example.com",
            "a@-x.example.com",
            "a@x-.example.com",
            "a%b@example.com",
            "\"a\"@example.com",
            "a@[127.0.0.1]",
            "ä@example.com",
            "a@b@example.com",
            "a@example.com.",
            "@example.com",
            "a@example.com\r\nBcc: x@example.com",
            "=a@example.com",
        ] {
            assert!(email(bad).is_err(), "{bad}");
        }
        let local = |l: usize| email(&format!("{}@example.com", "a".repeat(l)));
        assert!(local(64).is_ok() && local(65).is_err());
        let label = |l: usize| email(&format!("a@{}.com", "b".repeat(l)));
        assert!(label(63).is_ok() && label(64).is_err());
        let l = "b".repeat(63);
        let total = |tail: usize| email(&format!("a@{l}.{l}.{l}.{}", "c".repeat(tail)));
        assert!(total(60).is_ok() && total(61).is_err()); // 254 dan 255 byte
    }

    // trace: US-1907 AC4; batas sama dengan test `profile_rules.rs` (TD-141)
    #[test]
    fn phone_mirrors_the_profile_rule_without_repairing_zeros() {
        assert_eq!(phone("0812-3456 7890").unwrap(), "+6281234567890");
        assert_eq!(phone("+62 812-3456-7890").unwrap(), "+6281234567890");
        for n in [8, 9, 13] {
            assert!(phone(&format!("+62{}", "8".repeat(n))).is_ok());
            assert!(phone(&format!("0{}", "8".repeat(n))).is_ok());
        }
        for n in [0, 1, 7, 14, 15] {
            assert!(phone(&format!("+62{}", "8".repeat(n))).is_err());
            assert!(phone(&format!("0{}", "8".repeat(n))).is_err());
        }
        for bad in [
            "",
            "81234567890",
            "6281234567890",
            "+1234567890",
            "+6288888a888",
            "+62８１２３４５６７８",
            "0812\t3456789",
        ] {
            assert!(phone(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dates_are_strict_and_bounded() {
        let today = Date::from_calendar_date(2028, Month::February, 29).unwrap();
        let iso = |s: &str, age| birth_date(s, DateFormat::YearMonthDay, today, age, None);
        let age = NonZeroU16::new(3);
        assert!(iso("2028-02-29", None).is_ok());
        assert_eq!(iso("2028-03-01", None), Err(Reason::InFuture));
        assert!(iso("2025-02-28", age).is_ok());
        assert_eq!(iso("2025-02-27", age), Err(Reason::TooOld));
        assert!(iso("0001-01-01", None).is_ok());
        assert!(iso("2020-01-01", NonZeroU16::new(u16::MAX)).is_ok());
        for bad in [
            "",
            "2027-02-29",
            "2027-13-01",
            "2027-00-01",
            "2027-01-00",
            "2027-1-01",
            "+027-01-01",
            "0000-01-01",
            "01/02/2020",
            "2020/01/02",
            "2020-01-02T",
            "２020-01-0",
            "20é-01-010",
        ] {
            assert_eq!(iso(bad, None), Err(Reason::InvalidFormat), "{bad}");
        }
        let dmy = |s: &str| birth_date(s, DateFormat::DayMonthYear, today, None, None);
        assert_eq!(
            dmy("01/02/2020").unwrap(),
            Date::from_calendar_date(2020, Month::February, 1).unwrap()
        );
        assert!(dmy("01/13/2020").is_err() && dmy("2020-02-01").is_err());
    }

    // trace: US-1907 AC13 (batas usia anak dari pemanggil; lahir tepat N tahun lalu = cukup umur)
    #[test]
    fn minimum_age_rejects_only_those_below_it() {
        let today = Date::from_calendar_date(2026, Month::December, 16).unwrap();
        let min = |s: &str, age| {
            birth_date(
                s,
                DateFormat::YearMonthDay,
                today,
                NonZeroU16::new(120),
                NonZeroU16::new(age),
            )
        };
        assert!(min("2008-12-16", 18).is_ok());
        assert!(min("1990-01-01", 18).is_ok());
        assert_eq!(min("2008-12-17", 18), Err(Reason::Underage));
        assert_eq!(min("2026-12-16", 18), Err(Reason::Underage));
        assert_eq!(min("2026-12-17", 18), Err(Reason::InFuture));
        assert_eq!(min("1900-01-01", 18), Err(Reason::TooOld));
        // 29 Februari: umur 18 tercapai 28 Februari di tahun bukan kabisat (sama dengan `years_before`).
        let leap = Date::from_calendar_date(2027, Month::February, 28).unwrap();
        let born =
            |s: &str| birth_date(s, DateFormat::YearMonthDay, leap, None, NonZeroU16::new(18));
        assert!(born("2009-02-28").is_ok());
        assert_eq!(born("2009-03-01"), Err(Reason::Underage));
        assert!(birth_date("2026-01-01", DateFormat::YearMonthDay, today, None, None).is_ok());
    }

    #[test]
    fn nik_rejects_formula_leads_that_nik_parse_would_strip() {
        assert!(nik("3200000000000001").is_ok());
        assert!(nik("32.0000.000000.0001").is_ok());
        assert!(Nik::parse("=3200000000000001").is_ok());
        for lead in ["=", "+", "-", "@", "\t", "\r", "\n", "＝", "＋", "－", "＠"] {
            assert!(nik(&format!("{lead}3200000000000001")).is_err(), "{lead:?}");
        }
        for bad in [
            "320000000000001",
            "32000000000000011",
            "3.2E+15",
            "３200000000000001",
        ] {
            assert!(nik(bad).is_err());
        }
    }
}
