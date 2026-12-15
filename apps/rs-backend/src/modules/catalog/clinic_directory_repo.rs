//! SQL daftar klinik penaung untuk pendaftaran tenaga kesehatan (US-202 AC1, AC4). Hanya tabel milik modul
//! `catalog` (`partner`, A5.1). Syarat klinik dapat dipilih SAMA di pencarian dan di pemeriksaan pendaftaran:
//! belum terhapus (ADR-003), `partner_type = 'clinic'`, `lifecycle_status = 'active'` ("klinik rekanan sudah aktif",
//! US-202 AC1). Status integrasi tidak disyaratkan: klinik pengguna RME minimalis atau yang integrasinya terganggu
//! tetap menaungi tenaga kesehatannya (US-202 tidak menyebut integrasi).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Satu klinik di hasil pencarian.
pub(super) struct ClinicRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) city_name: String,
}

/// Satu halaman klinik aktif yang nama atau kotanya cocok `pattern` (pola `ILIKE` yang sudah di-escape), urut nama
/// lalu ID. Cursor yang tidak menunjuk klinik yang dapat dipilih menghasilkan halaman kosong (sama dengan cursor
/// asing), sehingga keberadaan rekanan tersembunyi tidak terbaca.
pub(super) async fn search_clinics(
    pool: &PgPool,
    pattern: &str,
    after: Option<Uuid>,
    fetch: i64,
) -> Result<Vec<ClinicRow>, sqlx::Error> {
    sqlx::query_as!(
        ClinicRow,
        r#"SELECT p.id, p.display_name, p.city_name
           FROM app.partner p
           WHERE p.deleted_at IS NULL AND p.lifecycle_status = 'active' AND p.partner_type = 'clinic'
             AND (p.display_name ILIKE $1 ESCAPE '\' OR p.city_name ILIKE $1 ESCAPE '\')
             AND ($2::uuid IS NULL
                  OR (p.display_name, p.id) > (SELECT c.display_name, c.id FROM app.partner c WHERE c.id = $2
                       AND c.deleted_at IS NULL AND c.lifecycle_status = 'active' AND c.partner_type = 'clinic'))
           ORDER BY p.display_name, p.id
           LIMIT $3"#,
        pattern,
        after,
        fetch,
    )
    .fetch_all(pool)
    .await
}

/// Klinik `partner_id` dapat dipilih sebagai klinik penaung (syarat sama dengan [`search_clinics`]).
pub(super) async fn is_selectable_clinic(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.partner p
              WHERE p.id = $1 AND p.deleted_at IS NULL AND p.lifecycle_status = 'active'
                AND p.partner_type = 'clinic'
           ) AS "selectable!""#,
        partner_id,
    )
    .fetch_one(conn)
    .await
}

/// Klinik penaung untuk tampilan Verifikator (US-203): nama tampilan, kota, dan apakah masih dapat dipilih, termasuk
/// rekanan yang sudah terhapus lunak atau tidak aktif (pengajuan tetap menunjuk kliniknya).
pub(super) struct ClinicLabelRow {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) city_name: String,
    pub(super) selectable: bool,
}

pub(super) async fn clinic_labels(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<ClinicLabelRow>, sqlx::Error> {
    sqlx::query_as!(
        ClinicLabelRow,
        r#"SELECT p.id, p.display_name, p.city_name,
                  (p.deleted_at IS NULL AND p.lifecycle_status = 'active' AND p.partner_type = 'clinic')
                    AS "selectable!"
           FROM app.partner p
           WHERE p.id = ANY($1::uuid[])"#,
        ids,
    )
    .fetch_all(pool)
    .await
}
