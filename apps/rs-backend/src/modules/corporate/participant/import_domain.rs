//! Aturan murni impor peserta ke daftar peserta perusahaan (CR-051 P5, US-1907 slice 2; T1 impor data peserta).
//!
//! Tanpa I/O dan tanpa jam sistem: menerima hasil urai `participant-import` dan peserta tersimpan yang cocok, lalu
//! menyusun rencana per baris, jumlah, dan sidik pratinjau.
//!
//! - Aturan berkas (KEPUTUSAN-721 usulan, KEPUTUSAN-782, KEPUTUSAN-1429): header `nama` (atau `nama lengkap`, label
//!   formulir peserta US-1918), `email`, `nomor_hp`, `tanggal_lahir`, `nomor_induk_karyawan` (opsional), `nik` (dibuang
//!   sampai PT-66, KEPUTUSAN-1428), tanpa beda huruf dan spasi/garis bawah (`Nomor HP` = `nomor_hp`, TD-589); pemisah
//!   koma atau titik koma (yang pertama membuat header dikenali); tanggal `YYYY-MM-DD`; umur maksimum 120 tahun (US-105
//!   AC1a); umur minimum [`participant_min_age_years`] (AC13, `[USER]` 18 tahun); paling banyak 2.000 baris dan 2.097.152
//!   byte (PB-23). Kolom dan sel dibatasi [`import_limits`]. Berkas CSV atau XLSX (lembar pertama), dikenali dari isi;
//!   XLSX tunduk pada batas arsip (AC11) dan jebakan format Excel (sel angka di nomor HP/tanggal lahir, angka 16 digit
//!   atau lebih) ditolak per field (TD-589, TD-622).
//! - Pencocokan dengan peserta tersimpan (KEPUTUSAN-1431, KEPUTUSAN-1433): semua pengenal yang terisi di baris (email,
//!   nomor HP, nomor induk karyawan tanpa beda huruf) harus menunjuk satu peserta aktif yang sama. Tidak menunjuk siapa
//!   pun = peserta baru; satu = "sudah terdaftar" (data tersimpan tidak diubah, field yang berbeda hanya disebut
//!   namanya); dua atau lebih = galat baris `matches_multiple`. Dua baris yang menunjuk peserta tersimpan yang sama:
//!   baris kedua ganda (tidak memasukkan orang yang sama dua kali).
//! - Sidik pratinjau ([`preview_version`]) mengikat grup tujuan, isi berkas, dan hasil setiap baris (termasuk ID dan
//!   versi peserta tersimpan yang cocok serta keanggotaan grupnya). Konfirmasi menghitung ulang di transaksinya; berbeda
//!   = `3132` tanpa efek.
//! - Hasil tidak pernah memuat isi sel yang galat (AC12); baris sah ditampilkan dengan kontak tersamar (KEPUTUSAN-1422).

use super::domain::{ParticipantData, mask_email, mask_phone};
use foundation::Uuid;
use participant_import::{
    ArchiveLimits, DateFormat, Delimiter, Field, HeaderNames, Limits, NikPolicy, Outcome,
    ParsedUpload, Reason, Rules,
};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::num::{NonZeroU16, NonZeroUsize};
use time::Date;

