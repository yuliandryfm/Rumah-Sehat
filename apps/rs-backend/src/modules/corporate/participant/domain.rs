//! Aturan murni peserta perusahaan (CR-051 US-1918): validasi isian lewat aturan bersama `participant-import`
//! (US-105 AC1a, US-1907 AC4/AC6, KEPUTUSAN-1429), samaran kontak (KEPUTUSAN-1422), pencarian, kursor, alasan hapus,
//! dan daftar field yang berubah (E-18 tanpa nilai, KEPUTUSAN-1421). Tanpa I/O dan tanpa jam sistem.

use envelope::FieldError;
use foundation::Uuid;
use participant_import::{EntryInput, Field, Issue, Reason, validate_entry};
use std::fmt;
use std::num::NonZeroU16;
use time::Date;

/// Ukuran halaman bawaan dan maksimum daftar peserta (US-1918 AC1, KEPUTUSAN-1424).
pub(super) const DEFAULT_PAGE_SIZE: i64 = 20;
pub(super) const MAX_PAGE_SIZE: i64 = 100;
/// US-105 AC1a: tanggal lahir tidak lebih dari 120 tahun sebelum hari ini (WIB).
const MAX_AGE_YEARS: u16 = 120;
/// Panjang teks pencarian maksimum (karakter, setelah dipangkas). Batas teknis pencegah query mahal; bukan angka
/// bisnis (KEPUTUSAN-1452).
pub(super) const SEARCH_MAX_CHARS: usize = 100;
/// Panjang alasan hapus maksimum (CHECK `ck_corporate_participant_delete_reason_length`).
pub(super) const DELETE_REASON_MAX_CHARS: usize = 500;

/// Data peserta dalam bentuk normal (sudah lolos aturan). `Debug` tanpa isi (data pribadi).
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ParticipantData {
    pub(super) full_name: String,
    /// Huruf kecil.
    pub(super) email: Option<String>,
    /// `+62...`.
    pub(super) phone: Option<String>,
    pub(super) birth_date: Date,
    pub(super) employee_number: Option<String>,
}

impl fmt::Debug for ParticipantData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParticipantData").finish_non_exhaustive()
    }
}

/// Isian mentah dari formulir.
pub(super) struct RawParticipant<'a> {
    pub(super) full_name: &'a str,
    pub(super) email: Option<&'a str>,
    pub(super) phone: Option<&'a str>,
    pub(super) birth_date: &'a str,
    pub(super) employee_number: Option<&'a str>,
    /// NIK yang dikirim klien; selalu ditolak sampai PT-66 (US-1918 AC6, KEPUTUSAN-1428).
    pub(super) nik: Option<&'a str>,
}

fn field_name(f: Field) -> &'static str {
    match f {
        Field::Name => "full_name",
        Field::Email => "email",
        Field::Phone => "phone",
        Field::BirthDate => "birth_date",
        Field::EmployeeNumber => "employee_number",
        Field::Contact => "contact",
        Field::Nik => "nik",
        Field::Row => "$",
    }
}

/// Pesan per field; tidak pernah menggemakan isi (US-1918 AC4).
fn message(f: Field, r: Reason) -> &'static str {
    match (f, r) {
        (Field::Name, Reason::Required) => "Nama wajib diisi",
        (Field::Name, Reason::TooLong) => "Nama paling banyak 100 karakter",
        (Field::Name, Reason::ControlCharacter) => "Nama tidak boleh memuat tab atau baris baru",
        (Field::Name, _) => {
            "Nama hanya boleh berisi huruf, spasi, titik, koma, apostrof, dan tanda hubung"
        }
        (Field::Email, _) => "Email tidak valid",
        (Field::Phone, _) => {
            "Nomor HP harus diawali +62 atau 0 dan berisi 8 sampai 13 digit sesudahnya"
        }
        (Field::Contact, _) => "Isi email atau nomor HP",
        (Field::BirthDate, Reason::Required) => "Tanggal lahir wajib diisi",
        (Field::BirthDate, Reason::InFuture) => "Tanggal lahir tidak boleh di masa depan",
        (Field::BirthDate, Reason::TooOld) => "Tanggal lahir tidak boleh lebih dari 120 tahun lalu",
        (Field::BirthDate, _) => "Tanggal lahir harus tanggal sah berformat TTTT-BB-HH",
        (Field::EmployeeNumber, Reason::TooLong) => {
            "Nomor induk karyawan paling banyak 50 karakter"
        }
        (Field::EmployeeNumber, _) => {
            "Nomor induk karyawan hanya boleh berisi huruf, angka, tanda hubung, titik, garis miring, dan garis bawah"
        }
        (Field::Nik | Field::Row, _) => "Isian tidak valid",
    }
}

