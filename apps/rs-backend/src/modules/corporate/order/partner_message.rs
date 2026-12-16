//! Pesan "pesanan terbayar" pesanan korporat ke klinik pelaksana (US-1911 AC4; ADR-014 butir 2 dengan catatan
//! 2026-12-09, ADR-036 butir 7). Modul kritis T1 (gateway integrasi ADR-014; penagihan ADR-036).
//!
//! - [`enqueue_order_paid`]: dipanggil penerima pelunasan payment gateway (`billing::gateway_payment_sink`) di transaksi
//!   pelunasan yang sama, sebelum penjadwalan. Baris outbox hanya berisi rujukan (`corporate_order`, ID pesanan); isi
//!   disusun saat dikirim. Rekanan tanpa URL webhook atau klien integrasi aktif = tidak ada baris outbox, pelunasan
//!   tetap berjalan (lihat [`PaidMessage::PartnerNotIntegrated`]).
//! - [`CorporateOrderComposer`]: penyusun isi untuk pekerja outbox `integration_gateway` (tanda tangan, idempotensi
//!   `event_id`, percobaan ulang ADR-014 butir 4 ada di pekerja itu).
//!
//! Isi minimal (catatan ADR-014 2026-12-09): pesanan, paket, lokasi, jumlah peserta ditagih, dan status lunas. Data
//! peserta TIDAK dikirim di sini: data peserta yang diteruskan ke rekanan mengikuti US-1917 (PT-74, L-17), jadi pesan
//! ini tanpa data pribadi dan tanpa E-17. Nama perusahaan, kontak lokasi on-site, dan ID layanan di sistem rekanan tidak
//! dikirim karena tidak disebut dokumen `[TIDAK DIKETAHUI]`.

use super::repo;
use crate::modules::integration_gateway::api::{
    ComposeError, ComposeFuture, ComposedMessage, OutboundComposer, OutboundError, OutboundMessage,
    OutboundMessageType, QueuedMessage, enqueue_partner_message,
};
use foundation::{CorrelationId, Sensitive, Uuid, new_id};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Jenis entitas rujukan baris outbox pesanan korporat.
pub const CORPORATE_ORDER_ENTITY: &str = "corporate_order";

/// Hasil penulisan pesan "pesanan terbayar".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum PaidMessage {
    /// Tertulis di outbox di transaksi pemanggil.
    Queued,
    /// Klinik belum punya URL webhook aktif atau klien integrasi aktif (mis. rekanan pengguna RME, PT-74): tidak ada
    /// baris outbox. Perlakuannya `[TIDAK DIKETAHUI]`; pemanggil mencatat peringatan dan pelunasan tetap tersimpan
    /// (dana sudah diterima DOKU; menolak pelunasan tidak mengembalikannya).
    PartnerNotIntegrated,
}

/// Galat penulisan pesan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum PaidMessageError {
    /// Database: transaksi pemanggil dibatalkan dan dicoba lagi.
    Unavailable,
    /// Pesanan tidak ada untuk perusahaan itu, atau permintaan tidak sah (galat program).
    Invalid,
}

/// Menulis pesan "pesanan terbayar" untuk pesanan `order_id` milik `client_id` ke outbox di transaksi `conn` (US-1911
/// AC4). Rekanan tujuan dibaca dari baris pesanan, bukan dari masukan.
pub(in crate::modules::corporate) async fn enqueue_order_paid(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    correlation_id: CorrelationId,
    now: OffsetDateTime,
) -> Result<PaidMessage, PaidMessageError> {
    let partner_id = repo::order_partner(&mut *conn, client_id, order_id)
        .await
        .map_err(|_| PaidMessageError::Unavailable)?
        .ok_or(PaidMessageError::Invalid)?;
    let msg = OutboundMessage {
        event_id: new_id(),
        partner_id,
        message_type: OutboundMessageType::OrderPaid,
        entity_type: CORPORATE_ORDER_ENTITY,
        entity_id: order_id,
        hold: None,
        // Batas percobaan ADR-014 butir 4 adalah jadwal mulai; pesanan korporat belum berjadwal saat lunas, jadi tanpa
        // batas (dicoba sampai diterima; peringatan 30 menit NFR-INT-03 dari keadaan outbox).
        deadline_at: None,
        correlation_id,
    };
    match enqueue_partner_message(conn, &msg, now).await {
        Ok(()) => Ok(PaidMessage::Queued),
        Err(OutboundError::NotConfigured) => Ok(PaidMessage::PartnerNotIntegrated),
        Err(OutboundError::Internal) => Err(PaidMessageError::Unavailable),
        Err(_) => Err(PaidMessageError::Invalid),
    }
}

