//! Query akun HR perusahaan (F1-T107, US-1904; DD A1.1 `account`, jenis `corporate_admin` realm
//! `korporat`). Keanggotaan (`corporate_member`) milik modul `corporate` dan hanya dibaca/diubah lewat
//! `corporate::api`. Penulisan berjalan di transaksi use case setelah `corporate::api::lock_members`.

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Akun HR (belum dihapus) beserta data yang ditampilkan ke HR perusahaan yang sama.
pub(super) struct HrAccountRow {
    pub(super) id: Uuid,
    /// Kosong hanya untuk akun `pending_provisioning` (`ck_account_idp_subject`).
    pub(super) idp_subject: Option<String>,
    pub(super) email: String,
    pub(super) full_name: Option<String>,
    pub(super) status: String,
}

/// Akun HR `ids` (hanya jenis `corporate_admin`, belum dihapus lunak). Akun yang tidak memenuhi tidak
/// dikembalikan (pemanggil menganggapnya bukan HR). Akun `pending_provisioning` (ADR-030 butir 5, undangan yang
/// penggunanya belum dibuat worker, `idp_subject` kosong) ikut dikembalikan supaya tampil di daftar HR dan
/// dihitung use case undangan (F1-T105/F1-T107); akun yang penyediaannya gagal sudah dihapus lunak dan tidak
/// muncul.
pub(super) async fn hr_accounts(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<HrAccountRow>, sqlx::Error> {
    sqlx::query_as!(
        HrAccountRow,
        r#"SELECT id, idp_subject, email, full_name, status FROM app.account
         WHERE id = ANY($1) AND account_type = 'corporate_admin' AND idp_realm = 'korporat'
           AND deleted_at IS NULL"#,
        ids,
    )
    .fetch_all(conn)
    .await
}

/// Nama tampilan akun HR `account_id` untuk kerangka member area HR (TD-500): hanya `full_name`, hanya akun
/// `corporate_admin` realm `korporat` yang belum dihapus dan belum dianonimkan. `None` = akun tidak memenuhi; nama
/// kosong (HR undangan yang belum mengisi nama) = `Some(None)`.
pub(super) async fn hr_display_name(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT full_name FROM app.account \
          WHERE id = $1 AND account_type = 'corporate_admin' AND idp_realm = 'korporat' \
            AND deleted_at IS NULL AND anonymized_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await
}

/// Menonaktifkan akun HR. `false` bila akun bukan HR, sudah nonaktif, atau terhapus.
pub(super) async fn deactivate_hr(
    conn: &mut PgConnection,
    account_id: Uuid,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_reason = $3, status_changed_at = $4, \
           updated_at = $4, updated_by = $2 \
         WHERE id = $1 AND account_type = 'corporate_admin' AND status <> 'inactive' \
           AND deleted_at IS NULL",
        account_id,
        by,
        reason,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Aktivasi pertama akun HR (TD-192): `pending_activation` → `active`, hanya akun `corporate_admin` realm
/// `korporat` yang belum dihapus. `false` bila akun bukan HR, belum diadopsi worker (`pending_provisioning`),
/// sudah aktif (login berikutnya), nonaktif, atau terhapus.
///
/// Tanpa syarat waktu tautan (O5, KEPUTUSAN-848, menggantikan jendela 24 jam KEPUTUSAN-832): sejak A32-T6
/// login `korporat` yang berhasil menuntut `rs_wa_phone` terverifikasi (`rs-wa-gate`, `rs-wa-account-guard`),
/// dan nomor itu hanya diikat `rs-wa-enroll` di sesi tautan aktivasi/pemulihan selama token aksi berlaku, atau
/// ditulis admin/worker pemegang `manage-users` (risiko ADR-030 yang diterima, KEPUTUSAN-845, TD-205).
/// Undangan kedaluwarsa yang dicoba dihidupkan lewat "Lupa kata sandi" ditolak penjaga mode reset sebelum
/// password dapat dipasang (keycloak-check skenario 8, TD-192 K1), jadi login berhasil = tautan selesai tepat
/// waktu, kapan pun login pertama terjadi (TD-198).
///
/// Satu `UPDATE` bersyarat: dua event login yang diproses bersamaan, atau aktivasi yang berbalapan dengan
/// [`deactivate_hr`], menghasilkan paling banyak satu perubahan (READ COMMITTED mengevaluasi ulang `WHERE`
/// setelah kunci baris, SRC-1636), dan akun yang sudah nonaktif tidak pernah diaktifkan lagi lewat jalur ini.
pub(super) async fn activate_pending_hr(
    conn: &mut PgConnection,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'active', status_changed_at = $2, updated_at = $2 \
         WHERE id = $1 AND account_type = 'corporate_admin' AND idp_realm = 'korporat' \
           AND status = 'pending_activation' AND deleted_at IS NULL",
        account_id,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
