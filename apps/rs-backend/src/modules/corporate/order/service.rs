//! Use case pesanan korporat (CR-047 Paket 2): daftar dan detail untuk HR perusahaan Aktif, serta jalur tulis status
//! lewat `status_flow` yang dipakai pembuatan pesanan (Paket 3) dan pelunasan (Paket 6).
//!
//! Isolasi tenant (ADR-028 butir 1, US-1904 AC3): perusahaan selalu dari `CorporateScope` (keanggotaan sesi), tidak
//! pernah dari permintaan. Daftar memfilter perusahaan di query; detail membaca pemilik lalu
//! `authz::corporate_object` (pesanan perusahaan lain = `404` yang sama dengan tidak ada, percobaannya dicatat di
//! security log), kemudian membaca isi dengan filter perusahaan lagi (pertahanan berlapis). Tidak ada aksi sensitif
//! pada baca pesanan (tanpa data pribadi), jadi tanpa event audit.

use super::domain::{CorporateOrderStatus, LocationKind, OrderRules, actor_may, actor_may_from};
use super::participants::stored_selection;
use super::repo::{self, OrderActor, OrderRepoError, OrderRow, OrderStatusStore};
use super::selection::Selection;
use crate::modules::catalog::api::{
    self as catalog, CatalogError, OfferLabel, PackageKind, TaxTreatment,
};
use crate::modules::corporate::billing::domain::wib_date;
use crate::modules::corporate::billing::service::{self as billing, CurrentInvoiceView};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use authz::{CorporateClientStatus, CorporateScope, corporate_object};
use envelope::{FieldError, Meta};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use sqlx::{PgPool, Postgres, Transaction};
use status_flow::{StatusStore, Step, TransitionError, TransitionRules};
use std::collections::HashMap;
use time::OffsetDateTime;

/// Pola rute detail (untuk pencatatan percobaan lintas perusahaan; bukan URL berisi ID).
pub(super) const DETAIL_ROUTE: &str = "/v1/corporate/orders/{corporate_order_id}";

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Satu pesanan untuk HR.
pub(super) struct OrderView {
    pub(super) id: Uuid,
    /// `catalog_item_id` paket (pilihan layanan rekanan), untuk pesanan pengganti (US-1920 AC2).
    pub(super) offer_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) status: CorporateOrderStatus,
    pub(super) service_name: String,
    pub(super) package_kind: Option<PackageKind>,
    pub(super) partner_name: String,
    pub(super) location_kind: LocationKind,
    pub(super) onsite_address: Option<String>,
    pub(super) participant_count: i32,
    /// Nomor pesanan `PK-YYMMDD-XXXXXX` (TD-573); `None` hanya untuk pesanan tanpa baris nomor.
    pub(super) order_number: Option<String>,
}

/// Jadwal ringkas untuk daftar (tanpa alamat): saat mulai dan zona waktu lokasi (AB-40).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules::corporate) struct ScheduleBrief {
    pub(in crate::modules::corporate) starts_at: OffsetDateTime,
    /// Nama IANA zona waktu jadwal.
    pub(in crate::modules::corporate) time_zone: String,
}

/// Jadwal ringkas dari dua kolom baris daftar; salah satu kosong = baris rusak (bukan ditebak).
pub(super) fn schedule_brief(
    starts_at: Option<OffsetDateTime>,
    time_zone: Option<String>,
) -> Result<Option<ScheduleBrief>, CorporateError> {
    match (starts_at, time_zone) {
        (Some(starts_at), Some(time_zone)) => Ok(Some(ScheduleBrief {
            starts_at,
            time_zone,
        })),
        (None, None) => Ok(None),
        _ => Err(corrupt("schedule_partial")),
    }
}

/// Satu pesanan di daftar HR beserta jadwal berlakunya bila sudah dijadwalkan (kolom "Pelaksanaan", TD-351).
pub(super) struct OrderListItem {
    pub(super) order: OrderView,
    pub(super) schedule: Option<ScheduleBrief>,
}

