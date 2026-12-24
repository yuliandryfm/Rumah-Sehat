//! Query penonaktifan dan pengaktifan kembali akun pasien oleh admin Ruang Sehat (US-207 AC1, AC4; tabel A1.1
//! `account`, A1.2 `rs_admin_role`, A1.5–A1.7 niat IdP). Hanya akun `patient` yang belum dihapus lunak.

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Akun pasien seperti ditampilkan ke admin (tanpa data identitas, kredensial, atau ID pengguna Keycloak).
#[derive(Clone, PartialEq, Eq)]
pub struct PatientAccountRow {
    /// `account.id`.
    pub id: Uuid,
    /// Email akun (salinan untuk notifikasi, KEPUTUSAN-45).
    pub email: String,
    /// Nama di akun bila ada (pasien boleh tanpa nama sampai profil diisi).
    pub full_name: Option<String>,
    /// `account.status` apa adanya (`pending_provisioning`, `pending_activation`, `active`, `inactive`).
    pub status: String,
    /// Alasan perubahan status terakhir oleh admin (penonaktifan atau pengaktifan kembali).
    pub status_reason: Option<String>,
    /// Waktu status terakhir berubah.
    pub status_changed_at: OffsetDateTime,
    /// Waktu akun dibuat.
    pub created_at: OffsetDateTime,
    /// Data pribadi akun sudah dianonimkan (hak subjek data atau retensi): tidak dapat diaktifkan kembali.
    pub anonymized: bool,
    /// Status niat `disable_user` terbaru akun ini (`pending`, `succeeded`, `rejected`, `failed`); `None` bila belum
    /// pernah ada. Penentu boleh tidaknya akun diaktifkan kembali (review keamanan US-207 BLOKIR-2).
    pub last_deactivation: Option<String>,
}

impl std::fmt::Debug for PatientAccountRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatientAccountRow")
            .field("id", &self.id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Akun pasien sasaran dengan subjek Keycloak, dikunci `FOR UPDATE` sampai akhir transaksi (berurutan dengan
/// penulis status lain atas baris yang sama).
#[derive(Clone, PartialEq, Eq)]
pub struct LockedPatient {
    /// Baris tampilan.
    pub row: PatientAccountRow,
    /// `account.idp_subject` (kosong hanya pada `pending_provisioning`).
    pub idp_subject: Option<String>,
}

/// Pelaku masih admin Ruang Sehat aktif dengan salah satu sub-peran `allowed` (dibaca ulang dari database, M-13).
pub async fn actor_allowed(
    conn: &mut PgConnection,
    actor: Uuid,
    allowed: &[&str],
) -> Result<bool, sqlx::Error> {
    let allowed: Vec<String> = allowed.iter().map(|s| (*s).to_string()).collect();
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.account a
               JOIN app.rs_admin_role r ON r.account_id = a.id AND r.deleted_at IS NULL
              WHERE a.id = $1 AND a.account_type = 'rs_admin' AND a.status = 'active' AND a.deleted_at IS NULL
                AND r.sub_role = ANY($2::text[])) AS "allowed!""#,
        actor,
        &allowed,
    )
    .fetch_one(conn)
    .await
}

/// Akun pasien belum terhapus dengan email persis `email` (sudah dinormalisasi huruf kecil). Paling banyak 20 baris
/// (email akun pasien tidak dijamin unik di database; pendaftaran menolak email ganda di realm yang sama).
pub async fn find_by_email(
    conn: &mut PgConnection,
    email: &str,
) -> Result<Vec<PatientAccountRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT a.id, a.email, a.full_name, a.status, a.status_reason, a.status_changed_at, a.created_at,
                  a.anonymized_at IS NOT NULL AS "anonymized!",
                  (SELECT s.status FROM app.idp_provisioning_intent i
                     JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
                    WHERE i.account_id = a.id AND i.operation = 'disable_user'
                    ORDER BY i.created_at DESC, i.id DESC LIMIT 1) AS last_deactivation
             FROM app.account a
            WHERE a.account_type = 'patient' AND a.deleted_at IS NULL AND lower(a.email) = $1
            ORDER BY a.created_at DESC
            LIMIT 20"#,
        email,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| PatientAccountRow {
            id: r.id,
            email: r.email,
            full_name: r.full_name,
            status: r.status,
            status_reason: r.status_reason,
            status_changed_at: r.status_changed_at,
            created_at: r.created_at,
            anonymized: r.anonymized,
            last_deactivation: r.last_deactivation,
        })
        .collect())
}

