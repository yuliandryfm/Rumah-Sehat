//! Pesan keluar pesanan korporat ke klinik pelaksana lewat outbox integrasi (ADR-014 butir 2 dengan catatan 2026-12-09
//! dan 2026-12-16, ADR-036 butir 7). Modul kritis T1 (gateway integrasi ADR-014; penagihan ADR-036; data peserta
//! ADR-028 butir 5).
//!
//! - [`enqueue_order_paid`] (US-1911 AC4): dipanggil penerima pelunasan payment gateway
//!   (`billing::gateway_payment_sink`) di transaksi pelunasan yang sama, sebelum penjadwalan. Isi minimal (catatan
//!   ADR-014 2026-12-09): pesanan, paket, lokasi, jumlah peserta ditagih, dan status lunas; tanpa data pribadi, tanpa
//!   E-17.
//! - [`enqueue_order_scheduled`] (US-1917 AC1): dipanggil penetapan jadwal (`schedule::set`) di transaksi yang sama
//!   saat pesanan menjadi Terjadwal. Isi: pesanan, paket, jadwal, lokasi, dan **data peserta minimal**; setiap kiriman
//!   yang mungkin sampai ke rekanan dicatat E-17 tanpa isi oleh pekerja outbox (ADR-014 butir 9, ADR-028 butir 5).
//! - [`enqueue_order_rescheduled`] (KEPUTUSAN-1791, PT-63 sebagian): dipanggil perubahan jadwal oleh Layanan Pelanggan
//!   (`schedule_change`) di transaksi yang sama. Jenis `order_rescheduled`; isi = isi `order_scheduled` untuk jadwal
//!   berlaku ditambah `schedule.revision` (1, 2, ...), termasuk data peserta minimal dan E-17, sehingga satu pesan cukup
//!   bagi klinik walau pesan jadwal sebelumnya tidak sampai (penanda tindak lanjut membaca pesan terakhir saja).
//! - [`enqueue_order_closed`] (US-1925 AC6): dipanggil persetujuan penutupan manual (`manual_closure`) di transaksi
//!   yang sama saat pesanan menjadi "Ditutup manual". Memakai jenis pesan pembatalan yang sudah ada (`order_cancelled`,
//!   rekanan menghentikan pelaksanaan dan melepas slot) dengan `reason_code` `closed_manually`; isi hanya rujukan
//!   pesanan, tanpa nominal, alasan internal Keuangan, atau data peserta (minimisasi ADR-028 butir 5), tanpa E-17.
//! - [`CorporateOrderComposer`]: penyusun isi ketiga pesan untuk pekerja outbox `integration_gateway` (tanda tangan,
//!   idempotensi `event_id`, percobaan ulang ADR-014 butir 4 ada di pekerja itu).
//!
//! Baris outbox hanya berisi rujukan (`corporate_order`, ID pesanan); isi disusun saat dikirim dari data terkini, jadi
//! peserta yang dihapus atau dianonimkan setelah penjadwalan tidak ikut terkirim. Rekanan tanpa URL webhook atau klien
//! integrasi aktif = tidak ada baris outbox, transaksi pemanggil tetap berjalan (lihat [`PaidMessage::PartnerNotIntegrated`]).
//!
//! ## Kontrak `order_scheduled` (US-1917; badan webhook ADR-014: `event_id`, `message_type`, `occurred_at`, `data`)
//!
//! Skema yang sama diterbitkan di bagian `webhooks` `openapi/partner-v1.json` (TD-1321) dari struktur yang dipakai
//! penyusun: [`CorporateOrderScheduledData`] (juga `order_rescheduled`), [`CorporateOrderPaidData`], dan
//! [`CorporateOrderCancelledData`].
//!
//! | Field `data` | Tipe | Isi |
//! | --- | --- | --- |
//! | `order_kind` | string | selalu `corporate` |
//! | `corporate_order_id` | UUID | ID pesanan (sama dengan pesan `order_paid`) |
//! | `service_name` | string | nama layanan/paket terkunci saat konfirmasi |
//! | `schedule.starts_at` | RFC 3339 UTC | waktu mulai yang ditetapkan (US-1911 AC1) |
//! | `schedule.time_zone` | string IANA | zona lokasi rekanan saat dijadwalkan (AB-40) |
//! | `location.kind` | `onsite` \| `partner_site` | lokasi pelaksanaan |
//! | `location.address` | string \| null | alamat on-site; `null` untuk lokasi di rekanan |
//! | `billed_participants` | integer | jumlah peserta ditagih |
//! | `participants[].participant_ref` | UUID | ID peserta **dalam pesanan ini** (baris snapshot), bukan ID peserta perusahaan: tidak dapat ditautkan antarpesanan atau antarrekanan (threat model INT-07 "ID pseudonim per rekanan"); rujukan untuk kehadiran/hasil yang kelak diterima kembali (US-1917 AC4) |
//! | `participants[].full_name` | string, **data pribadi** | nama peserta |
//! | `participants[].birth_date` | `YYYY-MM-DD`, **data pribadi** | tanggal lahir peserta |
//!
//! `order_rescheduled` (KEPUTUSAN-1791): field sama persis, `schedule` berisi jadwal berlaku setelah perubahan dan
//! ditambah `schedule.revision` (integer >= 1, naik per perubahan; pesan dengan revisi lebih kecil sudah usang).
//!
//! **Data peserta minimal `[TIDAK DIKETAHUI]` (L-17, PT-74).** Himpunan di atas adalah usulan teknis minimisasi
//! (ADR-028 butir 5, ADR-014 butir 9): nama dan tanggal lahir cukup bagi klinik untuk mengenali peserta di lokasi
//! (konfirmasi identitas, US-1915 AC4). Email, nomor HP, nomor induk karyawan (CR-051 §6.5: tidak dikirim kecuali L-17
//! menetapkannya), NIK (PT-66), nama perusahaan, dan grup TIDAK dikirim. Penambahan field hanya setelah L-17 dijawab.
//! Data peserta nyata tetap menunggu G-26 (ADR-028 Konsekuensi; TD-144); pekerja outbox belum dipasang di proses
//! production (TD-732/TD-738).
//!
//! Rekanan menolak atau tidak menerima sampai batas waktu (US-1917 AC2, TD-740(a)): pesan dicoba ulang ADR-014 butir 4
//! sampai jadwal mulai lalu `abandoned`; pesanan yang pesan terakhirnya gagal terus 30 menit atau `abandoned` ditandai
//! untuk tindak lanjut Layanan Pelanggan di backoffice (`backoffice.rs`), yang menghubungi klinik dan HR lalu mengubah
//! jadwal atau meminta Keuangan menutup pesanan (KEPUTUSAN-1791). Belum dibangun (tidak dikarang): pesan masuk penolakan
//! dari rekanan (kontraknya tidak ditetapkan dokumen); penerimaan
//! kehadiran, ringkasan, dan hasil (US-1917 AC4: PT-64, PT-65, US-901); jalur RME (PT-74).

