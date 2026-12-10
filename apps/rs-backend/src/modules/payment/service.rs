//! Use case penerimaan notifikasi payment gateway (US-802 AC2, ADR-015 butir 5, ADR-014 butir 4).
//!
//! Urutan tetap:
//! 1. verifikasi keaslian dan normalisasi lewat [`NotificationVerifier`] (murni, jam dari `Clock`); penolakan
//!    keaslian dicatat di security log (ADR-010) tanpa isi header/badan, dan tidak ada yang disimpan;
//! 2. satu `INSERT ... ON CONFLICT DO NOTHING` per `gateway_event_id`: kiriman ulang tidak membuat baris kedua
//!    dan mendapat jawaban yang sama (idempoten, KU-05);
//! 3. kiriman ulang dengan isi berbeda untuk ID yang sama ditolak sebagai anomali dan tidak diproses.
//!
//! Penyimpanan notifikasi bukan event audit: notifikasi adalah catatan kelas L, dan E-08 dicatat saat dana
//! dinilai menjadi penerimaan (slice 4) (KEPUTUSAN-697). Pemrosesan dijalankan job `payment_notification_process`
//! (CR-057 Paket 2C, `notification_job.rs`) yang diantrekan di transaksi yang sama untuk pembayaran berhasil.

use super::domain::{NotificationEffect, notification_effect};
use super::error::PaymentError;
use super::gateway::{
    NotificationKind, NotificationRejection, NotificationRequest, NotificationVerifier,
};
use super::notification_job;
use super::repo::{self, NewNotification};
use foundation::{Clock, Uuid, new_id};
use observability::security::{WebhookAnomaly, webhook_anomaly};
use serde_json::Value as Json;
use sqlx::PgPool;

/// Hasil penerimaan notifikasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ingested {
    /// ID baris `payment_gateway_notification`.
    pub notification_id: Uuid,
    /// Jenis notifikasi.
    pub kind: NotificationKind,
    /// `true` bila notifikasi ini kiriman ulang dari yang sudah tersimpan.
    pub duplicate: bool,
}

/// Menerima satu notifikasi. `route` = rute endpoint untuk security log.
pub(super) async fn ingest_notification(
    pool: &PgPool,
    verifier: &dyn NotificationVerifier,
    clock: &dyn Clock,
    route: &str,
    request: NotificationRequest<'_>,
) -> Result<Ingested, PaymentError> {
    let verified = match verifier.authenticate(request, clock.now()) {
        Ok(v) => v,
        Err(rejection) => {
            if rejection.is_authenticity_failure() {
                observability::security::webhook_signature_invalid(None, route);
            }
            match rejection {
                NotificationRejection::StaleTimestamp => {
                    webhook_anomaly(route, WebhookAnomaly::StaleTimestamp);
                }
                NotificationRejection::MalformedTimestamp => {
                    webhook_anomaly(route, WebhookAnomaly::MalformedTimestamp);
                }
                _ => {}
            }
            tracing::warn!(
                provider = verifier.provider(),
                reason = rejection.as_str(),
                "payment_notification_rejected"
            );
            return Err(PaymentError::NotificationRejected(rejection));
        }
    };

    if !verified.defects.is_empty() {
        webhook_anomaly(route, WebhookAnomaly::UnreadableContent);
        // Nama field tetap dari kode, tanpa nilai.
        tracing::error!(
            provider = verifier.provider(),
            defects = %verified.defects.join(","),
            "payment_notification_unreadable"
        );
    }

    let payload = Json::Object(verified.payload_sanitized);
    let row = NewNotification {
        id: new_id(),
        gateway_event_id: &verified.gateway_event_id,
        event_type: verified.kind.as_str(),
        gateway_payment_ref: verified.gateway_payment_ref.as_deref(),
        amount_idr: verified.amount.map(|a| a.get()),
        payload_sanitized: &payload,
    };
    // Baris notifikasi dan job pemrosesnya (hanya pembayaran berhasil, CR-057 Paket 2C) ditulis di satu transaksi:
    // 2xx ke penyedia hanya setelah keduanya tersimpan (ADR-033 butir 6), sehingga tidak ada notifikasi berhasil
    // yang tersimpan tanpa job.
    let mut tx = pool.begin().await?;
    if repo::insert_notification(&mut tx, &row).await? {
        if notification_effect(verified.kind) == NotificationEffect::AssessReceipt {
            let job = notification_job::new_job(row.id, clock.now())
                .map_err(|_| PaymentError::Database)?;
            platform_jobs::enqueue(&mut *tx, &job)
                .await
                .map_err(|_| PaymentError::Database)?;
        }
        tx.commit().await?;
        return Ok(Ingested {
            notification_id: row.id,
            kind: verified.kind,
            duplicate: false,
        });
    }
    let stored = repo::notification_by_event_id(&mut tx, row.gateway_event_id).await?;
    tx.commit().await?;
    let Some(stored) = stored else {
        // Konflik unik tanpa baris yang terbaca: tidak terjadi pada tabel tanpa DELETE oleh rs_app.
        return Err(PaymentError::Database);
    };
    let same = stored.event_type == row.event_type
        && stored.gateway_payment_ref.as_deref() == row.gateway_payment_ref
        && stored.amount_idr == row.amount_idr
        && stored.payload_sanitized == payload;
    if !same {
        // Tanda tangan sah dengan isi berbeda: indikasi Secret Key bocor (review C-4).
        webhook_anomaly(route, WebhookAnomaly::ContentConflict);
        tracing::error!(
            provider = verifier.provider(),
            notification_id = %stored.id,
            "payment_notification_conflict"
        );
        return Err(PaymentError::NotificationConflict);
    }
    Ok(Ingested {
        notification_id: stored.id,
        kind: verified.kind,
        duplicate: true,
    })
}
