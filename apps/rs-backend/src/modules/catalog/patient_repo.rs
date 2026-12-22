//! SQL pencarian klinik dan lab (US-401) dan informasi biaya per layanan (US-601) untuk aplikasi pasien: hanya baca
//! tabel milik modul `catalog` (`partner` A5.1, `margin_rule` A6.1, `default_margin` A6.9, `service_type` A7.8,
//! `partner_service_offer` A7.9, `partner_service_price` A7.10, `partner_slot` A7.4 untuk jadwal satu layanan).
//! Syarat tampil sama di daftar dan detail:
//!
//! - rekanan belum terhapus (ADR-003), berjenis `clinic` atau `lab`, `lifecycle_status = 'active'` (US-205) **dan**
//!   `integration_status = 'active'` ("rekanan aktif dan terintegrasi", US-401 AC1; TC-US-401-1 mengecualikan status
//!   integrasi Belum, Uji, dan Terganggu);
//! - layanan = pilihan layanan dan jenis layanan master yang belum terhapus, **di luar paket korporat**
//!   (`package_kind IS NULL`; paket korporat dihargai per kegiatan dengan batas peserta, DD A7.10, KEPUTUSAN-575/576);
//! - rekanan tanpa satu pun layanan yang memenuhi syarat tidak tampil.
//!
//! Layanan di pencarian dan detail klinik/lab (US-401 AC1, KEPUTUSAN-2060) dan informasi biaya (US-601) membaca harga
//! rekanan dan margin berlaku hanya untuk dihitung server (KEPUTUSAN-1766); kolom itu tidak pernah keluar ke respons
//! (AB-13). Syarat tampil tidak bergantung pada ada tidaknya harga. Pola teks pencarian di-escape pemanggil (`%`,
//! `_`, `\`) dan dicocokkan `ILIKE ... ESCAPE '\'`.

use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Satu rekanan di hasil pencarian atau detail.
pub(super) struct PatientPartnerRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) address_line: String,
    pub(super) city_name: String,
    pub(super) province_name: String,
    pub(super) time_zone: String,
    pub(super) latitude: Option<f64>,
    pub(super) longitude: Option<f64>,
}

/// Satu layanan rekanan yang tampil ke pasien beserta kolom harga rekanan dan margin berlakunya (arti sama dengan
/// [`PriceOfferRow`]; hanya untuk dihitung server, tidak pernah keluar ke respons, AB-13).
pub(super) struct PatientServiceRow {
    pub(super) partner_id: Uuid,
    pub(super) offer_id: Uuid,
    pub(super) service_type_id: Uuid,
    pub(super) name: String,
    pub(super) description: Option<String>,
    /// Perlakuan PPN jenis layanan (`service_type.tax_treatment`, KEPUTUSAN-1140); `None` = belum ditandai Keuangan.
    pub(super) tax_treatment: Option<String>,
    pub(super) partner_price_idr: Option<i64>,
    pub(super) min_participants: Option<i32>,
    pub(super) max_participants: Option<i32>,
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) margin_type: Option<String>,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) default_margin_percent_bp: Option<i32>,
}

/// Filter pencarian yang sudah divalidasi; pola `ILIKE` sudah di-escape dan dibungkus `%...%`.
pub(super) struct PartnerSearch<'a> {
    pub(super) partner_type: Option<&'a str>,
    pub(super) city_pattern: Option<&'a str>,
    pub(super) service_pattern: Option<&'a str>,
    /// ID rekanan terakhir halaman sebelumnya; urutan `(display_name, id)`.
    pub(super) after: Option<Uuid>,
    /// Jumlah baris yang dibaca (ukuran halaman + 1 untuk `has_more`).
    pub(super) fetch: i64,
}