use super::confirm::ORDER_POLICY;
use super::repo;
use crate::modules::integration_gateway::api::{
    ComposeError, ComposeFuture, ComposedDisclosure, ComposedMessage, OutboundComposer,
    OutboundError, OutboundMessage, OutboundMessageType, QueuedMessage, enqueue_partner_message,
};
use audit::{Code, Subject};
use foundation::{CorrelationId, Sensitive, Uuid, new_id};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

// ------------------------------------------------------------------------------------------------ kontrak `data`
//
// Struktur di bawah adalah isi `data` yang benar-benar diserialisasi penyusun pesan, sekaligus skema komponen yang
// diterbitkan di bagian `webhooks` `openapi/partner-v1.json` (TD-1321): kontrak dan kode tidak dapat berbeda.

/// Lokasi pelaksanaan pesanan korporat di pesan keluar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CorporateOrderLocation {
    /// `onsite` (di lokasi perusahaan) atau `partner_site` (di lokasi rekanan).
    #[schema(example = "onsite")]
    pub kind: String,
    /// Alamat on-site; `null` untuk lokasi di rekanan.
    #[schema(required, example = "Jl. Contoh No. 1")]
    pub address: Option<String>,
}

/// Objek `data` webhook `order_paid` untuk pesanan korporat (US-1911 AC4; ADR-014 butir 2 catatan 2026-12-09): isi
/// minimal pesanan, paket, lokasi, jumlah peserta ditagih, dan status lunas. Tanpa data pribadi dan tanpa data peserta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CorporateOrderPaidData {
    /// Selalu `corporate`.
    #[schema(example = "corporate")]
    pub order_kind: &'static str,
    /// ID pesanan korporat (UUID); sama di semua pesan pesanan ini.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub corporate_order_id: String,
    /// Nama layanan/paket yang terkunci saat konfirmasi pesanan.
    #[schema(example = "Paket MCU dasar")]
    pub service_name: String,
    /// Lokasi pelaksanaan.
    pub location: CorporateOrderLocation,
    /// Jumlah peserta yang ditagih.
    #[schema(example = 25, minimum = 0)]
    pub billed_participants: i32,
    /// Selalu `paid`.
    #[schema(example = "paid")]
    pub payment_status: &'static str,
    /// Waktu invoice pesanan menjadi Lunas.
    #[schema(format = DateTime, example = "2027-01-05T02:00:00Z")]
    pub paid_at: String,
}

