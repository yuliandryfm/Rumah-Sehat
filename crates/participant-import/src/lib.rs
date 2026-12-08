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
//! - Seluruh berkas ditolak bila rusak, melebihi batas, atau header tidak dikenali (AC3). XLSX dikenali dari isi
//!   dan ditolak eksplisit (KEPUTUSAN-720).
//! - Spasi putih (termasuk tab, CR, LF) di tepi nama dibuang; karakter kontrol di dalam nama menolak baris
//!   (KEPUTUSAN-774). Sesudah itu berlaku aturan nama pasien US-105 AC1a (KEPUTUSAN-775): awalan `=`, `+`, `@`
//!   menolak baris; awalan tanda hubung diterima sebagai teks dan dinetralkan saat ekspor lewat
//!   `csv_safe::cell` (AC6). Sebelum ekspor berisi nama dipasang: TD-142.
//! - Batas dari pemanggil tidak punya plafon keras di sini (TD-143).
//! - Batas usia anak (AC13) TIDAK diperiksa: `[TIDAK DIKETAHUI]` (PT-77, L-08). Pemanggil wajib memutuskannya
//!   sebelum mengimpor.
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

pub use entry::{EMPLOYEE_NUMBER_MAX_CHARS, Entry, EntryInput, employee_number, validate_entry};
pub use parse::parse;

use crypto::{BlindIndex, Nik, NikBlindIndexKeyring};
use foundation::Sensitive;
use std::fmt;
use std::num::{NonZeroU16, NonZeroUsize};
use time::Date;

/// Batas sumber daya; semuanya wajib diisi pemanggil (PB-23). Sengaja tanpa `Default`.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Ukuran berkas (byte), termasuk BOM.
    pub max_bytes: NonZeroUsize,
    /// Jumlah baris data yang tidak kosong.
    pub max_rows: NonZeroUsize,
    /// Jumlah kolom per baris, termasuk yang dibuang.
    pub max_columns: NonZeroUsize,
    /// Panjang satu sel (byte UTF-8 di berkas; kutip yang digandakan dihitung dua).
    pub max_cell_bytes: NonZeroUsize,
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
    /// Nomor record di berkas (bukan baris fisik: sel berkutip dapat memuat baris baru), header = 1, record kosong
    /// ikut dihitung.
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
    /// Aturan pemanggil tidak sah (nama header kosong atau dipakai dua kali, tanpa pemisah).
    InvalidRules,
    TooLarge,
    Empty,
    /// Arsip ZIP (XLSX, XLSM, atau lain): belum didukung (KEPUTUSAN-720).
    XlsxNotSupported,
    /// Wadah OLE.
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
            Self::XlsxNotSupported => "xlsx_not_supported",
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
