//! Use case kerangka dan Beranda member area HR (hanya baca):
//!
//! - [`shell`] (`GET /v1/corporate/me`, TD-500): nama badan usaha dan status perusahaan pemanggil untuk kartu
//!   perusahaan di navigasi samping, dan nama HR pemanggil untuk kepala. Dipakai juga oleh perusahaan Menunggu
//!   verifikasi dan Ditolak (dokumen perusahaan Aktif dijawab `409` tanpa nama).
//! - [`summary`] (`GET /v1/corporate/home-summary`, KEPUTUSAN-1439, isi ringkasan disetujui user "A" 2026-12-07
//!   15:34 UTC): angka agregat perusahaan pemanggil saja; tanpa hasil pemeriksaan atau data kesehatan apa pun
//!   (BR-143, ADR-027), tanpa data pribadi peserta (hanya hitungan).
//!
//! Isolasi tenant (ADR-028 butir 1): perusahaan selalu `CorporateScope::corporate_client_id()` dari keanggotaan sesi,
//! tidak ada parameter permintaan yang memilih perusahaan. Kedua bacaan tidak dicatat di audit trail: tidak membuka
//! data pribadi orang lain dan tidak mengubah data (pola baca daftar pesanan/invoice, `billing::read`; usulan
//! KEPUTUSAN di laporan paket).
//!
//! Angka yang belum dapat dihitung dari data yang ada tidak dikarang: "peserta dengan data belum lengkap" tidak punya
//! aturan di model peserta (`corporate_participant` sudah mewajibkan nama, tanggal lahir, dan salah satu kontak di
//! CHECK; tidak ada field wajib lain di PRD US-1918) sehingga tidak dikirim `[TIDAK DIKETAHUI]`.
//!
//! Jadwal terdekat (TD-572, KEPUTUSAN-1439 "jadwal terdekat"): pesanan Terjadwal yang hari pelaksanaannya hari ini atau
//! sesudahnya di zona lokasinya (AB-40), dari jadwal berlaku (US-1911, perubahan KEPUTUSAN-1791), dibaca lewat
//! `order::service::upcoming_schedules` dengan perusahaan sesi. Hanya paket, rekanan, lokasi, jumlah peserta, dan
//! waktu; tanpa alamat, peserta, atau kehadiran.

use super::repo;
use crate::modules::corporate::api::active_members;
use crate::modules::corporate::billing::domain::{InvoiceStatus, effective_status, wib_date};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::modules::corporate::order::service::{UpcomingScheduleView, upcoming_schedules};
use crate::modules::identity::api::{active_corporate_hr_accounts, corporate_hr_display_name};
use authz::{CorporateClientStatus, CorporateScope};
use foundation::{Clock, Sensitive, Uuid};
use sqlx::PgPool;
use time::{Date, Month, OffsetDateTime, UtcOffset};

/// Banyaknya invoice belum lunas di kartu "Invoice perlu dibayar" (batas tampilan, bukan angka bisnis; daftar lengkap
/// di menu Tagihan).
pub(super) const UNPAID_INVOICE_ITEMS: i64 = 5;

/// Banyaknya jadwal terdekat di kartu "Jadwal terdekat" (batas tampilan, bukan angka bisnis; semua pesanan di menu
/// Pesanan).
pub(super) const UPCOMING_SCHEDULE_ITEMS: i64 = 3;

/// Status perusahaan yang dapat mencapai kerangka (perusahaan Nonaktif ditolak `401` oleh middleware).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShellCompanyStatus {
    PendingVerification,
    Active,
    Rejected,
}

/// Isi kerangka member area HR.
pub(super) struct ShellView {
    pub(super) legal_name: String,
    pub(super) status: ShellCompanyStatus,
    /// Nama HR pemanggil; kosong bila belum diisi.
    pub(super) hr_full_name: Option<Sensitive<String>>,
    /// Peran HR pemanggil di perusahaan (CR-054 P2), dari keanggotaan sesi.
    pub(super) member_role: authz::CorporateMemberRole,
}

/// Jumlah pesanan per status UP-80.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct OrderCounts {
    pub(super) awaiting_payment: i64,
    pub(super) paid_awaiting_schedule: i64,
    pub(super) scheduled: i64,
    pub(super) completed: i64,
    pub(super) cancelled: i64,
    pub(super) closed_manually: i64,
}

/// Satu invoice belum lunas.
pub(super) struct UnpaidInvoiceView {
    pub(super) id: Uuid,
    pub(super) number: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) service_name: String,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    /// Terbit atau Lewat jatuh tempo (diturunkan dari jam server, KEPUTUSAN-1371).
    pub(super) status: InvoiceStatus,
}