/// PB-23 (KEPUTUSAN-782): 2.000 baris dan 2 MB (2.097.152 byte) per berkas. Kolom dan sel adalah batas teknis
/// pencegah berkas patologis (TD-143), bukan angka bisnis: 32 kolom (skema 6 kolom ditambah kolom lain yang dibuang)
/// dan 1.024 byte per sel (email paling panjang 254 byte, nama 100 karakter x 4 byte UTF-8).
pub(super) const MAX_FILE_BYTES: usize = 2_097_152;
pub(super) const MAX_ROWS: usize = 2_000;
const MAX_COLUMNS: usize = 32;
const MAX_CELL_BYTES: usize = 1_024;
/// Batas arsip XLSX (AC11), batas teknis bukan angka bisnis (usulan agent, belum diukur pada berkas HR nyata): buku
/// kerja Excel biasa berisi belasan entri, 256 memberi ruang untuk gambar, komentar, dan tema; 32 MiB terurai berada
/// jauh di atas XML 2.000 baris berkolom skema (perkiraan beberapa MiB) tetapi menahan zip bomb; rasio 100 (hanya
/// mulai 64 KiB terurai) menolak berkas yang hampir seluruhnya berulang. Per entri 16 MiB (lembar), teks bersama
/// 8 MiB (dimuat utuh), dan `styles.xml` 1 MiB.
const MAX_ARCHIVE_ENTRIES: usize = 256;
const MAX_UNPACKED_BYTES: usize = 33_554_432;
const MAX_COMPRESSION_RATIO: usize = 100;
const MAX_ENTRY_BYTES: usize = 16_777_216;
const MAX_SHARED_STRINGS_BYTES: usize = 8_388_608;
const MAX_STYLES_BYTES: usize = 1_048_576;
/// Gaya (review keamanan US-1907, amplifikasi `read_styles` calamine): atribut 255 byte (batas panjang kode format
/// angka di Excel, nama font jauh lebih pendek); 4.096 rekaman per jenis (`xf`, `numFmt`, `font`, `fill`, `border`;
/// buku kerja biasa memakai puluhan sampai ratusan); perkiraan salinan gaya 8 MiB.
const MAX_STYLE_ATTRIBUTE_BYTES: usize = 255;
const MAX_STYLE_RECORDS: usize = 4_096;
const MAX_STYLE_COPY_BYTES: usize = 8_388_608;
/// Total teks sel yang disimpan dari lembar: 8 MiB (CSV dibatasi 2 MiB oleh ukuran berkas; teks bersama XLSX dapat
/// dirujuk banyak sel).
const MAX_CELL_TEXT_BYTES: usize = 8_388_608;
/// US-105 AC1a.
const MAX_AGE_YEARS: u16 = 120;

/// **US-1907 AC13 (PT-77): peserta di bawah 18 tahun ditolak** `[USER]` (jawaban owner AC13 = A, Telegram 2026-12-16
/// 05:22 UTC; peserta anak belum didukung di rilis pertama karena persetujuan wali UU PDP belum ada alurnya). Umur
/// dihitung terhadap tanggal WIB hari ini: tepat 18 tahun hari ini diterima. Baris ditolak per field `birth_date` kode
/// `underage` ("Peserta di bawah 18 tahun belum dapat diimpor"). Satu-satunya tempat aturan ini diputuskan, dipakai
/// juga formulir tambah/ubah satu peserta (US-1918 AC4, "sama dengan US-1907 AC13") lewat `domain.rs`.
pub(super) const PARTICIPANT_MIN_AGE_YEARS: Option<u16> = Some(18);

/// Umur minimum peserta impor ([`PARTICIPANT_MIN_AGE_YEARS`]).
pub(super) fn participant_min_age_years() -> Option<NonZeroU16> {
    PARTICIPANT_MIN_AGE_YEARS.and_then(NonZeroU16::new)
}

/// Header yang diterima (KEPUTUSAN-721 usulan, KEPUTUSAN-1429). Dicocokkan tanpa beda huruf besar ASCII, spasi putih
/// tepi dibuang, dan spasi atau garis bawah di dalam nama disamakan (TD-589). Alias hanya `nama lengkap` (label isian
/// nama di formulir peserta US-1918); ejaan lain tidak ditebak.
pub(super) const HEADERS: HeaderNames<'static> = HeaderNames {
    name: &["nama", "nama_lengkap"],
    email: &["email"],
    phone: &["nomor_hp"],
    birth_date: &["tanggal_lahir"],
    nik: &["nik"],
    employee_number: &["nomor_induk_karyawan"],
};