/// Satu jadwal terdekat untuk Beranda HR (TD-572): pesanan Terjadwal dan jadwal berlakunya.
pub(in crate::modules::corporate) struct UpcomingScheduleView {
    pub(in crate::modules::corporate) order_id: Uuid,
    pub(in crate::modules::corporate) service_name: String,
    pub(in crate::modules::corporate) package_kind: Option<PackageKind>,
    pub(in crate::modules::corporate) partner_name: String,
    pub(in crate::modules::corporate) location_kind: LocationKind,
    pub(in crate::modules::corporate) participant_count: i32,
    pub(in crate::modules::corporate) schedule: ScheduleBrief,
}

/// Satu langkah linimasa status.
pub(super) struct HistoryView {
    pub(super) status: CorporateOrderStatus,
    pub(super) changed_at: OffsetDateTime,
}

/// Harga terkunci untuk HR (AB-81): tanpa harga rekanan, margin, dan pembagian PPN (AB-13).
pub(super) struct LockedPriceView {
    pub(super) priced_at: OffsetDateTime,
    pub(super) unit_price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) billed_participants: i32,
    pub(super) subtotal_idr: i64,
    pub(super) tax_treatment: TaxTreatment,
    pub(super) tax_rate_bp: i32,
    pub(super) tax_base_idr: i64,
    pub(super) tax_idr: i64,
    pub(super) total_idr: i64,
}

/// Detail pesanan: ringkasan, harga terkunci, dan linimasa status.
pub(super) struct OrderDetailView {
    pub(super) order: OrderView,
    pub(super) price: Option<LockedPriceView>,
    /// Invoice berlaku (CR-047 Paket 5a).
    pub(super) invoice: Option<CurrentInvoiceView>,
    pub(super) history: Vec<HistoryView>,
    /// Pilihan peserta saat konfirmasi (CR-051 P4); `None` = pesanan tanpa snapshot (KEPUTUSAN-1427).
    pub(super) selection: Option<Selection>,
    /// Grup snapshot `(ID, nama saat konfirmasi)`.
    pub(super) groups: Vec<(Uuid, String)>,
    /// Jadwal pelaksanaan berlaku (US-1911 AC1); `None` selama belum Terjadwal.
    pub(super) schedule: Option<super::schedule::ScheduleView>,
    /// Perubahan jadwal oleh Layanan Pelanggan, revisi terlama dulu (KEPUTUSAN-1791). HR melihat waktunya saja,
    /// tanpa sebab (catatan internal).
    pub(super) schedule_changes: Vec<super::schedule_change::ScheduleChangeView>,
}

pub(super) fn db_error(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    CorporateError::Database
}

fn catalog_error(e: CatalogError) -> CorporateError {
    match e {
        CatalogError::Database => CorporateError::Database,
        _ => CorporateError::Internal("offer_labels"),
    }
}

pub(super) fn corrupt(what: &'static str) -> CorporateError {
    tracing::error!(error = what, "corporate_order_row_invalid");
    CorporateError::Internal("corporate_order_row_invalid")
}

/// Pertahanan berlapis: middleware kebijakan `corporate_hr` sudah hanya meloloskan perusahaan Aktif.
pub(super) fn require_active(scope: &CorporateScope) -> Result<(), CorporateError> {
    if scope.client_status() == CorporateClientStatus::Active {
        Ok(())
    } else {
        Err(CorporateError::Forbidden)
    }
}

