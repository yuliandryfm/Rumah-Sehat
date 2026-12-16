//! Pengurai dan pemvalidasi daftar peserta korporat (US-1907 slice 1, T1 data karyawan; ADR-028 butir 6).
//!
//! Murni: menerima byte, mengembalikan baris atau galat bertipe. Tanpa I/O, database, jam, log, atau pesanan.
//!
//! **Data peserta nyata DIBLOKIR** sampai L-17 dijawab dan gate G-26 dipenuhi. Hanya data sintetis (ADR-019).
//! Crate ini belum boleh dipasang ke endpoint sebelum nilai PB-23 ditetapkan user.
//!
//! Aturan yang dipegang:
//! - Semua nilai yang belum diputuskan diberikan pemanggil dan TIDAK punya bawaan: batas (PB-23
//!   `[TIDAK DIKETAHUI]`), nama header, format tanggal, pemisah, batas umur (KEPUTUSAN-721).
//! - Galat dan `Debug` hanya memuat nomor baris, nomor kolom, field, dan kode alasan; tidak pernah isi sel (AC12).
//! - Seluruh berkas ditolak bila rusak, melebihi batas, atau header tidak dikenali (AC3). Jenis berkas dikenali dari
//!   isi: ZIP = XLSX (lembar pertama, dibaca calamine setelah arsip diperiksa dengan [`ArchiveLimits`], AC11), wadah
//!   OLE (XLS lama atau XLSX terkunci password) ditolak, selain itu CSV UTF-8. Baris XLSX melewati validasi yang sama
//!   dengan CSV; nomor baris XLSX = nomor baris lembar.
//! - Spasi putih (termasuk tab, CR, LF) di tepi nama dibuang; karakter kontrol di dalam nama menolak baris
//!   (KEPUTUSAN-774). Sesudah itu berlaku aturan nama pasien US-105 AC1a (KEPUTUSAN-775): awalan `=`, `+`, `@`
//!   menolak baris; awalan tanda hubung diterima sebagai teks dan dinetralkan saat ekspor lewat
//!   `csv_safe::cell` (AC6). Sebelum ekspor berisi nama dipasang: TD-142.
//! - Batas dari pemanggil punya plafon keras [`ceiling`] (TD-143): batas di atas plafon, atau umur minimum yang tidak
//!   lebih kecil dari umur maksimum, = [`FileError::InvalidRules`] sebelum byte apa pun dibaca.
//! - Batas usia anak (AC13, PT-77, L-08) diberikan pemanggil lewat [`Rules::min_age_years`]: `Some(n)` menolak baris
//!   yang umurnya di bawah `n` tahun ([`Reason::Underage`]); `None` = tidak diperiksa.
//! - Jebakan Excel (TD-589, TD-622): sel angka XLSX di kolom nomor HP atau tanggal lahir (nol depan atau `+` hilang,
//!   serial tanggal tanpa gaya tanggal) ditolak [`Reason::NumberCell`]; sel angka 16 digit atau lebih di kolom mana
//!   pun yang dibaca ditolak [`Reason::ImpreciseNumber`] karena Excel hanya menyimpan 15 digit bermakna. Keduanya
//!   meminta HR memformat kolom sebagai teks, bukan memperbaiki nilai diam-diam.
//! - Header dicocokkan setelah spasi putih tepi dibuang, huruf ASCII dikecilkan, dan setiap deret spasi putih atau
//!   garis bawah di dalamnya disamakan menjadi satu garis bawah (`Nomor HP` = `nomor_hp`).
//! - Duplikat dalam berkas memakai email, nomor HP, nomor induk karyawan (tanpa beda huruf), dan NIK. Pencocokan dengan
//!   peserta tersimpan di perusahaan yang sama (bagian kedua AC5, CR-051 KEPUTUSAN-1420/1433) diperiksa pemanggil.
//! - [`validate_entry`] memakai aturan field yang sama untuk satu peserta dari formulir menu Peserta (CR-051
//!   US-1918 AC4); tidak bergantung pada PB-23 karena bukan unggahan berkas.
//!
//! Byte masukan milik pemanggil dan tidak dinolkan di sini. Sel dipinjam dari masukan; hanya sel berkutip ganda
//! yang disalin.

mod entry;
mod fields;
mod parse;
mod scan;
mod xlsx;

pub use entry::{EMPLOYEE_NUMBER_MAX_CHARS, Entry, EntryInput, employee_number, validate_entry};
pub use parse::parse;

use crypto::{BlindIndex, Nik, NikBlindIndexKeyring};
use foundation::Sensitive;
use std::fmt;
use std::num::{NonZeroU16, NonZeroUsize};
use time::Date;

