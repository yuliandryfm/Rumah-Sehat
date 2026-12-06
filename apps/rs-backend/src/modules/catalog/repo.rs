//! Satu-satunya tempat SQL modul `catalog`: tabel `partner` (A5.1), `margin_rule` (A6.1), `service_type`,
//! `partner_service_offer`, `partner_service_price` (A7.8-A7.10). Semua kelas M (S, I, U tanpa DELETE, ADR-003).
//! Query default memfilter `deleted_at IS NULL` (KU-04). Penulisan harga rekanan memakai `clock_timestamp()` setelah
//! kunci pilihan layanan (bukan `now()` = awal transaksi; review DBA F-01, KEPUTUSAN-570); pembacaan di luar
//! transaksi tulis memakai `now()`, yang juga dipakai trigger berlaku-mulai (DD §0.8).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Baris `service_type`.
pub(super) struct ServiceTypeRow {
    pub(super) id: Uuid,
    pub(super) code: String,
    pub(super) name: String,
    pub(super) description: Option<String>,
    pub(super) package_kind: Option<String>,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
}

/// Rekanan untuk daftar pilihan staf.
pub(super) struct PartnerRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) city_name: String,
    pub(super) lifecycle_status: String,
    pub(super) margin_configured: bool,
}

/// Pilihan layanan satu rekanan beserta harga rekanan yang berlaku.
pub(super) struct OfferRow {
    pub(super) offer_id: Uuid,
    pub(super) service_type_id: Uuid,
    pub(super) code: String,
    pub(super) name: String,
    pub(super) package_kind: Option<String>,
    pub(super) onsite_available: bool,
    pub(super) price_idr: Option<i64>,
    pub(super) min_participants: Option<i32>,
    pub(super) max_participants: Option<i32>,
    pub(super) price_effective_from: Option<OffsetDateTime>,
}

/// Harga berlaku beserta kapasitas paket (satu baris riwayat berlaku-mulai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PriceTerms {
    pub(super) price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) max_participants: i32,
}

/// Pilihan layanan terkunci untuk diubah.
pub(super) struct LockedOffer {
    pub(super) id: Uuid,
    pub(super) onsite_available: bool,
}

/// Satu baris katalog korporat sebelum harga dihitung.
pub(super) struct CatalogRow {
    pub(super) offer_id: Uuid,
    pub(super) package_kind: String,
    pub(super) service_name: String,
    pub(super) service_description: Option<String>,
    pub(super) partner_name: String,
    pub(super) partner_city: String,
    pub(super) partner_province: String,
    pub(super) onsite_available: bool,
    pub(super) partner_price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) max_participants: i32,
    pub(super) margin_type: String,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
}

// ---------------------------------------------------------------- master jenis layanan

pub(super) async fn list_service_types(pool: &PgPool) -> Result<Vec<ServiceTypeRow>, sqlx::Error> {
    sqlx::query_as!(
        ServiceTypeRow,
        "SELECT id, code, name, description, package_kind, created_at, updated_at \
         FROM app.service_type WHERE deleted_at IS NULL ORDER BY name, id",
    )
    .fetch_all(pool)
    .await
}

