//! SQL pencarian klinik dan lab untuk aplikasi pasien (US-401): hanya baca tabel milik modul `catalog` (`partner`
//! A5.1, `partner_service_offer` A7.9, `service_type` A7.8). Syarat tampil sama di daftar dan detail:
//!
//! - rekanan belum terhapus (ADR-003), berjenis `clinic` atau `lab`, `lifecycle_status = 'active'` (US-205) **dan**
//!   `integration_status = 'active'` ("rekanan aktif dan terintegrasi", US-401 AC1; TC-US-401-1 mengecualikan status
//!   integrasi Belum, Uji, dan Terganggu);
//! - layanan = pilihan layanan dan jenis layanan master yang belum terhapus, **di luar paket korporat**
//!   (`package_kind IS NULL`; paket korporat dihargai per kegiatan dengan batas peserta, DD A7.10, KEPUTUSAN-575/576);
//! - rekanan tanpa satu pun layanan yang memenuhi syarat tidak tampil.
//!
//! Tanpa harga dan margin: harga per pasien belum ditetapkan sumbernya (TD-90, TD-431). Pola teks pencarian
//! di-escape pemanggil (`%`, `_`, `\`) dan dicocokkan `ILIKE ... ESCAPE '\'`.

use foundation::Uuid;
use sqlx::PgPool;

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

/// Satu layanan rekanan yang tampil ke pasien.
pub(super) struct PatientServiceRow {
    pub(super) partner_id: Uuid,
    pub(super) offer_id: Uuid,
    pub(super) service_type_id: Uuid,
    pub(super) name: String,
    pub(super) description: Option<String>,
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
/// lalu ID pilihan layanan.
pub(super) async fn visible_services(
    pool: &PgPool,
    partner_ids: &[Uuid],
    service_pattern: Option<&str>,
) -> Result<Vec<PatientServiceRow>, sqlx::Error> {
    sqlx::query_as!(
        PatientServiceRow,
        r#"SELECT o.partner_id, o.id AS offer_id, st.id AS service_type_id, st.name, st.description
           FROM app.partner_service_offer o
           JOIN app.service_type st
                ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
           WHERE o.partner_id = ANY($1::uuid[]) AND o.deleted_at IS NULL
             AND ($2::text IS NULL OR st.name ILIKE $2 ESCAPE '\')
           ORDER BY o.partner_id, st.name, o.id"#,
        partner_ids,
        service_pattern,
    )
    .fetch_all(pool)
    .await
}
