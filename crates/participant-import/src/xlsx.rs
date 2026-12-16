//! Pembaca XLSX lembar pertama (US-1907 AC1, AC3, AC11; persetujuan user "excel A": calamine).
//!
//! Dua tahap, keduanya di memori tanpa I/O berkas:
//! 1. [`inspect`]: arsip ZIP diperiksa dengan crate `zip` (versi yang sama dengan yang dipakai calamine) SEBELUM
//!    calamine membuka berkas. Setiap entri benar-benar diurai dengan batas, bukan hanya ukuran yang diklaim header,
//!    sehingga jumlah entri, total byte terurai (zip bomb), dan rasio kompresi terbatas. Entri terenkripsi, metode
//!    kompresi selain stored/deflate, DTD atau deklarasi entitas (UTF-8 dan UTF-16), makro (`vbaProject.bin`, tipe
//!    konten `macroEnabled`), dan paket selain buku kerja XLSX (XLSB, ODS, DOCX) ditolak. `styles.xml` dan
//!    `sharedStrings.xml` (dimuat utuh saat buku kerja dibuka) punya batas ukuran sendiri, dan `styles.xml` dipindai
//!    terhadap amplifikasi salinan gaya ([`check_styles`]). Karena calamine membaca entri yang sama dari byte yang sama,
//!    semua yang diurai calamine sesudahnya tunduk pada batas ini.
//! 2. [`read`]: calamine membaca lembar pertama (urutan buku kerja) sel demi sel. Sel rumus memberi nilai tersimpan
//!    (`<v>`), rumus tidak dievaluasi. Tanggal Excel (serial bergaya tanggal, sistem 1900 atau 1904, dan sel `t="d"`)
//!    diubah ke teks dengan format tanggal pemanggil; angka ditulis tanpa notasi ilmiah. Sesudah itu baris melewati
//!    validasi yang sama dengan CSV. Nomor baris = nomor baris lembar (baris 1 = header).
//!
//! Galat calamine dan zip tidak pernah diteruskan: isinya dapat memuat teks dari berkas. Hanya [`FileError`] tanpa isi.

use crate::{DateFormat, FileError, Limits};
use calamine::{DataRef, Reader as _, Xlsx};
use std::borrow::Cow;
use std::io::{Cursor, Read};
use zip::{CompressionMethod, ZipArchive};

/// Rasio kompresi hanya diperiksa untuk entri yang terurai sedikitnya sebesar ini; entri kecil wajar berasio tinggi.
const RATIO_FLOOR_BYTES: usize = 64 * 1024;

/// Angka bulat sebesar ini (16 digit) atau lebih tidak dapat dipercaya: Excel menyimpan paling banyak 15 digit bermakna,
/// sehingga digit ke-16 dan seterusnya sudah diganti nol saat diketik (TD-622). Di bawahnya f64 tepat.
const PRECISE_NUMBER_LIMIT: f64 = 1e15;

/// Asal teks sel, untuk jebakan format Excel (TD-589, TD-622). CSV selalu [`CellKind::Text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CellKind {
    /// Teks, tanggal bergaya tanggal (sudah diubah ke format pemanggil), boolean, atau galat.
    #[default]
    Text,
    /// Sel angka (termasuk serial tanggal tanpa gaya tanggal) di bawah [`PRECISE_NUMBER_LIMIT`].
    Number,
    /// Sel angka 16 digit atau lebih (atau bukan angka hingga).
    ImpreciseNumber,
}

/// Satu baris data lembar: nomor baris lembar, teks sel, dan asal setiap sel (panjang sama).
pub(crate) struct SheetRow {
    pub(crate) number: usize,
    pub(crate) cells: Vec<Cow<'static, str>>,
    pub(crate) kinds: Vec<CellKind>,
}

/// Lembar yang sudah dibaca: header (baris 1) dan baris data tidak kosong beserta nomor baris lembarnya.
pub(crate) struct Sheet {
    pub(crate) header: Vec<Cow<'static, str>>,
    pub(crate) rows: Vec<SheetRow>,
}

