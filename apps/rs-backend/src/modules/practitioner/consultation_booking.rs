//! Sisi tenaga kesehatan dari pemesanan sesi konsultasi (US-304; ADR-038 butir 3.2-3.7). Modul kritis T1 (penahanan
//! slot dan harga). Semua fungsi di koneksi atau transaksi pemanggil; urutan kunci ditentukan pemanggil (3.2):
//! `health_worker` `FOR SHARE` sebelum `order_state`, `consultation_slot` `FOR UPDATE` sesudahnya.
//!
//! Syarat "siap melayani" bagian tabel modul ini (AB-54; sama dengan pencarian US-303, `patient_search_repo`): profil
//! belum terhapus dan terverifikasi, STR disetujui, SIP disetujui dan berlaku sampai tanggal WIB hari ini atau
//! sesudahnya. Akun aktif (modul `identity`) dan klinik penaung aktif (modul `catalog`) diperiksa pemanggil.

use super::domain::Profession;
use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Galat database (tanpa rincian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotLookupFailed;

fn db(_: sqlx::Error) -> SlotLookupFailed {
    SlotLookupFailed
}

/// Slot konsultasi untuk pemesanan dan konfirmasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookingSlot {
    /// `consultation_slot.id`.
    pub id: Uuid,
    /// Tenaga kesehatan pemilik slot.
    pub health_worker_id: Uuid,
    /// `chat` | `video`.
    pub consultation_mode: String,
    /// Mulai.
    pub start_at: OffsetDateTime,
    /// Akhir.
    pub end_at: OffsetDateTime,
    /// Sudah dihapus lunak.
    pub deleted: bool,
    /// Pesanan yang memesan slot (Terkonfirmasi).
    pub booked_order_id: Option<Uuid>,
}

/// Slot `slot_id` tanpa kunci (pemeriksaan murah sebelum transaksi). `None` bila tidak ada.
pub async fn booking_slot(
    conn: &mut PgConnection,
    slot_id: Uuid,
) -> Result<Option<BookingSlot>, SlotLookupFailed> {
    sqlx::query_as!(
        BookingSlot,
        r#"SELECT id, health_worker_id, consultation_mode, start_at, end_at,
                  (deleted_at IS NOT NULL) AS "deleted!", booked_order_id
             FROM app.consultation_slot WHERE id = $1"#,
        slot_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(db)
}

/// Mengunci slot `slot_id` (`FOR UPDATE`, ADR-038 butir 3.2 langkah 4). `None` bila tidak ada.
pub async fn lock_booking_slot_in_tx(
    conn: &mut PgConnection,
    slot_id: Uuid,
) -> Result<Option<BookingSlot>, SlotLookupFailed> {
    sqlx::query_as!(
        BookingSlot,
        r#"SELECT id, health_worker_id, consultation_mode, start_at, end_at,
                  (deleted_at IS NOT NULL) AS "deleted!", booked_order_id
             FROM app.consultation_slot WHERE id = $1 FOR UPDATE"#,
        slot_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(db)
}

/// Memesan slot untuk pesanan `order_id` yang sudah "Terkonfirmasi" (ADR-038 butir 3.4 langkah 6). Mengembalikan jumlah
/// baris yang berubah: 1 = dipesan; 0 = slot sudah dipesan, dihapus, atau tidak ada (invarian rusak di bawah kunci).
/// Trigger `tg_consultation_slot_booking_guard` memeriksa status dan jam sesi pesanan itu.
pub async fn book_slot_in_tx(
    conn: &mut PgConnection,
    slot_id: Uuid,
    order_id: Uuid,
) -> Result<u64, SlotLookupFailed> {
    sqlx::query!(
        "UPDATE app.consultation_slot SET booked_order_id = $2, updated_at = now() \
          WHERE id = $1 AND booked_order_id IS NULL AND deleted_at IS NULL",
        slot_id,
        order_id,
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected())
    .map_err(db)
}

/// Melepas slot `slot_id` yang dipesan pesanan `order_id` karena pesanan itu dibatalkan (US-805 AC2 "slot dilepas",
/// ADR-038 butir 3.7, TD-1604). Pemanggil sudah mengunci proyeksi status pesanan dan memindahkannya ke status batal di
/// transaksi yang sama (urutan kunci butir 3.2: pesanan dulu, slot sesudahnya); trigger
/// `tg_consultation_slot_booking_guard` menolak pelepasan untuk pesanan yang belum batal. Mengembalikan jumlah baris
/// yang berubah: 1 = dilepas; 0 = slot tidak dipesan pesanan itu (invarian rusak di bawah kunci).
pub async fn release_slot_in_tx(
    conn: &mut PgConnection,
    slot_id: Uuid,
    order_id: Uuid,
) -> Result<u64, SlotLookupFailed> {
    sqlx::query!(
        "UPDATE app.consultation_slot SET booked_order_id = NULL, updated_at = now() \
          WHERE id = $1 AND booked_order_id = $2",
        slot_id,
        order_id,
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected())
    .map_err(db)
}

/// Tenaga kesehatan yang lolos syarat siap melayani bagian modul ini.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyHealthWorker {
    /// `health_worker.id`.
    pub id: Uuid,
    /// Akun `nakes` (status akun diperiksa pemanggil lewat `identity::api`).
    pub account_id: Uuid,
    /// Klinik penaung.
    pub partner_id: Uuid,
    /// Kode profesi (`health_worker.profession`): untuk tanda PPN per profesi. Tidak boleh ke log atau audit
    /// (KEPUTUSAN-2292).
    pub profession: String,
}

/// Tenaga kesehatan `health_worker_id` bila siap melayani menurut tabel modul ini; `None` selain itu. `lock = true`
/// mengunci baris profil `FOR SHARE` (pemesanan, ADR-038 butir 3.2 langkah 2); `false` tanpa kunci (pemeriksaan murah
/// dan pembuatan percobaan bayar, butir 3.6).
pub async fn ready_health_worker(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
    lock: bool,
) -> Result<Option<ReadyHealthWorker>, SlotLookupFailed> {
    let row = if lock {
        sqlx::query_as!(
            ReadyHealthWorker,
            r#"SELECT hw.id, hw.account_id, hw.partner_id, hw.profession
                 FROM app.health_worker hw
                WHERE hw.id = $1 AND hw.deleted_at IS NULL
                  FOR SHARE OF hw"#,
            health_worker_id,
        )
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?
    } else {
        sqlx::query_as!(
            ReadyHealthWorker,
            r#"SELECT hw.id, hw.account_id, hw.partner_id, hw.profession
                 FROM app.health_worker hw
                WHERE hw.id = $1 AND hw.deleted_at IS NULL"#,
            health_worker_id,
        )
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?
    };
    let Some(hw) = row else {
        return Ok(None);
    };
    let ready = sqlx::query_scalar!(
        r#"SELECT (hw.verification_status = 'approved'
                   AND EXISTS (
                         SELECT 1 FROM app.health_worker_license l
                          WHERE l.health_worker_id = hw.id AND l.deleted_at IS NULL
                            AND l.document_type_code = 'str' AND l.review_status = 'approved')
                   AND EXISTS (
                         SELECT 1 FROM app.health_worker_license l
                          WHERE l.health_worker_id = hw.id AND l.deleted_at IS NULL
                            AND l.document_type_code = 'sip' AND l.review_status = 'approved'
                            AND l.expires_on >= (now() AT TIME ZONE 'Asia/Jakarta')::date)) AS "ready!"
             FROM app.health_worker hw WHERE hw.id = $1"#,
        health_worker_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    Ok(ready.then_some(hw))
}

/// Akun realm `nakes` milik profil tenaga kesehatan `health_worker_id` yang belum dihapus lunak, untuk penerima
/// notifikasi sesi baru (US-304 AC2, ADR-038 butir 11). `None` bila profil tidak ada atau sudah dihapus. Tanpa kunci.
pub async fn account_of_health_worker(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
) -> Result<Option<Uuid>, SlotLookupFailed> {
    sqlx::query_scalar!(
        r#"SELECT hw.account_id FROM app.health_worker hw
            WHERE hw.id = $1 AND hw.deleted_at IS NULL"#,
        health_worker_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)
}

/// Tarif berlaku satu jenis sesi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentRate {
    /// `consultation_rate.id`.
    pub id: Uuid,
    /// Tarif tenaga kesehatan (Rupiah).
    pub fee_idr: i64,
    /// Durasi sesi (menit).
    pub duration_minutes: i32,
}