/// Plafon keras untuk nilai dari pemanggil (TD-143). Batas teknis pencegah salah konfigurasi (misalnya PB-23 yang diubah
/// Super Admin ke angka sangat besar), bukan angka bisnis: beberapa kali nilai yang dipakai backend (2 MiB, 2.000 baris,
/// 32 kolom, 1.024 byte per sel, umur 120 tahun; batas arsip KEPUTUSAN-1648).
pub mod ceiling {
    /// Ukuran berkas.
    pub const MAX_BYTES: usize = 8 * 1024 * 1024;
    /// Baris data.
    pub const MAX_ROWS: usize = 10_000;
    /// Kolom per baris.
    pub const MAX_COLUMNS: usize = 256;
    /// Byte per sel.
    pub const MAX_CELL_BYTES: usize = 4_096;
    /// Umur (tahun), untuk umur maksimum maupun minimum.
    pub const MAX_AGE_YEARS: u16 = 150;
    /// Entri arsip XLSX.
    pub const MAX_ENTRIES: usize = 1_024;
    /// Byte terurai seluruh arsip, juga plafon setiap batas byte arsip lainnya.
    pub const MAX_UNPACKED_BYTES: usize = 64 * 1024 * 1024;
    /// Rasio kompresi.
    pub const MAX_RATIO: usize = 1_000;
    /// Nilai atribut `styles.xml`.
    pub const MAX_STYLE_ATTRIBUTE_BYTES: usize = 4_096;
    /// Rekaman gaya per jenis.
    pub const MAX_STYLE_RECORDS: usize = 16_384;
}

/// Batas sumber daya; semuanya wajib diisi pemanggil (PB-23). Sengaja tanpa `Default`. Setiap nilai dibatasi
/// [`ceiling`].
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Ukuran berkas (byte), termasuk BOM.
    pub max_bytes: NonZeroUsize,
    /// Jumlah baris data yang tidak kosong.
    pub max_rows: NonZeroUsize,
    /// Jumlah kolom per baris, termasuk yang dibuang.
    pub max_columns: NonZeroUsize,
    /// Panjang satu sel (CSV: byte UTF-8 di berkas, kutip yang digandakan dihitung dua; XLSX: byte UTF-8 teks sel).
    pub max_cell_bytes: NonZeroUsize,
    /// Batas arsip XLSX, diperiksa sebelum isi diurai (AC11).
    pub archive: ArchiveLimits,
}

/// Batas arsip ZIP berkas XLSX (US-1907 AC11); diisi pemanggil, tanpa `Default`.
#[derive(Debug, Clone, Copy)]
pub struct ArchiveLimits {
    /// Jumlah entri di direktori pusat ZIP.
    pub max_entries: NonZeroUsize,
    /// Total byte setelah semua entri diurai (zip bomb); dihitung dari hasil urai nyata, bukan klaim header.
    pub max_unpacked_bytes: NonZeroUsize,
    /// Rasio byte terurai per byte terkompresi, per entri dan untuk seluruh arsip terhadap ukuran berkas; hanya bila
    /// terurai 64 KiB atau lebih.
    pub max_ratio: NonZeroUsize,
    /// Byte terurai satu entri (termasuk lembar), selain dua bagian di bawah.
    pub max_entry_bytes: NonZeroUsize,
    /// Byte terurai `sharedStrings.xml` (dimuat utuh ke memori saat buku kerja dibuka).
    pub max_shared_strings_bytes: NonZeroUsize,
    /// Byte terurai `styles.xml`.
    pub max_styles_bytes: NonZeroUsize,
    /// Nilai atribut terpanjang di `styles.xml` (kode format angka, nama font, dan lainnya).
    pub max_style_attribute_bytes: NonZeroUsize,
    /// Jumlah paling banyak setiap jenis rekaman gaya: `xf`, `numFmt`, `font`, `fill`, `border`.
    pub max_style_records: NonZeroUsize,
    /// Perkiraan atas byte yang disalin calamine untuk gaya: `jumlah xf x (bentang font + fill + border terpanjang +
    /// atribut terpanjang)`.
    pub max_style_copy_bytes: NonZeroUsize,
    /// Total byte teks sel yang disimpan dari lembar (teks bersama dapat dirujuk banyak sel).
    pub max_cell_text_bytes: NonZeroUsize,
}

/// Nama header yang diterima per field; dicocokkan setelah spasi tepi dibuang, tanpa membedakan huruf besar ASCII.
#[derive(Debug, Clone, Copy)]
pub struct HeaderNames<'a> {
    pub name: &'a [&'a str],
    pub email: &'a [&'a str],
    pub phone: &'a [&'a str],
    pub birth_date: &'a [&'a str],
    pub nik: &'a [&'a str],
    /// Nomor induk karyawan (opsional, KEPUTUSAN-1429; CR-051 US-1907 AC15).
    pub employee_number: &'a [&'a str],
}

