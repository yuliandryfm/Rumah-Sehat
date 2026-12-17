//! Layanan korporat peserta di aplikasi pasien (US-1911 AC3; ADR-028 butir 2, AB-87). `GET /patient/v1/corporate-services`
//! (realm `pasien`): pesanan korporat yang ditautkan akun pemanggil sendiri lewat undangan yang diterimanya (US-1908
//! AC3), beserta jadwal berlaku bila sudah ditetapkan (tanggal, jam dengan zona waktu lokasi AB-40, lokasi, dan revisi
//! bila jadwal pernah diubah Layanan Pelanggan, KEPUTUSAN-1791).
//!
//! Akun dari token, tidak pernah dari permintaan; tidak ada ID yang dapat dipalsukan. Tanpa harga, invoice, data peserta
//! lain, dan data HR. Bukan aksi sensitif (data penautan milik pemanggil sendiri), jadi tanpa event audit; respons
//! `no-store`.

use super::domain::{CorporateOrderStatus, LocationKind};
use super::schedule::{ScheduleRow, ScheduleView, partner_addresses, to_view};
use super::service::{corrupt, db_error};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use envelope::{FieldError, Meta};
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Satu layanan korporat peserta.
pub(super) struct PatientServiceView {
    pub(super) order_id: Uuid,
    pub(super) linked_at: OffsetDateTime,
    pub(super) company_name: String,
    pub(super) service_name: String,
    pub(super) partner_name: String,
    pub(super) status: CorporateOrderStatus,
    pub(super) location_kind: LocationKind,
    pub(super) schedule: Option<ScheduleView>,
}

struct Row {
    corporate_order_id: Uuid,
    linked_at: OffsetDateTime,
    company_name: String,
    service_name: Option<String>,
    partner_name: Option<String>,
    status: String,
    location_kind: String,
    onsite_address: Option<String>,
    partner_id: Uuid,
    starts_at: Option<OffsetDateTime>,
    time_zone: Option<String>,
    scheduled_at: Option<OffsetDateTime>,
    revision: Option<i32>,
    changed_at: Option<OffsetDateTime>,
}

fn page_size(limit: Option<i64>) -> Result<i64, CorporateError> {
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

/// Pesanan korporat yang ditautkan akun pasien `account_id`, penautan terbaru dulu, berhalaman kursor
/// (saat penautan, ID pesanan).
pub(super) async fn list(
    pool: &PgPool,
    account_id: Uuid,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<PatientServiceView>, Meta), CorporateError> {
    let limit = page_size(limit)?;
    // Nama paket dan rekanan dari salinan saat konfirmasi (harga terkunci); pesanan korporat yang dapat mengundang
    // peserta selalu punya salinan itu (US-1906 AC2), jadi baris tanpa salinan = data rusak.
    let mut rows = sqlx::query_as!(
        Row,
        r#"SELECT o.id AS corporate_order_id, r.created_at AS linked_at, c.legal_name AS company_name,
                  l.service_name AS "service_name?", l.partner_name AS "partner_name?", st.status,
                  o.location_kind, o.onsite_address, o.partner_id,
                  COALESCE(ch.starts_at, sc.starts_at) AS "starts_at?", COALESCE(ch.time_zone, sc.time_zone) AS "time_zone?",
                  sc.created_at AS "scheduled_at?",
                  CASE WHEN sc.id IS NULL THEN NULL ELSE COALESCE(ch.revision, 0) END AS "revision?",
                  ch.created_at AS "changed_at?"
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           JOIN app.corporate_order o
             ON o.id = i.corporate_order_id AND o.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = o.id AND st.corporate_client_id = o.corporate_client_id
           JOIN app.corporate_client c ON c.id = o.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           LEFT JOIN app.corporate_order_schedule sc
             ON sc.corporate_order_id = o.id AND sc.corporate_client_id = o.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone, c.revision, c.created_at FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE r.account_id = $1 AND r.decision = 'accepted'
             AND ($2::timestamptz IS NULL OR (r.created_at, o.id) < ($2, $3))
           ORDER BY r.created_at DESC, o.id DESC
           LIMIT $4"#,
        account_id,
        cursor.map(|c| c.submitted_at),
        cursor.map(|c| c.id),
        limit.saturating_add(1),
    )
    .fetch_all(pool)
    .await
    .map_err(db_error)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last()
            .map(|r| QueueCursor::after(r.linked_at, r.corporate_order_id).encode())
    } else {
        None
    };
    let mut partners: Vec<Uuid> = rows
        .iter()
        .filter(|r| r.starts_at.is_some())
        .map(|r| r.partner_id)
        .collect();
    partners.sort_unstable();
    partners.dedup();
    let addresses = partner_addresses(pool, &partners).await?;
    let items = rows
        .into_iter()
        .map(|r| {
            let schedule = match (r.starts_at, r.time_zone, r.scheduled_at, r.revision) {
                (Some(starts_at), Some(time_zone), Some(scheduled_at), Some(revision)) => {
                    Some(to_view(
                        ScheduleRow {
                            starts_at,
                            time_zone,
                            scheduled_at,
                            partner_id: r.partner_id,
                            location_kind: r.location_kind.clone(),
                            onsite_address: r.onsite_address.clone(),
                            revision,
                            changed_at: r.changed_at,
                        },
                        &addresses,
                    )?)
                }
                (None, None, None, None) => None,
                _ => return Err(corrupt("schedule_columns")),
            };
            Ok(PatientServiceView {
                order_id: r.corporate_order_id,
                linked_at: r.linked_at,
                company_name: r.company_name,
                service_name: r
                    .service_name
                    .ok_or_else(|| corrupt("price_lock_missing"))?,
                partner_name: r
                    .partner_name
                    .ok_or_else(|| corrupt("price_lock_missing"))?,
                status: CorporateOrderStatus::parse(&r.status).ok_or_else(|| corrupt("status"))?,
                location_kind: LocationKind::parse(&r.location_kind)
                    .ok_or_else(|| corrupt("location_kind"))?,
                schedule,
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}