pub(super) fn page_size(limit: Option<i64>) -> Result<i64, CorporateError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(CorporateError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

pub(super) async fn labels(
    pool: &PgPool,
    rows: &[OrderRow],
) -> Result<HashMap<Uuid, OfferLabel>, CorporateError> {
    let mut ids: Vec<Uuid> = rows.iter().map(|r| r.partner_service_offer_id).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(catalog::offer_labels(pool, &ids)
        .await
        .map_err(catalog_error)?
        .into_iter()
        .map(|l| (l.offer_id, l))
        .collect())
}

pub(super) fn to_view(
    r: OrderRow,
    labels: &HashMap<Uuid, OfferLabel>,
) -> Result<OrderView, CorporateError> {
    let label = labels
        .get(&r.partner_service_offer_id)
        .ok_or_else(|| corrupt("offer_missing"))?;
    Ok(OrderView {
        id: r.id,
        offer_id: r.partner_service_offer_id,
        created_at: r.created_at,
        status: CorporateOrderStatus::parse(&r.status).ok_or_else(|| corrupt("status"))?,
        // Salinan saat konfirmasi lebih dulu (TD-353); nama master hanya untuk pesanan tanpa harga terkunci.
        service_name: r
            .locked_service_name
            .unwrap_or_else(|| label.service_name.clone()),
        package_kind: label.package_kind,
        partner_name: r
            .locked_partner_name
            .unwrap_or_else(|| label.partner_name.clone()),
        location_kind: LocationKind::parse(&r.location_kind)
            .ok_or_else(|| corrupt("location_kind"))?,
        onsite_address: r.onsite_address,
        participant_count: r.participant_count,
        order_number: r.order_number,
    })
}

fn list_item(
    mut r: OrderRow,
    labels: &HashMap<Uuid, OfferLabel>,
) -> Result<OrderListItem, CorporateError> {
    let schedule = schedule_brief(r.starts_at.take(), r.time_zone.take())?;
    Ok(OrderListItem {
        order: to_view(r, labels)?,
        schedule,
    })
}

/// Panjang teks pencarian nomor pesanan paling panjang: sepanjang nomor penuh `PK-YYMMDD-XXXXXX` (TD-910).
pub(super) const ORDER_NUMBER_QUERY_MAX_CHARS: usize = 16;

/// Membaca teks pencarian nomor pesanan (TD-910): spasi di tepi dibuang, kosong = tanpa saringan, huruf dijadikan huruf
/// besar (nomor tersimpan berhuruf besar, KEPUTUSAN-1930). Selain huruf/angka ASCII dan tanda hubung, atau lebih dari
/// [`ORDER_NUMBER_QUERY_MAX_CHARS`] karakter, = galat isian `q` (tanpa menggemakan teksnya).
pub(super) fn parse_order_number_query(q: Option<&str>) -> Result<Option<String>, CorporateError> {
    let Some(t) = q.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if t.chars().count() > ORDER_NUMBER_QUERY_MAX_CHARS
        || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "q",
            "invalid_format",
            "Nomor pesanan berisi huruf, angka, atau tanda hubung, paling banyak 16 karakter",
        )]));
    }
    Ok(Some(t.to_ascii_uppercase()))
}

/// Banyaknya pesanan seluruh perusahaan per status UP-80 (tab status daftar pesanan HR, TD-854).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct OrderStatusCounts {
    pub(super) awaiting_payment: i64,
    pub(super) paid_awaiting_schedule: i64,
    pub(super) scheduled: i64,
    pub(super) completed: i64,
    pub(super) cancelled: i64,
    pub(super) closed_manually: i64,
}

impl OrderStatusCounts {
    /// Semua pesanan perusahaan (jumlah seluruh status).
    pub(super) fn total(&self) -> i64 {
        self.awaiting_payment
            .saturating_add(self.paid_awaiting_schedule)
            .saturating_add(self.scheduled)
            .saturating_add(self.completed)
            .saturating_add(self.cancelled)
            .saturating_add(self.closed_manually)
    }

