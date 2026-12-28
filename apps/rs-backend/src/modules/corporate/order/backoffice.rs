//! Pesanan korporat untuk Layanan Pelanggan di backoffice (US-1911 AC1 layar penjadwalan, TD-738; penanda klinik tanpa
//! integrasi aktif, TD-740(f)). Hanya baca, lintas perusahaan; kebijakan rute `policy::order_desk` membatasi sub-peran.
//!
//! - [`list`]: pesanan semua perusahaan, terbaru dulu, dapat disaring menurut status terkini (mis. "Lunas, menunggu
//!   jadwal" sebagai antrean penjadwalan).
//! - [`detail`]: satu pesanan dengan linimasa status, jadwal bila ada, dan zona waktu rekanan pelaksana (AB-40) untuk
//!   isian jadwal.
//! - [`list_for_company`]: pesanan satu perusahaan untuk panel Daftar perusahaan Verifikator (US-1916 AC1, TD-643),
//!   bentuk daftar HR tanpa penanda integrasi.
//!
//! Penanda integrasi: setiap pesanan membawa status integrasi rekanan pelaksana (`partner.integration_status`, DD A5.1)
//! dan apakah rekanan punya konfigurasi keluar (URL webhook aktif dan klien integrasi aktif) saat dibaca. "Diteruskan
//! otomatis" hanya bila status `active` DAN terkonfigurasi; konfigurasi dibaca lewat
//! `integration_gateway::api::partners_with_outbound_config`, predikat yang sama dengan penulisan outbox US-1917
//! (tanpa konfigurasi = `NotConfigured`, tanpa baris outbox), jadi penanda tidak pernah menjanjikan penerusan yang tidak
//! terjadi. Penanganan pesanan ke klinik tanpa integrasi `[TIDAK DIKETAHUI]` (PT-74); penanda ini tidak menetapkan
//! proses apa pun.
//!
//! Penanda tindak lanjut (US-1917 AC2, TD-740(a); KEPUTUSAN-1791): pesanan yang pesan keluar TERAKHIRNYA ke klinik gagal
//! terus sedikitnya 30 menit (termasuk klinik menolak pesan) atau dihentikan (`abandoned`, mis. tidak diterima sampai
//! jadwal mulai) membawa `delivery_issue` (ADR-014 butir 4 "ditandai untuk tindak lanjut Layanan Pelanggan"). Layanan
//! Pelanggan menghubungi klinik dan HR, lalu mengubah jadwal (`schedule_change.rs`) atau meminta Keuangan menutup
//! pesanan (US-1925). Pesan berikut yang diterima klinik (mis. perubahan jadwal) menutup penanda.
//!
//! Tanpa harga, invoice, dan data peserta (bukan kebutuhan penjadwalan), jadi tanpa event audit baca (sama dengan
//! daftar invoice Keuangan). Status integrasi dibaca lewat `catalog::api` (pemilik tabel `partner`).

use super::domain::CorporateOrderStatus;
use super::partner_message::CORPORATE_ORDER_ENTITY;
use super::repo::{self, BackofficeOrderRow};
use super::schedule::{self, ScheduleView};
use super::schedule_change::{self, ScheduleChangeView};
use super::service::{self, HistoryView, OrderListItem, OrderView, ScheduleBrief, db_error};
use crate::modules::catalog::api as catalog;
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::repo as corporate_repo;
use crate::modules::integration_gateway::api::{self as gateway, PartnerDeliveryIssue};
use envelope::Meta;
use foundation::Uuid;
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

/// Status integrasi rekanan pelaksana (DD A5.1, US-1405: Belum, Uji, Aktif, Terganggu, Nonaktif).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartnerIntegrationStatus {
    /// Belum.
    NotStarted,
    /// Uji.
    Testing,
    /// Aktif.
    Active,
    /// Terganggu.
    Disrupted,
    /// Nonaktif.
    Inactive,
}

impl PartnerIntegrationStatus {
    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub(super) fn parse(code: &str) -> Option<Self> {
        match code {
            "not_started" => Some(Self::NotStarted),
            "testing" => Some(Self::Testing),
            "active" => Some(Self::Active),
            "disrupted" => Some(Self::Disrupted),
            "inactive" => Some(Self::Inactive),
            _ => None,
        }
    }
}