/// Batas sumber daya pengurai.
pub(super) fn import_limits() -> Limits {
    let n = |v: usize| NonZeroUsize::new(v).unwrap_or(NonZeroUsize::MIN);
    Limits {
        max_bytes: n(MAX_FILE_BYTES),
        max_rows: n(MAX_ROWS),
        max_columns: n(MAX_COLUMNS),
        max_cell_bytes: n(MAX_CELL_BYTES),
        archive: ArchiveLimits {
            max_entries: n(MAX_ARCHIVE_ENTRIES),
            max_unpacked_bytes: n(MAX_UNPACKED_BYTES),
            max_ratio: n(MAX_COMPRESSION_RATIO),
            max_entry_bytes: n(MAX_ENTRY_BYTES),
            max_shared_strings_bytes: n(MAX_SHARED_STRINGS_BYTES),
            max_styles_bytes: n(MAX_STYLES_BYTES),
            max_style_attribute_bytes: n(MAX_STYLE_ATTRIBUTE_BYTES),
            max_style_records: n(MAX_STYLE_RECORDS),
            max_style_copy_bytes: n(MAX_STYLE_COPY_BYTES),
            max_cell_text_bytes: n(MAX_CELL_TEXT_BYTES),
        },
    }
}

/// Aturan penguraian dengan tanggal WIB hari ini.
pub(super) fn import_rules(today_wib: Date) -> Rules<'static> {
    Rules {
        headers: HEADERS,
        delimiters: &[Delimiter::Comma, Delimiter::Semicolon],
        date_format: DateFormat::YearMonthDay,
        today: today_wib,
        max_age_years: NonZeroU16::new(MAX_AGE_YEARS),
        min_age_years: participant_min_age_years(),
        nik: NikPolicy::Discard,
    }
}

/// Peserta aktif tersimpan yang pengenalnya cocok dengan salah satu baris. `Debug` tanpa isi.
#[derive(Clone)]
pub(super) struct Stored {
    pub(super) id: Uuid,
    pub(super) version: i32,
    pub(super) data: ParticipantData,
}

impl fmt::Debug for Stored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stored")
            .field("id", &self.id)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Pengenal yang dicari di peserta tersimpan: email (huruf kecil), nomor HP (+62), nomor induk karyawan (huruf kecil).
#[derive(Default)]
pub(super) struct Keys {
    pub(super) emails: Vec<String>,
    pub(super) phones: Vec<String>,
    pub(super) employee_numbers: Vec<String>,
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys").finish_non_exhaustive()
    }
}

/// Satu galat baris tanpa isi sel (AC12): nama field API, kode alasan, dan baris pertama untuk ganda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RowIssue {
    pub(super) field: &'static str,
    pub(super) code: &'static str,
    pub(super) first_row: Option<usize>,
}

/// Hasil satu baris.
#[derive(Clone)]
pub(super) enum RowPlan {
    /// Peserta baru (dibuat saat konfirmasi).
    New(ParticipantData),
    /// Cocok dengan satu peserta tersimpan; data tersimpan tidak diubah.
    Matched {
        row: ParticipantData,
        id: Uuid,
        version: i32,
        /// Field berkas yang berbeda dari data tersimpan (nama field saja).
        differing: Vec<&'static str>,
        /// Sudah anggota aktif grup tujuan (selalu `false` tanpa grup tujuan).
        already_in_group: bool,
    },
    Invalid(Vec<RowIssue>),
    Duplicate(Vec<RowIssue>),
}

impl fmt::Debug for RowPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::New(_) => f.write_str("New"),
            Self::Matched { id, .. } => f
                .debug_struct("Matched")
                .field("id", id)
                .finish_non_exhaustive(),
            Self::Invalid(i) => f.debug_tuple("Invalid").field(i).finish(),
            Self::Duplicate(i) => f.debug_tuple("Duplicate").field(i).finish(),
        }
    }
}

/// Satu baris berkas: nomor record (header = 1) dan hasilnya.
#[derive(Debug, Clone)]
pub(super) struct PlannedRow {
    pub(super) number: usize,
    pub(super) plan: RowPlan,
}

