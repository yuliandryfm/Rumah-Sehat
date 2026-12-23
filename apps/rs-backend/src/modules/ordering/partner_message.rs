//! Isi pesan keluar "pesanan terbayar" (`order_paid`) pendaftaran klinik/lab pasien ke rekanan pelaksana (US-402 AC2,
//! US-802; ADR-014 butir 2 dan 9; TD-749 butir a, TD-1104). Modul kritis T1 (gateway integrasi ADR-014).
//!
//! Baris outbox ditulis [`super::payment_link::confirm_paid_in_tx`] di transaksi konfirmasi pembayaran (rujukan saja:
//! `patient_order`, ID pesanan); isinya disusun di sini saat pekerja outbox mengirim (`integration_gateway::api::
//! DeliveryWorker`: tanda tangan HMAC, `event_id` sebagai kunci idempotensi, percobaan ulang sampai jadwal mulai).
//! Hanya jenis `order_paid` yang diantrekan untuk pesanan pasien; pembatalan dan kedaluwarsa pesanan pasien tidak
//! menulis pesan keluar (pesanan belum pernah dikirim ke rekanan sebelum dibayar, `cancel.rs`), sehingga jenis lain
//! untuk entitas ini dihentikan (`Gone`).
//!
//! ## Kontrak `order_paid` pesanan pasien (badan webhook ADR-014: `event_id`, `message_type`, `occurred_at`, `data`)
//!
//! Skema yang sama diterbitkan di `openapi/partner-v1.json` sebagai komponen `PatientRegistrationPaidData`.
//!
//! | Field `data` | Tipe | Isi |
//! | --- | --- | --- |
//! | `order_kind` | `clinic_registration` \| `lab_registration` | jenis pendaftaran |
//! | `order_number` | string `RS-YYMMDD-XXXXXX` | nomor pesanan; rujukan hasil lab (`POST /partner/v1/lab-results`) dan jawaban status check-in |
//! | `service_external_id` | string | ID layanan di sistem rekanan |
//! | `service_name` | string | nama layanan saat dipesan |
//! | `slot_external_id` | string | ID slot di sistem rekanan |
//! | `hold_id` | string \| null | ID penahanan yang dikembalikan rekanan saat pemeriksaan sebelum bayar; `null` bila tidak tersimpan lagi |
//! | `schedule.starts_at`, `schedule.ends_at` | RFC 3339 UTC | jadwal |
//! | `schedule.time_zone` | string IANA | zona waktu jadwal (AB-40) |
//! | `payment_status` | `paid` | selalu `paid` |
//! | `paid_at` | RFC 3339 UTC | waktu pesanan menjadi "Terkonfirmasi" |
//!
//! **Tanpa data pribadi (KEPUTUSAN-2031 `[USER]`).** Tidak ada nama, tanggal lahir, NIK, kontak, ID pasien, ID
//! penerima layanan, harga, maupun kode check-in. Pencocokan di lokasi: pasien menunjukkan kode check-in, sistem
//! rekanan mengirimkannya ke `POST /partner/v1/registration-status`, dan jawabannya memuat `order_number` pesanan ini
//! (US-404), jadi kode tidak perlu dikirim lebih dulu. Karena tidak memuat data pribadi, pesan ini tanpa E-17
//! (`disclosure: None`).
//!
//! **Titik perluasan L-08.** Data penerima minimal (mis. nama dan tanggal lahir) menunggu keputusan legal L-08. Saat
//! diputuskan: tambahkan field bertanda data pribadi di [`PatientRegistrationPaidData`], isi `disclosure` dengan
//! kategori dan subjek penerima layanan (E-17, ADR-014 butir 9, pola `corporate::order::partner_message`), dan
//! perbarui test `paid_message_carries_no_personal_data`. Sampai saat itu tidak ada jalur kode yang membaca data
//! penerima layanan di sini.

use super::payment_link::PATIENT_ORDER_ENTITY;
use crate::modules::integration_gateway::api::{
    ComposeError, ComposeFuture, ComposedMessage, OutboundComposer, OutboundMessageType,
    QueuedMessage,
};
use foundation::{Sensitive, Uuid};
use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

/// Jadwal pendaftaran di pesan `order_paid`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PatientRegistrationSchedule {
    /// Mulai jadwal (UTC).
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    pub starts_at: String,
    /// Akhir jadwal (UTC).
    #[schema(format = DateTime, example = "2027-03-01T02:30:00Z")]
    pub ends_at: String,
    /// Zona waktu jadwal (IANA) dari rekanan.
    #[schema(example = "Asia/Jakarta")]
    pub time_zone: String,
}