/// Jadwal pesanan korporat di pesan `order_scheduled` dan `order_rescheduled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CorporateOrderSchedule {
    /// Waktu mulai yang ditetapkan (UTC).
    #[schema(format = DateTime, example = "2027-03-01T01:00:00Z")]
    pub starts_at: String,
    /// Zona waktu lokasi rekanan saat dijadwalkan (IANA, AB-40).
    #[schema(example = "Asia/Jakarta")]
    pub time_zone: String,
    /// Hanya di `order_rescheduled` (KEPUTUSAN-1791): nomor revisi jadwal berlaku, mulai 1 dan naik per perubahan.
    /// Pesan dengan revisi lebih kecil sudah usang.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 1, minimum = 1)]
    pub revision: Option<i32>,
}

/// Satu peserta di pesan `order_scheduled`/`order_rescheduled`: **data pribadi** minimal agar klinik dapat mengenali
/// peserta di lokasi (konfirmasi identitas, US-1915 AC4). Himpunan field ini usulan teknis minimisasi sambil menunggu
/// keputusan legal data peserta minimal `[TIDAK DIKETAHUI]` (L-17, PT-74); email, nomor HP, nomor induk karyawan, NIK,
/// nama perusahaan, dan grup tidak dikirim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CorporateOrderParticipant {
    /// ID peserta dalam pesanan ini (bukan ID peserta perusahaan; tidak dapat ditautkan antarpesanan atau
    /// antarrekanan). Dipakai sebagai `participant_ref` di `POST /partner/v1/corporate-attendance` dan
    /// `POST /partner/v1/corporate-lab-results`.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub participant_ref: String,
    /// Nama peserta (data pribadi).
    #[schema(example = "Peserta Contoh")]
    pub full_name: String,
    /// Tanggal lahir peserta (data pribadi).
    #[schema(format = Date, example = "1990-01-31")]
    pub birth_date: String,
}

/// Objek `data` webhook `order_scheduled` (US-1917 AC1) dan `order_rescheduled` (KEPUTUSAN-1791) untuk pesanan
/// korporat: pesanan, paket, jadwal, lokasi, dan data peserta minimal. `order_rescheduled` membawa isi lengkap untuk
/// jadwal berlaku ditambah `schedule.revision`, sehingga satu pesan cukup walau pesan sebelumnya tidak sampai. Isi
/// disusun saat dikirim: peserta yang dihapus atau dianonimkan setelah penjadwalan tidak ikut terkirim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CorporateOrderScheduledData {
    /// Selalu `corporate`.
    #[schema(example = "corporate")]
    pub order_kind: &'static str,
    /// ID pesanan korporat (UUID), sama dengan pesan `order_paid`.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub corporate_order_id: String,
    /// Nama layanan/paket yang terkunci saat konfirmasi pesanan.
    #[schema(example = "Paket MCU dasar")]
    pub service_name: String,
    /// Jadwal berlaku.
    pub schedule: CorporateOrderSchedule,
    /// Lokasi pelaksanaan.
    pub location: CorporateOrderLocation,
    /// Jumlah peserta yang ditagih.
    #[schema(example = 25, minimum = 0)]
    pub billed_participants: i32,
    /// Peserta pesanan, urut nama.
    pub participants: Vec<CorporateOrderParticipant>,
}