/// Keadaan penerusan pesanan ke sistem klinik pelaksana saat dibaca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PartnerForwarding {
    pub(super) status: PartnerIntegrationStatus,
    /// URL webhook aktif dan klien integrasi aktif ada (syarat baris outbox US-1917).
    pub(super) configured: bool,
}

impl PartnerForwarding {
    /// Diteruskan otomatis hanya bila integrasi Aktif DAN konfigurasi keluar ada.
    pub(super) const fn forwards_automatically(self) -> bool {
        matches!(self.status, PartnerIntegrationStatus::Active) && self.configured
    }
}

/// Satu pesanan di daftar backoffice.
pub(super) struct BackofficeOrderView {
    pub(super) order: OrderView,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) integration: PartnerForwarding,
    pub(super) schedule: Option<ScheduleBrief>,
    /// Pesan keluar terakhir pesanan ini ke klinik gagal terus 30 menit atau dihentikan: perlu tindak lanjut manual
    /// Layanan Pelanggan (ADR-014 butir 4; US-1917 AC2, TD-740(a); KEPUTUSAN-1791).
    pub(super) delivery_issue: Option<PartnerDeliveryIssue>,
}

/// Detail pesanan backoffice.
pub(super) struct BackofficeOrderDetailView {
    pub(super) summary: BackofficeOrderView,
    pub(super) history: Vec<HistoryView>,
    pub(super) schedule: Option<ScheduleView>,
    /// Zona waktu IANA rekanan pelaksana saat ini (AB-40): zona jadwal yang akan ditetapkan.
    pub(super) partner_time_zone: String,
    /// Perubahan jadwal, revisi terlama dulu (KEPUTUSAN-1791).
    pub(super) schedule_changes: Vec<ScheduleChangeView>,
}

async fn integrations(
    pool: &PgPool,
    rows: &[BackofficeOrderRow],
) -> Result<HashMap<Uuid, PartnerForwarding>, CorporateError> {
    let mut ids: Vec<Uuid> = rows.iter().map(|r| r.partner_id).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let configured = gateway::partners_with_outbound_config(pool, &ids)
        .await
        .map_err(|_| CorporateError::Database)?;
    catalog::partner_integrations(pool, &ids)
        .await
        .map_err(|_| CorporateError::Database)?
        .into_iter()
        .map(|p| {
            PartnerIntegrationStatus::parse(&p.integration_status)
                .map(|status| {
                    (
                        p.id,
                        PartnerForwarding {
                            status,
                            configured: configured.contains(&p.id),
                        },
                    )
                })
                .ok_or_else(|| service::corrupt("partner_integration_status"))
        })
        .collect()
}

async fn views(
    pool: &PgPool,
    rows: Vec<BackofficeOrderRow>,
    now: OffsetDateTime,
) -> Result<Vec<BackofficeOrderView>, CorporateError> {
    let order_rows: Vec<_> = rows.iter().map(BackofficeOrderRow::order_row).collect();
    let labels = service::labels(pool, &order_rows).await?;
    let integrations = integrations(pool, &rows).await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let issues = gateway::partner_delivery_issues(pool, CORPORATE_ORDER_ENTITY, &ids, now)
        .await
        .map_err(|_| CorporateError::Database)?;
    rows.into_iter()
        .zip(order_rows)
        .map(|(r, o)| {
            let integration = *integrations
                .get(&r.partner_id)
                .ok_or_else(|| service::corrupt("partner_missing"))?;
            let schedule = service::schedule_brief(r.starts_at, r.time_zone)?;
            Ok(BackofficeOrderView {
                delivery_issue: issues.get(&r.id).copied(),
                order: service::to_view(o, &labels)?,
                corporate_client_id: r.corporate_client_id,
                company_legal_name: r.company_legal_name,
                integration,
                schedule,
            })
        })
        .collect()
}