fn reason_code(r: Reason) -> &'static str {
    match r {
        Reason::Required => "required",
        Reason::TooLong | Reason::InFuture | Reason::TooOld => "out_of_range",
        Reason::ControlCharacter
        | Reason::InvalidFormat
        | Reason::ColumnCount
        | Reason::Duplicate { .. } => "invalid_format",
    }
}

fn to_field_error(i: &Issue) -> FieldError {
    FieldError::new(
        field_name(i.field),
        reason_code(i.reason),
        message(i.field, i.reason),
    )
}

/// Memeriksa isian (US-1918 AC4, AC6). Semua galat per field dikumpulkan (KU-01). `today_wib` = tanggal WIB hari ini.
pub(super) fn validate(
    raw: &RawParticipant<'_>,
    today_wib: Date,
) -> Result<ParticipantData, Vec<FieldError>> {
    let input = EntryInput {
        name: raw.full_name,
        email: raw.email,
        phone: raw.phone,
        birth_date: raw.birth_date,
        employee_number: raw.employee_number,
    };
    let result = validate_entry(&input, today_wib, NonZeroU16::new(MAX_AGE_YEARS));
    let nik_sent = raw.nik.is_some_and(|n| !n.trim().is_empty());
    match result {
        Ok(e) if !nik_sent => Ok(ParticipantData {
            full_name: e.name.into_inner(),
            email: e.email.map(foundation::Sensitive::into_inner),
            phone: e.phone.map(foundation::Sensitive::into_inner),
            birth_date: e.birth_date.into_inner(),
            employee_number: e.employee_number.map(foundation::Sensitive::into_inner),
        }),
        other => {
            let mut errors: Vec<FieldError> = match other {
                Err(issues) => issues.iter().map(to_field_error).collect(),
                Ok(_) => Vec::new(),
            };
            if nik_sent {
                errors.push(FieldError::new(
                    "nik",
                    "not_accepted",
                    "NIK belum dapat diisi untuk peserta perusahaan",
                ));
            }
            Err(errors)
        }
    }
}

/// Nama field yang berubah (urutan tetap), untuk E-18 tanpa nilai (US-1918 AC8).
pub(super) fn changed_fields(old: &ParticipantData, new: &ParticipantData) -> Vec<&'static str> {
    let mut out = Vec::new();
    if old.full_name != new.full_name {
        out.push("full_name");
    }
    if old.email != new.email {
        out.push("email");
    }
    if old.phone != new.phone {
        out.push("phone");
    }
    if old.birth_date != new.birth_date {
        out.push("birth_date");
    }
    if old.employee_number != new.employee_number {
        out.push("employee_number");
    }
    out
}

/// Nama field yang terisi, untuk E-18 pembuatan tanpa nilai.
pub(super) fn filled_fields(d: &ParticipantData) -> Vec<&'static str> {
    let mut out = vec!["full_name", "birth_date"];
    if d.email.is_some() {
        out.push("email");
    }
    if d.phone.is_some() {
        out.push("phone");
    }
    if d.employee_number.is_some() {
        out.push("employee_number");
    }
    out
}

/// Email tersamar (KEPUTUSAN-1422): huruf pertama + `***` + `@domain`.
pub(super) fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => {
            let first: String = local.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        None => "***".to_string(),
    }
}

/// Nomor HP tersamar (KEPUTUSAN-1422): hanya 4 digit terakhir.
pub(super) fn mask_phone(phone: &str) -> String {
    let digits: Vec<char> = phone.chars().filter(char::is_ascii_digit).collect();
    let tail: String = digits.iter().skip(digits.len().saturating_sub(4)).collect();
    format!("****{tail}")
}

/// Pola pencarian (US-1918 AC2): teks untuk nama, email, nomor induk karyawan (`ILIKE`, karakter `%`, `_`, `\`
/// di-escape) dan, bila teks berupa nomor, deret digit nomor HP dalam bentuk `62...` (awalan `0` diganti `62`).
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Search {
    pub(super) text_pattern: String,
    pub(super) phone_pattern: Option<String>,
}

