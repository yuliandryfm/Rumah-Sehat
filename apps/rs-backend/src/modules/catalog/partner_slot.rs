//! Slot dan kuota dari sistem rekanan (DD A7.4 `partner_slot`; US-1402, ADR-014 butir 2 dan 6). Ditulis hanya lewat
//! Partner Integration API (modul `integration_gateway`) di transaksi gateway, dengan pelaku integrasi (kolom aktor
//! NULL, DD §0.3). Setiap fungsi menerima [`PartnerScope`] (KEPUTUSAN-128): rekanan selalu dari kredensial klien,
//! sehingga slot rekanan lain tidak pernah terbaca atau tertulis (ADR-014 butir 3).
//!
//! Kunci slot ke layanan rekanan: `service_external_id` (ID layanan di sistem rekanan) tanpa FK, bukan
//! `partner_service_id` DD A7.4, selama TD-90 (A7.1 `partner_service` vs A7.9 `partner_service_offer`) belum
//! diputuskan (usulan di laporan US-1402). Data yang dihapus rekanan di-soft delete dengan
//! `delete_reason = 'removed_by_partner'` (DD A7).

use super::error::CatalogError;
use authz::PartnerScope;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Alasan hapus lunak slot yang dihapus atau tidak lagi dikirim rekanan (DD A7).
pub const REMOVED_BY_PARTNER: &str = "removed_by_partner";

/// Slot yang dikirim rekanan (sudah divalidasi gateway; CHECK database tetap lapis terakhir).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotUpsert {
    /// ID slot di sistem rekanan.
    pub external_id: String,
    /// ID layanan di sistem rekanan.
    pub service_external_id: String,
    /// Mulai (instan).
    pub start_at: OffsetDateTime,
    /// Selesai (instan, setelah mulai).
    pub end_at: OffsetDateTime,
    /// Kuota total; `None` = tidak dikirim rekanan.
    pub capacity: Option<i32>,
    /// Sisa kuota; `None` = tidak dikirim rekanan.
    pub available_count: Option<i32>,
}

/// Jumlah slot yang disimpan dan dihapus satu pesan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSyncCounts {
    /// Slot baru atau diperbarui.
    pub upserted: u64,
    /// Slot aktif yang dihapus lunak.
    pub removed: u64,
}

/// Slot aktif milik rekanan pemanggil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerSlotView {
    /// ID slot di sistem rekanan.
    pub external_id: String,
    /// ID layanan di sistem rekanan.
    pub service_external_id: String,
    /// Mulai.
    pub start_at: OffsetDateTime,
    /// Selesai.
    pub end_at: OffsetDateTime,
    /// Zona waktu rekanan (IANA, AB-40).
    pub time_zone: String,
    /// Kuota total.
    pub capacity: Option<i32>,
    /// Sisa kuota.
    pub available_count: Option<i32>,
    /// Waktu sinkron terakhir (ADR-014 butir 6).
    pub synced_at: OffsetDateTime,
}

fn db(e: sqlx::Error) -> CatalogError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        return CatalogError::Database;
    }
    // Pelanggaran CHECK/unik di sini berarti validasi gateway terlewati: kesalahan pemrograman, bukan masukan.
    tracing::error!(
        constraint = e
            .as_database_error()
            .and_then(|d| d.constraint())
            .unwrap_or("-"),
        "partner_slot_write_failed"
    );
    CatalogError::Internal("partner_slot_write")
}

/// Mengunci baris rekanan pemanggil (`FOR NO KEY UPDATE`) untuk satu pesan sinkron dan mengembalikan zona waktunya.
/// Pesan sinkron rekanan yang sama menjadi berurutan (snapshot dan perubahan tidak berbalapan). `None` = rekanan
/// tidak ada atau terhapus lunak.
pub(crate) async fn lock_partner_for_sync(
    conn: &mut PgConnection,
    scope: &PartnerScope,
) -> Result<Option<String>, CatalogError> {
    sqlx::query_scalar!(
        "SELECT time_zone FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR NO KEY UPDATE",
        scope.partner_id(),
    )
    .fetch_optional(conn)
    .await
    .map_err(db)
}

