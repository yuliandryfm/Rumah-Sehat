//! Status integrasi rekanan (DD A5.1 `integration_status`, `integration_status_changed_at`,
//! `integration_status_reason`; US-1405). Modul `catalog` pemilik tabel `partner` hanya menyediakan baca dan satu jalur
//! tulis bersyarat; use case (otorisasi, aturan transisi, audit E-10, pekerja penanda Terganggu) ada di modul
//! `integration_gateway` (pemantauan, ADR-014 butir 7) yang memanggilnya lewat `catalog::api` di transaksinya.

use super::error::CatalogError;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Data rekanan untuk pemantauan integrasi (tanpa kontak dan tanpa data pribadi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerIntegrationRow {
    /// ID rekanan.
    pub id: Uuid,
    /// Nama badan usaha.
    pub legal_name: String,
    /// Nama tampil.
    pub display_name: String,
    /// `partner_type` (CHECK DD A5.1).
    pub partner_type: String,
    /// Kota usaha.
    pub city_name: String,
    /// `system_source`: `own_system` atau `rme_minimal`.
    pub system_source: String,
    /// `lifecycle_status` (CHECK DD A5.1).
    pub lifecycle_status: String,
    /// `integration_status` (CHECK DD A5.1).
    pub integration_status: String,
    /// Waktu status integrasi terakhir berubah.
    pub integration_status_changed_at: OffsetDateTime,
    /// Alasan perubahan terakhir oleh admin; `None` untuk perubahan oleh sistem atau data lama.
    pub integration_status_reason: Option<String>,
}

/// Semua rekanan tidak terhapus, nama tampil lalu ID (urutan stabil).
pub(super) async fn rows(pool: &PgPool) -> Result<Vec<PartnerIntegrationRow>, CatalogError> {
    Ok(sqlx::query_as!(
        PartnerIntegrationRow,
        "SELECT id, legal_name, display_name, partner_type, city_name, system_source, lifecycle_status, \
                integration_status, integration_status_changed_at, integration_status_reason \
           FROM app.partner WHERE deleted_at IS NULL ORDER BY display_name, id",
    )
    .fetch_all(pool)
    .await?)
}

/// Satu rekanan tidak terhapus; `lock` = kunci baris (FOR UPDATE) di transaksi pemanggil.
pub(super) async fn row(
    conn: &mut PgConnection,
    partner_id: Uuid,
    lock: bool,
) -> Result<Option<PartnerIntegrationRow>, CatalogError> {
    let r = if lock {
        sqlx::query_as!(
            PartnerIntegrationRow,
            "SELECT id, legal_name, display_name, partner_type, city_name, system_source, lifecycle_status, \
                    integration_status, integration_status_changed_at, integration_status_reason \
               FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
            partner_id,
        )
        .fetch_optional(conn)
        .await?
    } else {
        sqlx::query_as!(
            PartnerIntegrationRow,
            "SELECT id, legal_name, display_name, partner_type, city_name, system_source, lifecycle_status, \
                    integration_status, integration_status_changed_at, integration_status_reason \
               FROM app.partner WHERE id = $1 AND deleted_at IS NULL",
            partner_id,
        )
        .fetch_optional(conn)
        .await?
    };
    Ok(r)
}

/// Perubahan status integrasi satu rekanan.
#[derive(Debug, Clone, Copy)]
pub struct IntegrationStatusChange<'a> {
    /// Rekanan.
    pub partner_id: Uuid,
    /// Status yang diharapkan sekarang (dibaca di bawah kunci); berbeda = tidak ada perubahan.
    pub from: &'a str,
    /// Status baru (CHECK DD A5.1).
    pub to: &'a str,
    /// Alasan admin (1-500 karakter, sudah divalidasi); `None` untuk perubahan oleh sistem (alasan lama dihapus).
    pub reason: Option<&'a str>,
    /// Akun admin pelaku; `None` untuk sistem.
    pub actor: Option<Uuid>,
    /// Jam server.
    pub at: OffsetDateTime,
}

/// Menerapkan `c` bila rekanan tidak terhapus dan statusnya masih `c.from`. `false` = tidak ada baris yang berubah.
pub(super) async fn apply(
    conn: &mut PgConnection,
    c: &IntegrationStatusChange<'_>,
) -> Result<bool, CatalogError> {
    let n = sqlx::query!(
        "UPDATE app.partner \
            SET integration_status = $3, integration_status_reason = $4, integration_status_changed_at = $6, \
                updated_at = $6, updated_by = $5 \
          WHERE id = $1 AND deleted_at IS NULL AND integration_status = $2",
        c.partner_id,
        c.from,
        c.to,
        c.reason,
        c.actor,
        c.at,
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Rekanan tidak terhapus berstatus integrasi `status` beserta waktu perubahannya, terlama dulu.
pub(super) async fn in_status(
    pool: &PgPool,
    status: &str,
) -> Result<Vec<(Uuid, OffsetDateTime)>, CatalogError> {
    Ok(sqlx::query!(
        "SELECT id, integration_status_changed_at FROM app.partner \
          WHERE deleted_at IS NULL AND integration_status = $1 \
          ORDER BY integration_status_changed_at, id",
        status,
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.id, r.integration_status_changed_at))
    .collect())
}

/// Jumlah rekanan terintegrasi untuk KPI-03 (klinik) dan KPI-04 (lab) (US-1405 AC3, US-1701 AC4, AB-64).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntegratedPartnerCounts {
    /// KPI-03: klinik.
    pub clinics: i64,
    /// KPI-04: lab.
    pub labs: i64,
}

/// Rekanan terintegrasi = tidak terhapus, siklus hidup Aktif, dan status integrasi Aktif, termasuk pengguna RME
/// minimalis (AB-64); klinik/lab menurut `partner_type`. `scope` membatasi hitungan ke rekanan tertentu (test di basis
/// data bersama); produksi `None`.
pub(super) async fn integrated_counts(
    pool: &PgPool,
    scope: Option<&[Uuid]>,
) -> Result<IntegratedPartnerCounts, CatalogError> {
    let r = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE partner_type = 'clinic') AS "clinics!",
                  count(*) FILTER (WHERE partner_type = 'lab') AS "labs!"
             FROM app.partner
            WHERE deleted_at IS NULL AND lifecycle_status = 'active' AND integration_status = 'active'
              AND ($1::uuid[] IS NULL OR id = ANY($1))"#,
        scope,
    )
    .fetch_one(pool)
    .await?;
    Ok(IntegratedPartnerCounts {
        clinics: r.clinics,
        labs: r.labs,
    })
}
