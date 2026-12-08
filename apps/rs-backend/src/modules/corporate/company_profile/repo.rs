//! SQL Profil perusahaan (CR-054 paket 1): hanya baca, tabel modul Korporat saja (`corporate_client`,
//! `corporate_verification_decision`). Perusahaan selalu `corporate_client_id` dari cakupan sesi HR
//! (`CorporateScope`, ADR-028 butir 1); data master memakai filter `deleted_at IS NULL` (ADR-003). Dokumen aktif dibaca
//! lewat `corporate::repo::active_documents` yang sudah ada.

use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Data perusahaan untuk halaman Profil perusahaan. Sengaja tanpa `Debug` (memuat NPWP penuh, Terbatas DD A20; NPWP
/// disamarkan di service sebelum keluar dari submodul ini).
pub(super) struct CompanyProfileRow {
    pub(super) legal_name: String,
    pub(super) nib: String,
    pub(super) npwp: String,
    pub(super) office_address: String,
    pub(super) office_phone: String,
    pub(super) origin: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) submitted_at: OffsetDateTime,
    /// Waktu keputusan "disetujui" Verifikator atas putaran pengajuan berjalan; kosong bila belum/tidak ada.
    pub(super) approved_at: Option<OffsetDateTime>,
}

/// Profil perusahaan `client_id` yang belum dihapus lunak, beserta waktu persetujuan putaran berjalan
/// (`uq_corp_verif_decision_corporate_client_id_submission_round` melayani gabungan: paling banyak satu baris).
pub(super) async fn company_profile(
    pool: &PgPool,
    client_id: Uuid,
) -> Result<Option<CompanyProfileRow>, sqlx::Error> {
    sqlx::query_as!(
        CompanyProfileRow,
        r#"SELECT c.legal_name, c.nib, c.npwp, c.office_address, c.office_phone, c.origin, c.created_at,
                  c.submitted_at, d.created_at AS "approved_at?"
           FROM app.corporate_client c
           LEFT JOIN app.corporate_verification_decision d
             ON d.corporate_client_id = c.id AND d.submission_round = c.submission_round AND d.decision = 'approved'
           WHERE c.id = $1 AND c.deleted_at IS NULL"#,
        client_id,
    )
    .fetch_optional(pool)
    .await
}