/// Ringkasan Beranda perusahaan Aktif.
pub(super) struct SummaryView {
    pub(super) as_of_date: Date,
    pub(super) unpaid_count: i64,
    pub(super) unpaid_total_idr: i64,
    pub(super) overdue_count: i64,
    pub(super) nearest_due_date: Option<Date>,
    pub(super) unpaid_items: Vec<UnpaidInvoiceView>,
    pub(super) orders: OrderCounts,
    pub(super) order_value_year: i32,
    pub(super) order_value_total_idr: i64,
    pub(super) participant_count: i64,
    pub(super) group_count: i64,
    pub(super) hr_active_count: i64,
    /// Banyaknya pesanan Terjadwal yang belum lewat hari pelaksanaannya.
    pub(super) upcoming_count: i64,
    /// Paling banyak [`UPCOMING_SCHEDULE_ITEMS`] di antaranya, mulai paling awal dulu.
    pub(super) upcoming_items: Vec<UpcomingScheduleView>,
}

fn db(_: sqlx::Error) -> CorporateError {
    CorporateError::Database
}

fn corrupt(what: &'static str) -> CorporateError {
    tracing::error!(error = what, "corporate_home_row_invalid");
    CorporateError::Internal("corporate_home_row_invalid")
}

const WIB: UtcOffset = match UtcOffset::from_hms(7, 0, 0) {
    Ok(o) => o,
    Err(_) => UtcOffset::UTC,
};

/// Batas `[awal, akhir)` tahun kalender WIB `year` sebagai waktu absolut.
fn wib_year_bounds(year: i32) -> Result<(OffsetDateTime, OffsetDateTime), CorporateError> {
    let start = Date::from_calendar_date(year, Month::January, 1)
        .map_err(|_| CorporateError::Internal("year_bounds"))?;
    let end = Date::from_calendar_date(year.saturating_add(1), Month::January, 1)
        .map_err(|_| CorporateError::Internal("year_bounds"))?;
    Ok((
        start.midnight().assume_offset(WIB),
        end.midnight().assume_offset(WIB),
    ))
}

fn order_counts(rows: Vec<repo::OrderStatusCountRow>) -> Result<OrderCounts, CorporateError> {
    let mut c = OrderCounts::default();
    for r in rows {
        let slot =
            match CorporateOrderStatus::parse(&r.status).ok_or_else(|| corrupt("order_status"))? {
                CorporateOrderStatus::AwaitingPayment => &mut c.awaiting_payment,
                CorporateOrderStatus::PaidAwaitingSchedule => &mut c.paid_awaiting_schedule,
                CorporateOrderStatus::Scheduled => &mut c.scheduled,
                CorporateOrderStatus::Completed => &mut c.completed,
                CorporateOrderStatus::Cancelled => &mut c.cancelled,
                CorporateOrderStatus::ClosedManually => &mut c.closed_manually,
            };
        *slot = r.n;
    }
    Ok(c)
}

fn unpaid_view(
    r: repo::UnpaidInvoiceRow,
    today: Date,
) -> Result<UnpaidInvoiceView, CorporateError> {
    let stored = InvoiceStatus::parse(&r.status).ok_or_else(|| corrupt("invoice_status"))?;
    Ok(UnpaidInvoiceView {
        status: effective_status(stored, r.due_date, today),
        id: r.id,
        number: r.invoice_number,
        corporate_order_id: r.corporate_order_id,
        service_name: r.service_name,
        due_date: r.due_date,
        total_idr: r.total_idr,
    })
}

/// Kerangka member area HR: perusahaan pemanggil (Aktif, Menunggu verifikasi, atau Ditolak) dan nama HR pemanggil.
pub(super) async fn shell(
    pool: &PgPool,
    scope: &CorporateScope,
) -> Result<ShellView, CorporateError> {
    let status = match scope.client_status() {
        CorporateClientStatus::PendingVerification => ShellCompanyStatus::PendingVerification,
        CorporateClientStatus::Active => ShellCompanyStatus::Active,
        CorporateClientStatus::Rejected => ShellCompanyStatus::Rejected,
        // Middleware kebijakan menolak perusahaan Nonaktif (`401` `2004`) sebelum handler; tidak pernah dijawab di sini.
        CorporateClientStatus::Inactive => {
            return Err(CorporateError::Internal("inactive_company_reached_shell"));
        }
    };
    let legal_name = repo::company_legal_name(pool, scope.corporate_client_id())
        .await
        .map_err(db)?
        // Perusahaan terhapus lunak di antara middleware dan bacaan ini.
        .ok_or(CorporateError::NotFound)?;
    let hr_full_name = corporate_hr_display_name(pool, scope.account_id())
        .await
        .map_err(|_| CorporateError::Database)?;
    Ok(ShellView {
        legal_name,
        status,
        hr_full_name,
        member_role: scope.member_role(),
    })
}