/// ZIP dikenali dari isi (tanda tangan header lokal, arsip kosong, atau arsip berbentang).
pub(crate) fn is_zip(bytes: &[u8]) -> bool {
    let zip: [&[u8]; 3] = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];
    zip.iter().any(|m| bytes.starts_with(m))
}

/// Memeriksa arsip lalu membaca lembar pertama.
pub(crate) fn read(
    bytes: &[u8],
    limits: &Limits,
    date_format: DateFormat,
) -> Result<Sheet, FileError> {
    inspect(bytes, limits)?;
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| FileError::XlsxMalformed)?;
    let first = book
        .sheet_names()
        .into_iter()
        .next()
        .ok_or(FileError::XlsxMalformed)?;
    let mut cells = book
        .worksheet_cells_reader(&first)
        .map_err(|_| FileError::XlsxMalformed)?;
    let mut sheet = Sheet {
        header: Vec::new(),
        rows: Vec::new(),
    };
    let mut last: Option<(u32, u32)> = None;
    let mut text_bytes: usize = 0;
    while let Some(cell) = cells.next_cell().map_err(|_| FileError::XlsxMalformed)? {
        let pos = cell.get_position();
        // Urutan baris lalu kolom wajib naik ketat; posisi ganda atau mundur = berkas tidak wajar.
        if last.is_some_and(|l| pos <= l) {
            return Err(FileError::XlsxMalformed);
        }
        last = Some(pos);
        let Some((text, kind)) = text_of(cell.get_value(), date_format) else {
            continue;
        };
        let row = usize::try_from(pos.0)
            .ok()
            .and_then(|r| r.checked_add(1))
            .ok_or(FileError::XlsxMalformed)?;
        let column = usize::try_from(pos.1).map_err(|_| FileError::XlsxMalformed)?;
        if column >= limits.max_columns.get() {
            return Err(FileError::TooManyColumns { row });
        }
        if text.len() > limits.max_cell_bytes.get() {
            return Err(FileError::CellTooLong { row });
        }
        text_bytes = text_bytes.saturating_add(text.len());
        if text_bytes > limits.archive.max_cell_text_bytes.get() {
            return Err(FileError::ArchiveLimit);
        }
        if row == 1 {
            put(&mut sheet.header, column, Cow::Owned(text));
            continue;
        }
        if sheet.rows.last().is_none_or(|r| r.number != row) {
            if sheet.rows.len() >= limits.max_rows.get() {
                return Err(FileError::TooManyRows);
            }
            sheet.rows.push(SheetRow {
                number: row,
                cells: Vec::new(),
                kinds: Vec::new(),
            });
        }
        let Some(target) = sheet.rows.last_mut() else {
            return Err(FileError::XlsxMalformed);
        };
        put(&mut target.cells, column, Cow::Owned(text));
        put(&mut target.kinds, column, kind);
    }
    // Baris data dilebarkan ke lebar header supaya sel kosong di ujung tidak dianggap kolom kurang; sel berisi di luar
    // header tetap membuat baris lebih lebar dan ditandai jumlah kolom (sama dengan CSV).
    let width = sheet.header.len();
    for r in &mut sheet.rows {
        if r.cells.len() < width {
            r.cells.resize(width, Cow::Borrowed(""));
        }
        r.kinds.resize(r.cells.len(), CellKind::Text);
    }
    Ok(sheet)
}

/// Menaruh `value` di kolom `column`, melebarkan dengan nilai bawaan bila perlu.
fn put<T: Clone + Default>(target: &mut Vec<T>, column: usize, value: T) {
    if target.len() <= column {
        target.resize(column + 1, T::default());
    }
    if let Some(slot) = target.get_mut(column) {
        *slot = value;
    }
}

