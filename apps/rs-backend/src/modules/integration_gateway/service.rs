//! Use case sinkron slot rekanan (US-1402 AC1, AC2; ADR-014 butir 4 dan 6): satu pesan = satu transaksi. Baris rekanan
//! dikunci lebih dulu, sehingga pesan rekanan yang sama berurutan dan pemeriksaan kunci idempotensi tidak berbalapan.
//! Kunci sama + hash sama = respons tersimpan dikembalikan tanpa efek kedua; hash berbeda = `3006` tanpa efek.

use super::domain::{IDEMPOTENCY_TTL, SlotChanges};
use super::error::GatewayError;
use super::repo::{self, NewKey, RepoError};
use crate::modules::catalog::api::{self as catalog, CatalogError, SlotSyncCounts, SlotUpsert};
use crate::modules::corporate::api as corporate;
use audit::{AuditedTxError, in_audited_tx};
use authz::PartnerClient;
use envelope::FieldError;
use foundation::Clock;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Pesan sinkron yang sudah divalidasi.
pub(super) enum SyncMessage {
    /// Perubahan slot (`POST /partner/v1/slot-changes`).
    Changes(SlotChanges),
    /// Snapshot slot satu layanan (`PUT /partner/v1/services/{service_external_id}/slots`).
    Snapshot {
        service_external_id: String,
        slots: Vec<SlotUpsert>,
    },
}

/// Kunci idempotensi dan hash permintaan.
pub(super) struct Idempotency<'a> {
    pub(super) key: &'a str,
    pub(super) request_hash: [u8; 32],
}

fn repo_error(e: RepoError) -> GatewayError {
    match e {
        RepoError::Unavailable => GatewayError::Unavailable,
        RepoError::Database => GatewayError::Internal("integration_gateway_repo"),
    }
}

fn catalog_error(e: CatalogError) -> GatewayError {
    match e {
        CatalogError::Database => GatewayError::Unavailable,
        _ => GatewayError::Internal("partner_slot_sync"),
    }
}

fn tx_error(e: sqlx::Error) -> GatewayError {
    repo_error(repo::map_db(e))
}

/// Menerapkan `message` rekanan `client` sekali untuk kunci idempotensi `idem`. Mengembalikan objek `data` respons
/// (baru, atau yang tersimpan untuk kiriman ulang).
pub(super) async fn sync(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: Idempotency<'_>,
    message: SyncMessage,
) -> Result<Value, GatewayError> {
    let mut tx = pool.begin().await.map_err(tx_error)?;
    let Some(time_zone) = catalog::lock_partner_for_sync(&mut tx, client.scope())
        .await
        .map_err(catalog_error)?
    else {
        // Rekanan dihapus di antara penegakan dan transaksi ini.
        return Err(GatewayError::NotFound);
    };
    let now = clock.now();
    if let Some(stored) = repo::find_key(&mut tx, client.integration_client_id(), idem.key)
        .await
        .map_err(repo_error)?
    {
        if stored.expires_at > now {
            if stored.request_hash.as_slice() != idem.request_hash.as_slice() {
                return Err(GatewayError::IdempotencyConflict);
            }
            if stored.response_status != 200 {
                return Err(GatewayError::Internal("idempotency_stored_status"));
            }
            return Ok(stored.response_body.unwrap_or_else(|| json!({})));
        }
        // Kedaluwarsa (lebih dari 7 hari): kunci boleh dipakai lagi sebagai pesan baru.
        repo::delete_key(&mut tx, stored.id)
            .await
            .map_err(repo_error)?;
    }
    let counts: SlotSyncCounts = match &message {
        SyncMessage::Changes(c) => catalog::apply_slot_changes(
            &mut tx,
            client.scope(),
            &time_zone,
            now,
            &c.upserts,
            &c.removals,
        )
        .await
        .map_err(catalog_error)?,
        SyncMessage::Snapshot {
            service_external_id,
            slots,
        } => catalog::replace_service_slots(
            &mut tx,
            client.scope(),
            &time_zone,
            now,
            service_external_id,
            slots,
        )
        .await
        .map_err(catalog_error)?,
    };
    let expires_at = now
        .checked_add(IDEMPOTENCY_TTL)
        .ok_or(GatewayError::Internal("idempotency_expiry"))?;
    let synced_at = now
        .format(&Rfc3339)
        .map_err(|_| GatewayError::Internal("synced_at_format"))?;
    let data = json!({
        "upserted_count": counts.upserted,
        "removed_count": counts.removed,
        "synced_at": synced_at,
    });
    repo::insert_key(
        &mut tx,
        &NewKey {
            client_id: client.integration_client_id(),
            key: idem.key,
            request_hash: &idem.request_hash,
            created_at: now,
            expires_at,
            response_status: 200,
            response_body: &data,
        },
    )
    .await
    .map_err(repo_error)?;
    tx.commit().await.map_err(tx_error)?;
    Ok(data)
}

/// Kegagalan di dalam transaksi pesan kehadiran: galat sungguhan, kiriman ulang (respons tersimpan), atau pesan tanpa
/// perubahan (transaksi beraudit tidak boleh tanpa event; kunci disimpan di transaksi biasa).
enum AttendanceTxFail {
    Gateway(GatewayError),
    Replay(Value),
    Unchanged(Value),
}

impl From<GatewayError> for AttendanceTxFail {
    fn from(e: GatewayError) -> Self {
        Self::Gateway(e)
    }
}

