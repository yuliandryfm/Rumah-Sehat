//! Penulis PDF 1.4 teks saja; murni, tanpa I/O dan tanpa dependensi (CR-047 Paket 5b, US-1909 AC3; KEPUTUSAN-1370).
//!
//! Cakupan sengaja sempit, cukup untuk dokumen tagihan:
//! - halaman A4 tegak (595 x 842 point), satu aliran konten tanpa kompresi per halaman;
//! - dua font standar Type 1 tanpa font tertanam: Helvetica ([`Font::Regular`]) dan Helvetica-Bold
//!   ([`Font::Bold`]), keduanya `/Encoding /WinAnsiEncoding`;
//! - teks satu baris di posisi tetap dan garis lurus;
//! - tanpa metadata (`/Info`), JavaScript, aksi, tautan, lampiran, formulir, atau enkripsi, sehingga pemeriksa PDF
//!   unggahan (qpdf, ADR-018 butir 6) menerimanya.
//!
//! Teks dikodekan WinAnsi oleh [`encode_win_ansi`]: ASCII cetak dan Latin-1 (U+00A0-U+00FF) apa adanya, beberapa
//! tanda baca tipografis diganti padanan ASCII, karakter lain (termasuk kendali) menjadi `?`. Literal string
//! di-escape [`literal`] (`\`, `(`, `)`). Tabel xref klasik berentri 20 byte; offset dihitung dari byte yang benar-benar
//! ditulis.
//!
//! Struktur diuji dengan qpdf asli di job `test-qpdf` (`apps/rs-backend/tests/corporate_documents_pdf_qpdf.rs`).

use std::fmt::Write as _;

/// Lebar halaman A4 dalam point (1/72 inci).
pub const PAGE_WIDTH: u16 = 595;
/// Tinggi halaman A4 dalam point.
pub const PAGE_HEIGHT: u16 = 842;

/// Font standar yang tersedia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    /// Helvetica.
    Regular,
    /// Helvetica-Bold.
    Bold,
}

impl Font {
    const fn resource(self) -> &'static str {
        match self {
            Self::Regular => "F1",
            Self::Bold => "F2",
        }
    }
}

/// Satu halaman A4: urutan operator konten.
#[derive(Debug, Default, Clone)]
pub struct Page {
    content: Vec<u8>,
}

impl Page {
    /// Halaman kosong.
    pub fn new() -> Self {
        Self::default()
    }

    /// Teks satu baris dengan garis dasar di `(x, y)` (point dari kiri bawah). Teks dikodekan [`encode_win_ansi`].
    pub fn text(&mut self, x: u16, y: u16, size: u8, font: Font, text: &str) {
        let mut op = format!("BT /{} {} Tf {} {} Td ", font.resource(), size, x, y).into_bytes();
        op.extend_from_slice(&literal(&encode_win_ansi(text)));
        op.extend_from_slice(b" Tj ET\n");
        self.content.extend_from_slice(&op);
    }

    /// Garis lurus setebal 0,5 point dari `(x1, y1)` ke `(x2, y2)`.
    pub fn line(&mut self, x1: u16, y1: u16, x2: u16, y2: u16) {
        let mut op = String::new();
        // Menulis ke String tidak pernah gagal.
        let _ = writeln!(op, "0.5 w {x1} {y1} m {x2} {y2} l S");
        self.content.extend_from_slice(op.as_bytes());
    }

    /// Isi aliran konten (untuk test).
    pub fn content(&self) -> &[u8] {
        &self.content
    }
}

/// Dokumen PDF berisi satu atau lebih halaman.
#[derive(Debug, Default, Clone)]
pub struct Document {
    pages: Vec<Page>,
}

/// Objek tetap: 1 katalog, 2 pohon halaman, 3 Helvetica, 4 Helvetica-Bold; halaman dan kontennya mulai nomor 5.
const FIRST_PAGE_OBJECT: usize = 5;

impl Document {
    /// Dokumen tanpa halaman.
    pub fn new() -> Self {
        Self::default()
    }

    /// Menambah halaman di akhir.
    pub fn push(&mut self, page: Page) {
        self.pages.push(page);
    }

