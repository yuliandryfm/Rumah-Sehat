//! Klinik penaung yang dapat tampil di pencarian tenaga kesehatan oleh pasien (US-303 AC1-AC2) beserta harga bayar
//! konsultasi (AB-10, US-301 AC5). Hanya baca, tanpa aksi sensitif (PRD US-303 "Audit: tidak ada aksi sensitif").
//! Modul kritis T1 (harga dan margin, ADR-015).
//!
//! Syarat tampil klinik (gagal-tertutup):
//! - rekanan belum terhapus (ADR-003), `partner_type = 'clinic'` (AB-50), `lifecycle_status = 'active'` ("terhubung ke
//!   klinik rekanan yang aktif", AB-54) **dan** `integration_status = 'active'` (US-205 AC2: rekanan tampil untuk pasien
//!   hanya bila izin disetujui, margin diatur, dan integrasi Aktif; syarat sama dengan pencarian klinik US-401,
//!   KEPUTUSAN-1745);
//! - punya margin berlaku ([`pricing::effective_margin`]: aturan rekanan menang, tanpa itu margin default;
//!   KEPUTUSAN-1310). Tanpa margin berlaku harga bayar tidak dapat dihitung, sehingga klinik dan tenaga kesehatannya
//!   tidak tampil (US-205 AC2 "margin sudah diatur").
//!
//! Harga bayar = tarif tenaga kesehatan + margin klinik ([`domain::retail_unit_price_idr`], persen dibulatkan setengah
//! ke atas ke Rupiah, AB-11a), satu angka tanpa PPN dan biaya transaksi (AB-10a, AB-12, AB-13). Margin tidak pernah
//! keluar dari modul ini: [`ConsultationClinic`] hanya memberi harga hasil hitung.

use super::domain::{self, Margin};
use super::error::CatalogError;
use super::patient_repo;
use super::pricing::{self, MarginColumns};
use foundation::Uuid;
use sqlx::PgPool;
use std::fmt;

/// Klinik penaung yang tampil untuk pasien beserta syarat harga bayarnya (margin, internal).
#[derive(Clone)]
pub struct ConsultationClinic {
    /// `partner.id`.
    pub id: Uuid,
    /// Nama tampilan klinik (BR-014).
    pub display_name: String,
    /// Kota klinik.
    pub city_name: String,
    margin: Margin,
}

impl fmt::Debug for ConsultationClinic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Margin internal (AB-13) tidak ikut format debug.
        f.debug_struct("ConsultationClinic")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl ConsultationClinic {
    /// Harga bayar pasien untuk tarif `fee_idr` tenaga kesehatan klinik ini (AB-10, US-301 AC5). `None` bila tarif di
    /// luar batas Rupiah atau hasilnya melewati batas (gagal-tertutup: jenis itu tidak dapat dipesan).
    pub fn patient_price_idr(&self, fee_idr: i64) -> Option<i64> {
        domain::retail_unit_price_idr(fee_idr, self.margin)
    }
}

/// Klinik dengan margin persen `percent_bp` untuk test unit modul lain (tanpa database).
#[cfg(test)]
pub(super) fn for_test(id: Uuid, display_name: &str, percent_bp: i32) -> ConsultationClinic {
    ConsultationClinic {
        id,
        display_name: display_name.to_string(),
        city_name: "Kota Sintetis".to_string(),
        margin: Margin::PercentBp(percent_bp),
    }
}

/// Semua klinik yang memenuhi syarat tampil di atas, urut ID. Klinik dengan margin rusak (di luar CHECK) atau tanpa
/// margin berlaku dilewati.
pub(super) async fn consultation_clinics(
    pool: &PgPool,
) -> Result<Vec<ConsultationClinic>, CatalogError> {
    let rows = patient_repo::consultation_clinics(pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let (_, margin) = pricing::effective_margin(&MarginColumns {
                rule_id: r.margin_rule_id,
                rule_type: r.margin_type.as_deref(),
                rule_percent_bp: r.margin_percent_bp,
                rule_fixed_idr: r.margin_fixed_idr,
                default_id: r.default_margin_id,
                default_percent_bp: r.default_margin_percent_bp,
            })?;
            Some(ConsultationClinic {
                id: r.id,
                display_name: r.display_name,
                city_name: r.city_name,
                margin,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clinic(margin: Margin) -> ConsultationClinic {
        ConsultationClinic {
            id: Uuid::nil(),
            display_name: "Klinik".into(),
            city_name: "Kota".into(),
            margin,
        }
    }

    // trace: US-301 AC5, AB-10, AB-11a (harga = tarif + margin; persen setengah ke atas)
    #[test]
    fn patient_price_is_fee_plus_margin_and_margin_stays_hidden() {
        assert_eq!(
            clinic(Margin::PercentBp(1_000)).patient_price_idr(75_000),
            Some(82_500)
        );
        // 5% dari 10.001 = 500,05 -> 500.
        assert_eq!(
            clinic(Margin::PercentBp(500)).patient_price_idr(10_001),
            Some(10_501)
        );
        // 5% dari 10.010 = 500,5 -> 501 (setengah ke atas).
        assert_eq!(
            clinic(Margin::PercentBp(500)).patient_price_idr(10_010),
            Some(10_511)
        );
        assert_eq!(
            clinic(Margin::FixedIdr(5_000)).patient_price_idr(75_000),
            Some(80_000)
        );
        assert_eq!(
            clinic(Margin::PercentBp(0)).patient_price_idr(75_000),
            Some(75_000)
        );
        let dbg = format!("{:?}", clinic(Margin::PercentBp(1_234)));
        assert!(!dbg.contains("1234"), "{dbg}");
    }

    // trace: US-301 AC5 (gagal-tertutup: hasil di luar batas Rupiah tidak menghasilkan harga)
    #[test]
    fn out_of_range_price_is_not_available() {
        assert_eq!(
            clinic(Margin::FixedIdr(1)).patient_price_idr(999_999_999_999),
            None
        );
        assert_eq!(clinic(Margin::PercentBp(1_000)).patient_price_idr(-1), None);
    }
}