/// Isi pesan pesanan korporat terbayar (tanpa data pribadi).
struct PaidOrderRow {
    location_kind: String,
    onsite_address: Option<String>,
    service_name: String,
    billed_participants: i32,
    paid_at: OffsetDateTime,
}

async fn paid_order(pool: &PgPool, order_id: Uuid) -> Result<Option<PaidOrderRow>, sqlx::Error> {
    // Invoice berlaku Lunas dan waktu Lunas dari riwayat status invoice; pesanan tanpa invoice Lunas tidak dikirim.
    sqlx::query_as!(
        PaidOrderRow,
        r#"SELECT o.location_kind, o.onsite_address, l.service_name, l.billed_participants,
                  e.created_at AS paid_at
           FROM app.corporate_order o
           JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           JOIN app.b2b_invoice i ON i.corporate_order_id = o.id AND i.corporate_client_id = o.corporate_client_id
           JOIN app.b2b_invoice_state st ON st.b2b_invoice_id = i.id AND st.status = 'paid'
           JOIN app.b2b_invoice_status_event e
             ON e.b2b_invoice_id = i.id AND e.version = st.version AND e.to_status = 'paid'
           WHERE o.id = $1"#,
        order_id,
    )
    .fetch_optional(pool)
    .await
}

fn compose_data(order_id: Uuid, row: &PaidOrderRow) -> Result<serde_json::Value, ComposeError> {
    let paid_at = row
        .paid_at
        .format(&Rfc3339)
        .map_err(|_| ComposeError::Gone)?;
    Ok(json!({
        "order_kind": "corporate",
        "corporate_order_id": order_id.hyphenated().to_string(),
        "service_name": row.service_name,
        "location": {
            "kind": row.location_kind,
            "address": row.onsite_address,
        },
        "billed_participants": row.billed_participants,
        "payment_status": "paid",
        "paid_at": paid_at,
    }))
}

/// Penyusun isi pesan pesanan korporat untuk pekerja outbox (`integration_gateway::api::DeliveryWorker`).
#[derive(Debug, Default)]
pub struct CorporateOrderComposer;

impl OutboundComposer for CorporateOrderComposer {
    fn compose<'a>(&'a self, pool: &'a PgPool, message: &'a QueuedMessage) -> ComposeFuture<'a> {
        Box::pin(async move {
            if message.entity_type != CORPORATE_ORDER_ENTITY
                || message.message_type != OutboundMessageType::OrderPaid
            {
                return Err(ComposeError::Gone);
            }
            let row = paid_order(pool, message.entity_id)
                .await
                .map_err(|_| ComposeError::Unavailable)?
                .ok_or(ComposeError::Gone)?;
            Ok(ComposedMessage {
                data: Sensitive::new(compose_data(message.entity_id, &row)?),
                disclosure: None,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: US-1911 AC4 (isi minimal ADR-014 catatan 2026-12-09: pesanan, paket, lokasi, jumlah ditagih, status lunas;
    // tanpa data peserta US-1917/L-17)
    #[test]
    fn the_paid_message_carries_only_the_minimal_order_facts() {
        let id = new_id();
        let row = PaidOrderRow {
            location_kind: "onsite".into(),
            onsite_address: Some("Jl. Contoh No. 1".into()),
            service_name: "Paket MCU dasar".into(),
            billed_participants: 25,
            paid_at: datetime!(2027-01-05 02:00 UTC),
        };
        let data = compose_data(id, &row).unwrap();
        let mut keys: Vec<&str> = data
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "billed_participants",
                "corporate_order_id",
                "location",
                "order_kind",
                "paid_at",
                "payment_status",
                "service_name"
            ]
        );
        assert_eq!(data["payment_status"], "paid");
        assert_eq!(data["billed_participants"], 25);
        assert_eq!(data["location"]["address"], "Jl. Contoh No. 1");
        assert_eq!(data["paid_at"], "2027-01-05T02:00:00Z");
    }
}