/// Menyimpan `slots` milik rekanan pemanggil (baru atau perbarui per `external_id` aktif) dengan zona `time_zone`
/// dan waktu sinkron `synced_at`. Satu pernyataan.
async fn upsert(
    conn: &mut PgConnection,
    scope: &PartnerScope,
    time_zone: &str,
    synced_at: OffsetDateTime,
    slots: &[SlotUpsert],
) -> Result<u64, CatalogError> {
    if slots.is_empty() {
        return Ok(0);
    }
    let ids: Vec<Uuid> = slots.iter().map(|_| foundation::new_id()).collect();
    let services: Vec<String> = slots
        .iter()
        .map(|s| s.service_external_id.clone())
        .collect();
    let externals: Vec<String> = slots.iter().map(|s| s.external_id.clone()).collect();
    let starts: Vec<OffsetDateTime> = slots.iter().map(|s| s.start_at).collect();
    let ends: Vec<OffsetDateTime> = slots.iter().map(|s| s.end_at).collect();
    let capacities: Vec<Option<i32>> = slots.iter().map(|s| s.capacity).collect();
    let available: Vec<Option<i32>> = slots.iter().map(|s| s.available_count).collect();
    let r = sqlx::query!(
        r#"INSERT INTO app.partner_slot
             (id, created_at, updated_at, partner_id, service_external_id, external_id, start_at, end_at, time_zone,
              capacity, available_count, synced_at)
           SELECT u.id, $2, $2, $1, u.service_external_id, u.external_id, u.start_at, u.end_at, $3,
                  u.capacity, u.available_count, $2
             FROM unnest($4::uuid[], $5::text[], $6::text[], $7::timestamptz[], $8::timestamptz[], $9::int4[],
                         $10::int4[])
               AS u(id, service_external_id, external_id, start_at, end_at, capacity, available_count)
           ON CONFLICT (partner_id, external_id) WHERE deleted_at IS NULL
           DO UPDATE SET service_external_id = EXCLUDED.service_external_id,
                         start_at = EXCLUDED.start_at,
                         end_at = EXCLUDED.end_at,
                         time_zone = EXCLUDED.time_zone,
                         capacity = EXCLUDED.capacity,
                         available_count = EXCLUDED.available_count,
                         synced_at = EXCLUDED.synced_at,
                         updated_at = EXCLUDED.updated_at"#,
        scope.partner_id(),
        synced_at,
        time_zone,
        &ids,
        &services,
        &externals,
        &starts,
        &ends,
        &capacities as &[Option<i32>],
        &available as &[Option<i32>],
    )
    .execute(conn)
    .await
    .map_err(db)?;
    Ok(r.rows_affected())
}

/// Perubahan slot dari rekanan (US-1402 AC1): `upserts` disimpan, `removals` (ID slot rekanan) yang masih aktif
/// dihapus lunak. ID yang tidak dikenal di `removals` dilewati (penghapusan idempoten). Di transaksi pemanggil, setelah
/// [`lock_partner_for_sync`].
pub(crate) async fn apply_slot_changes(
    conn: &mut PgConnection,
    scope: &PartnerScope,
    time_zone: &str,
    synced_at: OffsetDateTime,
    upserts: &[SlotUpsert],
    removals: &[String],
) -> Result<SlotSyncCounts, CatalogError> {
    let upserted = upsert(&mut *conn, scope, time_zone, synced_at, upserts).await?;
    let removed = if removals.is_empty() {
        0
    } else {
        sqlx::query!(
            "UPDATE app.partner_slot \
                SET deleted_at = $2, delete_reason = $3, updated_at = $2, synced_at = $2 \
              WHERE partner_id = $1 AND deleted_at IS NULL AND external_id = ANY($4::text[])",
            scope.partner_id(),
            synced_at,
            REMOVED_BY_PARTNER,
            removals,
        )
        .execute(&mut *conn)
        .await
        .map_err(db)?
        .rows_affected()
    };
    Ok(SlotSyncCounts { upserted, removed })
}