/// Pesanan semua perusahaan, terbaru dulu, berhalaman kursor; `status` menyaring status terkini dan `number` (hasil
/// [`service::parse_order_number_query`]) pesanan yang nomornya memuat teks itu (TD-850).
pub(super) async fn list(
    pool: &PgPool,
    now: OffsetDateTime,
    status: Option<CorporateOrderStatus>,
    number: Option<&str>,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<BackofficeOrderView>, Meta), CorporateError> {
    let limit = service::page_size(limit)?;
    let mut rows = repo::list_all_orders(
        pool,
        status.map(CorporateOrderStatus::as_str),
        number,
        cursor.map(|c| c.submitted_at),
        cursor.map(|c| c.id),
        limit.saturating_add(1),
    )
    .await
    .map_err(db_error)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last()
            .map(|r| QueueCursor::after(r.created_at, r.id).encode())
    } else {
        None
    };
    Ok((
        views(pool, rows, now).await?,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Pesanan satu perusahaan untuk panel detail Daftar perusahaan Verifikator (US-1916 AC1 "pesanan dan invoice"),
/// terbaru dulu, berhalaman kursor, dengan bentuk daftar HR yang sama (paket, klinik, lokasi, jumlah peserta, status,
/// jadwal berlaku): tanpa harga, alamat on-site, data peserta, ringkasan, maupun hasil. Perusahaan tidak ada atau
/// terhapus = `NotFound` (bukan daftar kosong). Tanpa audit baca (tidak ada data pribadi, sama dengan [`list`]).
pub(super) async fn list_for_company(
    pool: &PgPool,
    client_id: Uuid,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<OrderListItem>, Meta), CorporateError> {
    corporate_repo::live_client_status(pool, client_id)
        .await
        .map_err(db_error)?
        .ok_or(CorporateError::NotFound)?;
    service::list_for_client(pool, client_id, None, None, cursor, limit).await
}

/// Detail pesanan `order_id` dari perusahaan mana pun. Tidak ada = `NotFound`.
pub(super) async fn detail(
    pool: &PgPool,
    now: OffsetDateTime,
    order_id: Uuid,
) -> Result<BackofficeOrderDetailView, CorporateError> {
    let row = repo::find_any_order(pool, order_id)
        .await
        .map_err(db_error)?
        .ok_or(CorporateError::NotFound)?;
    let client_id = row.corporate_client_id;
    let partner_id = row.partner_id;
    let history = repo::status_history(pool, client_id, order_id)
        .await
        .map_err(db_error)?
        .into_iter()
        .map(|h| {
            Ok(HistoryView {
                status: CorporateOrderStatus::parse(&h.to_status)
                    .ok_or_else(|| service::corrupt("history_status"))?,
                changed_at: h.created_at,
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    let schedule = schedule::find(pool, client_id, order_id).await?;
    let schedule_changes = schedule_change::history(pool, client_id, order_id).await?;
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let partner_time_zone = catalog::partner_time_zone(&mut conn, partner_id)
        .await
        .map_err(|_| CorporateError::Database)?
        .ok_or_else(|| service::corrupt("partner_missing"))?;
    drop(conn);
    let mut summary = views(pool, vec![row], now)
        .await?
        .pop()
        .ok_or(CorporateError::Internal("order_view_missing"))?;
    // Status dari riwayat yang sama dengan linimasa (pola detail HR, review DBA C9).
    summary.order.status = history
        .last()
        .map(|h| h.status)
        .ok_or_else(|| service::corrupt("history_empty"))?;
    Ok(BackofficeOrderDetailView {
        summary,
        history,
        schedule,
        partner_time_zone,
        schedule_changes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-740(f) (penanda klinik tanpa integrasi aktif), DD A5.1 (kode status integrasi)
    #[test]
    fn only_an_active_and_configured_integration_forwards_automatically() {
        use PartnerIntegrationStatus as S;
        for (code, status, auto) in [
            ("not_started", S::NotStarted, false),
            ("testing", S::Testing, false),
            ("active", S::Active, true),
            ("disrupted", S::Disrupted, false),
            ("inactive", S::Inactive, false),
        ] {
            assert_eq!(S::parse(code), Some(status), "{code}");
            let f = |configured| PartnerForwarding { status, configured }.forwards_automatically();
            assert_eq!(f(true), auto, "{code} terkonfigurasi");
            assert!(
                !f(false),
                "{code} tanpa konfigurasi keluar tidak pernah otomatis"
            );
        }
        assert_eq!(S::parse("Active"), None);
        assert_eq!(S::parse(""), None);
    }
}