/// Pertahanan berlapis: middleware kebijakan `corporate_hr` sudah hanya meloloskan perusahaan Aktif.
fn require_active(scope: &CorporateScope) -> Result<(), CorporateError> {
    if scope.client_status() == CorporateClientStatus::Active {
        Ok(())
    } else {
        Err(CorporateError::Forbidden)
    }
}

/// Ringkasan Beranda perusahaan Aktif pemanggil.
pub(super) async fn summary(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
) -> Result<SummaryView, CorporateError> {
    require_active(scope)?;
    let client = scope.corporate_client_id();
    let today = wib_date(clock.now());
    let year = today.year();
    let (from, to) = wib_year_bounds(year)?;

    let totals = repo::unpaid_totals(pool, client, today).await.map_err(db)?;
    let unpaid_items = repo::unpaid_invoices(pool, client, UNPAID_INVOICE_ITEMS)
        .await
        .map_err(db)?
        .into_iter()
        .map(|r| unpaid_view(r, today))
        .collect::<Result<Vec<_>, _>>()?;
    let orders = order_counts(repo::order_status_counts(pool, client).await.map_err(db)?)?;
    let order_value_total_idr = repo::order_value_between(pool, client, from, to)
        .await
        .map_err(db)?;
    let people = repo::participant_counts(pool, client).await.map_err(db)?;
    let (upcoming_count, upcoming_items) =
        upcoming_schedules(pool, client, clock.now(), UPCOMING_SCHEDULE_ITEMS).await?;

    let mut conn = pool.acquire().await.map_err(db)?;
    let members: Vec<Uuid> = active_members(&mut conn, client)
        .await
        .map_err(db)?
        .into_iter()
        .map(|m| m.account_id)
        .collect();
    let hr_active = active_corporate_hr_accounts(&mut conn, &members)
        .await
        .map_err(|_| CorporateError::Database)?;

    Ok(SummaryView {
        as_of_date: today,
        unpaid_count: totals.count,
        unpaid_total_idr: totals.total_idr,
        overdue_count: totals.overdue_count,
        nearest_due_date: totals.nearest_due_date,
        unpaid_items,
        orders,
        order_value_year: year,
        order_value_total_idr,
        participant_count: people.participants,
        group_count: people.groups,
        hr_active_count: i64::try_from(hr_active.len())
            .map_err(|_| CorporateError::Internal("hr_count"))?,
        upcoming_count,
        upcoming_items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: KEPUTUSAN-1439 (nilai pesanan tahun ini, tahun kalender WIB)
    #[test]
    fn year_bounds_follow_wib_calendar_year() {
        let (from, to) = wib_year_bounds(2026).unwrap();
        assert_eq!(from, datetime!(2025-12-31 17:00 UTC));
        assert_eq!(to, datetime!(2026-12-31 17:00 UTC));
        // 31 Desember 23:59 WIB masih tahun itu; 1 Januari 00:00 WIB sudah tahun berikutnya.
        assert!(datetime!(2026-12-31 16:59:59 UTC) < to);
        assert_eq!(wib_date(datetime!(2026-12-31 17:00 UTC)).year(), 2027);
    }

    // trace: KEPUTUSAN-1439 (pesanan per status); status tidak dikenal = galat, bukan ditebak
    #[test]
    fn order_counts_map_every_status_and_reject_unknown_codes() {
        let row = |s: &str, n| repo::OrderStatusCountRow {
            status: s.into(),
            n,
        };
        let c = order_counts(vec![
            row("awaiting_payment", 3),
            row("paid_awaiting_schedule", 2),
            row("scheduled", 4),
            row("completed", 1),
            row("cancelled", 5),
            row("closed_manually", 6),
        ])
        .unwrap();
        assert_eq!(
            c,
            OrderCounts {
                awaiting_payment: 3,
                paid_awaiting_schedule: 2,
                scheduled: 4,
                completed: 1,
                cancelled: 5,
                closed_manually: 6,
            }
        );
        assert_eq!(order_counts(Vec::new()).unwrap(), OrderCounts::default());
        assert!(order_counts(vec![row("shipped", 1)]).is_err());
    }
}