/// Jumlah per hasil (E-18 dan `participant_import_batch`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ImportCounts {
    pub(super) rows: usize,
    pub(super) new: usize,
    pub(super) matched: usize,
    /// Peserta (baru dan tersimpan) yang menjadi anggota baru grup tujuan.
    pub(super) added_to_group: usize,
    pub(super) invalid: usize,
    pub(super) duplicate: usize,
}

impl ImportCounts {
    /// Impor mengubah sesuatu: ada peserta baru atau anggota grup baru.
    pub(super) fn has_effect(&self) -> bool {
        self.new + self.added_to_group > 0
    }
}

/// Rencana impor satu berkas.
#[derive(Debug, Clone)]
pub(super) struct ImportPlan {
    pub(super) rows: Vec<PlannedRow>,
    pub(super) counts: ImportCounts,
    /// Nomor kolom (mulai 1) yang dibuang (AC10).
    pub(super) discarded_columns: Vec<usize>,
    /// Kolom NIK ada dan dibuang (KEPUTUSAN-1428).
    pub(super) nik_discarded: bool,
}

fn data_of(p: &participant_import::Participant) -> ParticipantData {
    ParticipantData {
        full_name: p.name.expose().clone(),
        email: p.email.as_ref().map(|e| e.expose().clone()),
        phone: p.phone.as_ref().map(|e| e.expose().clone()),
        birth_date: *p.birth_date.expose(),
        employee_number: p.employee_number.as_ref().map(|e| e.expose().clone()),
    }
}

/// Pengenal semua baris sah (untuk satu query pencarian peserta tersimpan).
pub(super) fn keys(parsed: &ParsedUpload) -> Keys {
    let mut k = Keys::default();
    for r in &parsed.rows {
        if let Outcome::Valid(p) = &r.outcome {
            if let Some(e) = &p.email {
                k.emails.push(e.expose().clone());
            }
            if let Some(ph) = &p.phone {
                k.phones.push(ph.expose().clone());
            }
            if let Some(n) = &p.employee_number {
                k.employee_numbers.push(n.expose().to_ascii_lowercase());
            }
        }
    }
    for v in [&mut k.emails, &mut k.phones, &mut k.employee_numbers] {
        v.sort_unstable();
        v.dedup();
    }
    k
}

/// Nama field API untuk galat baris.
fn field_name(f: Field) -> &'static str {
    match f {
        Field::Name => "full_name",
        Field::Email => "email",
        Field::Phone => "phone",
        Field::BirthDate => "birth_date",
        Field::EmployeeNumber => "employee_number",
        Field::Contact => "contact",
        Field::Nik => "nik",
        Field::Row => "row",
    }
}

fn issue_of(i: &participant_import::Issue) -> RowIssue {
    let first_row = match i.reason {
        Reason::Duplicate { first_row } => Some(first_row),
        _ => None,
    };
    RowIssue {
        field: field_name(i.field),
        code: i.reason.code(),
        first_row,
    }
}

fn differing(row: &ParticipantData, stored: &ParticipantData) -> Vec<&'static str> {
    let mut out = Vec::new();
    if row.full_name != stored.full_name {
        out.push("full_name");
    }
    if row.birth_date != stored.birth_date {
        out.push("birth_date");
    }
    if row.email.is_some() && row.email != stored.email {
        out.push("email");
    }
    if row.phone.is_some() && row.phone != stored.phone {
        out.push("phone");
    }
    let lower = |v: &Option<String>| v.as_ref().map(|s| s.to_ascii_lowercase());
    if row.employee_number.is_some()
        && lower(&row.employee_number) != lower(&stored.employee_number)
    {
        out.push("employee_number");
    }
    out
}