/// Sub-peran aktif pelaku (kode database), urut abjad; untuk aktor audit.
pub async fn actor_roles(conn: &mut PgConnection, actor: Uuid) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT sub_role FROM app.rs_admin_role WHERE account_id = $1 AND deleted_at IS NULL ORDER BY sub_role",
        actor,
    )
    .fetch_all(conn)
    .await
}

/// Mengunci akun pasien `account_id` yang belum dihapus. `None` bila tidak ada atau bukan akun pasien.
pub async fn lock_patient(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<LockedPatient>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT a.id, a.email, a.full_name, a.status, a.status_reason, a.status_changed_at, a.created_at,
                  a.anonymized_at IS NOT NULL AS "anonymized!", a.idp_subject,
                  (SELECT s.status FROM app.idp_provisioning_intent i
                     JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
                    WHERE i.account_id = a.id AND i.operation = 'disable_user'
                    ORDER BY i.created_at DESC, i.id DESC LIMIT 1) AS last_deactivation
             FROM app.account a
            WHERE a.id = $1 AND a.account_type = 'patient' AND a.deleted_at IS NULL
            FOR UPDATE OF a"#,
        account_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| LockedPatient {
        row: PatientAccountRow {
            id: r.id,
            email: r.email,
            full_name: r.full_name,
            status: r.status,
            status_reason: r.status_reason,
            status_changed_at: r.status_changed_at,
            created_at: r.created_at,
            anonymized: r.anonymized,
            last_deactivation: r.last_deactivation,
        },
        idp_subject: r.idp_subject,
    }))
}

/// Mengunci akun pasien `account_id` bersama (`FOR KEY SHARE`) sampai akhir transaksi pemanggil (TD-1584). Bentrok
/// dengan `FOR UPDATE` [`lock_patient`] sehingga konfirmasi pembayaran dan penonaktifan berurutan per akun, tetapi
/// tidak dengan penguncian lain (email, faktor). `false` bila akun tidak ada.
pub async fn lock_account_shared(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let row = sqlx::query_scalar!(
        "SELECT id FROM app.account WHERE id = $1 AND account_type = 'patient' FOR KEY SHARE",
        account_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.is_some())
}

/// Mengubah status akun pasien yang terkunci dari `from` ke `to` beserta alasan. `false` bila status sudah berubah.
pub async fn set_status(
    conn: &mut PgConnection,
    account_id: Uuid,
    from: &str,
    to: &str,
    reason: &str,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = $3, status_reason = $4, status_changed_at = $6, updated_at = $6, \
           updated_by = $5 \
         WHERE id = $1 AND account_type = 'patient' AND status = $2 AND deleted_at IS NULL",
        account_id,
        from,
        to,
        reason,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Memperbarui alasan akun pasien nonaktif yang terkunci tanpa mengubah status (penonaktifan ulang sesudah niat
/// `disable_user` sebelumnya gagal atau ditolak, review keamanan US-207 BLOKIR-2). `false` bila status sudah berubah.
pub async fn set_inactive_reason(
    conn: &mut PgConnection,
    account_id: Uuid,
    reason: &str,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status_reason = $2, updated_at = $4, updated_by = $3 \
         WHERE id = $1 AND account_type = 'patient' AND status = 'inactive' AND deleted_at IS NULL",
        account_id,
        reason,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