/// Objek `data` webhook `order_cancelled` untuk pesanan korporat yang Ditutup manual (US-1925 AC6): rekanan
/// menghentikan pelaksanaan dan melepas slot. Hanya rujukan pesanan dan kode alasan; tanpa nominal, alasan internal,
/// atau data peserta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CorporateOrderCancelledData {
    /// Selalu `corporate`.
    #[schema(example = "corporate")]
    pub order_kind: &'static str,
    /// ID pesanan korporat (UUID).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub corporate_order_id: String,
    /// Kode alasan; saat ini hanya `closed_manually`.
    #[schema(example = "closed_manually")]
    pub reason_code: &'static str,
}

fn to_data<T: Serialize>(data: &T) -> Result<serde_json::Value, ComposeError> {
    serde_json::to_value(data).map_err(|_| ComposeError::Gone)
}

/// Jenis entitas rujukan baris outbox pesanan korporat.
pub const CORPORATE_ORDER_ENTITY: &str = "corporate_order";

/// Hasil penulisan pesan ke outbox ("pesanan terbayar" atau "pesanan terjadwal").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum PaidMessage {
    /// Tertulis di outbox di transaksi pemanggil.
    Queued,
    /// Klinik belum punya URL webhook aktif atau klien integrasi aktif (mis. rekanan pengguna RME, PT-74): tidak ada
    /// baris outbox. Perlakuannya `[TIDAK DIKETAHUI]`; pemanggil mencatat peringatan dan transaksinya tetap tersimpan
    /// (pelunasan: dana sudah diterima DOKU; penjadwalan: jadwal sudah dikonfirmasi dengan klinik di luar sistem).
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

/// Menulis satu pesan `kind` untuk pesanan `order_id` milik `client_id` ke outbox di transaksi `conn`. Rekanan tujuan
/// dibaca dari baris pesanan, bukan dari masukan (ADR-014 butir 3).
async fn enqueue(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    kind: OutboundMessageType,
    deadline_at: Option<OffsetDateTime>,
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
        message_type: kind,
        entity_type: CORPORATE_ORDER_ENTITY,
        entity_id: order_id,
        hold: None,
        deadline_at,
        correlation_id,
    };
    match enqueue_partner_message(conn, &msg, now).await {
        Ok(()) => Ok(PaidMessage::Queued),
        Err(OutboundError::NotConfigured) => Ok(PaidMessage::PartnerNotIntegrated),
        Err(OutboundError::Internal) => Err(PaidMessageError::Unavailable),
        Err(_) => Err(PaidMessageError::Invalid),
    }
}

/// Menulis pesan "pesanan terbayar" untuk pesanan `order_id` milik `client_id` ke outbox di transaksi `conn` (US-1911
/// AC4).
pub(in crate::modules::corporate) async fn enqueue_order_paid(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    correlation_id: CorrelationId,
    now: OffsetDateTime,
) -> Result<PaidMessage, PaidMessageError> {
    // Batas percobaan ADR-014 butir 4 adalah jadwal mulai; pesanan korporat belum berjadwal saat lunas, jadi tanpa batas
    // (dicoba sampai diterima; peringatan 30 menit NFR-INT-03 dari keadaan outbox).
    enqueue(
        conn,
        client_id,
        order_id,
        OutboundMessageType::OrderPaid,
        None,
        correlation_id,
        now,
    )
    .await
}

/// Menulis pesan "pesanan terjadwal" (penerusan pesanan beserta data peserta minimal, US-1917 AC1) untuk pesanan
/// `order_id` milik `client_id` ke outbox di transaksi penjadwalan `conn`. Percobaan ulang berjalan sampai diterima atau
/// sampai `starts_at` (ADR-014 butir 4 "layanan terjadwal"); sesudahnya pesan dihentikan dan perlakuannya
/// `[TIDAK DIKETAHUI]` (US-1917 AC2, PT-63).
pub(in crate::modules::corporate) async fn enqueue_order_scheduled(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    starts_at: OffsetDateTime,
    correlation_id: CorrelationId,
    now: OffsetDateTime,
) -> Result<PaidMessage, PaidMessageError> {
    enqueue(
        conn,
        client_id,
        order_id,
        OutboundMessageType::OrderScheduled,
        Some(starts_at),
        correlation_id,
        now,
    )
    .await
}

