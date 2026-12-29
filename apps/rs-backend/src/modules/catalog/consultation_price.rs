//! Harga bayar konsultasi untuk pemesanan dan pembayaran (US-304; ADR-038 butir 4, KEPUTUSAN-2083/2287). Modul kritis
//! T1 (harga dan margin, ADR-015). Hanya baca, di koneksi atau transaksi pemanggil.
//!
//! - [`consultation_tax_treatment`]: tanda PPN tarif konsultasi per profesi (`consultation_tax_treatment`, diisi
//!   Keuangan, TD-1203). Tanpa baris hidup atau `NULL` = belum ditandai (gagal-tertutup: tidak dapat dipesan).
//! - [`consultation_price`]: harga bayar = tarif tenaga kesehatan + margin efektif klinik penaung
//!   ([`pricing::effective_margin`], AB-11a), beserta sumber margin untuk disalin ke ringkasan dan harga terkunci.
//!   Klinik yang tidak lagi tampil untuk pasien (terhapus, bukan klinik, tidak aktif, tidak terintegrasi, US-205 AC2)
//!   atau tanpa margin berlaku = `None` (syarat sama dengan [`super::consultation_clinic`]). Margin hanya keluar ke modul
//!   `ordering` untuk disalin ke baris harga (AB-13: tidak pernah ke respons).

use super::domain::{self, TaxTreatment};
use super::error::CatalogError;
use super::pricing::{self, MarginColumns, MarginSource, MarginTerms};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Harga bayar satu sesi konsultasi beserta sumbernya (internal; margin tidak pernah ke respons, AB-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsultationPrice {
    /// Sumber margin berlaku klinik.
    pub margin_source: MarginSource,
    /// Nilai margin berlaku.
    pub margin: MarginTerms,
    /// Tarif tenaga kesehatan (bagian rekanan).
    pub fee_idr: i64,
    /// Margin setelah pembulatan (AB-11a).
    pub margin_idr: i64,
    /// Harga bayar = tarif + margin, tanpa PPN dan biaya transaksi.
    pub price_idr: i64,
}

/// Tanda PPN tarif konsultasi profesi `profession` (`None` = belum ditandai). Kode tersimpan di luar daftar = galat.
pub(super) async fn consultation_tax_treatment(
    conn: &mut PgConnection,
    profession: &str,
) -> Result<Option<TaxTreatment>, CatalogError> {
    let row = sqlx::query_scalar!(
        "SELECT tax_treatment FROM app.consultation_tax_treatment \
          WHERE profession = $1 AND deleted_at IS NULL",
        profession,
    )
    .fetch_optional(conn)
    .await?;
    match row.flatten() {
        None => Ok(None),
        Some(code) => TaxTreatment::parse(&code)
            .map(Some)
            .ok_or(CatalogError::Internal("consultation_tax_treatment")),
    }
}

/// Kode profesi dengan tanda hidup `exempt` (dapat dipesan, KEPUTUSAN-2287); profesi tanpa baris, `NULL`, atau
/// `taxable` tidak ikut (gagal-tertutup sama dengan [`consultation_tax_treatment`]).
pub(super) async fn bookable_consultation_professions(
    pool: &PgPool,
) -> Result<Vec<String>, CatalogError> {
    Ok(sqlx::query_scalar!(
        "SELECT profession FROM app.consultation_tax_treatment \
          WHERE deleted_at IS NULL AND tax_treatment = $1",
        TaxTreatment::Exempt.as_str(),
    )
    .fetch_all(pool)
    .await?)
}

struct MarginRow {
    margin_rule_id: Option<Uuid>,
    margin_type: Option<String>,
    margin_percent_bp: Option<i32>,
    margin_fixed_idr: Option<i64>,
    default_margin_id: Option<Uuid>,
    default_margin_percent_bp: Option<i32>,
}

/// Harga bayar tarif `fee_idr` di klinik `clinic_id` (lihat dokumentasi modul). Jam pembanding = `now()` database.
pub(super) async fn consultation_price(
    conn: &mut PgConnection,
    clinic_id: Uuid,
    fee_idr: i64,
) -> Result<Option<ConsultationPrice>, CatalogError> {
    let row = sqlx::query_as!(
        MarginRow,
        r#"SELECT mr.id AS "margin_rule_id?",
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
           WHERE p.id = $1 AND p.deleted_at IS NULL AND p.partner_type = 'clinic'
             AND p.lifecycle_status = 'active' AND p.integration_status = 'active'"#,
        clinic_id,
    )
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let Some((source, margin)) = pricing::effective_margin(&MarginColumns {
        rule_id: r.margin_rule_id,
        rule_type: r.margin_type.as_deref(),
        rule_percent_bp: r.margin_percent_bp,
        rule_fixed_idr: r.margin_fixed_idr,
        default_id: r.default_margin_id,
        default_percent_bp: r.default_margin_percent_bp,
    }) else {
        return Ok(None);
    };
    let Some(price) = domain::retail_unit_price_idr(fee_idr, margin) else {
        return Ok(None);
    };
    Ok(Some(ConsultationPrice {
        margin_source: source,
        margin: margin.into(),
        fee_idr,
        margin_idr: price - fee_idr,
        price_idr: price,
    }))
}