/// Tarif berlaku `now()` database untuk tenaga kesehatan dan jenis sesi (pola berlaku-mulai DD §0.8; sama dengan
/// pencarian US-303). `None` bila jenis itu tidak punya tarif berlaku.
pub async fn current_rate(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
    consultation_mode: &str,
) -> Result<Option<CurrentRate>, SlotLookupFailed> {
    sqlx::query_as!(
        CurrentRate,
        "SELECT id, fee_idr, duration_minutes FROM app.consultation_rate \
          WHERE health_worker_id = $1 AND consultation_mode = $2 AND deleted_at IS NULL AND effective_from <= now() \
          ORDER BY effective_from DESC LIMIT 1",
        health_worker_id,
        consultation_mode,
    )
    .fetch_optional(conn)
    .await
    .map_err(db)
}

/// Nama dan profesi tenaga kesehatan untuk riwayat konsultasi pasien (US-310 AC1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthWorkerLabel {
    /// `health_worker.id`.
    pub id: Uuid,
    /// Nama tenaga kesehatan.
    pub full_name: String,
    /// Profesi; `None` bila nilai kolom tidak dikenal.
    pub profession: Option<Profession>,
}

struct LabelRow {
    id: Uuid,
    full_name: String,
    profession: String,
}

/// Nama dan profesi tenaga kesehatan `ids` untuk riwayat sesi yang sudah terjadi (US-310 AC1). Profil yang sudah dihapus
/// lunak tetap ikut: riwayat pasien tetap menyebut siapa yang melayaninya (pengecualian baca riwayat atas filter ADR-003,
/// sama dengan nama penerima layanan yang sudah dihapus, US-109 AC3). Hanya ID yang ada yang masuk hasil.
pub async fn health_worker_labels(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<HealthWorkerLabel>, SlotLookupFailed> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as!(
        LabelRow,
        "SELECT id, full_name, profession FROM app.health_worker WHERE id = ANY($1) ORDER BY id",
        ids,
    )
    .fetch_all(conn)
    .await
    .map_err(db)?;
    Ok(rows
        .into_iter()
        .map(|r| HealthWorkerLabel {
            id: r.id,
            full_name: r.full_name,
            profession: Profession::parse(&r.profession),
        })
        .collect())
}