    /// Jumlah halaman.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Byte PDF lengkap. Dokumen tanpa halaman diberi satu halaman kosong (pohon halaman tidak pernah kosong).
    pub fn to_bytes(&self) -> Vec<u8> {
        let empty = [Page::new()];
        let pages: &[Page] = if self.pages.is_empty() {
            &empty
        } else {
            &self.pages
        };
        let mut objects: Vec<Vec<u8>> = Vec::with_capacity(4 + pages.len() * 2);
        let kids: Vec<String> = (0..pages.len())
            .map(|i| format!("{} 0 R", FIRST_PAGE_OBJECT + i * 2))
            .collect();
        objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        objects.push(
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                pages.len()
            )
            .into_bytes(),
        );
        for base in ["Helvetica", "Helvetica-Bold"] {
            objects.push(
                format!(
                    "<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding >>"
                )
                .into_bytes(),
            );
        }
        for (i, page) in pages.iter().enumerate() {
            let contents = FIRST_PAGE_OBJECT + i * 2 + 1;
            objects.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_WIDTH} {PAGE_HEIGHT}] \
                     /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {contents} 0 R >>"
                )
                .into_bytes(),
            );
            let mut stream = format!("<< /Length {} >>\nstream\n", page.content.len()).into_bytes();
            stream.extend_from_slice(&page.content);
            stream.extend_from_slice(b"\nendstream");
            objects.push(stream);
        }
        write_file(&objects)
    }
}

/// Menyusun berkas: header, objek bernomor 1.., tabel xref klasik, trailer.
fn write_file(objects: &[Vec<u8>]) -> Vec<u8> {
    // Komentar biner di baris kedua menandai berkas berisi byte di atas 127 (konvensi PDF untuk alat transfer).
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_at = out.len();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for off in offsets {
        // Entri 20 byte: offset 10 digit, generasi 5 digit, `n`, spasi + LF.
        let _ = writeln!(xref, "{off:010} 00000 n ");
    }
    let _ = write!(
        xref,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
        objects.len() + 1
    );
    out.extend_from_slice(xref.as_bytes());
    out
}

/// Pengganti karakter yang tidak dapat dikodekan.
pub const REPLACEMENT: u8 = b'?';

/// Mengodekan teks ke WinAnsi untuk font standar: ASCII cetak (U+0020-U+007E) dan Latin-1 (U+00A0-U+00FF) satu byte
/// bernilai sama; kutip tipografis, tanda pisah, dan elipsis diganti padanan ASCII; selain itu (kendali, U+0080-U+009F,
/// dan karakter di luar Latin-1) menjadi [`REPLACEMENT`].
pub fn encode_win_ansi(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        let code = u32::from(c);
        match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' => out.push(b'\''),
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2033}' => out.push(b'"'),
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => {
                out.push(b'-');
            }
            '\u{2026}' => out.extend_from_slice(b"..."),
            _ => match u8::try_from(code) {
                Ok(b @ (0x20..=0x7E | 0xA0..=0xFF)) => out.push(b),
                _ => out.push(REPLACEMENT),
            },
        }
    }
    out
}