/// Menulis pesan "jadwal pesanan diubah" (`order_rescheduled`, KEPUTUSAN-1791) untuk pesanan `order_id` milik
/// `client_id` ke outbox di transaksi perubahan jadwal `conn`. Isi sama dengan `order_scheduled` untuk jadwal berlaku
/// beserta nomor revisinya; percobaan ulang sampai diterima atau sampai `starts_at` baru (ADR-014 butir 4).
pub(in crate::modules::corporate) async fn enqueue_order_rescheduled(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    starts_at: OffsetDateTime,
    correlation_id: CorrelationId,
    now: OffsetDateTime,
) -> Result<PaidMessage, PaidMessageError> {
    enqueue(
        conn,
        client_id,
        order_id,
        OutboundMessageType::OrderRescheduled,
        Some(starts_at),
        correlation_id,
        now,
    )
    .await
}

/// Menulis pesan "pesanan ditutup" (jenis `order_cancelled`, `reason_code` `closed_manually`) untuk pesanan `order_id`
/// milik `client_id` ke outbox di transaksi persetujuan penutupan manual `conn` (US-1925 AC6, penerusan US-1917). Tanpa
/// batas waktu: dicoba sampai diterima.
pub(in crate::modules::corporate) async fn enqueue_order_closed(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    correlation_id: CorrelationId,
    now: OffsetDateTime,
) -> Result<PaidMessage, PaidMessageError> {
    enqueue(
        conn,
        client_id,
        order_id,
        OutboundMessageType::OrderCancelled,
        None,
        correlation_id,
        now,
    )
    .await
}

/// Kode alasan pesan `order_cancelled` untuk pesanan korporat yang Ditutup manual (US-1925 AC6).
const CLOSED_MANUALLY_REASON: &str = "closed_manually";

/// Pesanan Ditutup manual beserta rekanan pelaksananya (US-1925 AC6). Pesanan dengan status lain tidak dikirim.
async fn closed_order_partner(pool: &PgPool, order_id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT o.partner_id
           FROM app.corporate_order o
           JOIN app.corporate_order_state st ON st.corporate_order_id = o.id AND st.status = 'closed_manually'
           WHERE o.id = $1"#,
        order_id,
    )
    .fetch_optional(pool)
    .await
}

/// Isi pesan pesanan ditutup: rujukan pesanan dan kode alasan saja (tanpa nominal, alasan internal, atau peserta).
fn compose_closed_data(order_id: Uuid) -> Result<serde_json::Value, ComposeError> {
    to_data(&CorporateOrderCancelledData {
        order_kind: "corporate",
        corporate_order_id: order_id.hyphenated().to_string(),
        reason_code: CLOSED_MANUALLY_REASON,
    })
}

/// Isi pesan pesanan korporat terbayar (tanpa data pribadi).
struct PaidOrderRow {
    partner_id: Uuid,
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
        r#"SELECT o.partner_id, o.location_kind, o.onsite_address, l.service_name, l.billed_participants,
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
    to_data(&CorporateOrderPaidData {
        order_kind: "corporate",
        corporate_order_id: order_id.hyphenated().to_string(),
        service_name: row.service_name.clone(),
        location: CorporateOrderLocation {
            kind: row.location_kind.clone(),
            address: row.onsite_address.clone(),
        },
        billed_participants: row.billed_participants,
        payment_status: "paid",
        paid_at,
    })
}

/// Pesanan Terjadwal beserta jadwalnya (US-1917). Pesanan yang tidak lagi Terjadwal (Selesai, Ditutup manual) tidak
/// dikirim: data peserta hanya diteruskan selama layanan masih akan dilaksanakan (minimisasi ADR-028 butir 5).
struct ScheduledOrderRow {
    corporate_client_id: Uuid,
    partner_id: Uuid,
    location_kind: String,
    onsite_address: Option<String>,
    service_name: String,
    billed_participants: i32,
    starts_at: OffsetDateTime,
    time_zone: String,
    /// Revisi jadwal berlaku (0 = jadwal awal; KEPUTUSAN-1791).
    revision: i32,
}

