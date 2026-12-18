//! Blok jadwal email penetapan jadwal pertama pesanan korporat (US-1911 AC1; `[USER]` KEPUTUSAN-1809). Isi dibaca saat
//! kirim dari modul `corporate` (`corporate::api::schedule_notice_for_*`), sehingga baris job tidak pernah memuat nama
//! layanan atau waktu. Waktu ditampilkan dalam zona waktu lokasi rekanan pelaksana (AB-40, ADR-017 butir 2). Nama
//! layanan hanya di email HR; email peserta hanya waktu (preseden US-1908: tanpa nama layanan di email ke peserta).

use crate::modules::corporate::api::CorporateScheduleNotice;
use email_template::{ScheduleTime, ScheduleZone, ServiceSchedule, TemplateError};
use time::UtcOffset;

/// Zona tampilan dan selisih UTC untuk nama IANA zona Indonesia (tanpa musim panas). Zona lain = `None`.
fn zone(iana: &str) -> Option<(ScheduleZone, i8)> {
    match iana {
        "Asia/Jakarta" => Some((ScheduleZone::Wib, 7)),
        "Asia/Makassar" => Some((ScheduleZone::Wita, 8)),
        "Asia/Jayapura" => Some((ScheduleZone::Wit, 9)),
        _ => None,
    }
}

/// Penerima email jadwal: menentukan apakah nama layanan dicantumkan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScheduleAudience {
    /// HR perusahaan: layanan dan waktu (nama layanan wajib ada).
    Hr,
    /// Peserta tertaut: waktu saja, nama layanan tidak pernah dicantumkan.
    Participant,
}

/// Blok jadwal email dari isi yang dibaca saat kirim; zona di luar WIB/WITA/WIT, waktu tidak sah, atau email HR tanpa
/// nama layanan = [`TemplateError::InvalidSchedule`] (gagal-tertutup: email tidak dikirim dengan jadwal yang salah).
pub(super) fn email_schedule(
    n: &CorporateScheduleNotice,
    audience: ScheduleAudience,
) -> Result<ServiceSchedule, TemplateError> {
    let (label, hours) = zone(&n.time_zone).ok_or(TemplateError::InvalidSchedule)?;
    let offset = UtcOffset::from_hms(hours, 0, 0).map_err(|_| TemplateError::InvalidSchedule)?;
    let t = n.starts_at.to_offset(offset);
    let at = ScheduleTime::new(
        u16::try_from(t.year()).map_err(|_| TemplateError::InvalidSchedule)?,
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        label,
    )?;
    match audience {
        ScheduleAudience::Hr => ServiceSchedule::new(
            n.service_name
                .as_deref()
                .ok_or(TemplateError::InvalidSchedule)?,
            at,
        ),
        ScheduleAudience::Participant => Ok(ServiceSchedule::time_only(at)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use email_template::{AppLink, Branding, Recipient, SupportContact, catalog, render};
    use time::OffsetDateTime;
    use time::macros::datetime;

    fn notice(starts_at: OffsetDateTime, tz: &str) -> CorporateScheduleNotice {
        CorporateScheduleNotice {
            service_name: Some("Pemeriksaan Kesehatan Karyawan".into()),
            starts_at,
            time_zone: tz.into(),
        }
    }

    fn text(n: &CorporateScheduleNotice) -> String {
        let branding = Branding {
            app_link: AppLink::new("https://app.example.test/buka")
                .unwrap_or_else(|_| unreachable!()),
            support: SupportContact::new("bantuan@example.test").unwrap_or_else(|_| unreachable!()),
        };
        let s = email_schedule(n, ScheduleAudience::Participant).unwrap_or_else(|_| unreachable!());
        render(
            &catalog::corporate_service_scheduled().with_schedule(s),
            &Recipient::anonymous(),
            &branding,
        )
        .text
    }

    // trace: US-1911 AC1 dan AB-40 (jam dalam zona waktu lokasi), coding-standards §5.7 (zona waktu Indonesia): instan
    // yang sama tampil menurut zona lokasi, termasuk pergantian hari.
    #[test]
    fn start_is_shown_in_the_location_time_zone() {
        let at = datetime!(2027-01-20 01:00 UTC);
        assert!(text(&notice(at, "Asia/Makassar")).contains("Waktu: 20 Januari 2027 09.00 WITA"));
        assert!(text(&notice(at, "Asia/Jakarta")).contains("Waktu: 20 Januari 2027 08.00 WIB"));
        assert!(text(&notice(at, "Asia/Jayapura")).contains("Waktu: 20 Januari 2027 10.00 WIT"));
        let late = datetime!(2027-01-19 16:30 UTC);
        assert!(text(&notice(late, "Asia/Jakarta")).contains("19 Januari 2027 23.30 WIB"));
        assert!(text(&notice(late, "Asia/Makassar")).contains("20 Januari 2027 00.30 WITA"));
        // Email peserta tanpa nama layanan walaupun nama tersedia (preseden US-1908).
        assert!(!text(&notice(at, "Asia/Makassar")).contains("Pemeriksaan"));
        // Offset masukan tidak berpengaruh.
        assert_eq!(
            text(&notice(at, "Asia/Makassar")),
            text(&notice(datetime!(2027-01-20 09:00 +08:00), "Asia/Makassar"))
        );
    }

    #[test]
    fn unknown_zone_or_blank_service_makes_no_schedule() {
        let at = datetime!(2027-01-20 01:00 UTC);
        for tz in ["UTC", "Asia/Singapore", "", "asia/jakarta"] {
            assert_eq!(
                email_schedule(&notice(at, tz), ScheduleAudience::Hr),
                Err(TemplateError::InvalidSchedule),
                "{tz}"
            );
        }
        let mut n = notice(at, "Asia/Jakarta");
        for blank in [Some(" ".to_string()), None] {
            n.service_name = blank;
            assert_eq!(
                email_schedule(&n, ScheduleAudience::Hr),
                Err(TemplateError::InvalidSchedule)
            );
        }
        // Peserta: tanpa nama layanan tetap sah.
        assert!(email_schedule(&n, ScheduleAudience::Participant).is_ok());
        assert_eq!(format!("{n:?}"), "CorporateScheduleNotice(..)");
    }
}