/// Menyusun rencana: `stored` = peserta aktif perusahaan yang cocok dengan [`keys`]; `group_members` = ID peserta
/// tersimpan yang sudah anggota aktif grup tujuan; `has_group` = ada grup tujuan.
pub(super) fn plan(
    parsed: &ParsedUpload,
    stored: &[Stored],
    group_members: &HashSet<Uuid>,
    has_group: bool,
) -> ImportPlan {
    let mut by_email: HashMap<&str, usize> = HashMap::new();
    let mut by_phone: HashMap<&str, usize> = HashMap::new();
    let mut by_employee: HashMap<String, usize> = HashMap::new();
    for (i, s) in stored.iter().enumerate() {
        if let Some(e) = &s.data.email {
            by_email.insert(e.as_str(), i);
        }
        if let Some(p) = &s.data.phone {
            by_phone.insert(p.as_str(), i);
        }
        if let Some(n) = &s.data.employee_number {
            by_employee.insert(n.to_ascii_lowercase(), i);
        }
    }
    let mut claimed: HashMap<Uuid, usize> = HashMap::new();
    let mut counts = ImportCounts::default();
    let mut rows = Vec::with_capacity(parsed.rows.len());
    for r in &parsed.rows {
        let plan = match &r.outcome {
            Outcome::Invalid(issues) => RowPlan::Invalid(issues.iter().map(issue_of).collect()),
            Outcome::Duplicate(issues) => RowPlan::Duplicate(issues.iter().map(issue_of).collect()),
            Outcome::Valid(p) => {
                let row = data_of(p);
                let mut hits: Vec<usize> = [
                    row.email.as_deref().and_then(|e| by_email.get(e).copied()),
                    row.phone
                        .as_deref()
                        .and_then(|ph| by_phone.get(ph).copied()),
                    row.employee_number
                        .as_ref()
                        .and_then(|n| by_employee.get(&n.to_ascii_lowercase()).copied()),
                ]
                .into_iter()
                .flatten()
                .collect();
                hits.sort_unstable();
                hits.dedup();
                match hits.as_slice() {
                    [] => RowPlan::New(row),
                    [one] => match stored.get(*one) {
                        Some(s) => match claimed.get(&s.id) {
                            Some(first) => RowPlan::Duplicate(vec![RowIssue {
                                field: "row",
                                code: "duplicate",
                                first_row: Some(*first),
                            }]),
                            None => {
                                claimed.insert(s.id, r.number);
                                RowPlan::Matched {
                                    differing: differing(&row, &s.data),
                                    already_in_group: has_group && group_members.contains(&s.id),
                                    row,
                                    id: s.id,
                                    version: s.version,
                                }
                            }
                        },
                        None => RowPlan::New(row),
                    },
                    _ => RowPlan::Invalid(vec![RowIssue {
                        field: "row",
                        code: "matches_multiple",
                        first_row: None,
                    }]),
                }
            }
        };
        counts.rows += 1;
        match &plan {
            RowPlan::New(_) => {
                counts.new += 1;
                if has_group {
                    counts.added_to_group += 1;
                }
            }
            RowPlan::Matched {
                already_in_group, ..
            } => {
                counts.matched += 1;
                if has_group && !already_in_group {
                    counts.added_to_group += 1;
                }
            }
            RowPlan::Invalid(_) => counts.invalid += 1,
            RowPlan::Duplicate(_) => counts.duplicate += 1,
        }
        rows.push(PlannedRow {
            number: r.number,
            plan,
        });
    }
    ImportPlan {
        rows,
        counts,
        discarded_columns: parsed.discarded_columns.clone(),
        nik_discarded: parsed.nik_discarded,
    }
}

fn push_len(b: &mut Vec<u8>, n: usize) {
    b.extend_from_slice(&u64::try_from(n).unwrap_or(u64::MAX).to_be_bytes());
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|x| format!("{x:02x}")).collect()
}

