//! Penjadwalan pesanan korporat setelah lunas (US-1911; BR-142, BR-135, AB-40, AB-83; ADR-036 butir 7). Modul kritis T1
//! (penagihan ADR-015/ADR-036; isolasi tenant ADR-028).
//!
//! **Pihak yang menetapkan jadwal `[TIDAK DIKETAHUI]`** (US-1911 AC1 "pihak dan cara konfirmasi rekanan: PT-63"). Tabel
//! pelaku transisi pesanan (KEPUTUSAN-1164) hanya mengizinkan admin Ruang Sehat ke Terjadwal, jadi penetapan dibangun
//! sebagai aksi backoffice: admin mencatat jadwal yang sudah dikonfirmasi klinik pelaksana di luar sistem. Sub-peran
//! yang boleh: `policy::ORDER_SCHEDULER_ROLES` (usulan teknis, menunggu jawaban pemilik; lihat kebijakan `policy::order_scheduler`).
//!
//! `PUT /backoffice/v1/corporate-orders/{corporate_order_id}/schedule`, SATU transaksi `audit::in_audited_tx`:
//! 1. waktu mulai wajib sesudah saat ini (jam aplikasi), selain itu `422` `1001` tanpa efek;
//! 2. pesanan tidak ada = `404` `3001`;
//! 3. proyeksi invoice berlaku pesanan dikunci lebih dulu, lalu proyeksi pesanan (`FOR UPDATE`), urutan yang sama dengan
//!    pelunasan, pembalik alokasi, dan pembatalan, sehingga penjadwalan tidak berlomba dengan pembalik Lunas;
//! 4. pesanan Menunggu pembayaran atau invoice belum Lunas = `409` `3175` (AC2, AB-83); status lain (Terjadwal,
//!    Dibatalkan, Selesai, Ditutup manual) = `409` `3005`;
//! 5. pesanan → Terjadwal (pelaku admin Ruang Sehat) lewat `status_flow` di savepoint, lalu baris
//!    `corporate_order_schedule` dengan zona waktu rekanan pelaksana (AB-40). Penjaga database
//!    `tg_co_schedule_requires_paid` menolak jadwal tanpa status Terjadwal dan invoice Lunas (lapis kedua AB-83);
//! 6. pesan `order_scheduled` ke outbox integrasi untuk rekanan pelaksana (US-1917 AC1, `partner_message`): isi beserta
//!    data peserta minimal disusun saat dikirim, E-17 dicatat pekerja outbox. Rekanan tanpa integrasi aktif = tanpa
//!    baris outbox + peringatan log, jadwal tetap tersimpan (PT-74);
//! 7. `[USER]` KEPUTUSAN-1809 (pola KEPUTUSAN-1799): email `corporate_order_scheduled` ke setiap HR aktif perusahaan
//!    dan notifikasi `corporate_service_scheduled` (email + di dalam aplikasi) ke setiap akun peserta yang menautkan
//!    undangan pesanan ini (sama dengan penerima `GET /patient/v1/corporate-services`). Email memuat tanggal
//!    dan jam dalam zona waktu lokasi yang dibaca saat kirim (`schedule_notice.rs`), ditambah nama layanan untuk HR
//!    saja (email peserta tanpa nama layanan, preseden US-1908); payload job hanya ID.
//!    Penetapan kedua ditolak `409` `3005` dan transaksinya batal, sehingga pemberitahuan tidak pernah terkirim ganda;
//! 8. event E-09 `corporate_order_scheduled` bertenant perusahaan: status asal dan tujuan, tanpa alamat dan peserta.
//!
//! Perubahan jadwal sesudah Terjadwal oleh Layanan Pelanggan (KEPUTUSAN-1791) ada di `schedule_change.rs`; [`find`]
//! mengembalikan jadwal berlaku (perubahan terakhir, atau jadwal awal). Belum dibangun (menunggu keputusan, tidak
//! dikarang): jadwal per sesi dan preferensi jadwal dari HR (PT-63).