/// Asal sel angka: di bawah [`PRECISE_NUMBER_LIMIT`] = [`CellKind::Number`].
fn number_kind(f: f64) -> CellKind {
    if f.is_finite() && f.abs() < PRECISE_NUMBER_LIMIT {
        CellKind::Number
    } else {
        CellKind::ImpreciseNumber
    }
}

/// Teks dan asal sel; `None` untuk sel kosong.
fn text_of(value: &DataRef<'_>, date_format: DateFormat) -> Option<(String, CellKind)> {
    let (text, kind) = match value {
        DataRef::Empty => return None,
        DataRef::String(s) => (s.clone(), CellKind::Text),
        DataRef::SharedString(s) => ((*s).to_owned(), CellKind::Text),
        DataRef::Int(i) => {
            let kind = if i.unsigned_abs() < 1_000_000_000_000_000 {
                CellKind::Number
            } else {
                CellKind::ImpreciseNumber
            };
            (i.to_string(), kind)
        }
        DataRef::Float(f) => (number(*f), number_kind(*f)),
        DataRef::Bool(b) => (if *b { "TRUE" } else { "FALSE" }.to_owned(), CellKind::Text),
        DataRef::DateTime(d) if d.is_datetime() => {
            let (year, month, day, ..) = d.to_ymd_hms_milli();
            (date_text(year, month, day, date_format), CellKind::Text)
        }
        DataRef::DateTime(d) => (number(d.as_f64()), number_kind(d.as_f64())),
        DataRef::DateTimeIso(s) => (
            iso_date(s, date_format).unwrap_or_else(|| s.clone()),
            CellKind::Text,
        ),
        DataRef::DurationIso(s) => (s.clone(), CellKind::Text),
        DataRef::Error(e) => (e.to_string(), CellKind::Text),
    };
    // Sel berisi spasi putih saja sama dengan kosong (CSV: baris kosong tidak dihitung).
    (!text.trim().is_empty()).then_some((text, kind))
}

/// Angka tanpa notasi ilmiah: `Display` f64 Rust tidak pernah memakai eksponen. Bilangan bulat tanpa `.0`.
fn number(f: f64) -> String {
    if f == 0.0 {
        "0".to_owned()
    } else if f.is_finite() && f.fract() == 0.0 {
        format!("{f:.0}")
    } else {
        format!("{f}")
    }
}

fn date_text(year: u16, month: u8, day: u8, format: DateFormat) -> String {
    match format {
        DateFormat::YearMonthDay => format!("{year:04}-{month:02}-{day:02}"),
        DateFormat::DayMonthYear => format!("{day:02}/{month:02}/{year:04}"),
    }
}

/// Bagian tanggal dari sel `t="d"` (`YYYY-MM-DD`, boleh diikuti `T` atau spasi dan waktu).
fn iso_date(s: &str, format: DateFormat) -> Option<String> {
    let b = s.as_bytes();
    let date = b.get(..10)?;
    let shape = date.iter().enumerate().all(|(i, c)| {
        if i == 4 || i == 7 {
            *c == b'-'
        } else {
            c.is_ascii_digit()
        }
    });
    let tail_ok = matches!(b.get(10), None | Some(b'T' | b' '));
    if !shape || !tail_ok {
        return None;
    }
    let year = s.get(0..4)?.parse().ok()?;
    let month = s.get(5..7)?.parse().ok()?;
    let day = s.get(8..10)?.parse().ok()?;
    Some(date_text(year, month, day, format))
}