/// Literal string PDF `( ... )` dari byte WinAnsi: `\`, `(`, dan `)` di-escape dengan garis miring terbalik. Byte
/// kendali tidak pernah ada karena [`encode_win_ansi`] sudah menggantinya; bila ada, ditulis sebagai escape oktal.
pub fn literal(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.push(b'(');
    for &b in bytes {
        match b {
            b'\\' | b'(' | b')' => {
                out.push(b'\\');
                out.push(b);
            }
            0x00..=0x1F | 0x7F => out.extend_from_slice(format!("\\{b:03o}").as_bytes()),
            _ => out.push(b),
        }
    }
    out.push(b')');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    fn sample() -> Document {
        let mut d = Document::new();
        for n in 0..3u16 {
            let mut p = Page::new();
            p.text(
                50,
                800,
                12,
                Font::Bold,
                &format!("Halaman {n} (uji) \\ akhir"),
            );
            p.line(50, 790, 545, 790);
            p.text(50, 770, 10, Font::Regular, "Café – “kutip” 漢字 😀");
            d.push(p);
        }
        d
    }

    // trace: KEPUTUSAN-1370 (escape literal string: \ ( ) dan byte kendali)
    #[test]
    fn literal_escapes_backslash_and_parentheses() {
        assert_eq!(literal(b"a(b)c\\d"), b"(a\\(b\\)c\\\\d)".to_vec());
        assert_eq!(literal(b"()"), b"(\\(\\))".to_vec());
        assert_eq!(literal(b"\\)"), b"(\\\\\\))".to_vec());
        assert_eq!(literal(b""), b"()".to_vec());
        assert_eq!(literal(b"\n\x7f"), b"(\\012\\177)".to_vec());
        // Teks yang mencoba menutup string lalu menyisipkan operator tetap satu literal.
        let mut p = Page::new();
        p.text(1, 2, 9, Font::Regular, ") Tj ET BT (x");
        assert_eq!(
            p.content(),
            b"BT /F1 9 Tf 1 2 Td (\\) Tj ET BT \\(x) Tj ET\n".to_vec()
        );
    }

    // trace: KEPUTUSAN-1370 (karakter di luar Latin-1 diganti, keputusan orkestrator Q1 = B)
    #[test]
    fn characters_outside_latin1_are_replaced() {
        assert_eq!(encode_win_ansi("Rp1.000,-"), b"Rp1.000,-".to_vec());
        assert_eq!(encode_win_ansi("Café ü ÿ"), b"Caf\xE9 \xFC \xFF".to_vec());
        assert_eq!(encode_win_ansi("漢字"), b"??".to_vec());
        assert_eq!(encode_win_ansi("😀"), b"?".to_vec());
        assert_eq!(encode_win_ansi("€"), b"?".to_vec());
        assert_eq!(encode_win_ansi("a\tb\nc\u{7f}\u{85}"), b"a?b?c??".to_vec());
        assert_eq!(
            encode_win_ansi("‘a’ “b” c–d—e …"),
            b"'a' \"b\" c-d-e ...".to_vec()
        );
        let bytes = sample().to_bytes();
        assert!(find(&bytes, b"(Caf\xE9 - \"kutip\" ?? ?) Tj").is_some());
    }

    // trace: KEPUTUSAN-1370 (offset xref = posisi byte "n 0 obj" sebenarnya; entri 20 byte; startxref)
    #[test]
    fn xref_offsets_point_at_each_object() {
        let bytes = sample().to_bytes();
        assert!(bytes.starts_with(b"%PDF-1.4\n"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let sx = find(&bytes, b"startxref\n").unwrap();
        let tail = std::str::from_utf8(bytes.get(sx + 10..).unwrap()).unwrap();
        let xref_at: usize = tail.lines().next().unwrap().parse().unwrap();
        assert_eq!(bytes.get(xref_at..xref_at + 5), Some(&b"xref\n"[..]));
        let table = std::str::from_utf8(bytes.get(xref_at..sx).unwrap()).unwrap();
        let mut lines = table.split_inclusive('\n');
        assert_eq!(lines.next(), Some("xref\n"));
        // 4 objek tetap + 3 halaman x (halaman, konten) = 10 objek, ditambah entri 0.
        assert_eq!(lines.next(), Some("0 11\n"));
        let entries: Vec<&str> = lines.take_while(|l| !l.starts_with("trailer")).collect();
        assert_eq!(entries.len(), 11);
        assert_eq!(entries.first(), Some(&"0000000000 65535 f \n"));
        for (n, e) in entries.iter().enumerate().skip(1) {
            assert_eq!(e.len(), 20, "entri {n}");
            assert!(e.ends_with(" 00000 n \n"), "entri {n}");
            let off: usize = e.get(..10).unwrap().parse().unwrap();
            let head = format!("{n} 0 obj\n");
            assert_eq!(
                bytes.get(off..off + head.len()),
                Some(head.as_bytes()),
                "entri {n}"
            );
        }
        assert!(find(&bytes, b"trailer\n<< /Size 11 /Root 1 0 R >>").is_some());
    }

    // trace: KEPUTUSAN-1370 (/Length = panjang aliran sebenarnya)
    #[test]
    fn stream_length_matches_content() {
        let d = sample();
        let bytes = d.to_bytes();
        let first = d.pages.first().unwrap();
        let head = format!("<< /Length {} >>\nstream\n", first.content().len());
        let at = find(&bytes, head.as_bytes()).unwrap() + head.len();
        let end = at + first.content().len();
        assert_eq!(bytes.get(at..end), Some(first.content()));
        assert_eq!(bytes.get(end..end + 10), Some(&b"\nendstream"[..]));
    }

    // trace: KEPUTUSAN-1370 (tanpa konten aktif dan metadata; dua font standar WinAnsi; jumlah halaman)
    #[test]
    fn document_has_only_standard_fonts_and_no_active_content() {
        let bytes = sample().to_bytes();
        for banned in [
            &b"/JavaScript"[..],
            b"/JS",
            b"/OpenAction",
            b"/AA",
            b"/Launch",
            b"/URI",
            b"/EmbeddedFile",
            b"/AcroForm",
            b"/Info",
            b"/Encrypt",
            b"/FontFile",
        ] {
            assert!(find(&bytes, banned).is_none(), "{banned:?}");
        }
        assert!(find(&bytes, b"/BaseFont /Helvetica /Encoding /WinAnsiEncoding").is_some());
        assert!(
            find(
                &bytes,
                b"/BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding"
            )
            .is_some()
        );
        assert!(find(&bytes, b"/Kids [5 0 R 7 0 R 9 0 R] /Count 3").is_some());
        let empty = Document::new().to_bytes();
        assert!(find(&empty, b"/Kids [5 0 R] /Count 1").is_some());
    }
}