/// Pemisah kolom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    Comma,
    Semicolon,
}

/// Format tanggal lahir; satu format per pemanggilan supaya tidak ada tanggal yang dapat dibaca dua arah.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateFormat {
    /// `YYYY-MM-DD`.
    YearMonthDay,
    /// `DD/MM/YYYY`.
    DayMonthYear,
}

/// Kebijakan NIK paket (ADR-028 butir 5).
#[derive(Debug, Clone, Copy)]
pub enum NikPolicy<'a> {
    /// Paket tidak mewajibkan NIK: kolom NIK dibuang seperti kolom di luar skema.
    Discard,
    /// Paket mewajibkan NIK; kunci dipakai untuk duplikat dan blind index.
    Required(&'a NikBlindIndexKeyring),
}

/// Aturan penguraian, semuanya dari pemanggil.
#[derive(Debug, Clone, Copy)]
pub struct Rules<'a> {
    pub headers: HeaderNames<'a>,
    /// Pemisah yang diterima; dicoba berurutan sampai header dikenali.
    pub delimiters: &'a [Delimiter],
    pub date_format: DateFormat,
    /// Tanggal "hari ini" untuk aturan masa depan.
    pub today: Date,
    /// Umur maksimum; `None` = tidak diperiksa.
    pub max_age_years: Option<NonZeroU16>,
    /// Umur minimum (batas usia anak, US-1907 AC13, PT-77): baris yang umurnya di bawah ini ditolak
    /// [`Reason::Underage`]; `None` = tidak diperiksa. Harus lebih kecil dari `max_age_years` bila keduanya ada.
    pub min_age_years: Option<NonZeroU16>,
    pub nik: NikPolicy<'a>,
}

/// Field yang disebut galat baris.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// Baris secara utuh (jumlah kolom).
    Row,
    Name,
    /// Email dan nomor HP sama-sama kosong.
    Contact,
    Email,
    Phone,
    BirthDate,
    Nik,
    /// Nomor induk karyawan (KEPUTUSAN-1429; formulir menu Peserta dan kolom impor CR-051 US-1907 AC15).
    EmployeeNumber,
}

/// Kode alasan galat baris (AC4, AC5, AC12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Required,
    InvalidFormat,
    /// Nama lebih dari 100 karakter (KEPUTUSAN-775).
    TooLong,
    /// Tab, baris baru, atau karakter kontrol lain di dalam nama (KEPUTUSAN-774).
    ControlCharacter,
    /// Tanggal lahir di masa depan.
    InFuture,
    /// Tanggal lahir melewati umur maksimum dari pemanggil.
    TooOld,
    /// Umur di bawah umur minimum dari pemanggil (batas usia anak, US-1907 AC13).
    Underage,
    /// XLSX: sel angka di kolom nomor HP atau tanggal lahir (nol depan atau `+` hilang, serial tanggal tanpa gaya
    /// tanggal); kolom harus berformat teks atau tanggal (TD-589).
    NumberCell,
    /// XLSX: sel angka 16 digit atau lebih; Excel hanya menyimpan 15 digit bermakna sehingga nilainya tidak dapat
    /// dipercaya (TD-622).
    ImpreciseNumber,
    /// Jumlah kolom berbeda dari header.
    ColumnCount,
    /// Sama dengan baris sebelumnya di berkas ini.
    Duplicate {
        first_row: usize,
    },
}

impl Reason {
    /// Kode stabil untuk respons.
    pub fn code(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::InvalidFormat => "invalid_format",
            Self::TooLong => "too_long",
            Self::ControlCharacter => "control_character",
            Self::InFuture => "in_future",
            Self::TooOld => "too_old",
            Self::Underage => "underage",
            Self::NumberCell => "number_cell",
            Self::ImpreciseNumber => "number_precision",
            Self::ColumnCount => "column_count",
            Self::Duplicate { .. } => "duplicate",
        }
    }
}

/// Satu galat baris, tanpa isi sel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Issue {
    pub field: Field,
    pub reason: Reason,
}

/// Peserta sah. `Debug` tersamar; sengaja tanpa `Serialize` dan `Clone`.
#[derive(Debug)]
pub struct Participant {
    pub name: Sensitive<String>,
    /// Huruf kecil.
    pub email: Option<Sensitive<String>>,
    /// `+62...`.
    pub phone: Option<Sensitive<String>>,
    pub birth_date: Sensitive<Date>,
    pub nik: Option<ParticipantNik>,
    /// Nomor induk karyawan setelah dipangkas (KEPUTUSAN-1429), bila kolomnya ada dan terisi.
    pub employee_number: Option<Sensitive<String>>,
}