use super::confirm::ORDER_POLICY;
use super::domain::{CorporateOrderStatus, LocationKind};
use super::partner_message::{self, PaidMessage, PaidMessageError};
use super::repo::{self as order_repo, OrderActor};
use super::service::{self, OrderTransitionError, db_error};
use crate::modules::catalog::api as catalog;
use crate::modules::corporate::billing::domain::InvoiceStatus;
use crate::modules::corporate::billing::order_cancel;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::modules::notification::api::{
    CorporateNotificationEvent, NotificationEvent, enqueue_corporate, notify_patient,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef,
    Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{Connection, PgConnection, PgPool};
use time::OffsetDateTime;

/// Pola rute penetapan jadwal (security log; bukan URL berisi ID).
pub(super) const SCHEDULE_ROUTE: &str =
    "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule";
const SCHEDULED_ACTION: &str = "corporate_order_scheduled";

/// Jadwal satu pesanan (AC1, AB-40): saat mulai, zona waktu lokasi rekanan, dan alamat lokasi pelaksanaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules::corporate) struct ScheduleView {
    pub(in crate::modules::corporate) starts_at: OffsetDateTime,
    /// Nama IANA zona rekanan pelaksana saat jadwal ditetapkan.
    pub(in crate::modules::corporate) time_zone: String,
    /// Saat jadwal ditetapkan (jam database).
    pub(in crate::modules::corporate) scheduled_at: OffsetDateTime,
    /// Alamat pelaksanaan: alamat on-site pesanan, atau alamat rekanan pelaksana untuk lokasi di rekanan (brief KR-37).
    pub(in crate::modules::corporate) location_address: String,
    /// Revisi jadwal berlaku: 0 = jadwal awal, 1, 2, ... = sesudah perubahan jadwal (KEPUTUSAN-1791).
    pub(in crate::modules::corporate) revision: i32,
    /// Saat perubahan jadwal terakhir; kosong bila jadwal belum pernah diubah.
    pub(in crate::modules::corporate) changed_at: Option<OffsetDateTime>,
}

/// Baris jadwal beserta lokasi pesanan (tanpa alamat rekanan; itu milik modul katalog).
pub(in crate::modules::corporate) struct ScheduleRow {
    pub(in crate::modules::corporate) starts_at: OffsetDateTime,
    pub(in crate::modules::corporate) time_zone: String,
    pub(in crate::modules::corporate) scheduled_at: OffsetDateTime,
    pub(in crate::modules::corporate) partner_id: Uuid,
    pub(in crate::modules::corporate) location_kind: String,
    pub(in crate::modules::corporate) onsite_address: Option<String>,
    pub(in crate::modules::corporate) revision: i32,
    pub(in crate::modules::corporate) changed_at: Option<OffsetDateTime>,
}