/// Pemeriksaan arsip sebelum calamine (AC11).
fn inspect(bytes: &[u8], limits: &Limits) -> Result<(), FileError> {
    let archive = &limits.archive;
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| FileError::XlsxMalformed)?;
    if zip.len() > archive.max_entries.get() {
        return Err(FileError::ArchiveLimit);
    }
    let mut total: usize = 0;
    let mut compressed_total: usize = 0;
    let mut content_types: Option<Vec<u8>> = None;
    for i in 0..zip.len() {
        {
            let raw = zip.by_index_raw(i).map_err(|_| FileError::XlsxMalformed)?;
            if raw.encrypted()
                || !matches!(
                    raw.compression(),
                    CompressionMethod::Stored | CompressionMethod::Deflated
                )
            {
                return Err(FileError::XlsxUnsupported);
            }
            if raw
                .name_raw()
                .to_ascii_lowercase()
                .ends_with(b"vbaproject.bin")
            {
                return Err(FileError::XlsxMacro);
            }
        }
        let mut entry = zip.by_index(i).map_err(|_| FileError::XlsxMalformed)?;
        // Ukuran terkompresi dari header membatasi byte yang dibaca pengurai, tetapi dikendalikan pengirim: entri yang
        // saling tumpang (beberapa entri menunjuk data yang sama) dikenali dari jumlahnya yang melebihi ukuran berkas.
        let compressed = usize::try_from(entry.compressed_size())
            .unwrap_or(usize::MAX)
            .min(bytes.len())
            .max(1);
        compressed_total = compressed_total.saturating_add(compressed);
        if compressed_total > bytes.len() {
            return Err(FileError::ArchiveLimit);
        }
        let name = entry.name_raw().to_ascii_lowercase();
        let is_content_types = name == b"[content_types].xml";
        // Bagian yang dibaca calamine saat membuka buku kerja dicari dengan akhiran nama tanpa beda huruf, sama dengan
        // pencarian calamine (`{folder buku kerja}styles.xml`), sehingga memindahkan folder tidak melewati batas.
        let is_styles = name.ends_with(b"styles.xml");
        let entry_cap = if is_styles {
            archive.max_styles_bytes.get()
        } else if name.ends_with(b"sharedstrings.xml") {
            archive.max_shared_strings_bytes.get()
        } else {
            archive.max_entry_bytes.get()
        };
        let room = archive
            .max_unpacked_bytes
            .get()
            .saturating_sub(total)
            .min(entry_cap);
        let mut data = Vec::new();
        // Satu byte lebih dari sisa jatah: bila terbaca, batas terlampaui tanpa mengurai sisanya.
        let cap = u64::try_from(room).unwrap_or(u64::MAX).saturating_add(1);
        (&mut entry)
            .take(cap)
            .read_to_end(&mut data)
            .map_err(|_| FileError::XlsxMalformed)?;
        if data.len() > room {
            return Err(FileError::ArchiveLimit);
        }
        total = total.saturating_add(data.len());
        if data.len() >= RATIO_FLOOR_BYTES && data.len() / compressed > archive.max_ratio.get() {
            return Err(FileError::ArchiveLimit);
        }
        if declares_dtd(&data) {
            return Err(FileError::XmlDtd);
        }
        if is_styles {
            check_styles(&data, archive)?;
        }
        if is_content_types {
            content_types = Some(data);
        }
    }
    if total >= RATIO_FLOOR_BYTES && total / bytes.len().max(1) > archive.max_ratio.get() {
        return Err(FileError::ArchiveLimit);
    }
    let types = content_types.ok_or(FileError::XlsxUnsupported)?;
    let has = |needle: &[u8]| contains_ci(&types, needle);
    if has(b"sheet.binary") {
        return Err(FileError::XlsxUnsupported);
    }
    if has(b"macroenabled") {
        return Err(FileError::XlsxMacro);
    }
    if !has(b"spreadsheetml.sheet.main+xml") && !has(b"spreadsheetml.template.main+xml") {
        return Err(FileError::XlsxUnsupported);
    }
    Ok(())
}

/// Rekaman gaya yang disalin calamine per `<xf>` (font, fill, border) dan yang dihitung.
#[derive(Clone, Copy)]
enum StyleTag {
    Xf,
    NumFmt,
    Font,
    Fill,
    Border,
}

