//! Kalender hari kerja (DD A6.5, `workday_calendar`): satu baris eksplisit per tanggal, diatur Super Admin
//! (KEPUTUSAN-58, UP-37). Modul ini hanya membaca; layar pengaturan menyusul. Dipakai batas berbasis hari kerja
//! (PB-05 keputusan klaim, PB-16, PB-20) lewat `platform::api`.

use super::error::ParameterError;
use sqlx::PgConnection;
use time::Date;

/// Tanggal kalender beserta penandanya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkdayEntry {
    /// Tanggal kalender (WIB, PRD §3.7 "hari kerja").
    pub date: Date,
    /// Hari kerja (`true`) atau hari libur (`false`).
    pub is_workday: bool,
}

/// Baris kalender aktif dari `first` sampai `last` (inklusif), urut tanggal. Tanggal yang tidak tercatat tidak
/// dikembalikan; pemakai tidak boleh menebak (KEPUTUSAN-58).
pub(super) async fn entries_between(
    conn: &mut PgConnection,
    first: Date,
    last: Date,
) -> Result<Vec<WorkdayEntry>, ParameterError> {
    sqlx::query!(
        "SELECT calendar_date, is_workday FROM app.workday_calendar \
          WHERE calendar_date BETWEEN $1 AND $2 AND deleted_at IS NULL \
          ORDER BY calendar_date",
        first,
        last,
    )
    .fetch_all(conn)
    .await
    .map(|rows| {
        rows.into_iter()
            .map(|r| WorkdayEntry {
                date: r.calendar_date,
                is_workday: r.is_workday,
            })
            .collect()
    })
    .map_err(|e| match e {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => {
            ParameterError::Database
        }
        _ => ParameterError::Internal("workday_calendar"),
    })
}