/// Satu halaman rekanan yang memenuhi syarat tampil dan filter, urut nama lalu ID. Cursor yang tidak menunjuk baris
/// mana pun menghasilkan halaman kosong.
pub(super) async fn search_partners(
    pool: &PgPool,
    s: &PartnerSearch<'_>,
) -> Result<Vec<PatientPartnerRow>, sqlx::Error> {
    sqlx::query_as!(
        PatientPartnerRow,
        r#"SELECT p.id, p.display_name, p.partner_type, p.address_line, p.city_name, p.province_name,
                  p.time_zone, p.latitude::float8 AS latitude, p.longitude::float8 AS longitude
           FROM app.partner p
           WHERE p.deleted_at IS NULL AND p.lifecycle_status = 'active' AND p.integration_status = 'active'
             AND p.partner_type IN ('clinic', 'lab')
             AND ($1::text IS NULL OR p.partner_type = $1)
             AND ($2::text IS NULL OR p.city_name ILIKE $2 ESCAPE '\')
             AND EXISTS (
                   SELECT 1 FROM app.partner_service_offer o
                   JOIN app.service_type st
                        ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
                   WHERE o.partner_id = p.id AND o.deleted_at IS NULL
                     AND ($3::text IS NULL OR st.name ILIKE $3 ESCAPE '\'))
             AND ($4::uuid IS NULL
                  OR (p.display_name, p.id) > (SELECT c.display_name, c.id FROM app.partner c WHERE c.id = $4
                       AND c.deleted_at IS NULL AND c.lifecycle_status = 'active'
                       AND c.integration_status = 'active'))
           ORDER BY p.display_name, p.id
           LIMIT $5"#,
        s.partner_type,
        s.city_pattern,
        s.service_pattern,
        s.after,
        s.fetch,
    )
    .fetch_all(pool)
    .await
}

/// Satu rekanan bila memenuhi syarat tampil; selain itu `None` (tidak ada, terhapus, nonaktif, belum terintegrasi,
/// bukan klinik/lab, atau tanpa layanan).
pub(super) async fn visible_partner(
    pool: &PgPool,
    partner_id: Uuid,
) -> Result<Option<PatientPartnerRow>, sqlx::Error> {
    sqlx::query_as!(
        PatientPartnerRow,
        r#"SELECT p.id, p.display_name, p.partner_type, p.address_line, p.city_name, p.province_name,
                  p.time_zone, p.latitude::float8 AS latitude, p.longitude::float8 AS longitude
           FROM app.partner p
           WHERE p.id = $1
             AND p.deleted_at IS NULL AND p.lifecycle_status = 'active' AND p.integration_status = 'active'
             AND p.partner_type IN ('clinic', 'lab')
             AND EXISTS (
                   SELECT 1 FROM app.partner_service_offer o
                   JOIN app.service_type st
                        ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
                   WHERE o.partner_id = p.id AND o.deleted_at IS NULL)"#,
        partner_id,
    )
    .fetch_optional(pool)
    .await
}

/// Layanan yang tampil untuk rekanan `partner_ids`, disaring nama bila `service_pattern` ada; urut rekanan, nama,
/// lalu ID pilihan layanan. Harga rekanan dan margin dibaca dengan aturan yang sama dengan [`search_offers`] (baris
/// harga berlaku terbaru per pilihan layanan, aturan margin berlaku rekanan, margin default berlaku) dalam satu
/// pernyataan dengan satu `now()`.
pub(super) async fn visible_services(
    pool: &PgPool,
    partner_ids: &[Uuid],
    service_pattern: Option<&str>,
) -> Result<Vec<PatientServiceRow>, sqlx::Error> {
    sqlx::query_as!(
        PatientServiceRow,
        r#"SELECT o.partner_id, o.id AS offer_id, st.id AS service_type_id, st.name, st.description, st.tax_treatment,
                  pr.price_idr AS "partner_price_idr?",
                  pr.min_participants AS "min_participants?",
                  pr.max_participants AS "max_participants?",
                  mr.id AS "margin_rule_id?",
                  mr.margin_type AS "margin_type?",
                  mr.percent_bp AS "margin_percent_bp?",
                  mr.fixed_idr AS "margin_fixed_idr?",
                  dm.id AS "default_margin_id?",
                  dm.percent_bp AS "default_margin_percent_bp?"
           FROM app.partner_service_offer o
           JOIN app.service_type st
                ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
           LEFT JOIN LATERAL (
                SELECT x.price_idr, x.min_participants, x.max_participants FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           LEFT JOIN LATERAL (
                SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr FROM app.margin_rule m
                 WHERE m.partner_id = o.partner_id AND m.deleted_at IS NULL AND m.effective_from <= now()
                 ORDER BY m.effective_from DESC LIMIT 1) mr ON true
           LEFT JOIN LATERAL (
                SELECT d.id, d.percent_bp FROM app.default_margin d
                 WHERE d.deleted_at IS NULL AND d.effective_from <= now()
                 ORDER BY d.effective_from DESC LIMIT 1) dm ON true
           WHERE o.partner_id = ANY($1::uuid[]) AND o.deleted_at IS NULL
             AND ($2::text IS NULL OR st.name ILIKE $2 ESCAPE '\')
           ORDER BY o.partner_id, st.name, o.id"#,
        partner_ids,
        service_pattern,
    )
    .fetch_all(pool)
    .await
}

/// Satu pilihan layanan rekanan di informasi biaya (US-601): layanan beserta rekanan penyedianya. Syarat tampil sama
/// dengan pencarian klinik dan lab di atas (rekanan aktif dan terintegrasi, klinik/lab, layanan bukan paket
/// korporat, tidak terhapus; KEPUTUSAN-1745).
///
/// Kolom harga dan margin (KEPUTUSAN-1766) hanya untuk dihitung server lewat `pricing::effective_margin` dan
/// `domain::retail_unit_price_idr`; tidak pernah keluar sebagai kolom respons (AB-13). Semuanya dibaca dalam satu
/// pernyataan dengan satu `now()`, sehingga harga dan margin berasal dari snapshot dan instan yang sama (TD-123
/// R-3/R-4).
pub(super) struct PriceOfferRow {
    pub(super) offer_id: Uuid,
    pub(super) service_type_id: Uuid,
    pub(super) service_name: String,
    pub(super) service_description: Option<String>,
    /// Perlakuan PPN jenis layanan (`service_type.tax_treatment`, KEPUTUSAN-1140); `None` = belum ditandai Keuangan.
    pub(super) tax_treatment: Option<String>,
    pub(super) partner_id: Uuid,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) address_line: String,
    pub(super) city_name: String,
    pub(super) province_name: String,
    pub(super) time_zone: String,
    pub(super) latitude: Option<f64>,
    pub(super) longitude: Option<f64>,
    /// Harga rekanan berlaku: baris `partner_service_price` terbaru yang `effective_from <= now()` (satu baris berlaku
    /// per pilihan layanan, pola berlaku-mulai §0.8); ketiganya `None` bila tidak ada.
    pub(super) partner_price_idr: Option<i64>,
    pub(super) min_participants: Option<i32>,
    pub(super) max_participants: Option<i32>,
    /// `margin_rule` berlaku rekanan (semua `None` bila tidak ada).
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) margin_type: Option<String>,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    /// Margin default berlaku (keduanya `None` bila tidak ada; KEPUTUSAN-1310).
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) default_margin_percent_bp: Option<i32>,
}

/// Filter informasi biaya yang sudah divalidasi; pola `ILIKE` sudah di-escape dan dibungkus `%...%`.
pub(super) struct OfferSearch<'a> {
    pub(super) partner_type: Option<&'a str>,
    pub(super) city_pattern: Option<&'a str>,
    pub(super) service_pattern: Option<&'a str>,
    /// Hanya satu jenis layanan master (membandingkan satu layanan antar-rekanan).
    pub(super) service_type_id: Option<Uuid>,
    /// ID pilihan layanan terakhir halaman sebelumnya; urutan `(nama layanan, nama rekanan, id)`. `None` untuk halaman
    /// pertama dan untuk urutan harga (diurutkan dan dipotong pemanggil).
    pub(super) after: Option<Uuid>,
    /// Jumlah baris yang dibaca (ukuran halaman + 1 untuk `has_more`); `None` = semua baris yang cocok (urutan harga:
    /// harga dihitung di server dengan kode harga, bukan di SQL).
    pub(super) fetch: Option<i64>,
}

/// Pilihan layanan yang tampil, urut nama layanan, nama rekanan, lalu ID pilihan layanan. Cursor yang tidak menunjuk
/// pilihan layanan yang tampil menghasilkan halaman kosong (tanpa oracle keberadaan baris tersembunyi).
pub(super) async fn search_offers(
    pool: &PgPool,
    s: &OfferSearch<'_>,
) -> Result<Vec<PriceOfferRow>, sqlx::Error> {
    sqlx::query_as!(
        PriceOfferRow,
        r#"SELECT o.id AS offer_id, st.id AS service_type_id, st.name AS service_name,
                  st.description AS service_description, st.tax_treatment, p.id AS partner_id, p.display_name,
                  p.partner_type,
                  p.address_line, p.city_name, p.province_name, p.time_zone,
                  p.latitude::float8 AS latitude, p.longitude::float8 AS longitude,
                  pr.price_idr AS "partner_price_idr?",
                  pr.min_participants AS "min_participants?",
                  pr.max_participants AS "max_participants?",
                  mr.id AS "margin_rule_id?",
                  mr.margin_type AS "margin_type?",
                  mr.percent_bp AS "margin_percent_bp?",
                  mr.fixed_idr AS "margin_fixed_idr?",
                  dm.id AS "default_margin_id?",
                  dm.percent_bp AS "default_margin_percent_bp?"
           FROM app.partner_service_offer o
           JOIN app.service_type st
                ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
           JOIN app.partner p
                ON p.id = o.partner_id AND p.deleted_at IS NULL AND p.lifecycle_status = 'active'
               AND p.integration_status = 'active' AND p.partner_type IN ('clinic', 'lab')
           LEFT JOIN LATERAL (
                SELECT x.price_idr, x.min_participants, x.max_participants FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           LEFT JOIN LATERAL (
                SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr FROM app.margin_rule m
                 WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now()
                 ORDER BY m.effective_from DESC LIMIT 1) mr ON true
           LEFT JOIN LATERAL (
                SELECT d.id, d.percent_bp FROM app.default_margin d
                 WHERE d.deleted_at IS NULL AND d.effective_from <= now()
                 ORDER BY d.effective_from DESC LIMIT 1) dm ON true
           WHERE o.deleted_at IS NULL
             AND ($1::text IS NULL OR p.partner_type = $1)
             AND ($2::text IS NULL OR p.city_name ILIKE $2 ESCAPE '\')
             AND ($3::text IS NULL OR st.name ILIKE $3 ESCAPE '\')
             AND ($4::uuid IS NULL OR st.id = $4)
             AND ($5::uuid IS NULL
                  OR (st.name, p.display_name, o.id) > (
                       SELECT cst.name, cp.display_name, co.id
                       FROM app.partner_service_offer co
                       JOIN app.service_type cst
                            ON cst.id = co.service_type_id AND cst.deleted_at IS NULL
                           AND cst.package_kind IS NULL
                       JOIN app.partner cp
                            ON cp.id = co.partner_id AND cp.deleted_at IS NULL AND cp.lifecycle_status = 'active'
                           AND cp.integration_status = 'active' AND cp.partner_type IN ('clinic', 'lab')
                       WHERE co.id = $5 AND co.deleted_at IS NULL))
           ORDER BY st.name, p.display_name, o.id
           LIMIT $6::bigint"#,
        s.partner_type,
        s.city_pattern,
        s.service_pattern,
        s.service_type_id,
        s.after,
        s.fetch,
    )
    .fetch_all(pool)
    .await
}

/// Satu pilihan layanan bila memenuhi syarat tampil; selain itu `None` (tidak ada, terhapus, paket korporat, jenis
/// layanan terhapus, atau rekanan tidak tampil).
pub(super) async fn visible_offer(
    pool: &PgPool,
    offer_id: Uuid,
) -> Result<Option<PriceOfferRow>, sqlx::Error> {
    sqlx::query_as!(
        PriceOfferRow,
        r#"SELECT o.id AS offer_id, st.id AS service_type_id, st.name AS service_name,
                  st.description AS service_description, st.tax_treatment, p.id AS partner_id, p.display_name,
                  p.partner_type,
                  p.address_line, p.city_name, p.province_name, p.time_zone,
                  p.latitude::float8 AS latitude, p.longitude::float8 AS longitude,
                  pr.price_idr AS "partner_price_idr?",
                  pr.min_participants AS "min_participants?",
                  pr.max_participants AS "max_participants?",
                  mr.id AS "margin_rule_id?",
                  mr.margin_type AS "margin_type?",
                  mr.percent_bp AS "margin_percent_bp?",
                  mr.fixed_idr AS "margin_fixed_idr?",
                  dm.id AS "default_margin_id?",
                  dm.percent_bp AS "default_margin_percent_bp?"
           FROM app.partner_service_offer o
           JOIN app.service_type st
                ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
           JOIN app.partner p
                ON p.id = o.partner_id AND p.deleted_at IS NULL AND p.lifecycle_status = 'active'
               AND p.integration_status = 'active' AND p.partner_type IN ('clinic', 'lab')
           LEFT JOIN LATERAL (
                SELECT x.price_idr, x.min_participants, x.max_participants FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           LEFT JOIN LATERAL (
                SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr FROM app.margin_rule m
                 WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now()
                 ORDER BY m.effective_from DESC LIMIT 1) mr ON true
           LEFT JOIN LATERAL (
                SELECT d.id, d.percent_bp FROM app.default_margin d
                 WHERE d.deleted_at IS NULL AND d.effective_from <= now()
                 ORDER BY d.effective_from DESC LIMIT 1) dm ON true
           WHERE o.id = $1 AND o.deleted_at IS NULL"#,
        offer_id,
    )
    .fetch_optional(pool)
    .await
}

/// Satu klinik penaung yang tampil untuk pencarian tenaga kesehatan (US-303) beserta kolom margin berlakunya (hanya
/// untuk dihitung server lewat `pricing::effective_margin`; tidak pernah keluar ke respons, AB-13). Satu pernyataan
/// dengan satu `now()`.
pub(super) struct ConsultationClinicRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) city_name: String,
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) margin_type: Option<String>,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) default_margin_percent_bp: Option<i32>,
}

/// Klinik aktif dan terintegrasi (syarat `consultation_clinic`), urut ID.
pub(super) async fn consultation_clinics(
    pool: &PgPool,
) -> Result<Vec<ConsultationClinicRow>, sqlx::Error> {
    sqlx::query_as!(
        ConsultationClinicRow,
        r#"SELECT p.id, p.display_name, p.city_name,
                  mr.id AS "margin_rule_id?",
                  mr.margin_type AS "margin_type?",
                  mr.percent_bp AS "margin_percent_bp?",
                  mr.fixed_idr AS "margin_fixed_idr?",
                  dm.id AS "default_margin_id?",
                  dm.percent_bp AS "default_margin_percent_bp?"
           FROM app.partner p
           LEFT JOIN LATERAL (
                SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr FROM app.margin_rule m
                 WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now()
                 ORDER BY m.effective_from DESC LIMIT 1) mr ON true
           LEFT JOIN LATERAL (
                SELECT d.id, d.percent_bp FROM app.default_margin d
                 WHERE d.deleted_at IS NULL AND d.effective_from <= now()
                 ORDER BY d.effective_from DESC LIMIT 1) dm ON true
           WHERE p.deleted_at IS NULL AND p.partner_type = 'clinic'
             AND p.lifecycle_status = 'active' AND p.integration_status = 'active'
           ORDER BY p.id"#,
    )
    .fetch_all(pool)
    .await
}

/// Satu slot rekanan yang dapat dipilih pasien (A7.4). `id` hanya untuk posisi cursor; tidak keluar ke respons.
pub(super) struct PatientSlotRow {
    pub(super) id: Uuid,
    pub(super) external_id: String,
    pub(super) start_at: OffsetDateTime,
    pub(super) end_at: OffsetDateTime,
    pub(super) time_zone: String,
    pub(super) available_count: Option<i32>,
}

/// Slot aktif rekanan `partner_id` untuk layanan `service_external_id` (= ID pilihan layanan Ruang Sehat,
/// KEPUTUSAN-2061) yang mulai setelah `now()` dan kuotanya tidak habis menurut salinan (`available_count` NULL = tidak
/// dikirim rekanan, diputuskan pemeriksaan sinkron saat memesan), urut waktu mulai lalu ID. `after` = posisi utuh
/// `(start_at, id)` baris terakhir halaman sebelumnya (tanpa membaca ulang baris cursor).
pub(super) async fn open_partner_slots(
    pool: &PgPool,
    partner_id: Uuid,
    service_external_id: &str,
    after: Option<(OffsetDateTime, Uuid)>,
    fetch: i64,
) -> Result<Vec<PatientSlotRow>, sqlx::Error> {
    let (after_start, after_id) = after.unzip();
    sqlx::query_as!(
        PatientSlotRow,
        r#"SELECT s.id, s.external_id, s.start_at, s.end_at, s.time_zone, s.available_count
           FROM app.partner_slot s
           WHERE s.partner_id = $1 AND s.service_external_id = $2 AND s.deleted_at IS NULL
             AND s.start_at > now() AND (s.available_count IS NULL OR s.available_count > 0)
             AND ($3::timestamptz IS NULL OR (s.start_at, s.id) > ($3::timestamptz, $4::uuid))
           ORDER BY s.start_at, s.id
           LIMIT $5"#,
        partner_id,
        service_external_id,
        after_start,
        after_id,
        fetch,
    )
    .fetch_all(pool)
    .await
}