impl fmt::Debug for Search {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Search").finish_non_exhaustive()
    }
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Membaca teks pencarian; kosong = tanpa saringan. Lebih dari [`SEARCH_MAX_CHARS`] atau memuat karakter kontrol =
/// galat isian `q`.
pub(super) fn parse_search(q: Option<&str>) -> Result<Option<Search>, FieldError> {
    let Some(t) = q.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if t.chars().count() > SEARCH_MAX_CHARS || t.chars().any(char::is_control) {
        return Err(FieldError::new(
            "q",
            "invalid_format",
            "Teks pencarian paling banyak 100 karakter tanpa karakter kontrol",
        ));
    }
    let phone_like = t
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-'));
    let digits: String = t.chars().filter(char::is_ascii_digit).collect();
    let phone_pattern = (phone_like && digits.len() >= 3).then(|| {
        let normal = match digits.strip_prefix('0') {
            Some(rest) => format!("62{rest}"),
            None => digits.clone(),
        };
        format!("%{normal}%")
    });
    Ok(Some(Search {
        text_pattern: format!("%{}%", escape_like(t)),
        phone_pattern,
    }))
}

/// Saringan grup daftar peserta (US-1918 AC2). Grup baru ada di CR-051 P3 (TD-512).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupFilter {
    All,
    /// Hanya peserta tanpa grup.
    Ungrouped,
    /// Anggota satu grup milik perusahaan pemanggil.
    Group(Uuid),
}

/// Membaca saringan grup: `group_id` dan `ungrouped=true` tidak boleh bersamaan; `group_id` bukan UUID = galat isian.
pub(super) fn parse_group_filter(
    group_id: Option<&str>,
    ungrouped: Option<bool>,
) -> Result<GroupFilter, FieldError> {
    match (group_id, ungrouped.unwrap_or(false)) {
        (Some(_), true) => Err(FieldError::new(
            "group_id",
            "invalid_combination",
            "Pilih satu grup atau tanpa grup, tidak keduanya",
        )),
        (Some(g), false) => Uuid::parse_str(g)
            .map(GroupFilter::Group)
            .map_err(|_| FieldError::new("group_id", "invalid_format", "ID grup tidak valid")),
        (None, true) => Ok(GroupFilter::Ungrouped),
        (None, false) => Ok(GroupFilter::All),
    }
}

/// Ukuran halaman (1-100, bawaan 20).
pub(super) fn page_size(limit: Option<i64>) -> Result<i64, FieldError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )),
    }
}

/// Kursor daftar = ID peserta terakhir halaman (opaque bagi klien; tanpa nama, supaya data pribadi tidak masuk URL).
pub(super) fn parse_cursor(c: Option<&str>) -> Result<Option<Uuid>, FieldError> {
    c.map(|t| {
        Uuid::parse_str(t)
            .map_err(|_| FieldError::new("cursor", "invalid_format", "Cursor tidak valid"))
    })
    .transpose()
}

/// Alasan hapus wajib (ADR-003): 1-500 karakter setelah dipangkas, tanpa karakter kontrol selain spasi.
pub(super) fn delete_reason(raw: &str) -> Result<String, FieldError> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(FieldError::new(
            "delete_reason",
            "required",
            "Alasan hapus wajib diisi",
        ));
    }
    if t.chars().count() > DELETE_REASON_MAX_CHARS || t.chars().any(char::is_control) {
        return Err(FieldError::new(
            "delete_reason",
            "out_of_range",
            "Alasan hapus paling banyak 500 karakter tanpa karakter kontrol",
        ));
    }
    Ok(t.to_string())
}

