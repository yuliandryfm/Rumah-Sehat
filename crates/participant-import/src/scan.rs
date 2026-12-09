//! Pemindai record CSV: satu lintasan, tanpa rekursi, sel dipinjam dari masukan.
//! Akhir baris CRLF atau LF (boleh campur); CR tunggal di luar kutip ditolak.

use crate::{Delimiter, FileError, Limits};
use std::borrow::Cow;

pub(crate) struct Scanner<'a> {
    text: &'a str,
    pos: usize,
    delimiter: u8,
    limits: Limits,
    /// Nomor record terakhir yang dibaca (mulai 1).
    pub(crate) row: usize,
}

impl<'a> Scanner<'a> {
    pub(crate) fn new(text: &'a str, delimiter: Delimiter, limits: Limits) -> Self {
        let delimiter = match delimiter {
            Delimiter::Comma => b',',
            Delimiter::Semicolon => b';',
        };
        Self {
            text,
            pos: 0,
            delimiter,
            limits,
            row: 0,
        }
    }

    fn byte(&self, i: usize) -> Option<u8> {
        self.text.as_bytes().get(i).copied()
    }

    /// Record berikutnya ke `cells` (dikosongkan dulu); `false` = habis.
    pub(crate) fn read(&mut self, cells: &mut Vec<Cow<'a, str>>) -> Result<bool, FileError> {
        cells.clear();
        if self.pos >= self.text.len() {
            return Ok(false);
        }
        self.row += 1;
        let row = self.row;
        loop {
            if cells.len() >= self.limits.max_columns.get() {
                return Err(FileError::TooManyColumns { row });
            }
            let (cell, end) = if self.byte(self.pos) == Some(b'"') {
                self.quoted(self.pos + 1)?
            } else {
                self.bare(self.pos)?
            };
            cells.push(cell);
            match (self.byte(end), self.byte(end + 1)) {
                (Some(d), _) if d == self.delimiter => self.pos = end + 1,
                (Some(b'\r'), Some(b'\n')) => {
                    self.pos = end + 2;
                    return Ok(true);
                }
                (Some(b'\n'), _) => {
                    self.pos = end + 1;
                    return Ok(true);
                }
                (None, _) => {
                    self.pos = end;
                    return Ok(true);
                }
                _ => return Err(FileError::Malformed { row }),
            }
        }
    }

    fn check_len(&self, start: usize, i: usize) -> Result<(), FileError> {
        if i - start > self.limits.max_cell_bytes.get() {
            return Err(FileError::CellTooLong { row: self.row });
        }
        Ok(())
    }

    fn slice(&self, start: usize, end: usize) -> Result<&'a str, FileError> {
        self.text
            .get(start..end)
            .ok_or(FileError::Malformed { row: self.row })
    }

    /// Sel berkutip; mengembalikan isi dan posisi setelah kutip penutup.
    fn quoted(&self, start: usize) -> Result<(Cow<'a, str>, usize), FileError> {
        let malformed = FileError::Malformed { row: self.row };
        let mut i = start;
        let mut escaped = false;
        loop {
            self.check_len(start, i)?;
            match self.byte(i).ok_or(malformed)? {
                b'"' if self.byte(i + 1) == Some(b'"') => {
                    escaped = true;
                    i += 2;
                }
                b'"' => break,
                _ => i += 1,
            }
        }
        let raw = self.slice(start, i)?;
        let cell = if escaped {
            Cow::Owned(raw.replace("\"\"", "\""))
        } else {
            Cow::Borrowed(raw)
        };
        Ok((cell, i + 1))
    }

    /// Sel tanpa kutip; tanda kutip di dalamnya membuat berkas rusak.
    fn bare(&self, start: usize) -> Result<(Cow<'a, str>, usize), FileError> {
        let mut i = start;
        loop {
            self.check_len(start, i)?;
            match self.byte(i) {
                None | Some(b'\r' | b'\n') => break,
                Some(d) if d == self.delimiter => break,
                Some(b'"') => return Err(FileError::Malformed { row: self.row }),
                Some(_) => i += 1,
            }
        }
        Ok((Cow::Borrowed(self.slice(start, i)?), i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroUsize;

    #[test]
    fn quoted_cells_are_unescaped_and_keep_separators_and_line_breaks() {
        let n = NonZeroUsize::new(50).unwrap();
        let limits = Limits {
            max_bytes: n,
            max_rows: n,
            max_columns: n,
            max_cell_bytes: n,
            archive: crate::ArchiveLimits {
                max_entries: n,
                max_unpacked_bytes: n,
                max_ratio: n,
                max_entry_bytes: n,
                max_shared_strings_bytes: n,
                max_styles_bytes: n,
                max_style_attribute_bytes: n,
                max_style_records: n,
                max_style_copy_bytes: n,
                max_cell_text_bytes: n,
            },
        };
        let text = "\"A \"\"B\"\"\",\"x,\r\ny\",\"\",z\n\"\"\"\"\r\nakhir,";
        let mut s = Scanner::new(text, Delimiter::Comma, limits);
        let mut cells = Vec::new();
        assert_eq!(s.read(&mut cells), Ok(true));
        assert_eq!(cells, ["A \"B\"", "x,\r\ny", "", "z"]);
        assert_eq!(s.read(&mut cells), Ok(true));
        assert_eq!(cells, ["\""]);
        assert_eq!(s.read(&mut cells), Ok(true));
        assert_eq!(cells, ["akhir", ""]);
        assert_eq!(s.row, 3);
        assert_eq!(s.read(&mut cells), Ok(false));
    }
}