/// Objek `data` webhook `order_paid` untuk pendaftaran klinik/lab pasien (US-402 AC2; ADR-014 butir 2). Badan webhook:
/// `{"event_id": UUID, "message_type": "order_paid", "occurred_at": RFC 3339, "data": <objek ini>}`, ditandatangani
/// HMAC-SHA256 atas `<x-rs-timestamp>.<badan>` di header `x-rs-signature` (`v1=<hex>`); header `idempotency-key` =
/// `event_id` (kiriman ulang membawa `event_id` yang sama; tolak duplikat). Pesan lebih tua dari 5 menit ditolak.
/// Tanpa data pribadi pasien (KEPUTUSAN-2031); data penerima minimal menunggu L-08.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PatientRegistrationPaidData {
    /// Jenis pendaftaran.
    #[schema(example = "clinic_registration")]
    pub order_kind: &'static str,
    /// Nomor pesanan Ruang Sehat (dipakai juga di hasil lab dan jawaban status check-in).
    #[schema(
        example = "RS-270301-7KQ2MX",
        pattern = "^RS-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$"
    )]
    pub order_number: String,
    /// ID layanan di sistem rekanan.
    #[schema(example = "svc-umum")]
    pub service_external_id: String,
    /// Nama layanan saat dipesan.
    #[schema(example = "Pemeriksaan umum")]
    pub service_name: String,
    /// ID slot di sistem rekanan.
    #[schema(example = "slot-20270301-0900")]
    pub slot_external_id: String,
    /// ID penahanan dari jawaban pemeriksaan sebelum bayar; `null` bila tidak tersimpan lagi.
    #[schema(required, example = "H-1")]
    pub hold_id: Option<String>,
    /// Jadwal.
    pub schedule: PatientRegistrationSchedule,
    /// Selalu `paid`.
    #[schema(example = "paid")]
    pub payment_status: &'static str,
    /// Waktu pesanan menjadi "Terkonfirmasi" (UTC).
    #[schema(format = DateTime, example = "2027-02-27T03:00:00Z")]
    pub paid_at: String,
}

/// Pesanan pendaftaran "Terkonfirmasi" beserta salinan jadwalnya.
struct PaidRegistrationRow {
    partner_id: Uuid,
    order_number: String,
    order_kind: String,
    service_external_id: String,
    service_name: String,
    slot_external_id: String,
    hold_id: Option<String>,
    starts_at: OffsetDateTime,
    ends_at: OffsetDateTime,
    time_zone: String,
    paid_at: OffsetDateTime,
}

/// Pendaftaran `order_id` yang **masih** "Terkonfirmasi". Status lain (check-in, selesai, dibatalkan, tidak hadir) =
/// `None`: rekanan sudah menerima pasien atau layanan tidak lagi akan dilaksanakan. Waktu bayar = event status versi
/// berlaku (transisi ke "Terkonfirmasi" hanya terjadi setelah tangkapan dana, KEPUTUSAN-1801).
async fn paid_registration(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<PaidRegistrationRow>, sqlx::Error> {
    sqlx::query_as!(
        PaidRegistrationRow,
        r#"SELECT o.partner_id, o.order_number, o.order_kind,
                  a.partner_service_external_id AS service_external_id, a.service_name_snapshot AS service_name,
                  a.partner_slot_external_id AS slot_external_id, h.partner_hold_ref AS "hold_id?",
                  a.scheduled_start_at AS starts_at, a.scheduled_end_at AS ends_at, a.time_zone,
                  e.created_at AS paid_at
           FROM app.patient_order o
           JOIN app.order_state st ON st.patient_order_id = o.id AND st.status = 'confirmed'
           JOIN app.order_status_event e
             ON e.patient_order_id = o.id AND e.version = st.version AND e.to_status = 'confirmed'
           JOIN app.appointment a ON a.patient_order_id = o.id
           LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
           WHERE o.id = $1 AND o.order_kind IN ('clinic_registration', 'lab_registration')"#,
        order_id,
    )
    .fetch_optional(pool)
    .await
}

fn utc(t: OffsetDateTime) -> Result<String, ComposeError> {
    t.to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|_| ComposeError::Gone)
}

fn kind(raw: &str) -> Result<&'static str, ComposeError> {
    super::domain::RegistrationKind::parse(raw)
        .map(super::domain::RegistrationKind::as_str)
        .ok_or(ComposeError::Gone)
}

/// Isi `data` dari baris pesanan (tanpa data pribadi; lihat dokumentasi modul).
fn compose_paid_data(
    row: &PaidRegistrationRow,
) -> Result<PatientRegistrationPaidData, ComposeError> {
    Ok(PatientRegistrationPaidData {
        order_kind: kind(&row.order_kind)?,
        order_number: row.order_number.clone(),
        service_external_id: row.service_external_id.clone(),
        service_name: row.service_name.clone(),
        slot_external_id: row.slot_external_id.clone(),
        hold_id: row.hold_id.clone(),
        schedule: PatientRegistrationSchedule {
            starts_at: utc(row.starts_at)?,
            ends_at: utc(row.ends_at)?,
            time_zone: row.time_zone.clone(),
        },
        payment_status: "paid",
        paid_at: utc(row.paid_at)?,
    })
}