/// ID dari klien untuk pembuatan idempoten (coding-standards §5.2, KU-05): UUIDv7.
pub(super) fn client_id(raw: &str) -> Result<Uuid, FieldError> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|u| u.get_version_num() == 7)
        .ok_or_else(|| {
            FieldError::new(
                "corporate_participant_id",
                "invalid_format",
                "ID peserta harus UUIDv7",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    fn today() -> Date {
        Date::from_calendar_date(2026, Month::December, 7).unwrap()
    }

    fn raw<'a>(email: Option<&'a str>, nik: Option<&'a str>) -> RawParticipant<'a> {
        RawParticipant {
            full_name: "Budi Santoso",
            email,
            phone: None,
            birth_date: "1990-05-17",
            employee_number: Some("KRY-1"),
            nik,
        }
    }

    // trace: US-1918 AC4 (per field, pesan tanpa isi), AC6 (NIK ditolak, KEPUTUSAN-1428)
    #[test]
    fn validation_reports_fields_without_echo_and_rejects_nik() {
        assert!(validate(&raw(Some("a@b.co"), None), today()).is_ok());
        assert!(validate(&raw(Some("a@b.co"), Some("  ")), today()).is_ok());
        let e = validate(&raw(Some("bukan@"), Some("3200000000000001")), today()).unwrap_err();
        let got: Vec<(&str, &str)> = e
            .iter()
            .map(|f| (f.field.as_str(), f.code.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![("email", "invalid_format"), ("nik", "not_accepted")]
        );
        assert!(e.iter().all(|f| !f.message.contains("bukan")));
        let e = validate(&raw(None, None), today()).unwrap_err();
        assert_eq!(e[0].field, "contact");
        assert_eq!(e[0].code, "required");
    }

    // trace: KEPUTUSAN-1422 (email: huruf pertama + *** + domain; HP: 4 digit terakhir)
    #[test]
    fn contacts_are_masked() {
        assert_eq!(mask_email("budi.s@contoh.co.id"), "b***@contoh.co.id");
        assert_eq!(mask_phone("+6281234567788"), "****7788");
        assert_eq!(mask_phone("12"), "****12");
    }

    // trace: US-1918 AC2 (cari nama/email/HP/nomor induk; karakter LIKE di-escape)
    #[test]
    fn search_patterns() {
        assert_eq!(parse_search(None).unwrap(), None);
        assert_eq!(parse_search(Some("   ")).unwrap(), None);
        let s = parse_search(Some(" 50%_a\\ ")).unwrap().unwrap();
        assert_eq!(s.text_pattern, "%50\\%\\_a\\\\%");
        assert_eq!(s.phone_pattern, None);
        let p = parse_search(Some("0812-34")).unwrap().unwrap();
        assert_eq!(p.phone_pattern.as_deref(), Some("%6281234%"));
        let p = parse_search(Some("+62 812")).unwrap().unwrap();
        assert_eq!(p.phone_pattern.as_deref(), Some("%62812%"));
        assert_eq!(
            parse_search(Some("7788"))
                .unwrap()
                .unwrap()
                .phone_pattern
                .as_deref(),
            Some("%7788%")
        );
        assert_eq!(
            parse_search(Some("12")).unwrap().unwrap().phone_pattern,
            None
        );
        assert!(parse_search(Some(&"a".repeat(101))).is_err());
        assert!(parse_search(Some("a\u{0}b")).is_err());
    }

    // trace: US-1918 AC2 (grup atau tanpa grup), AC1 (20 per halaman, maks 100)
    #[test]
    fn filters_pages_cursors_and_reasons() {
        let g = foundation::new_id();
        assert_eq!(parse_group_filter(None, None).unwrap(), GroupFilter::All);
        assert_eq!(
            parse_group_filter(None, Some(true)).unwrap(),
            GroupFilter::Ungrouped
        );
        assert_eq!(
            parse_group_filter(Some(&g.to_string()), Some(false)).unwrap(),
            GroupFilter::Group(g)
        );
        assert!(parse_group_filter(Some(&g.to_string()), Some(true)).is_err());
        assert!(parse_group_filter(Some("x"), None).is_err());
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        assert!(page_size(Some(0)).is_err() && page_size(Some(101)).is_err());
        assert_eq!(parse_cursor(None).unwrap(), None);
        assert!(parse_cursor(Some("x")).is_err());
        assert!(delete_reason("  ").is_err());
        assert!(delete_reason(&"a".repeat(501)).is_err());
        assert!(delete_reason("a\nb").is_err());
        assert_eq!(delete_reason(" resign ").unwrap(), "resign");
    }

    // trace: KU-05 (ID dari klien UUIDv7), coding-standards §5.2
    #[test]
    fn client_ids_must_be_uuid_v7() {
        assert!(client_id(&foundation::new_id().to_string()).is_ok());
        assert!(client_id("00000000-0000-4000-8000-000000000000").is_err());
        assert!(client_id("bukan").is_err());
    }

    // trace: US-1918 AC8 (E-18 hanya nama field yang berubah)
    #[test]
    fn changed_fields_lists_names_only() {
        let a = validate(&raw(Some("a@b.co"), None), today()).unwrap();
        let mut b = a.clone();
        assert!(changed_fields(&a, &b).is_empty());
        b.email = None;
        b.phone = Some("+6281234567788".into());
        b.employee_number = None;
        assert_eq!(
            changed_fields(&a, &b),
            vec!["email", "phone", "employee_number"]
        );
        assert_eq!(
            filled_fields(&a),
            vec!["full_name", "birth_date", "email", "employee_number"]
        );
    }
}
