//! Blok jadwal layanan korporat di email penetapan jadwal pertama (US-1911 AC1; `[USER]` KEPUTUSAN-1809: HR dan
//! peserta tertaut diberi tahu tanggal dan jam dalam zona waktu lokasi AB-40; nama layanan hanya di email HR, email
//! peserta tanpa nama layanan mengikuti preseden US-1908).
//!
//! Pola sama dengan blok bukti pembayaran ([`crate::PaymentReceipt`], KEPUTUSAN-1806): label konstanta, nilai dinamis
//! bertipe sempit yang divalidasi saat dibentuk (waktu dari komponen angka dengan zona WIB/WITA/WIT, nama layanan tanpa
//! karakter kontrol dengan batas panjang), lalu di-escape saat dirender. Tanpa nominal, sebab internal, alamat, nama
//! peserta, atau data klinis.

use crate::escape::clean_text;
use crate::receipt::{MONTHS, days_in_month};
use crate::types::TemplateError;
use std::fmt;

/// Judul blok jadwal.
pub(crate) const SCHEDULE_HEADING: &str = "Jadwal layanan";
/// Label baris.
pub(crate) const LABEL_SERVICE: &str = "Layanan";
pub(crate) const LABEL_TIME: &str = "Waktu";

/// Zona waktu Indonesia lokasi pelaksanaan (ADR-017 butir 2: WIB, WITA, WIT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleZone {
    /// UTC+7.
    Wib,
    /// UTC+8.
    Wita,
    /// UTC+9.
    Wit,
}

impl ScheduleZone {
    /// Label tampilan.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Wib => "WIB",
            Self::Wita => "WITA",
            Self::Wit => "WIT",
        }
    }
}

/// Waktu mulai layanan dalam zona lokasi. Pemanggil mengonversi instan ke zona itu; crate ini tanpa dependensi waktu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ScheduleTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    zone: ScheduleZone,
}

impl ScheduleTime {
    /// Waktu dari komponennya; tanggal atau jam yang tidak ada = [`TemplateError::InvalidSchedule`].
    pub fn new(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        zone: ScheduleZone,
    ) -> Result<Self, TemplateError> {
        let ok = (2000..=9999).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month)
            && hour < 24
            && minute < 60;
        if ok {
            Ok(Self {
                year,
                month,
                day,
                hour,
                minute,
                zone,
            })
        } else {
            Err(TemplateError::InvalidSchedule)
        }
    }

    /// `20 Januari 2027 09.00 WITA`.
    pub(crate) fn text(self) -> String {
        let month = MONTHS
            .get(usize::from(self.month).saturating_sub(1))
            .copied()
            .unwrap_or("?");
        format!(
            "{} {month} {} {:02}.{:02} {}",
            self.day,
            self.year,
            self.hour,
            self.minute,
            self.zone.label()
        )
    }
}

impl fmt::Debug for ScheduleTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ScheduleTime(..)")
    }
}

/// Jadwal layanan bervalidasi. Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct ServiceSchedule {
    /// `None` = blok tanpa nama layanan (email peserta, pola US-1908: tanpa nama layanan di email ke peserta).
    pub(crate) service_name: Option<String>,
    pub(crate) starts_at: ScheduleTime,
}

impl ServiceSchedule {
    /// Panjang maksimal nama layanan (karakter; sama dengan `ck_co_price_lock_service_name`).
    pub const MAX_SERVICE_CHARS: usize = 200;

    /// Jadwal dari nilai yang dibaca saat kirim. Nama layanan kosong atau terlalu panjang (setelah karakter kontrol
    /// dibuang) = [`TemplateError::InvalidSchedule`] (gagal-tertutup).
    pub fn new(service_name: &str, starts_at: ScheduleTime) -> Result<Self, TemplateError> {
        let name = clean_text(service_name);
        if name.is_empty() || name.chars().count() > Self::MAX_SERVICE_CHARS {
            return Err(TemplateError::InvalidSchedule);
        }
        Ok(Self {
            service_name: Some(name),
            starts_at,
        })
    }

    /// Jadwal tanpa nama layanan: hanya tanggal dan jam dalam zona lokasi (email peserta tertaut, KEPUTUSAN-1809;
    /// mengikuti preseden US-1908: email ke peserta tidak memuat nama layanan atau istilah kesehatan).
    pub fn time_only(starts_at: ScheduleTime) -> Self {
        Self {
            service_name: None,
            starts_at,
        }
    }

    /// Baris blok (label konstanta, nilai teks); baris layanan hanya bila ada.
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = Vec::with_capacity(2);
        if let Some(name) = &self.service_name {
            rows.push((LABEL_SERVICE, name.clone()));
        }
        rows.push((LABEL_TIME, self.starts_at.text()));
        rows
    }
}

impl fmt::Debug for ServiceSchedule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServiceSchedule(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_validated_and_rendered_with_its_zone() {
        let t = ScheduleTime::new(2027, 1, 20, 9, 0, ScheduleZone::Wita)
            .unwrap_or_else(|_| unreachable!());
        assert_eq!(t.text(), "20 Januari 2027 09.00 WITA");
        let t = ScheduleTime::new(2027, 12, 1, 23, 5, ScheduleZone::Wit)
            .unwrap_or_else(|_| unreachable!());
        assert_eq!(t.text(), "1 Desember 2027 23.05 WIT");
        for (y, mo, d, h, mi) in [
            (2027, 2, 29, 0, 0),
            (2027, 4, 31, 0, 0),
            (2027, 0, 1, 0, 0),
            (2027, 1, 1, 24, 0),
            (2027, 1, 1, 0, 60),
            (1999, 1, 1, 0, 0),
        ] {
            assert_eq!(
                ScheduleTime::new(y, mo, d, h, mi, ScheduleZone::Wib),
                Err(TemplateError::InvalidSchedule),
                "{y}-{mo}-{d} {h}:{mi}"
            );
        }
    }

    #[test]
    fn service_name_is_cleaned_and_bounded() {
        let t = ScheduleTime::new(2027, 1, 20, 9, 0, ScheduleZone::Wib)
            .unwrap_or_else(|_| unreachable!());
        let s = ServiceSchedule::new(" MCU\r\nDasar ", t).unwrap_or_else(|_| unreachable!());
        assert_eq!(s.service_name.as_deref(), Some("MCUDasar"));
        let only = ServiceSchedule::time_only(t);
        let rows = only.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().map(|r| r.0), Some(LABEL_TIME));
        let long = "a".repeat(ServiceSchedule::MAX_SERVICE_CHARS + 1);
        for bad in ["", " \r\n ", long.as_str()] {
            assert_eq!(
                ServiceSchedule::new(bad, t),
                Err(TemplateError::InvalidSchedule)
            );
        }
        assert_eq!(format!("{s:?}"), "ServiceSchedule(..)");
        assert_eq!(format!("{t:?}"), "ScheduleTime(..)");
    }
}