    fn from_rows(rows: Vec<repo::OrderStatusCountRow>) -> Result<Self, CorporateError> {
        let mut c = Self::default();
        for r in rows {
            let slot = match CorporateOrderStatus::parse(&r.status)
                .ok_or_else(|| corrupt("order_status_count"))?
            {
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
}

/// Satu halaman daftar pesanan HR beserta jumlah per status seluruh pesanan perusahaan (TD-854).
pub(super) struct OrderListPage {
    pub(super) items: Vec<OrderListItem>,
    pub(super) meta: Meta,
    pub(super) counts: OrderStatusCounts,
}

/// Daftar pesanan perusahaan pemanggil, terbaru dulu, berhalaman kursor, dengan jadwal berlaku bila ada; `status`
/// menyaring status terkini (TD-854) dan `number` (hasil [`parse_order_number_query`]) menyaring pesanan yang nomornya
/// memuat teks itu (TD-910). Jumlah per status selalu untuk seluruh pesanan perusahaan (tidak dipengaruhi saringan,
/// pencarian, atau halaman; pola KEPUTUSAN-2521), dibaca dalam kueri terpisah sehingga dapat berbeda sesaat dengan
/// halaman bila pesanan berubah status di antara keduanya.
pub(super) async fn list(
    pool: &PgPool,
    scope: &CorporateScope,
    status: Option<CorporateOrderStatus>,
    number: Option<&str>,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<OrderListPage, CorporateError> {
    require_active(scope)?;
    let client_id = scope.corporate_client_id();
    let (items, meta) = list_for_client(pool, client_id, status, number, cursor, limit).await?;
    let counts = OrderStatusCounts::from_rows(
        repo::order_status_counts(pool, client_id)
            .await
            .map_err(db_error)?,
    )?;
    Ok(OrderListPage {
        items,
        meta,
        counts,
    })
}

/// Satu halaman pesanan perusahaan `client_id`, terbaru dulu, dengan jadwal berlaku bila ada, disaring status terkini
/// `status` (TD-854) dan nomor pesanan `number` (TD-910) bila ada. Pemanggil yang
/// menetapkan `client_id`: HR lewat [`list`] (perusahaan dari `CorporateScope`, ADR-028 butir 1) atau Verifikator
/// lewat [`super::backoffice::list_for_company`] (US-1916 AC1).
pub(super) async fn list_for_client(
    pool: &PgPool,
    client_id: Uuid,
    status: Option<CorporateOrderStatus>,
    number: Option<&str>,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<OrderListItem>, Meta), CorporateError> {
    let limit = page_size(limit)?;
    let mut rows = repo::list_orders(
        pool,
        client_id,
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
    let labels = labels(pool, &rows).await?;
    let items = rows
        .into_iter()
        .map(|r| list_item(r, &labels))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Jadwal terdekat perusahaan `client_id` untuk Beranda HR (TD-572): banyaknya pesanan Terjadwal yang hari
/// pelaksanaannya hari ini atau sesudahnya (zona lokasi), dan paling banyak `limit` di antaranya, mulai paling awal
/// dulu. Pemanggil wajib memberi perusahaan dari keanggotaan sesi (ADR-028 butir 1).
pub(in crate::modules::corporate) async fn upcoming_schedules(
    pool: &PgPool,
    client_id: Uuid,
    now: OffsetDateTime,
    limit: i64,
) -> Result<(i64, Vec<UpcomingScheduleView>), CorporateError> {
    let count = repo::count_upcoming_scheduled(pool, client_id, now)
        .await
        .map_err(db_error)?;
    let rows = repo::upcoming_scheduled(pool, client_id, now, limit)
        .await
        .map_err(db_error)?;
    let labels = labels(pool, &rows).await?;
    let items = rows
        .into_iter()
        .map(|r| {
            let item = list_item(r, &labels)?;
            let schedule = item
                .schedule
                .ok_or_else(|| corrupt("upcoming_without_schedule"))?;
            let o = item.order;
            Ok(UpcomingScheduleView {
                order_id: o.id,
                service_name: o.service_name,
                package_kind: o.package_kind,
                partner_name: o.partner_name,
                location_kind: o.location_kind,
                participant_count: o.participant_count,
                schedule,
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    Ok((count, items))
}

/// Detail pesanan `order_id` milik perusahaan pemanggil. Tidak ada atau milik perusahaan lain = `NotFound` yang sama.
pub(super) async fn detail(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    order_id: Uuid,
) -> Result<OrderDetailView, CorporateError> {
    require_active(scope)?;
    let owner = repo::order_owner(pool, order_id).await.map_err(db_error)?;
    let client_id = corporate_object(scope, DETAIL_ROUTE, owner, |c| *c)
        .map_err(|_| CorporateError::NotFound)?;
    let row = repo::find_order(pool, client_id, order_id)
        .await
        .map_err(db_error)?
        .ok_or(CorporateError::NotFound)?;
    let history = repo::status_history(pool, client_id, order_id)
        .await
        .map_err(db_error)?
        .into_iter()
        .map(|h| {
            Ok(HistoryView {
                status: CorporateOrderStatus::parse(&h.to_status)
                    .ok_or_else(|| corrupt("history_status"))?,
                changed_at: h.created_at,
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    let price = repo::locked_price(pool, client_id, order_id)
        .await
        .map_err(db_error)?
        .map(|p| {
            Ok::<_, CorporateError>(LockedPriceView {
                priced_at: p.priced_at,
                unit_price_idr: p.unit_price_idr,
                min_participants: p.min_participants,
                billed_participants: p.billed_participants,
                subtotal_idr: p.subtotal_idr,
                tax_treatment: TaxTreatment::parse(&p.tax_treatment)
                    .ok_or_else(|| corrupt("price_tax_treatment"))?,
                tax_rate_bp: p.tax_rate_bp,
                tax_base_idr: p.tax_base_idr,
                tax_idr: p.tax_idr,
                total_idr: p.total_idr,
            })
        })
        .transpose()?;
    let invoice =
        billing::current_invoice(pool, client_id, order_id, wib_date(clock.now())).await?;
    let participants = stored_selection(pool, client_id, order_id).await?;
    let schedule = super::schedule::find(pool, client_id, order_id).await?;
    let schedule_changes = super::schedule_change::history(pool, client_id, order_id).await?;
    let labels = labels(pool, std::slice::from_ref(&row)).await?;
    let mut order = to_view(row, &labels)?;
    // Status dari riwayat yang sama dengan linimasa (review DBA C9): kepala detail dan langkah terakhir linimasa tidak
    // dapat berbeda walau transisi terjadi di antara dua query. Riwayat kosong = baris rusak (versi 1 wajib ada).
    order.status = history
        .last()
        .map(|h| h.status)
        .ok_or_else(|| corrupt("history_empty"))?;
    Ok(OrderDetailView {
        order,
        price,
        invoice,
        history,
        selection: participants.selection,
        groups: participants.groups,
        schedule,
        schedule_changes,
    })
}

/// Galat jalur tulis status pesanan.
#[derive(Debug, PartialEq, Eq)]
pub enum OrderTransitionError {
    /// Transisi tidak sah dari status terkini (termasuk transisi yang menunggu PT-63).
    NotAllowed,
    /// Kalah bersaing berulang kali.
    Contended,
    /// Pesanan tidak ada atau milik perusahaan lain (tanpa membedakan keduanya; tidak ada baris yang ditulis).
    OrderNotFound,
    /// Pelaku tidak boleh melakukan transisi ini (tabel pelaku per transisi, KEPUTUSAN-1164), atau HR bukan anggota
    /// aktif perusahaan pemilik pesanan.
    ActorNotAllowed,
    /// Proyeksi menyimpang dari riwayat: pemanggil membatalkan transaksi lalu mencatat kejadian keamanan
    /// (`observability::security::status_projection_mismatch("corporate_order", id)`, ADR-008 butir 4).
    ProjectionMismatch,
    /// Galat database atau baris rusak.
    Storage,
}

/// Satu transisi status pesanan `order_id` milik `corporate_client_id` ke `to` di dalam transaksi pemanggil, lewat
/// `status_flow::transition` dengan [`OrderRules`]. Versi 1 = pesanan baru. Urutan pemeriksaan (KEPUTUSAN-1164):
/// tabel pelaku per transisi ([`actor_may`]), keanggotaan aktif HR di perusahaan pemilik, lalu kepemilikan pesanan
/// (di `current()` dan `append`), aturan transisi, riwayat, dan proyeksi. Tipe `Transaction` mencegah pemanggilan dalam
/// mode autocommit (riwayat tanpa proyeksi). `reason_code` disimpan di riwayat (hanya pembatalan, KEPUTUSAN-1434).
pub(in crate::modules::corporate) async fn transition(
    tx: &mut Transaction<'_, Postgres>,
    order_id: Uuid,
    corporate_client_id: Uuid,
    to: CorporateOrderStatus,
    actor: OrderActor,
    reason_code: Option<&'static str>,
    correlation_id: CorrelationId,
) -> Result<Step<CorporateOrderStatus>, OrderTransitionError> {
    if !actor_may(to, actor.kind()) {
        return Err(OrderTransitionError::ActorNotAllowed);
    }
    if let OrderActor::CorporateAdmin(account_id) = actor {
        let member = repo::is_active_member(&mut *tx, account_id, corporate_client_id)
            .await
            .map_err(|_| OrderTransitionError::Storage)?;
        if !member {
            return Err(OrderTransitionError::ActorNotAllowed);
        }
    }
    let mut store = OrderStatusStore {
        conn: &mut *tx,
        order_id,
        corporate_client_id,
        event_id: new_id(),
        actor,
        reason_code,
        correlation_id,
    };
    // Tujuan Menunggu pembayaran: pelaku dibedakan menurut status asal (pesanan baru hanya HR; kembali dari Lunas hanya
    // admin Ruang Sehat, KEPUTUSAN-1549). Bila status berubah setelah dibaca, `status_flow` menilai ulang transisinya.
    // Transisi yang memang tidak ada (mis. pesanan lahir dua kali) tetap `NotAllowed`, bukan `ActorNotAllowed`.
    if to == CorporateOrderStatus::AwaitingPayment {
        let from = store.current().await.map_err(|e| match e {
            OrderRepoError::NotFound => OrderTransitionError::OrderNotFound,
            OrderRepoError::Corrupt | OrderRepoError::Database => OrderTransitionError::Storage,
        })?;
        let from = from.map(|c| c.status);
        if !OrderRules.allows(from, to) {
            return Err(OrderTransitionError::NotAllowed);
        }
        if !actor_may_from(from, to, actor.kind()) {
            return Err(OrderTransitionError::ActorNotAllowed);
        }
    }
    status_flow::transition(&mut store, &OrderRules, to)
        .await
        .map_err(|e| match e {
            TransitionError::NotAllowed { .. } => OrderTransitionError::NotAllowed,
            TransitionError::Contended => OrderTransitionError::Contended,
            TransitionError::ProjectionMismatch => OrderTransitionError::ProjectionMismatch,
            TransitionError::Store(OrderRepoError::NotFound) => OrderTransitionError::OrderNotFound,
            TransitionError::VersionOverflow
            | TransitionError::Store(OrderRepoError::Corrupt | OrderRepoError::Database) => {
                OrderTransitionError::Storage
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(e: CorporateError) -> Option<String> {
        match e {
            CorporateError::Validation(f) => f.first().map(|f| f.field.clone()),
            _ => None,
        }
    }

    // trace: TD-910 (cari pesanan menurut nomor), TD-854
    #[test]
    fn an_order_number_query_is_trimmed_upper_cased_and_limited_to_number_characters() {
        assert_eq!(parse_order_number_query(None).ok(), Some(None));
        assert_eq!(parse_order_number_query(Some("   ")).ok(), Some(None));
        assert_eq!(
            parse_order_number_query(Some(" pk-261220-7k3qxp ")).ok(),
            Some(Some("PK-261220-7K3QXP".to_string()))
        );
        assert_eq!(
            parse_order_number_query(Some("7k3")).ok(),
            Some(Some("7K3".to_string()))
        );
        // Negatif: karakter pola LIKE, spasi di tengah, karakter kontrol, huruf non-ASCII, dan lebih dari 16 karakter
        // ditolak sebagai isian `q`.
        for bad in [
            "PK%",
            "PK_1",
            "PK 26",
            "PK-26122\u{0}",
            "\u{c4}7K3",
            "PK-261220-7K3QXPX",
        ] {
            let e = parse_order_number_query(Some(bad)).expect_err(bad);
            assert_eq!(field(e).as_deref(), Some("q"), "{bad}");
        }
    }
}