/// Sidik isi kiriman (grup tujuan + byte berkas) untuk pembanding kiriman ulang konfirmasi (KU-05).
pub(super) fn request_digest(group: Option<Uuid>, bytes: &[u8]) -> [u8; 32] {
    let mut b = Vec::with_capacity(64 + bytes.len());
    b.extend_from_slice(b"rs.participant_import_request.v1");
    match group {
        None => b.push(0),
        Some(g) => {
            b.push(1);
            b.extend_from_slice(g.as_bytes());
        }
    }
    push_len(&mut b, bytes.len());
    b.extend_from_slice(bytes);
    crypto::sha256(&b)
}

/// Sidik pratinjau (64 heksadesimal SHA-256): sidik kiriman, lalu nomor dan hasil setiap baris (jenis, ID dan versi
/// peserta tersimpan yang cocok, keanggotaan grup). Isi sel sudah terikat lewat sidik kiriman.
pub(super) fn preview_version(request: &[u8; 32], plan: &ImportPlan) -> String {
    let mut b = Vec::with_capacity(64 + plan.rows.len() * 32);
    b.extend_from_slice(b"rs.participant_import_preview.v1");
    b.extend_from_slice(request);
    push_len(&mut b, plan.rows.len());
    for r in &plan.rows {
        push_len(&mut b, r.number);
        match &r.plan {
            RowPlan::New(_) => b.push(1),
            RowPlan::Matched {
                id,
                version,
                already_in_group,
                ..
            } => {
                b.push(2);
                b.extend_from_slice(id.as_bytes());
                b.extend_from_slice(&version.to_be_bytes());
                b.push(u8::from(*already_in_group));
            }
            RowPlan::Invalid(i) => {
                b.push(3);
                push_len(&mut b, i.len());
                for x in i {
                    b.extend_from_slice(x.field.as_bytes());
                    b.push(0);
                    b.extend_from_slice(x.code.as_bytes());
                    b.push(0);
                }
            }
            RowPlan::Duplicate(i) => {
                b.push(4);
                push_len(&mut b, i.len());
                for x in i {
                    push_len(&mut b, x.first_row.unwrap_or(0));
                }
            }
        }
    }
    hex(&crypto::sha256(&b))
}

/// Sidik pratinjau dari klien: tepat 64 heksadesimal huruf kecil.
pub(super) fn parse_preview_version(raw: &str) -> Option<String> {
    (raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| raw.to_string())
}

/// Kontak tersamar untuk baris pratinjau (KEPUTUSAN-1422).
pub(super) fn masked(d: &ParticipantData) -> (Option<String>, Option<String>) {
    (
        d.email.as_deref().map(mask_email),
        d.phone.as_deref().map(mask_phone),
    )
}

#[cfg(test)]
mod tests {

    use super::*;
    use participant_import::parse;
    use time::Month;

    fn today() -> Date {
        Date::from_calendar_date(2026, Month::December, 8).unwrap()
    }

    fn parsed(body: &str) -> ParsedUpload {
        let text = format!("nama,email,nomor_hp,tanggal_lahir,nomor_induk_karyawan\n{body}");
        parse(text.as_bytes(), &import_limits(), &import_rules(today())).unwrap()
    }

    fn stored(
        id: u128,
        name: &str,
        email: Option<&str>,
        phone: Option<&str>,
        emp: Option<&str>,
    ) -> Stored {
        Stored {
            id: Uuid::from_u128(id),
            version: 1,
            data: ParticipantData {
                full_name: name.into(),
                email: email.map(Into::into),
                phone: phone.map(Into::into),
                birth_date: Date::from_calendar_date(1990, Month::January, 1).unwrap(),
                employee_number: emp.map(Into::into),
            },
        }
    }