fn attendance_error(e: corporate::PartnerAttendanceError) -> GatewayError {
    use corporate::PartnerAttendanceError as E;
    match e {
        E::UnknownReferences(indices) => GatewayError::Validation(
            indices
                .into_iter()
                .map(|i| {
                    FieldError::new(
                        format!("records[{i}].participant_ref"),
                        "unknown_participant_ref",
                        "Peserta tidak dikenal untuk rekanan ini",
                    )
                })
                .collect(),
        ),
        E::OrderNotRecordable => GatewayError::AttendanceUnavailable,
        E::BeforeServiceDay => GatewayError::AttendanceBeforeServiceDay,
        E::Unavailable => GatewayError::Unavailable,
        E::Internal(w) => GatewayError::Internal(w),
    }
}

/// Kunci idempotensi `idem` milik klien: `Some(respons)` untuk kiriman ulang yang sah, `Err` untuk isi berbeda; kunci
/// kedaluwarsa dihapus supaya dapat dipakai lagi. Dipanggil setelah baris rekanan dikunci.
async fn check_key(
    conn: &mut PgConnection,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    now: OffsetDateTime,
) -> Result<Option<Value>, GatewayError> {
    let Some(stored) = repo::find_key(conn, client.integration_client_id(), idem.key)
        .await
        .map_err(repo_error)?
    else {
        return Ok(None);
    };
    if stored.expires_at > now {
        if stored.request_hash.as_slice() != idem.request_hash.as_slice() {
            return Err(GatewayError::IdempotencyConflict);
        }
        if stored.response_status != 200 {
            return Err(GatewayError::Internal("idempotency_stored_status"));
        }
        return Ok(Some(stored.response_body.unwrap_or_else(|| json!({}))));
    }
    repo::delete_key(conn, stored.id)
        .await
        .map_err(repo_error)?;
    Ok(None)
}

async fn store_key(
    conn: &mut PgConnection,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    now: OffsetDateTime,
    data: &Value,
) -> Result<(), GatewayError> {
    let expires_at = now
        .checked_add(IDEMPOTENCY_TTL)
        .ok_or(GatewayError::Internal("idempotency_expiry"))?;
    repo::insert_key(
        conn,
        &NewKey {
            client_id: client.integration_client_id(),
            key: idem.key,
            request_hash: &idem.request_hash,
            created_at: now,
            expires_at,
            response_status: 200,
            response_body: data,
        },
    )
    .await
    .map_err(repo_error)
}

async fn lock_partner(conn: &mut PgConnection, client: &PartnerClient) -> Result<(), GatewayError> {
    catalog::lock_partner_for_sync(conn, client.scope())
        .await
        .map_err(catalog_error)?
        // Rekanan dihapus di antara penegakan dan transaksi ini.
        .ok_or(GatewayError::NotFound)
        .map(|_| ())
}

/// Kehadiran peserta pesanan korporat dari klinik pelaksana (US-1917 AC4, KEPUTUSAN-1788): satu transaksi beraudit
/// (E-09 per pesanan dan status) dengan kunci idempotensi; baris rekanan dikunci lebih dulu sehingga pesan rekanan yang
/// sama berurutan. Kiriman ulang = respons tersimpan; pesan tanpa perubahan tetap menyimpan kuncinya.
pub(super) async fn record_attendance(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: Idempotency<'_>,
    records: Vec<corporate::PartnerAttendanceRecord>,
) -> Result<Value, GatewayError> {
    let now = clock.now();
    let received_at = now
        .format(&Rfc3339)
        .map_err(|_| GatewayError::Internal("received_at_format"))?;
    let owned_key = idem.key.to_owned();
    let hash = idem.request_hash;
    let tx_client = client.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let idem = Idempotency {
                key: &owned_key,
                request_hash: hash,
            };
            lock_partner(&mut *conn, &tx_client).await?;
            if let Some(stored) = check_key(&mut *conn, &tx_client, &idem, now).await? {
                return Err(AttendanceTxFail::Replay(stored));
            }
            let (counts, events) = corporate::record_partner_attendance(
                &mut *conn,
                tx_client.partner_id(),
                &records,
                tx_client.correlation_id(),
                tx_client.client_ip(),
                now,
            )
            .await
            .map_err(attendance_error)?;
            let data = json!({
                "recorded_count": counts.recorded,
                "unchanged_count": counts.unchanged,
                "received_at": received_at,
            });
            if events.is_empty() {
                return Err(AttendanceTxFail::Unchanged(data));
            }
            store_key(&mut *conn, &tx_client, &idem, now, &data).await?;
            Ok((data, events))
        })
    })
    .await;
    match result {
        Ok(data) | Err(AuditedTxError::Work(AttendanceTxFail::Replay(data))) => Ok(data),
        Err(AuditedTxError::Work(AttendanceTxFail::Gateway(e))) => Err(e),
        Err(AuditedTxError::Work(AttendanceTxFail::Unchanged(data))) => {
            // Tanpa perubahan: simpan kunci saja (transaksi biasa, berurutan lewat kunci baris rekanan).
            let mut tx = pool.begin().await.map_err(tx_error)?;
            lock_partner(&mut tx, client).await?;
            if let Some(stored) = check_key(&mut tx, client, &idem, now).await? {
                return Ok(stored);
            }
            store_key(&mut tx, client, &idem, now, &data).await?;
            tx.commit().await.map_err(tx_error)?;
            Ok(data)
        }
        Err(AuditedTxError::Audit(_)) => Err(GatewayError::Internal("attendance_audit")),
        Err(AuditedTxError::Database { .. }) => Err(GatewayError::Unavailable),
    }
}