/// Penyusun isi pesan pendaftaran klinik/lab pasien untuk pekerja outbox.
///
/// Pertahanan ADR-014 butir 3: isi hanya disusun bila rekanan tujuan baris outbox sama dengan rekanan pelaksana pada
/// baris pesanan; selain itu pesan dihentikan tanpa dikirim.
#[derive(Debug, Default)]
pub struct PatientOrderComposer;

impl PatientOrderComposer {
    async fn paid(
        &self,
        pool: &PgPool,
        message: &QueuedMessage,
    ) -> Result<ComposedMessage, ComposeError> {
        let row = paid_registration(pool, message.entity_id)
            .await
            .map_err(|_| ComposeError::Unavailable)?
            .ok_or(ComposeError::Gone)?;
        if row.partner_id != message.partner_id {
            tracing::error!(event_id = %message.event_id, "patient_order_message_partner_mismatch");
            return Err(ComposeError::Gone);
        }
        let data =
            serde_json::to_value(compose_paid_data(&row)?).map_err(|_| ComposeError::Gone)?;
        Ok(ComposedMessage {
            data: Sensitive::new(data),
            // Tanpa data pribadi (KEPUTUSAN-2031) = tanpa E-17. Titik perluasan L-08: lihat dokumentasi modul.
            disclosure: None,
        })
    }
}

impl OutboundComposer for PatientOrderComposer {
    fn compose<'a>(&'a self, pool: &'a PgPool, message: &'a QueuedMessage) -> ComposeFuture<'a> {
        Box::pin(async move {
            if message.entity_type != PATIENT_ORDER_ENTITY {
                return Err(ComposeError::Gone);
            }
            match message.message_type {
                OutboundMessageType::OrderPaid => self.paid(pool, message).await,
                // Tidak pernah diantrekan untuk pesanan pasien (lihat dokumentasi modul).
                OutboundMessageType::OrderCancelled
                | OutboundMessageType::OrderScheduled
                | OutboundMessageType::OrderRescheduled => Err(ComposeError::Gone),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn row(kind: &str, hold: Option<&str>) -> PaidRegistrationRow {
        PaidRegistrationRow {
            partner_id: foundation::new_id(),
            order_number: "RS-270301-7KQ2MX".into(),
            order_kind: kind.into(),
            service_external_id: "svc-umum".into(),
            service_name: "Pemeriksaan umum".into(),
            slot_external_id: "slot-20270301-0900".into(),
            hold_id: hold.map(Into::into),
            starts_at: datetime!(2027-03-01 09:00 +07:00),
            ends_at: datetime!(2027-03-01 09:30 +07:00),
            time_zone: "Asia/Jakarta".into(),
            paid_at: datetime!(2027-02-27 10:00 +07:00),
        }
    }

    fn keys(v: &serde_json::Value) -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort_unstable();
        k
    }

    // trace: US-402 AC2, TD-1104 (nomor pesanan untuk hasil lab), KEPUTUSAN-2031 (tanpa data pribadi; pencocokan lewat
    // kode check-in di lokasi)
    #[test]
    fn paid_message_carries_no_personal_data() {
        let data =
            serde_json::to_value(compose_paid_data(&row("lab_registration", Some("H-1"))).unwrap())
                .unwrap();
        assert_eq!(
            keys(&data),
            [
                "hold_id",
                "order_kind",
                "order_number",
                "paid_at",
                "payment_status",
                "schedule",
                "service_external_id",
                "service_name",
                "slot_external_id"
            ]
        );
        assert_eq!(
            keys(&data["schedule"]),
            ["ends_at", "starts_at", "time_zone"]
        );
        assert_eq!(data["order_kind"], "lab_registration");
        assert_eq!(data["order_number"], "RS-270301-7KQ2MX");
        assert_eq!(data["hold_id"], "H-1");
        assert_eq!(data["schedule"]["starts_at"], "2027-03-01T02:00:00Z");
        assert_eq!(data["schedule"]["ends_at"], "2027-03-01T02:30:00Z");
        assert_eq!(data["paid_at"], "2027-02-27T03:00:00Z");
        assert_eq!(data["payment_status"], "paid");
        let text = data.to_string();
        for forbidden in [
            "full_name",
            "birth_date",
            "nik",
            "phone",
            "email",
            "check_in_code",
            "patient_id",
            "care_recipient",
            "price",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
    }

    // trace: US-402 AC2 (penahanan yang sudah tidak tersimpan tetap dikirim sebagai null, bukan dihilangkan)
    #[test]
    fn missing_hold_is_null_and_unknown_kind_is_not_sent() {
        let data =
            serde_json::to_value(compose_paid_data(&row("clinic_registration", None)).unwrap())
                .unwrap();
        assert!(data["hold_id"].is_null());
        assert_eq!(data["order_kind"], "clinic_registration");
        assert_eq!(
            compose_paid_data(&row("consultation", None)),
            Err(ComposeError::Gone)
        );
    }
}