/// Amplifikasi memori `styles.xml` (calamine `read_styles`, dipanggil setiap kali buku kerja dibuka): untuk setiap
/// `<xf>` di `cellXfs` calamine menyalin kode format angka, font, fill, dan border yang dirujuk. Berkas kecil dengan
/// banyak `<xf>` yang merujuk rekaman besar dapat menghabiskan memori proses (abort, bukan panik). Pemindaian byte ini
/// menolak sebelum calamine dipanggil: nilai atribut terpanjang, jumlah setiap jenis rekaman, dan perkiraan atas byte
/// salinan `jumlah xf x (font + fill + border + atribut terpanjang)` berdasarkan bentang XML terpanjang tiap jenis.
/// Nama tag dicocokkan pada nama lokal (awalan namespace dibuang), sama dengan calamine. Konservatif: tag di dalam
/// komentar atau CDATA ikut terhitung.
fn check_styles(data: &[u8], archive: &crate::ArchiveLimits) -> Result<(), FileError> {
    // UTF-16 (atau pengodean lain yang memuat NUL) akan membuat pemindaian byte buta; ditolak.
    if data.contains(&0) {
        return Err(FileError::XlsxMalformed);
    }
    let mut counts = [0usize; 5];
    let mut open: [Option<usize>; 3] = [None; 3];
    let mut longest = [0usize; 3];
    let mut longest_attr = 0usize;
    let mut i = 0;
    while let Some(off) = data
        .get(i..)
        .and_then(|rest| rest.iter().position(|b| *b == b'<'))
    {
        let start = i + off;
        let mut j = start + 1;
        let closing = data.get(j) == Some(&b'/');
        if closing {
            j += 1;
        }
        if matches!(data.get(j), Some(b'?' | b'!')) {
            i = j;
            continue;
        }
        let name_start = j;
        while data
            .get(j)
            .is_some_and(|c| !(c.is_ascii_whitespace() || *c == b'>' || *c == b'/'))
        {
            j += 1;
        }
        let name = data.get(name_start..j).unwrap_or_default();
        let local = name.rsplit(|c| *c == b':').next().unwrap_or(name);
        let mut self_closing = false;
        loop {
            match data.get(j) {
                None => return Err(FileError::XlsxMalformed),
                Some(b'>') => {
                    j += 1;
                    break;
                }
                Some(q @ (b'"' | b'\'')) => {
                    let value_start = j + 1;
                    let len = data
                        .get(value_start..)
                        .and_then(|rest| rest.iter().position(|b| b == q))
                        .ok_or(FileError::XlsxMalformed)?;
                    longest_attr = longest_attr.max(len);
                    if len > archive.max_style_attribute_bytes.get() {
                        return Err(FileError::ArchiveLimit);
                    }
                    j = value_start + len + 1;
                }
                Some(b'/') => {
                    self_closing = data.get(j + 1) == Some(&b'>');
                    j += 1;
                }
                Some(_) => j += 1,
            }
        }
        let tag = match local {
            b"xf" => Some(StyleTag::Xf),
            b"numFmt" => Some(StyleTag::NumFmt),
            b"font" => Some(StyleTag::Font),
            b"fill" => Some(StyleTag::Fill),
            b"border" => Some(StyleTag::Border),
            _ => None,
        };
        if let Some(tag) = tag {
            let copied = match tag {
                StyleTag::Font => Some(0),
                StyleTag::Fill => Some(1),
                StyleTag::Border => Some(2),
                StyleTag::Xf | StyleTag::NumFmt => None,
            };
            if closing {
                if let Some(k) = copied
                    && let (Some(slot), Some(max)) = (open.get_mut(k), longest.get_mut(k))
                    && let Some(s) = slot.take()
                {
                    *max = (*max).max(j - s);
                }
            } else {
                if let Some(c) = counts.get_mut(tag as usize) {
                    *c += 1;
                    if *c > archive.max_style_records.get() {
                        return Err(FileError::ArchiveLimit);
                    }
                }
                if let Some(k) = copied {
                    if self_closing {
                        if let Some(max) = longest.get_mut(k) {
                            *max = (*max).max(j - start);
                        }
                    } else if let Some(slot) = open.get_mut(k) {
                        // Bersarang: awal terluar dipertahankan (bentang terpanjang).
                        slot.get_or_insert(start);
                    }
                }
            }
        }
        i = j;
    }
    // Rekaman yang tidak ditutup dibaca calamine sampai akhir bagian.
    for (slot, max) in open.iter().zip(longest.iter_mut()) {
        if let Some(s) = slot {
            *max = (*max).max(data.len() - s);
        }
    }
    let per_xf = longest.iter().sum::<usize>().saturating_add(longest_attr);
    let xf = counts.first().copied().unwrap_or(0);
    if xf.saturating_mul(per_xf) > archive.max_style_copy_bytes.get() {
        return Err(FileError::ArchiveLimit);
    }
    Ok(())
}