/// NIK peserta dan blind index versi kunci terbaru.
#[derive(Debug)]
pub struct ParticipantNik {
    pub nik: Nik,
    pub blind_index: BlindIndex,
}

/// Hasil satu baris.
#[derive(Debug)]
pub enum Outcome {
    Valid(Box<Participant>),
    /// Galat field; dapat memuat galat ganda juga.
    Invalid(Vec<Issue>),
    /// Semua galatnya ganda.
    Duplicate(Vec<Issue>),
}

/// Satu baris data.
#[derive(Debug)]
pub struct Row {
    /// CSV: nomor record di berkas (bukan baris fisik: sel berkutip dapat memuat baris baru), header = 1, record
    /// kosong ikut dihitung. XLSX: nomor baris lembar (header = baris 1).
    pub number: usize,
    pub outcome: Outcome,
}

/// Jumlah per hasil (E-18 hanya mencatat jumlah).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub valid: usize,
    pub invalid: usize,
    pub duplicate: usize,
}

/// Hasil berkas yang diterima.
#[derive(Debug)]
pub struct ParsedUpload {
    pub rows: Vec<Row>,
    pub counts: Counts,
    /// Nomor kolom (mulai 1) yang dibuang karena di luar skema (AC10); tanpa teks header.
    pub discarded_columns: Vec<usize>,
    /// Kolom NIK ada padahal paket tidak mewajibkannya.
    pub nik_discarded: bool,
}

/// Galat seluruh berkas (AC3), tanpa isi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    /// Aturan pemanggil tidak sah (nama header kosong atau dipakai dua kali, tanpa pemisah, batas di atas [`ceiling`],
    /// atau umur minimum tidak lebih kecil dari umur maksimum).
    InvalidRules,
    TooLarge,
    Empty,
    /// ZIP atau XLSX rusak, atau isi lembar tidak wajar (posisi sel ganda atau mundur, tanpa lembar).
    XlsxMalformed,
    /// ZIP yang bukan buku kerja XLSX (XLSB, ODS, dokumen Office lain), entri terenkripsi, atau metode kompresi selain
    /// stored/deflate.
    XlsxUnsupported,
    /// Buku kerja bermakro (XLSM, XLTM, XLAM, atau `vbaProject.bin`).
    XlsxMacro,
    /// Melebihi [`ArchiveLimits`]: jumlah entri, byte terurai (total, per entri, teks bersama, gaya), rasio kompresi,
    /// entri tumpang, batas gaya, atau total teks sel.
    ArchiveLimit,
    /// Bagian XML memuat DTD atau deklarasi entitas.
    XmlDtd,
    /// Wadah OLE: XLS lama, atau XLSX terkunci password (dienkripsi di dalam wadah OLE).
    OleContainer,
    /// Bukan UTF-8.
    InvalidEncoding,
    /// Memuat byte NUL.
    NulByte,
    /// Kutip atau akhir baris tidak sah.
    Malformed {
        row: usize,
    },
    CellTooLong {
        row: usize,
    },
    TooManyColumns {
        row: usize,
    },
    TooManyRows,
    HeaderNotRecognized,
    DuplicateHeader(Field),
    /// Hanya header, atau semua baris kosong.
    NoRows,
    /// Blind index gagal dihitung.
    NikIndex,
}

impl FileError {
    /// Kode stabil untuk respons.
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRules => "invalid_rules",
            Self::TooLarge => "too_large",
            Self::Empty => "empty",
            Self::XlsxMalformed => "xlsx_malformed",
            Self::XlsxUnsupported => "xlsx_unsupported",
            Self::XlsxMacro => "xlsx_macro",
            Self::ArchiveLimit => "archive_limit",
            Self::XmlDtd => "xml_dtd",
            Self::OleContainer => "ole_container",
            Self::InvalidEncoding => "invalid_encoding",
            Self::NulByte => "nul_byte",
            Self::Malformed { .. } => "malformed",
            Self::CellTooLong { .. } => "cell_too_long",
            Self::TooManyColumns { .. } => "too_many_columns",
            Self::TooManyRows => "too_many_rows",
            Self::HeaderNotRecognized => "header_not_recognized",
            Self::DuplicateHeader(_) => "duplicate_header",
            Self::NoRows => "no_rows",
            Self::NikIndex => "nik_index",
        }
    }
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for FileError {}
