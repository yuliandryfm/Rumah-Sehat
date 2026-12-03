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

/// Hasil percobaan aktivasi pertama akun HR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HrActivation {
    /// `pending_activation` → `active`.
    Activated,
    /// Akun bukan HR yang menunggu aktivasi (bukan HR, `pending_provisioning`, sudah aktif, nonaktif, terhapus).
    NotPending,
    /// Akun HR menunggu aktivasi, tetapi login terjadi di luar masa berlaku tautan aktivasi terakhir yang
    /// terkirim (atau tidak pernah ada tautan terkirim): tidak diaktifkan (US-1903 AC2, KEPUTUSAN-832).
    LinkExpired,
}

/// Aktivasi pertama akun HR (TD-192): `pending_activation` → `active`, hanya akun `corporate_admin` realm
/// `korporat` yang belum dihapus, dan hanya bila login (`at`) terjadi selama masih ada tautan aktivasi yang
/// berlaku: niat `send_activation` realm `korporat` yang berhasil (`succeeded`) pada atau setelah
/// `link_valid_after` (= `at` − masa berlaku tautan, KEPUTUSAN-832). Waktu berhasil niat dicatat worker setelah
/// panggilan `execute-actions-email` selesai, jadi jendelanya paling longgar beberapa detik dibanding `exp`
/// token aksi. Undangan yang kedaluwarsa lalu "dihidupkan" lewat atur ulang password tidak mengaktifkan akun.
///
/// Satu `UPDATE` bersyarat: dua event login yang diproses bersamaan, atau aktivasi yang berbalapan dengan
/// [`deactivate_hr`], menghasilkan paling banyak satu perubahan (READ COMMITTED mengevaluasi ulang `WHERE`
/// setelah kunci baris, SRC-1636), dan akun yang sudah nonaktif tidak pernah diaktifkan lagi lewat jalur ini.
pub(super) async fn activate_pending_hr(
    conn: &mut PgConnection,
    account_id: Uuid,
    at: OffsetDateTime,
    link_valid_after: OffsetDateTime,
) -> Result<HrActivation, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account a SET status = 'active', status_changed_at = $2, updated_at = $2 \
         WHERE a.id = $1 AND a.account_type = 'corporate_admin' AND a.idp_realm = 'korporat' \
           AND a.status = 'pending_activation' AND a.deleted_at IS NULL \
           AND EXISTS (SELECT 1 FROM app.idp_provisioning_intent i \
                         JOIN app.idp_provisioning_intent_status_event e \
                           ON e.idp_provisioning_intent_id = i.id \
                        WHERE i.account_id = a.id AND i.idp_realm = 'korporat' \
                          AND i.operation = 'send_activation' AND e.to_status = 'succeeded' \
                          AND e.created_at >= $3)",
        account_id,
        at,
        link_valid_after,
    )
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 1 {
        return Ok(HrActivation::Activated);
    }
    let pending = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.account
             WHERE id = $1 AND account_type = 'corporate_admin' AND idp_realm = 'korporat'
               AND status = 'pending_activation' AND deleted_at IS NULL) AS "e!""#,
        account_id,
    )
    .fetch_one(conn)
    .await?;
    Ok(if pending {
        HrActivation::LinkExpired
    } else {
        HrActivation::NotPending
    })
}
