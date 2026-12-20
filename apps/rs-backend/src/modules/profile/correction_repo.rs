//! Query perbaikan data diri penerima layanan oleh Petugas PDP (US-1603 AC5): satu penerima layanan aktif milik pasien
//! tertentu (pemilik akun maupun anggota keluarga), dengan status identitas efektifnya. Tabel milik modul `profile`.

use super::repo::RepoError;
use foundation::Uuid;
use sqlx::PgConnection;
use time::Date;

/// Data diri penerima layanan yang dapat diperbaiki Petugas PDP. `Debug` manual: nama dan tanggal lahir adalah data
/// pribadi dan tidak boleh tercetak.
pub(super) struct SubjectRow {
    pub(super) is_account_owner: bool,
    pub(super) relationship: Option<String>,
    pub(super) full_name: String,
    pub(super) birth_date: Date,
    pub(super) sex: String,
    pub(super) latest_verification_request_id: Option<Uuid>,
    /// Status permintaan efektif (`None` = "Belum diunggah").
    pub(super) identity_status: Option<String>,
}

impl std::fmt::Debug for SubjectRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubjectRow")
            .field("is_account_owner", &self.is_account_owner)
            .field("identity_status", &self.identity_status)
            .finish_non_exhaustive()
    }
}

/// Penerima layanan `care_recipient_id` milik pasien `patient_id` yang belum terhapus (penerima layanan dan pasiennya),
/// tanpa mengunci. `None` bila tidak ada, terhapus, atau milik pasien lain.
pub(super) async fn subject(
    conn: &mut PgConnection,
    patient_id: Uuid,
    care_recipient_id: Uuid,
) -> Result<Option<SubjectRow>, RepoError> {
    sqlx::query_as!(
        SubjectRow,
        r#"SELECT cr.is_account_owner, cr.relationship, cr.full_name, cr.birth_date, cr.sex,
                  cr.latest_verification_request_id, s.status AS "identity_status?"
           FROM app.care_recipient cr
           JOIN app.patient p ON p.id = cr.patient_id AND p.deleted_at IS NULL
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE cr.id = $1 AND cr.patient_id = $2 AND cr.deleted_at IS NULL"#,
        care_recipient_id,
        patient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(|_| RepoError::Database)
}

/// Seperti [`subject`], dengan baris penerima layanan dikunci `FOR UPDATE` sampai transaksi selesai, sehingga perbaikan
/// Petugas PDP dan perubahan profil oleh pasien (yang mengunci baris yang sama) berjalan berurutan.
pub(super) async fn lock_subject(
    conn: &mut PgConnection,
    patient_id: Uuid,
    care_recipient_id: Uuid,
) -> Result<Option<SubjectRow>, RepoError> {
    sqlx::query_as!(
        SubjectRow,
        r#"SELECT cr.is_account_owner, cr.relationship, cr.full_name, cr.birth_date, cr.sex,
                  cr.latest_verification_request_id, s.status AS "identity_status?"
           FROM app.care_recipient cr
           JOIN app.patient p ON p.id = cr.patient_id AND p.deleted_at IS NULL
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE cr.id = $1 AND cr.patient_id = $2 AND cr.deleted_at IS NULL
           FOR UPDATE OF cr"#,
        care_recipient_id,
        patient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(|_| RepoError::Database)
}