    fn kinds(p: &ImportPlan) -> Vec<&'static str> {
        p.rows
            .iter()
            .map(|r| match &r.plan {
                RowPlan::New(_) => "new",
                RowPlan::Matched { .. } => "matched",
                RowPlan::Invalid(_) => "invalid",
                RowPlan::Duplicate(_) => "duplicate",
            })
            .collect()
    }

    // trace: US-1907 AC5 (CR-051), KEPUTUSAN-1431, KEPUTUSAN-1433
    #[test]
    fn rows_are_matched_by_any_identifier_and_never_to_two_people() {
        let p = parsed(
            "Ani,ani@contoh.co.id,,1990-01-01,\n\
             Budi Baru,budi@contoh.co.id,,1990-01-01,\n\
             Citra,,081200000003,1991-02-02,\n\
             Dodi,dodi@contoh.co.id,081200000003,1990-01-01,\n\
             Eka,eka.lain@contoh.co.id,,1990-01-01,kry-5\n\
             Ani Lagi,,081299999999,1990-01-01,KRY-1\n",
        );
        let s = vec![
            stored(1, "Ani", Some("ani@contoh.co.id"), None, Some("KRY-1")),
            stored(3, "Citra Lama", None, Some("+6281200000003"), None),
            stored(5, "Eka", Some("eka@contoh.co.id"), None, Some("KRY-5")),
        ];
        let members: HashSet<Uuid> = [Uuid::from_u128(5)].into_iter().collect();
        let plan = plan(&p, &s, &members, true);
        // Dodi: email baru, nomor HP milik Citra tersimpan -> cocok Citra; tetapi Citra sudah diklaim baris 4 -> ganda.
        assert_eq!(
            kinds(&plan),
            [
                "matched",
                "new",
                "matched",
                "duplicate",
                "matched",
                "duplicate"
            ]
        );
        let RowPlan::Matched {
            differing,
            already_in_group,
            ..
        } = &plan.rows[2].plan
        else {
            panic!()
        };
        assert_eq!(differing, &["full_name", "birth_date"]);
        assert!(!already_in_group);
        let RowPlan::Matched {
            differing,
            already_in_group,
            id,
            ..
        } = &plan.rows[4].plan
        else {
            panic!()
        };
        assert_eq!(*id, Uuid::from_u128(5));
        assert_eq!(
            differing,
            &["email"],
            "nomor induk karyawan dibandingkan tanpa beda huruf"
        );
        assert!(already_in_group);
        assert_eq!(
            plan.counts,
            ImportCounts {
                rows: 6,
                new: 1,
                matched: 3,
                added_to_group: 3,
                invalid: 0,
                duplicate: 2
            }
        );
    }

    // trace: KEPUTUSAN-1433 (pengenal menunjuk dua peserta = galat baris tanpa efek)
    #[test]
    fn identifiers_pointing_to_two_people_reject_the_row() {
        let p = parsed("Ani,ani@contoh.co.id,081200000002,1990-01-01,\n");
        let s = vec![
            stored(1, "Ani", Some("ani@contoh.co.id"), None, None),
            stored(2, "Budi", None, Some("+6281200000002"), None),
        ];
        let plan = plan(&p, &s, &HashSet::new(), false);
        let RowPlan::Invalid(i) = &plan.rows[0].plan else {
            panic!()
        };
        assert_eq!(i[0].code, "matches_multiple");
        assert_eq!(plan.counts.invalid, 1);
        assert!(!plan.counts.has_effect());
    }

    // trace: KEPUTUSAN-1433 (tanpa grup tujuan, baris cocok dihitung "sudah terdaftar" tanpa perubahan)
    #[test]
    fn without_a_group_matched_rows_change_nothing() {
        let p = parsed("Ani,ani@contoh.co.id,,1990-01-01,\n");
        let s = vec![stored(1, "Ani", Some("ani@contoh.co.id"), None, None)];
        let plan = plan(&p, &s, &HashSet::new(), false);
        assert_eq!(plan.counts.matched, 1);
        assert_eq!(plan.counts.added_to_group, 0);
        assert!(!plan.counts.has_effect());
    }

    // trace: KEPUTUSAN-1423 pola (sidik berubah bila data tersimpan, keanggotaan, isi, atau grup berubah)
    #[test]
    fn preview_version_binds_content_group_and_stored_state() {
        let p = parsed("Ani,ani@contoh.co.id,,1990-01-01,\nBudi,budi@contoh.co.id,,1990-01-01,\n");
        let s = vec![stored(1, "Ani", Some("ani@contoh.co.id"), None, None)];
        let g = Some(Uuid::from_u128(9));
        let req = request_digest(g, b"isi");
        let base = preview_version(&req, &plan(&p, &s, &HashSet::new(), true));
        assert_eq!(base.len(), 64);
        assert_eq!(
            base,
            preview_version(&req, &plan(&p, &s, &HashSet::new(), true))
        );
        let mut s2 = s.clone();
        s2[0].version = 2;
        assert_ne!(
            base,
            preview_version(&req, &plan(&p, &s2, &HashSet::new(), true))
        );
        let members: HashSet<Uuid> = [Uuid::from_u128(1)].into_iter().collect();
        assert_ne!(base, preview_version(&req, &plan(&p, &s, &members, true)));
        assert_ne!(
            base,
            preview_version(&req, &plan(&p, &[], &HashSet::new(), true))
        );
        assert_ne!(
            base,
            preview_version(
                &request_digest(None, b"isi"),
                &plan(&p, &s, &HashSet::new(), true)
            )
        );
        assert_ne!(
            base,
            preview_version(
                &request_digest(g, b"isi2"),
                &plan(&p, &s, &HashSet::new(), true)
            )
        );
        assert!(parse_preview_version(&base).is_some());
        assert!(parse_preview_version(&base.to_uppercase()).is_none());
        assert!(parse_preview_version("abc").is_none());
    }

    // trace: US-1907 AC13 (`[USER]` owner AC13 = A 2026-12-16: tolak di bawah 18 tahun; tepat 18 tahun hari ini diterima)
    #[test]
    fn minors_are_rejected_by_the_single_age_rule() {
        assert_eq!(PARTICIPANT_MIN_AGE_YEARS, Some(18));
        // Hari ini 2026-12-08: lahir 2008-12-08 tepat 18 tahun.
        let p = parsed("Dewasa,a@contoh.co.id,,2008-12-08,\nRemaja,b@contoh.co.id,,2008-12-09,\n");
        let plan = plan(&p, &[], &HashSet::new(), false);
        assert_eq!(kinds(&plan), ["new", "invalid"]);
        let RowPlan::Invalid(i) = &plan.rows[1].plan else {
            panic!()
        };
        assert_eq!(
            i.as_slice(),
            [RowIssue {
                field: "birth_date",
                code: "underage",
                first_row: None
            }]
        );
    }

    // trace: TD-589 (alias header: label formulir "Nama lengkap", spasi dan huruf besar)
    #[test]
    fn form_labels_are_accepted_as_headers() {
        let text = "Nama Lengkap,Email,Nomor HP,Tanggal Lahir,Nomor Induk Karyawan\nAni,ani@contoh.co.id,,1990-01-01,\n";
        let p = parse(text.as_bytes(), &import_limits(), &import_rules(today())).unwrap();
        assert_eq!(p.counts.valid, 1);
        assert!(p.discarded_columns.is_empty());
    }

    // trace: US-1907 AC6, AC12 (baris galat tidak membawa isi; nama berawalan rumus ditolak)
    #[test]
    fn invalid_rows_carry_codes_only() {
        let p = parsed("=HYPERLINK(1),a@b.co,,1990-01-01,\n@Budi,+62812,0812,2099-01-01,-KRY\n");
        let plan = plan(&p, &[], &HashSet::new(), false);
        let all = format!("{plan:?}");
        assert!(!all.contains("HYPERLINK") && !all.contains("Budi"));
        let RowPlan::Invalid(i) = &plan.rows[1].plan else {
            panic!()
        };
        let fields: Vec<_> = i.iter().map(|x| (x.field, x.code)).collect();
        assert_eq!(
            fields,
            [
                ("full_name", "invalid_format"),
                ("email", "invalid_format"),
                ("phone", "invalid_format"),
                ("birth_date", "in_future"),
            ]
        );
    }
}