/// `<!DOCTYPE` atau `<!ENTITY` dalam UTF-8 (dan pengodean yang ASCII-nya sama) atau UTF-16 LE/BE, tanpa beda huruf.
fn declares_dtd(data: &[u8]) -> bool {
    [&b"<!doctype"[..], b"<!entity"].iter().any(|word| {
        let le: Vec<u8> = word.iter().flat_map(|c| [*c, 0]).collect();
        let be: Vec<u8> = word.iter().flat_map(|c| [0, *c]).collect();
        contains_ci(data, word) || contains_ci(data, &le) || contains_ci(data, &be)
    })
}

/// Pencarian sub-urutan tanpa beda huruf ASCII; kandidat hanya di posisi byte pertama yang cocok.
fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    let Some(first) = needle.first() else {
        return true;
    };
    hay.windows(needle.len()).any(|w| {
        w.first().is_some_and(|c| c.eq_ignore_ascii_case(first))
            && w.iter().zip(needle).all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_never_use_scientific_notation() {
        assert_eq!(number(3_201_234_567_890_123.0), "3201234567890123");
        assert_eq!(number(81_234_567_890.0), "81234567890");
        assert_eq!(number(1e21), "1000000000000000000000");
        assert_eq!(number(0.000_000_1), "0.0000001");
        assert_eq!(number(-0.0), "0");
        assert_eq!(number(12.5), "12.5");
    }

    // trace: TD-622 (angka 16 digit atau lebih tidak dapat dipercaya)
    #[test]
    fn numbers_from_sixteen_digits_are_imprecise() {
        assert_eq!(number_kind(999_999_999_999_999.0), CellKind::Number);
        assert_eq!(number_kind(-999_999_999_999_999.0), CellKind::Number);
        assert_eq!(number_kind(81_234_567_890.0), CellKind::Number);
        assert_eq!(number_kind(1e15), CellKind::ImpreciseNumber);
        assert_eq!(
            number_kind(3_201_234_567_890_120.0),
            CellKind::ImpreciseNumber
        );
        assert_eq!(number_kind(f64::NAN), CellKind::ImpreciseNumber);
        assert_eq!(number_kind(f64::INFINITY), CellKind::ImpreciseNumber);
    }

    #[test]
    fn iso_dates_keep_only_the_date_part() {
        let ymd = DateFormat::YearMonthDay;
        assert_eq!(iso_date("1990-05-01", ymd).as_deref(), Some("1990-05-01"));
        assert_eq!(
            iso_date("1990-05-01T08:00:00", ymd).as_deref(),
            Some("1990-05-01")
        );
        assert_eq!(
            iso_date("1990-05-01", DateFormat::DayMonthYear).as_deref(),
            Some("01/05/1990")
        );
        for bad in ["1990-5-01", "1990-05-01x", "199O-05-01", "", "12:00:00"] {
            assert_eq!(iso_date(bad, ymd), None, "{bad}");
        }
    }

    fn style_limits() -> crate::ArchiveLimits {
        let n = |v: usize| std::num::NonZeroUsize::new(v).unwrap();
        crate::ArchiveLimits {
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
        }
    }

    fn styles(body: &str) -> Result<(), FileError> {
        check_styles(
            format!("<styleSheet>{body}</styleSheet>").as_bytes(),
            &style_limits(),
        )
    }

    fn xf(k: usize) -> String {
        format!("<cellXfs>{}</cellXfs>", "<xf/>".repeat(k))
    }

    /// Setiap aturan diuji sendiri, tanpa batas ukuran entri atau rasio yang ikut menolak.
    #[test]
    fn each_style_rule_rejects_on_its_own() {
        assert_eq!(styles(&xf(4_096)), Ok(()));
        assert_eq!(styles(&xf(4_097)), Err(FileError::ArchiveLimit));
        for tag in ["numFmt", "font", "fill", "border", "x:xf"] {
            let body = format!("<{tag}/>").repeat(4_097);
            assert_eq!(styles(&body), Err(FileError::ArchiveLimit), "{tag}");
        }
        let attr = |len: usize| format!(r#"<numFmt formatCode="{}"/>"#, "0".repeat(len));
        assert_eq!(styles(&attr(255)), Ok(()));
        assert_eq!(styles(&attr(256)), Err(FileError::ArchiveLimit));
        let font_name = format!("<font><name val='{}'/></font>", "F".repeat(256));
        assert_eq!(styles(&font_name), Err(FileError::ArchiveLimit));
        // Bentang font ±8 KiB: x 1.000 xf masih di bawah 8 MiB; x 1.100 xf ditolak (perkiraan salinan).
        let font = format!("<fonts><font>{}</font></fonts>", "<b/>".repeat(2_040));
        assert_eq!(styles(&format!("{font}{}", xf(1_000))), Ok(()));
        assert_eq!(
            styles(&format!("{font}{}", xf(1_100))),
            Err(FileError::ArchiveLimit)
        );
        for item in ["fill", "border"] {
            let big = format!("<{item}>{}</{item}>", "<b/>".repeat(2_040));
            assert_eq!(
                styles(&format!("{big}{}", xf(1_100))),
                Err(FileError::ArchiveLimit),
                "{item}"
            );
        }
        // Bersarang dan tidak ditutup diukur dari awal terluar.
        let nested = format!("<font><font/>{}</font>", "<b/>".repeat(2_040));
        assert_eq!(
            styles(&format!("{nested}{}", xf(1_100))),
            Err(FileError::ArchiveLimit)
        );
        let open = format!("{}<font>{}", xf(1_100), "<b/>".repeat(2_040));
        assert_eq!(styles(&open), Err(FileError::ArchiveLimit));
        // Kutip atau tag yang tidak ditutup dan NUL: rusak.
        assert_eq!(
            check_styles(br#"<numFmt formatCode="0"#, &style_limits()),
            Err(FileError::XlsxMalformed)
        );
        assert_eq!(
            check_styles(b"<xf", &style_limits()),
            Err(FileError::XlsxMalformed)
        );
        assert_eq!(
            check_styles(b"<xf/>\0", &style_limits()),
            Err(FileError::XlsxMalformed)
        );
    }

    #[test]
    fn dtd_is_found_in_utf8_and_utf16() {
        assert!(declares_dtd(b"<?xml?><!DocType x [<!ENTITY a 'b'>]>"));
        assert!(declares_dtd(b"x<!eNtItY a"));
        let le: Vec<u8> = "<!DOCTYPE".bytes().flat_map(|c| [c, 0]).collect();
        let be: Vec<u8> = "<!doctype".bytes().flat_map(|c| [0, c]).collect();
        assert!(declares_dtd(&le) && declares_dtd(&be));
        assert!(!declares_dtd(
            b"<!-- komentar --><![CDATA[x]]><a>DOCTYPE</a>"
        ));
    }
}
