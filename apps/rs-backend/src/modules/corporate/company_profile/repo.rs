//! SQL Profil perusahaan (CR-054 paket 1): hanya baca, tabel modul Korporat saja (`corporate_client`,
//! `corporate_verification_decision`). Perusahaan selalu `corporate_client_id` dari cakupan sesi HR
//! (`CorporateScope`, ADR-028 butir 1); data master memakai filter `deleted_at IS NULL` (ADR-003). Dokumen aktif dibaca
//! lewat `corporate::repo::active_documents` yang sudah ada.

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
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

// ----- CR-054 paket 2: ubah alamat/telepon kantor oleh Super Admin HR -----

/// Kontak kantor dan status perusahaan yang dikunci untuk diubah. Sengaja tanpa `Debug` (data perusahaan).
pub(super) struct ContactRow {
    pub(super) status: String,
    pub(super) office_address: String,
    pub(super) office_phone: String,
}

/// Mengunci baris perusahaan `client_id` (`FOR UPDATE`, belum dihapus lunak) di transaksi ubah kontak; `None` bila
/// perusahaan terhapus lunak di antara middleware dan transaksi.
pub(super) async fn lock_contact(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<ContactRow>, sqlx::Error> {
    sqlx::query_as!(
        ContactRow,
        "SELECT status, office_address, office_phone FROM app.corporate_client \
         WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Peran keanggotaan hidup akun `account_id` di perusahaan `client_id`, dikunci `FOR SHARE` sampai akhir transaksi
/// (perubahan peran memperbarui baris yang sama sehingga terserialkan). `None` bila keanggotaan tidak ada.
pub(super) async fn actor_member_role(
    conn: &mut PgConnection,
    client_id: Uuid,
    account_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT member_role FROM app.corporate_member \
         WHERE corporate_client_id = $1 AND account_id = $2 AND deleted_at IS NULL FOR SHARE",
        client_id,
        account_id,
    )
    .fetch_optional(conn)
    .await
}

/// Mengubah alamat dan/atau telepon kantor perusahaan Aktif (`None` = tidak diubah). Hanya dipanggil
/// `contact::change_contact` setelah [`lock_contact`], dan selalu diikuti [`insert_contact_change`] di transaksi yang
/// sama (penjaga KEPUTUSAN-930, `tests/corporate_office_phone_guard.rs`). `false` bila baris tidak lagi Aktif.
pub(super) async fn update_contact(
    conn: &mut PgConnection,
    client_id: Uuid,
    office_address: Option<&str>,
    office_phone: Option<&str>,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.corporate_client SET office_address = COALESCE($2, office_address), \
           office_phone = COALESCE($3, office_phone), updated_at = $5, updated_by = $4 \
         WHERE id = $1 AND status = 'active' AND deleted_at IS NULL",
        client_id,
        office_address,
        office_phone,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Satu baris `corporate_client_contact_change` (T). `None` = field tidak berubah (minimal satu terisi).
pub(super) struct NewContactChange<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) previous_office_address: Option<&'a str>,
    pub(super) previous_office_phone: Option<&'a str>,
    pub(super) now: OffsetDateTime,
}

/// Menyisipkan nilai sebelumnya kontak kantor (hanya `INSERT`, ADR-004).
pub(super) async fn insert_contact_change(
    conn: &mut PgConnection,
    c: &NewContactChange<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_client_contact_change \
           (id, created_at, created_by, corporate_client_id, previous_office_address, previous_office_phone) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        c.id,
        c.now,
        c.created_by,
        c.corporate_client_id,
        c.previous_office_address,
        c.previous_office_phone,
    )
    .execute(conn)
    .await?;
    Ok(())
}