async fn scheduled_order(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<ScheduledOrderRow>, sqlx::Error> {
    sqlx::query_as!(
        ScheduledOrderRow,
        r#"SELECT o.corporate_client_id, o.partner_id, o.location_kind, o.onsite_address, l.service_name,
                  l.billed_participants, COALESCE(ch.starts_at, s.starts_at) AS "starts_at!",
                  COALESCE(ch.time_zone, s.time_zone) AS "time_zone!", COALESCE(ch.revision, 0) AS "revision!"
           FROM app.corporate_order o
           JOIN app.corporate_order_state st ON st.corporate_order_id = o.id AND st.status = 'scheduled'
           JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           JOIN app.corporate_order_schedule s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone, c.revision FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE o.id = $1"#,
        order_id,
    )
    .fetch_optional(pool)
    .await
}

/// Data peserta minimal satu baris snapshot pesanan (lihat tabel kontrak di dokumentasi modul).
struct ForwardedParticipant {
    /// ID baris snapshot `corporate_order_participant` (`participant_ref`).
    id: Uuid,
    /// ID peserta perusahaan: hanya untuk subjek E-17, tidak dikirim.
    corporate_participant_id: Uuid,
    full_name: String,
    birth_date: time::Date,
}

/// Peserta pesanan `order_id` milik `client_id` yang belum dihapus atau dianonimkan (KU-04), urut nama.
async fn forwarded_participants(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<ForwardedParticipant>, sqlx::Error> {
    sqlx::query_as!(
        ForwardedParticipant,
        r#"SELECT id, corporate_participant_id, full_name, birth_date
           FROM app.corporate_order_participant
           WHERE corporate_order_id = $1 AND corporate_client_id = $2
             AND deleted_at IS NULL AND anonymized_at IS NULL
           ORDER BY lower(full_name), id"#,
        order_id,
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// Jenis data pribadi yang dimuat pesan `order_scheduled` (E-17 `disclosure_data_categories`).
const SCHEDULED_DATA_CATEGORIES: [&str; 2] = ["full_name", "birth_date"];

fn compose_scheduled_data(
    order_id: Uuid,
    row: &ScheduledOrderRow,
    participants: &[ForwardedParticipant],
    rescheduled: bool,
) -> Result<serde_json::Value, ComposeError> {
    let starts_at = row
        .starts_at
        .to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|_| ComposeError::Gone)?;
    let date = time::macros::format_description!("[year]-[month]-[day]");
    let participants = participants
        .iter()
        .map(|p| {
            Ok(CorporateOrderParticipant {
                participant_ref: p.id.hyphenated().to_string(),
                full_name: p.full_name.clone(),
                birth_date: p.birth_date.format(date).map_err(|_| ComposeError::Gone)?,
            })
        })
        .collect::<Result<Vec<_>, ComposeError>>()?;
    to_data(&CorporateOrderScheduledData {
        order_kind: "corporate",
        corporate_order_id: order_id.hyphenated().to_string(),
        service_name: row.service_name.clone(),
        schedule: CorporateOrderSchedule {
            starts_at,
            time_zone: row.time_zone.clone(),
            // Nomor revisi jadwal berlaku (1, 2, ...) hanya di `order_rescheduled`: klinik memakai yang terbesar bila
            // pesan tiba tidak berurutan.
            revision: rescheduled.then_some(row.revision),
        },
        location: CorporateOrderLocation {
            kind: row.location_kind.clone(),
            address: row.onsite_address.clone(),
        },
        billed_participants: row.billed_participants,
        participants,
    })
}

/// Pengungkapan E-17 pesan `order_scheduled`: objek pesanan, jenis data, dan subjek setiap peserta yang dikirim.
fn scheduled_disclosure(
    participants: &[ForwardedParticipant],
) -> Result<Option<ComposedDisclosure>, ComposeError> {
    if participants.is_empty() {
        return Ok(None);
    }
    // Satu event E-17 memuat semua subjek; di atas batas pustaka audit, event tidak dapat dicatat sehingga pesan tidak
    // boleh dikirim (gagal-tertutup).
    if participants.len() > audit::MAX_SUBJECTS {
        tracing::error!(
            count = participants.len(),
            "corporate_order_forward_too_many_subjects"
        );
        return Err(ComposeError::Gone);
    }
    let data_categories = SCHEDULED_DATA_CATEGORIES
        .iter()
        .map(|c| Code::new(c).map_err(|_| ComposeError::Gone))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(ComposedDisclosure {
        object: &ORDER_POLICY,
        data_categories,
        subjects: participants
            .iter()
            .map(|p| Subject::corporate_participant(p.corporate_participant_id))
            .collect(),
    }))
}

/// Penyusun isi pesan pesanan korporat untuk pekerja outbox (`integration_gateway::api::DeliveryWorker`).
///
/// Pertahanan ADR-014 butir 3 (US-1917 AC3): isi hanya disusun bila rekanan tujuan baris outbox sama dengan rekanan
/// pelaksana pada baris pesanan; selain itu pesan dihentikan tanpa dikirim.
#[derive(Debug, Default)]
pub struct CorporateOrderComposer;

impl CorporateOrderComposer {
    async fn paid(
        &self,
        pool: &PgPool,
        message: &QueuedMessage,
    ) -> Result<ComposedMessage, ComposeError> {
        let row = paid_order(pool, message.entity_id)
            .await
            .map_err(|_| ComposeError::Unavailable)?
            .ok_or(ComposeError::Gone)?;
        if row.partner_id != message.partner_id {
            tracing::error!(event_id = %message.event_id, "corporate_order_message_partner_mismatch");
            return Err(ComposeError::Gone);
        }
        Ok(ComposedMessage {
            data: Sensitive::new(compose_data(message.entity_id, &row)?),
            disclosure: None,
        })
    }

    async fn scheduled(
        &self,
        pool: &PgPool,
        message: &QueuedMessage,
        rescheduled: bool,
    ) -> Result<ComposedMessage, ComposeError> {
        let row = scheduled_order(pool, message.entity_id)
            .await
            .map_err(|_| ComposeError::Unavailable)?
            .ok_or(ComposeError::Gone)?;
        if row.partner_id != message.partner_id {
            tracing::error!(event_id = %message.event_id, "corporate_order_message_partner_mismatch");
            return Err(ComposeError::Gone);
        }
        let participants = forwarded_participants(pool, row.corporate_client_id, message.entity_id)
            .await
            .map_err(|_| ComposeError::Unavailable)?;
        let disclosure = scheduled_disclosure(&participants)?;
        Ok(ComposedMessage {
            data: Sensitive::new(compose_scheduled_data(
                message.entity_id,
                &row,
                &participants,
                rescheduled,
            )?),
            disclosure,
        })
    }
}

impl CorporateOrderComposer {
    async fn closed(
        &self,
        pool: &PgPool,
        message: &QueuedMessage,
    ) -> Result<ComposedMessage, ComposeError> {
        let partner_id = closed_order_partner(pool, message.entity_id)
            .await
            .map_err(|_| ComposeError::Unavailable)?
            .ok_or(ComposeError::Gone)?;
        if partner_id != message.partner_id {
            tracing::error!(event_id = %message.event_id, "corporate_order_message_partner_mismatch");
            return Err(ComposeError::Gone);
        }
        Ok(ComposedMessage {
            data: Sensitive::new(compose_closed_data(message.entity_id)?),
            disclosure: None,
        })
    }
}

impl OutboundComposer for CorporateOrderComposer {
    fn compose<'a>(&'a self, pool: &'a PgPool, message: &'a QueuedMessage) -> ComposeFuture<'a> {
        Box::pin(async move {
            if message.entity_type != CORPORATE_ORDER_ENTITY {
                return Err(ComposeError::Gone);
            }
            match message.message_type {
                OutboundMessageType::OrderPaid => self.paid(pool, message).await,
                OutboundMessageType::OrderScheduled => self.scheduled(pool, message, false).await,
                OutboundMessageType::OrderRescheduled => self.scheduled(pool, message, true).await,
                OutboundMessageType::OrderCancelled => self.closed(pool, message).await,
            }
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
            partner_id: new_id(),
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

    fn keys(v: &serde_json::Value) -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort_unstable();
        k
    }

    fn participant(name: &str) -> ForwardedParticipant {
        ForwardedParticipant {
            id: new_id(),
            corporate_participant_id: new_id(),
            full_name: name.into(),
            birth_date: time::macros::date!(1990 - 02 - 03),
        }
    }

    // trace: US-1917 AC1 (data peserta minimal, usulan teknis atas L-17: nama + tanggal lahir + ID per pesanan;
    // tanpa email, HP, nomor induk karyawan, NIK, perusahaan, grup), ADR-028 butir 5, threat model INT-07
    #[test]
    fn the_scheduled_message_carries_the_schedule_and_only_the_minimal_participant_fields() {
        let id = new_id();
        let row = ScheduledOrderRow {
            corporate_client_id: new_id(),
            partner_id: new_id(),
            location_kind: "partner_site".into(),
            onsite_address: None,
            service_name: "Paket MCU dasar".into(),
            billed_participants: 10,
            starts_at: datetime!(2027-01-12 09:00 +08:00),
            time_zone: "Asia/Makassar".into(),
            revision: 0,
        };
        let people = [participant("Budi Santoso"), participant("Ani Lestari")];
        let data = compose_scheduled_data(id, &row, &people, false).unwrap();
        assert_eq!(
            keys(&data),
            [
                "billed_participants",
                "corporate_order_id",
                "location",
                "order_kind",
                "participants",
                "schedule",
                "service_name"
            ]
        );
        assert_eq!(data["schedule"]["starts_at"], "2027-01-12T01:00:00Z");
        assert_eq!(data["schedule"]["time_zone"], "Asia/Makassar");
        assert!(data["location"]["address"].is_null());
        let sent = data["participants"].as_array().unwrap();
        assert_eq!(sent.len(), 2);
        for (p, s) in people.iter().zip(sent) {
            assert_eq!(keys(s), ["birth_date", "full_name", "participant_ref"]);
            // ID per pesanan, bukan ID peserta perusahaan (tidak dapat ditautkan antarpesanan).
            assert_eq!(s["participant_ref"], p.id.hyphenated().to_string());
            assert!(
                !data
                    .to_string()
                    .contains(&p.corporate_participant_id.to_string())
            );
            assert_eq!(s["birth_date"], "1990-02-03");
        }
    }

    // trace: KEPUTUSAN-1791 (perubahan jadwal diteruskan ke klinik pelaksana): isi sama dengan order_scheduled untuk
    // jadwal berlaku + revisi jadwal; tanpa sebab perubahan
    #[test]
    fn the_rescheduled_message_is_the_scheduled_message_plus_the_schedule_revision() {
        let id = new_id();
        let row = ScheduledOrderRow {
            corporate_client_id: new_id(),
            partner_id: new_id(),
            location_kind: "onsite".into(),
            onsite_address: Some("Jl. Contoh No. 1".into()),
            service_name: "Paket MCU dasar".into(),
            billed_participants: 10,
            starts_at: datetime!(2027-01-19 09:00 +07:00),
            time_zone: "Asia/Jakarta".into(),
            revision: 2,
        };
        let people = [participant("Budi Santoso")];
        let first = compose_scheduled_data(id, &row, &people, false).unwrap();
        let data = compose_scheduled_data(id, &row, &people, true).unwrap();
        assert_eq!(keys(&data), keys(&first));
        assert_eq!(
            keys(&data["schedule"]),
            ["revision", "starts_at", "time_zone"]
        );
        assert_eq!(keys(&first["schedule"]), ["starts_at", "time_zone"]);
        assert_eq!(data["schedule"]["revision"], 2);
        assert_eq!(data["schedule"]["starts_at"], "2027-01-19T02:00:00Z");
        assert_eq!(data["participants"], first["participants"]);
        assert!(!data.to_string().contains("clinic_declined"));
    }

    // trace: US-1925 AC6 (klinik diberi tahu lewat saluran penerusan pesanan; tanpa nominal, alasan, atau peserta)
    #[test]
    fn the_closed_message_carries_only_the_order_reference_and_reason_code() {
        let id = new_id();
        let data = compose_closed_data(id).unwrap();
        assert_eq!(
            keys(&data),
            ["corporate_order_id", "order_kind", "reason_code"]
        );
        assert_eq!(data["reason_code"], "closed_manually");
        assert_eq!(data["corporate_order_id"], id.hyphenated().to_string());
    }

    // trace: US-1917 AC1 (E-17 tanpa isi: jenis data + subjek peserta), ADR-014 butir 9
    #[test]
    fn the_disclosure_names_the_categories_and_every_participant_as_subject() {
        assert!(scheduled_disclosure(&[]).unwrap().is_none());
        let people = [participant("Budi Santoso"), participant("Ani Lestari")];
        let d = scheduled_disclosure(&people).unwrap().unwrap();
        let cats: Vec<&str> = d.data_categories.iter().map(Code::as_str).collect();
        assert_eq!(cats, SCHEDULED_DATA_CATEGORIES);
        assert_eq!(d.subjects.len(), 2);
    }
}