/// Snapshot lengkap slot satu layanan rekanan (ADR-014 butir 6, rekonsiliasi): `slots` disimpan, dan slot aktif
/// layanan `service_external_id` milik rekanan pemanggil yang tidak ada di `slots` dihapus lunak. Snapshot kosong
/// menghapus semua slot layanan itu. Di transaksi pemanggil, setelah [`lock_partner_for_sync`].
pub(crate) async fn replace_service_slots(
    conn: &mut PgConnection,
    scope: &PartnerScope,
    time_zone: &str,
    synced_at: OffsetDateTime,
    service_external_id: &str,
    slots: &[SlotUpsert],
) -> Result<SlotSyncCounts, CatalogError> {
    let keep: Vec<String> = slots.iter().map(|s| s.external_id.clone()).collect();
    let removed = sqlx::query!(
        "UPDATE app.partner_slot \
            SET deleted_at = $3, delete_reason = $4, updated_at = $3, synced_at = $3 \
          WHERE partner_id = $1 AND service_external_id = $2 AND deleted_at IS NULL \
            AND NOT (external_id = ANY($5::text[]))",
        scope.partner_id(),
        service_external_id,
        synced_at,
        REMOVED_BY_PARTNER,
        &keep,
    )
    .execute(&mut *conn)
    .await
    .map_err(db)?
    .rows_affected();
    let upserted = upsert(&mut *conn, scope, time_zone, synced_at, slots).await?;
    Ok(SlotSyncCounts { upserted, removed })
}

/// ID layanan di `service_external_ids` yang BUKAN ID pilihan layanan klinik/lab Ruang Sehat milik rekanan pemanggil
/// (TD-1080 butir 2, KEPUTUSAN-2061): pilihan layanan dan jenis layanannya tidak terhapus dan jenis layanannya bukan
/// paket korporat, syarat yang sama dengan jadwal pasien (`patient_booking::registration_offer`, tanpa status
/// rekanan yang dapat berubah sesudah sinkron). Slot layanan seperti itu tersimpan tetapi tidak pernah tampil ke pasien
/// dan tidak dapat dipesan; hasilnya dikembalikan ke rekanan agar kesalahan pemetaan saat onboarding terlihat. Unik,
/// urut naik. Di transaksi pemanggil.
pub(crate) async fn unmapped_service_ids(
    conn: &mut PgConnection,
    scope: &PartnerScope,
    service_external_ids: &[String],
) -> Result<Vec<String>, CatalogError> {
    if service_external_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar!(
        r#"SELECT DISTINCT u.sid AS "sid!"
             FROM unnest($2::text[]) AS u(sid)
            WHERE NOT EXISTS (
                  SELECT 1 FROM app.partner_service_offer o
                    JOIN app.service_type st
                         ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
                   WHERE o.partner_id = $1 AND o.deleted_at IS NULL AND o.id::text = u.sid)
            ORDER BY 1"#,
        scope.partner_id(),
        service_external_ids,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(db)
}

/// Rekanan `partner_id` boleh memakai Partner Integration API (US-1401; usulan gagal-tertutup, menunggu konfirmasi
/// owner): belum terhapus lunak, status siklus `pending_verification` (uji integrasi saat onboarding) atau `active`,
/// dan status integrasi bukan `inactive` (dinonaktifkan admin, US-1405 AC1). Rekanan `inactive` atau `rejected` ditolak.
pub(crate) async fn partner_accepts_integration(
    pool: &PgPool,
    partner_id: Uuid,
) -> Result<bool, CatalogError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.partner
              WHERE id = $1 AND deleted_at IS NULL
                AND (lifecycle_status IN ('pending_verification', 'active')
                     -- Ditolak saat verifikasi ulang (pernah Aktif): integrasi tetap terbuka untuk pesanan yang sudah
                     -- ada; pesanan baru tertutup karena katalog dan pemesanan menyaring Aktif (KEPUTUSAN-1838, owner C).
                     OR (lifecycle_status = 'rejected' AND reverification_requested_at IS NOT NULL))
                AND integration_status <> 'inactive'
           ) AS "accepts!""#,
        partner_id,
    )
    .fetch_one(pool)
    .await
    .map_err(db)
}

/// Slot aktif `external_id` milik rekanan pemanggil; slot rekanan lain atau yang sudah dihapus = `None` (identik dengan
/// tidak ada, KU-03).
pub(crate) async fn own_slot(
    pool: &PgPool,
    scope: &PartnerScope,
    external_id: &str,
) -> Result<Option<PartnerSlotView>, CatalogError> {
    sqlx::query_as!(
        PartnerSlotView,
        "SELECT external_id, service_external_id, start_at, end_at, time_zone, capacity, available_count, synced_at \
           FROM app.partner_slot \
          WHERE partner_id = $1 AND external_id = $2 AND deleted_at IS NULL",
        scope.partner_id(),
        external_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(db)
}