/// Alamat rekanan `partner_id` (alamat, kota, provinsi) untuk lokasi "di rekanan".
pub(in crate::modules::corporate) async fn partner_addresses(
    pool: &PgPool,
    partner_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, String>, CorporateError> {
    if partner_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    Ok(catalog::partner_cards(pool, partner_ids)
        .await
        .map_err(|_| CorporateError::Database)?
        .into_iter()
        .map(|c| {
            (
                c.id,
                format!("{}, {}, {}", c.address_line, c.city_name, c.province_name),
            )
        })
        .collect())
}

/// Menggabungkan baris jadwal dengan alamat lokasinya.
pub(in crate::modules::corporate) fn to_view(
    row: ScheduleRow,
    partner_addresses: &std::collections::HashMap<Uuid, String>,
) -> Result<ScheduleView, CorporateError> {
    let location_address = match LocationKind::parse(&row.location_kind) {
        Some(LocationKind::Onsite) => row
            .onsite_address
            .ok_or_else(|| service::corrupt("onsite_address_missing"))?,
        Some(LocationKind::PartnerSite) => partner_addresses
            .get(&row.partner_id)
            .cloned()
            .ok_or_else(|| service::corrupt("partner_missing"))?,
        None => return Err(service::corrupt("location_kind")),
    };
    Ok(ScheduleView {
        starts_at: row.starts_at,
        time_zone: row.time_zone,
        scheduled_at: row.scheduled_at,
        location_address,
        revision: row.revision,
        changed_at: row.changed_at,
    })
}

/// Jadwal berlaku pesanan `order_id` milik perusahaan `client_id` (perubahan terakhir, atau jadwal awal); `None` = belum
/// dijadwalkan.
pub(in crate::modules::corporate) async fn find(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<ScheduleView>, CorporateError> {
    let Some(row) = sqlx::query_as!(
        ScheduleRow,
        r#"SELECT COALESCE(ch.starts_at, s.starts_at) AS "starts_at!", COALESCE(ch.time_zone, s.time_zone) AS "time_zone!",
                  s.created_at AS scheduled_at, o.partner_id, o.location_kind, o.onsite_address,
                  COALESCE(ch.revision, 0) AS "revision!", ch.created_at AS "changed_at?"
           FROM app.corporate_order_schedule s
           JOIN app.corporate_order o
             ON o.id = s.corporate_order_id AND o.corporate_client_id = s.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone, c.revision, c.created_at FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = s.corporate_order_id AND c.corporate_client_id = s.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE s.corporate_order_id = $1 AND s.corporate_client_id = $2"#,
        order_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(db_error)?
    else {
        return Ok(None);
    };
    let addresses = partner_addresses(pool, &[row.partner_id]).await?;
    to_view(row, &addresses).map(Some)
}

/// Pemilik dan rekanan pelaksana pesanan `order_id` (tanpa filter tenant: rute backoffice lintas perusahaan).
pub(super) struct OrderTarget {
    pub(super) corporate_client_id: Uuid,
    pub(super) partner_id: Uuid,
}

pub(super) async fn order_target(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<OrderTarget>, sqlx::Error> {
    sqlx::query_as!(
        OrderTarget,
        "SELECT corporate_client_id, partner_id FROM app.corporate_order WHERE id = $1",
        order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Akun peserta yang menautkan undangan pesanan `order_id` (penerima yang sama dengan `patient_services::list`).
pub(super) async fn linked_accounts(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT r.account_id AS "account_id!"
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2
             AND r.decision = 'accepted' AND r.account_id IS NOT NULL
           ORDER BY 1"#,
        order_id,
        client_id,
    )
    .fetch_all(conn)
    .await
}

async fn insert(
    conn: &mut PgConnection,
    created_by: Uuid,
    client_id: Uuid,
    order_id: Uuid,
    starts_at: OffsetDateTime,
    time_zone: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order_schedule \
             (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        new_id(),
        created_by,
        order_id,
        client_id,
        starts_at,
        time_zone,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

pub(super) fn actor(principal: &Principal) -> Result<Actor, CorporateError> {
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

pub(super) fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

/// Peta galat jalur tulis status pesanan (TD-352 butir 4).
fn transition_error(e: OrderTransitionError, order_id: Uuid, account_id: Uuid) -> CorporateError {
    match e {
        OrderTransitionError::OrderNotFound => CorporateError::NotFound,
        OrderTransitionError::ActorNotAllowed => {
            security::access_denied(
                Some(account_id),
                SCHEDULE_ROUTE,
                AccessDenial::RoleNotAllowed,
            );
            CorporateError::Forbidden
        }
        OrderTransitionError::ProjectionMismatch => {
            security::status_projection_mismatch("corporate_order", order_id);
            CorporateError::Internal("status_projection_mismatch")
        }
        OrderTransitionError::Contended | OrderTransitionError::NotAllowed => {
            CorporateError::StatusConflict
        }
        OrderTransitionError::Storage => CorporateError::Database,
    }
}

/// Keputusan murni atas status pesanan dan invoice berlaku yang sudah dikunci (AC2, AB-83).
fn check_schedulable(
    order: CorporateOrderStatus,
    invoice: Option<InvoiceStatus>,
) -> Result<(), CorporateError> {
    match order {
        CorporateOrderStatus::PaidAwaitingSchedule => {}
        CorporateOrderStatus::AwaitingPayment => return Err(CorporateError::OrderNotPaid),
        _ => return Err(CorporateError::StatusConflict),
    }
    // Lunas menurut AB-82: invoice berlaku Lunas. Tanpa invoice atau invoice lain = belum lunas (gagal-tertutup).
    if invoice == Some(InvoiceStatus::Paid) {
        Ok(())
    } else {
        Err(CorporateError::OrderNotPaid)
    }
}

/// Validasi waktu mulai: wajib sesudah `now` (AC1). Batas atas tidak ditetapkan dokumen dan tidak dikarang.
pub(super) fn validate_starts_at(
    starts_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<(), CorporateError> {
    if starts_at > now {
        Ok(())
    } else {
        Err(CorporateError::Validation(vec![FieldError::new(
            "starts_at",
            "not_in_future",
            "Waktu mulai harus setelah saat ini",
        )]))
    }
}

fn scheduled_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    order_id: Uuid,
    version: i32,
) -> Result<AuditEvent, CorporateError> {
    let action =
        Code::new(SCHEDULED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        EventCode::E09,
        action,
        actor,
        ObjectRef::with_uuid(&ORDER_POLICY, order_id).version(version),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        Some(code_value(
            CorporateOrderStatus::PaidAwaitingSchedule.as_str(),
        )?),
        Some(code_value(CorporateOrderStatus::Scheduled.as_str())?),
    )))
}

/// Menetapkan jadwal pesanan `order_id` mulai `starts_at`. Lihat dokumentasi modul.
pub(super) async fn set(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    order_id: Uuid,
    starts_at: OffsetDateTime,
) -> Result<ScheduleView, CorporateError> {
    // Pertahanan berlapis: middleware kebijakan rute sudah menolak sub-peran lain.
    if !policy::holds_any(principal, policy::ORDER_SCHEDULER_ROLES) {
        security::access_denied(
            Some(principal.account_id()),
            SCHEDULE_ROUTE,
            AccessDenial::RoleNotAllowed,
        );
        return Err(CorporateError::Forbidden);
    }
    let now = clock.now();
    validate_starts_at(starts_at, now)?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = SCHEDULE_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let tx_actor = actor(principal)?;
    let context = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::Backoffice).ip(ip),
    );
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let target = order_target(&mut *conn, order_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let client_id = target.corporate_client_id;
            let invoice = order_cancel::lock_current(&mut *conn, client_id, order_id).await?;
            let state = order_repo::lock_order_state(&mut *conn, client_id, order_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let status = CorporateOrderStatus::parse(&state.status)
                .ok_or_else(|| service::corrupt("status"))?;
            check_schedulable(status, invoice.as_ref().map(|i| i.status))?;
            let time_zone = catalog::partner_time_zone(&mut *conn, target.partner_id)
                .await
                .map_err(|_| CorporateError::Database)?
                .ok_or_else(|| service::corrupt("partner_missing"))?;
            let mut sp = conn.begin().await.map_err(db_error)?;
            let step = service::transition(
                &mut sp,
                order_id,
                client_id,
                CorporateOrderStatus::Scheduled,
                OrderActor::RsAdmin(account_id),
                None,
                correlation_id,
            )
            .await
            .map_err(|e| transition_error(e, order_id, account_id))?;
            sp.commit().await.map_err(db_error)?;
            if step.version != state.version + 1 {
                return Err(CorporateError::StatusConflict);
            }
            insert(
                &mut *conn, account_id, client_id, order_id, starts_at, &time_zone,
            )
            .await
            .map_err(db_error)?;
            // US-1917 AC1: penerusan pesanan Terjadwal ke rekanan pelaksana lewat outbox di transaksi yang sama.
            match partner_message::enqueue_order_scheduled(
                &mut *conn,
                client_id,
                order_id,
                starts_at,
                correlation_id,
                now,
            )
            .await
            {
                Ok(PaidMessage::Queued) => {}
                // PT-74 `[TIDAK DIKETAHUI]`: jadwal sudah dikonfirmasi dengan klinik di luar sistem, jadi penjadwalan
                // tetap tersimpan; penerusan untuk klinik tanpa integrasi aktif ditindaklanjuti manual (TD-738).
                Ok(PaidMessage::PartnerNotIntegrated) => {
                    tracing::warn!(
                        corporate_order_id = %order_id,
                        "corporate_order_forward_partner_not_integrated"
                    );
                }
                Err(PaidMessageError::Unavailable) => return Err(CorporateError::Database),
                Err(PaidMessageError::Invalid) => {
                    return Err(CorporateError::Internal("partner_message_invalid"));
                }
            }
            // KEPUTUSAN-1809: HR dan peserta tertaut diberi tahu di transaksi yang sama (tersimpan atau batal bersama).
            let tx_clock = FixedClock::new(now);
            enqueue_corporate(
                &mut *conn,
                CorporateNotificationEvent::OrderScheduled,
                client_id,
                order_id,
                &tx_clock,
            )
            .await
            .map_err(|_| CorporateError::Database)?;
            for account in linked_accounts(&mut *conn, client_id, order_id)
                .await
                .map_err(db_error)?
            {
                notify_patient(
                    &mut *conn,
                    NotificationEvent::CorporateServiceScheduled,
                    account,
                    order_id,
                    &tx_clock,
                )
                .await
                .map_err(|_| CorporateError::Database)?;
            }
            let events = vec![scheduled_event(
                tx_actor,
                &context,
                client_id,
                order_id,
                step.version,
            )?];
            Ok((client_id, events))
        })
    })
    .await;
    match result {
        Ok(client_id) => {
            tracing::info!(corporate_order_id = %order_id, "corporate_order_scheduled");
            find(pool, client_id, order_id)
                .await?
                .ok_or(CorporateError::Internal("schedule_missing"))
        }
        Err(AuditedTxError::Work(e)) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use authz::AdminSubRole;
    use envelope::ApiError;
    use time::macros::datetime;

    // trace: US-1911 AC2 (negatif, belum lunas = 3175), AB-83; status lain = 3005
    #[test]
    fn only_a_paid_order_with_a_paid_invoice_can_be_scheduled() {
        use CorporateOrderStatus as S;
        assert!(check_schedulable(S::PaidAwaitingSchedule, Some(InvoiceStatus::Paid)).is_ok());
        let rc = |o, i| {
            check_schedulable(o, i)
                .err()
                .map(|e| e.response_code().as_str().to_owned())
        };
        assert_eq!(
            rc(S::AwaitingPayment, Some(InvoiceStatus::Issued)).as_deref(),
            Some("3175")
        );
        assert_eq!(
            rc(S::AwaitingPayment, Some(InvoiceStatus::Overdue)).as_deref(),
            Some("3175")
        );
        // Proyeksi pesanan Lunas tetapi invoice berlaku tidak Lunas (mis. data lama): tetap ditolak, gagal-tertutup.
        for inv in [
            None,
            Some(InvoiceStatus::Issued),
            Some(InvoiceStatus::Cancelled),
        ] {
            assert_eq!(rc(S::PaidAwaitingSchedule, inv).as_deref(), Some("3175"));
        }
        for s in [S::Scheduled, S::Cancelled, S::Completed] {
            assert_eq!(rc(s, Some(InvoiceStatus::Paid)).as_deref(), Some("3005"));
        }
    }

    // trace: US-1911 AC1 (waktu mulai di masa depan)
    #[test]
    fn the_start_must_be_in_the_future() {
        let now = datetime!(2027-01-10 03:00 UTC);
        assert!(validate_starts_at(datetime!(2027-01-10 03:00:01 UTC), now).is_ok());
        for bad in [now, datetime!(2027-01-09 03:00 UTC)] {
            let e = validate_starts_at(bad, now).unwrap_err();
            assert_eq!(e.response_code().as_str(), "1001");
        }
    }

    // trace: US-1911 AC1 (audit E-09), ADR-009 butir 7
    #[test]
    fn the_audit_action_is_a_valid_code() {
        assert!(Code::new(SCHEDULED_ACTION).is_ok());
        assert_eq!(
            policy::ORDER_SCHEDULER_ROLES,
            &[AdminSubRole::CustomerService]
        );
    }
}
