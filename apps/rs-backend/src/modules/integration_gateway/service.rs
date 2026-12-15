//! Use case sinkron slot rekanan (US-1402 AC1, AC2; ADR-014 butir 4 dan 6): satu pesan = satu transaksi. Baris rekanan
//! dikunci lebih dulu, sehingga pesan rekanan yang sama berurutan dan pemeriksaan kunci idempotensi tidak berbalapan.
//! Kunci sama + hash sama = respons tersimpan dikembalikan tanpa efek kedua; hash berbeda = `3006` tanpa efek.

use super::domain::{IDEMPOTENCY_TTL, SlotChanges};
use super::error::GatewayError;
use super::repo::{self, NewKey, RepoError};
use crate::modules::catalog::api::{self as catalog, CatalogError, SlotSyncCounts, SlotUpsert};
use authz::PartnerClient;
use foundation::Clock;
use serde_json::{Value, json};
use sqlx::PgPool;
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