pub(super) async fn find_service_type(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<ServiceTypeRow>, sqlx::Error> {
    sqlx::query_as!(
        ServiceTypeRow,
        "SELECT id, code, name, description, package_kind, created_at, updated_at \
         FROM app.service_type WHERE id = $1 AND deleted_at IS NULL",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Mengunci jenis layanan yang belum terhapus sampai transaksi selesai.
pub(super) async fn lock_service_type(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<ServiceTypeRow>, sqlx::Error> {
    sqlx::query_as!(
        ServiceTypeRow,
        "SELECT id, code, name, description, package_kind, created_at, updated_at \
         FROM app.service_type WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
}

pub(super) async fn insert_service_type(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    code: &str,
    name: &str,
    description: Option<&str>,
    package_kind: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.service_type (id, created_by, updated_by, code, name, description, package_kind) \
         VALUES ($1, $2, $2, $3, $4, $5, $6)",
        id,
        actor,
        code,
        name,
        description,
        package_kind,
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn update_service_type(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    name: &str,
    description: Option<&str>,
    package_kind: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.service_type SET name = $3, description = $4, package_kind = $5, \
                updated_at = now(), updated_by = $2 \
         WHERE id = $1 AND deleted_at IS NULL",
        id,
        actor,
        name,
        description,
        package_kind,
    )
    .execute(&mut *conn)
    .await?;
    Ok(r.rows_affected() == 1)
}

pub(super) async fn soft_delete_service_type(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.service_type SET deleted_at = now(), deleted_by = $2, delete_reason = $3,
                updated_at = now(), updated_by = $2
         WHERE id = $1 AND deleted_at IS NULL
         RETURNING deleted_at AS "deleted_at!""#,
        id,
        actor,
        reason,
    )
    .fetch_optional(&mut *conn)
    .await
}

// ---------------------------------------------------------------- rekanan dan pilihan layanan

pub(super) async fn list_partners(pool: &PgPool) -> Result<Vec<PartnerRow>, sqlx::Error> {
    sqlx::query_as!(
        PartnerRow,
        r#"SELECT p.id, p.display_name, p.partner_type, p.city_name, p.lifecycle_status,
                  EXISTS (SELECT 1 FROM app.margin_rule m
                           WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now())
                      AS "margin_configured!"
           FROM app.partner p WHERE p.deleted_at IS NULL ORDER BY p.display_name, p.id"#,
    )
    .fetch_all(pool)
    .await
}

/// Rekanan yang belum terhapus (pendaftaran dan verifikasi rekanan milik US-205).
pub(super) async fn partner_exists(pool: &PgPool, id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.partner WHERE id = $1 AND deleted_at IS NULL) AS "exists!""#,
        id,
    )
    .fetch_one(pool)
    .await
}

/// Mengunci rekanan yang belum terhapus (FOR SHARE, bukan KEY SHARE) selama transaksi pengisian layanan: hapus lunak
/// rekanan oleh US-205 kelak hanya mengubah kolom non-kunci, dan FOR KEY SHARE tidak bentrok dengan UPDATE itu
/// (review DBA C-1); FOR SHARE bentrok, sehingga pilihan layanan tidak ditulis ke rekanan yang sedang dihapus.
pub(super) async fn lock_partner(conn: &mut PgConnection, id: Uuid) -> Result<bool, sqlx::Error> {
    let r = sqlx::query_scalar!(
        "SELECT id FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        id,
    )
    .fetch_optional(&mut *conn)
    .await?;
    Ok(r.is_some())
}

/// Mengunci jenis layanan yang belum terhapus (FOR KEY SHARE) supaya tidak terhapus di tengah transaksi.
pub(super) async fn lock_service_type_shared(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query_scalar!(
        "SELECT id FROM app.service_type WHERE id = $1 AND deleted_at IS NULL FOR KEY SHARE",
        id,
    )
    .fetch_optional(&mut *conn)
    .await?;
    Ok(r.is_some())
}

pub(super) async fn list_offers(
    pool: &PgPool,
    partner_id: Uuid,
) -> Result<Vec<OfferRow>, sqlx::Error> {
    sqlx::query_as!(
        OfferRow,
        r#"SELECT o.id AS offer_id, st.id AS service_type_id, st.code, st.name, st.package_kind,
                  o.onsite_available, pr.price_idr AS "price_idr?", pr.min_participants AS "min_participants?",
                  pr.max_participants AS "max_participants?", pr.effective_from AS "price_effective_from?"
           FROM app.partner_service_offer o
           JOIN app.service_type st ON st.id = o.service_type_id AND st.deleted_at IS NULL
           LEFT JOIN LATERAL (
                SELECT x.price_idr, x.min_participants, x.max_participants, x.effective_from FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           WHERE o.partner_id = $1 AND o.deleted_at IS NULL
           ORDER BY st.name, st.id"#,
        partner_id,
    )
    .fetch_all(pool)
    .await
}

pub(super) async fn find_offer(
    pool: &PgPool,
    partner_id: Uuid,
    service_type_id: Uuid,
) -> Result<Option<OfferRow>, sqlx::Error> {
    sqlx::query_as!(
        OfferRow,
        r#"SELECT o.id AS offer_id, st.id AS service_type_id, st.code, st.name, st.package_kind,
                  o.onsite_available, pr.price_idr AS "price_idr?", pr.min_participants AS "min_participants?",
                  pr.max_participants AS "max_participants?", pr.effective_from AS "price_effective_from?"
           FROM app.partner_service_offer o
           JOIN app.service_type st ON st.id = o.service_type_id AND st.deleted_at IS NULL
           LEFT JOIN LATERAL (
                SELECT x.price_idr, x.min_participants, x.max_participants, x.effective_from FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           WHERE o.partner_id = $1 AND o.service_type_id = $2 AND o.deleted_at IS NULL"#,
        partner_id,
        service_type_id,
    )
    .fetch_optional(pool)
    .await
}

pub(super) async fn lock_offer(
    conn: &mut PgConnection,
    partner_id: Uuid,
    service_type_id: Uuid,
) -> Result<Option<LockedOffer>, sqlx::Error> {
    sqlx::query_as!(
        LockedOffer,
        "SELECT id, onsite_available FROM app.partner_service_offer \
         WHERE partner_id = $1 AND service_type_id = $2 AND deleted_at IS NULL FOR UPDATE",
        partner_id,
        service_type_id,
    )
    .fetch_optional(&mut *conn)
    .await
}

pub(super) async fn insert_offer(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    partner_id: Uuid,
    service_type_id: Uuid,
    onsite_available: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_service_offer \
           (id, created_by, updated_by, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $2, $3, $4, $5)",
        id,
        actor,
        partner_id,
        service_type_id,
        onsite_available,
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn update_offer_onsite(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    onsite_available: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE app.partner_service_offer SET onsite_available = $3, updated_at = now(), updated_by = $2 \
         WHERE id = $1 AND deleted_at IS NULL",
        id,
        actor,
        onsite_available,
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Harga rekanan yang berlaku untuk pilihan layanan itu (terbaru yang `effective_from <= clock_timestamp()`).
/// `clock_timestamp()`, bukan `now()`: `now()` adalah awal transaksi, sehingga transaksi yang menunggu kunci
/// pilihan layanan akan membaca instan yang lebih lama dari baris yang baru di-commit transaksi lain (review DBA F-01).
pub(super) async fn current_price(
    conn: &mut PgConnection,
    offer_id: Uuid,
) -> Result<Option<PriceTerms>, sqlx::Error> {
    sqlx::query_as!(
        PriceTerms,
        "SELECT price_idr, min_participants, max_participants FROM app.partner_service_price \
         WHERE partner_service_offer_id = $1 AND deleted_at IS NULL AND effective_from <= clock_timestamp() \
         ORDER BY effective_from DESC LIMIT 1",
        offer_id,
    )
    .fetch_optional(&mut *conn)
    .await
}

/// Harga baru berlaku segera: `effective_from = clock_timestamp()`. Dipanggil setelah `lock_offer` (baris pilihan
/// layanan terkunci), dan hanya menyisip bila belum ada baris harga yang belum terhapus dengan waktu berlaku sama
/// atau lebih baru dari instan ini (mis. harga bertanggal mendatang, atau perubahan lain pada instan yang sama).
/// `false` = tidak disisip; pemanggil menjawab `409` `3502` (review DBA F-01, KEPUTUSAN-570).
pub(super) async fn insert_price(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    offer_id: Uuid,
    terms: PriceTerms,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "INSERT INTO app.partner_service_price \
           (id, created_by, updated_by, partner_service_offer_id, price_idr, min_participants, max_participants, \
            effective_from) \
         SELECT $1, $2, $2, $3, $4, $5, $6, clock_timestamp() \
          WHERE NOT EXISTS (SELECT 1 FROM app.partner_service_price x \
                             WHERE x.partner_service_offer_id = $3 AND x.deleted_at IS NULL \
                               AND x.effective_from >= clock_timestamp())",
        id,
        actor,
        offer_id,
        terms.price_idr,
        terms.min_participants,
        terms.max_participants,
    )
    .execute(&mut *conn)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Apakah jenis layanan masih dipilih rekanan mana pun (pilihan belum terhapus).
pub(super) async fn service_type_has_offers(
    conn: &mut PgConnection,
    service_type_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.partner_service_offer
                           WHERE service_type_id = $1 AND deleted_at IS NULL) AS "exists!""#,
        service_type_id,
    )
    .fetch_one(&mut *conn)
    .await
}

pub(super) async fn soft_delete_offer(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.partner_service_offer SET deleted_at = now(), deleted_by = $2, delete_reason = $3,
                updated_at = now(), updated_by = $2
         WHERE id = $1 AND deleted_at IS NULL
         RETURNING deleted_at AS "deleted_at!""#,
        id,
        actor,
        reason,
    )
    .fetch_optional(&mut *conn)
    .await
}

// ---------------------------------------------------------------- katalog korporat (US-1905)

/// Baris katalog yang memenuhi semua syarat tampil (KEPUTUSAN-552): rekanan belum terhapus dan `active`;
/// pilihan layanan dan jenis layanan belum terhapus; jenis layanan berjenis paket korporat; punya harga rekanan
/// berlaku; **punya margin berlaku** (tanpa margin tidak ada baris, gagal-tertutup, US-809 AC3). Harga rekanan
/// dan margin hanya dibaca di sini untuk dihitung server; tidak keluar sebagai kolom respons.
pub(super) async fn catalog_rows(pool: &PgPool) -> Result<Vec<CatalogRow>, sqlx::Error> {
    sqlx::query_as!(
        CatalogRow,
        r#"SELECT o.id AS offer_id,
                  st.package_kind AS "package_kind!",
                  st.name AS service_name,
                  st.description AS service_description,
                  p.display_name AS partner_name,
                  p.city_name AS partner_city,
                  p.province_name AS partner_province,
                  o.onsite_available,
                  pr.price_idr AS "partner_price_idr!",
                  pr.min_participants AS "min_participants!",
                  pr.max_participants AS "max_participants!",
                  mr.margin_type AS "margin_type!",
                  mr.percent_bp AS margin_percent_bp,
                  mr.fixed_idr AS margin_fixed_idr
           FROM app.partner p
           JOIN app.partner_service_offer o ON o.partner_id = p.id AND o.deleted_at IS NULL
           JOIN app.service_type st
                ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NOT NULL
           JOIN LATERAL (
                SELECT x.price_idr, x.min_participants, x.max_participants FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           JOIN LATERAL (
                SELECT m.margin_type, m.percent_bp, m.fixed_idr FROM app.margin_rule m
                 WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now()
                 ORDER BY m.effective_from DESC LIMIT 1) mr ON true
           WHERE p.deleted_at IS NULL AND p.lifecycle_status = 'active'
           ORDER BY st.package_kind, st.name, p.display_name, o.id"#,
    )
    .fetch_all(pool)
    .await
}

/// Nama paket dan rekanan satu pilihan layanan untuk tampilan pesanan korporat (CR-047 Paket 2).
pub(super) struct OfferLabelRow {
    pub(super) offer_id: Uuid,
    pub(super) service_name: String,
    pub(super) package_kind: Option<String>,
    pub(super) partner_name: String,
}

/// Nama pilihan layanan yang dirujuk pesanan, **termasuk yang sudah dihapus lunak**: pesanan adalah catatan
/// transaksi yang tetap menunjuk pilihan layanan yang dipesan (ADR-004), jadi rujukan historis lewat ID tidak memakai
/// filter `deleted_at` bawaan (ADR-003 berlaku untuk daftar data aktif, bukan untuk membaca kembali baris yang dirujuk
/// transaksi). Nama yang dikembalikan adalah nama saat ini, bukan salinan saat konfirmasi (TD-353). Tanpa harga dan
/// margin.
pub(super) async fn offer_labels(
    pool: &PgPool,
    offer_ids: &[Uuid],
) -> Result<Vec<OfferLabelRow>, sqlx::Error> {
    sqlx::query_as!(
        OfferLabelRow,
        r#"SELECT o.id AS offer_id, st.name AS service_name, st.package_kind, p.display_name AS partner_name
           FROM app.partner_service_offer o
           JOIN app.service_type st ON st.id = o.service_type_id
           JOIN app.partner p ON p.id = o.partner_id
           WHERE o.id = ANY($1::uuid[])"#,
        offer_ids,
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------- tarif pajak (EN-24, DD A6.8)

/// Baris `tax_rate` (M berlaku-mulai, KEPUTUSAN-680, KEPUTUSAN-738).
pub(super) struct TaxRateRow {
    pub(super) id: Uuid,
    pub(super) tax_code: String,
    pub(super) rate_bp: i32,
    pub(super) effective_from: OffsetDateTime,
}

/// Tarif yang berlaku pada instan `at` (DD §0.8 butir 1): baris belum terhapus dengan `effective_from <= at`
/// terbesar; index `uqp_tax_rate_effective_from` melayani urutan ini. Tanpa baris = `None`, yang menjadi galat `NotSet`
/// di service (KEPUTUSAN-682). Menerima koneksi untuk mesin harga US-801; satu transaksi READ COMMITTED belum satu snapshot
/// (TD-123).
pub(super) async fn effective_tax_rate(
    conn: &mut PgConnection,
    at: OffsetDateTime,
) -> Result<Option<TaxRateRow>, sqlx::Error> {
    sqlx::query_as!(
        TaxRateRow,
        "SELECT id, tax_code, rate_bp, effective_from \
         FROM app.tax_rate WHERE deleted_at IS NULL AND effective_from <= $1 \
         ORDER BY effective_from DESC LIMIT 1",
        at,
    )
    .fetch_optional(&mut *conn)
    .await
}
