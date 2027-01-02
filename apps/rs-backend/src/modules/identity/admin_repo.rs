//! Query akun dan sub-peran admin Ruang Sehat (F1-T65, US-208; DD A1.1 `account`, A1.2 `rs_admin_role`).
//!
//! Semua penulisan berjalan di transaksi use case (`audit::in_audited_tx`) setelah
//! [`lock_admin_roles`]: kunci tabel `rs_admin_role` mode `SHARE ROW EXCLUSIVE` yang hanya bentrok dengan
//! dirinya sendiri dan dengan penulisan baris (`ROW EXCLUSIVE`), bukan dengan pembacaan resolver akun
//! (`ACCESS SHARE`). Akibatnya pemeriksaan aturan (Super Admin/Auditor terakhir, bootstrap hanya sekali) dan
//! perubahannya berurutan di antara semua pengubah sub-peran: dua bootstrap bersamaan tidak menghasilkan dua
//! akun, dan dua Super Admin yang saling mencabut tidak menyisakan nol (klarifikasi T-19 a-iii). Hak
//! `LOCK ... SHARE ROW EXCLUSIVE` cukup dengan hak `UPDATE` yang dimiliki `rs_app` (SRC-673).
//! Master tanpa DELETE (ADR-003): pencabutan sub-peran = soft delete.
//!
//! Aplikasi Back Office per admin (CR-063, `rs_admin_app_access`) memakai kunci yang sama ([`lock_admin_roles`]):
//! setiap pengubah sub-peran, aplikasi, atau status admin mengambil kunci `rs_admin_role` lebih dulu, sehingga aturan
//! "Super Admin/Auditor aktif terakhir yang memegang aplikasi Umum" diperiksa dan diterapkan berurutan.

use authz::{AccountStatus, AdminApp, AdminSubRole};
use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

use super::admin_domain::{AdminAccount, AdminCensus, INVITATION_CANCELLED};

/// Mengunci tabel `rs_admin_role` sampai akhir transaksi (lihat dokumentasi modul).
pub async fn lock_admin_roles(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query!("LOCK TABLE app.rs_admin_role IN SHARE ROW EXCLUSIVE MODE")
        .execute(conn)
        .await?;
    Ok(())
}

/// Nilai `account.status` akun yang menunggu penyediaan identitas (ADR-030 butir 5).
const PENDING_PROVISIONING: &str = "pending_provisioning";

/// Status akun admin: `pending_provisioning` (akun undangan yang belum dibuat worker IdP, US-208 TD-102) dibaca
/// sebagai menunggu aktivasi beserta penandanya; status lain lewat [`AccountStatus::parse`].
fn admin_status(raw: &str) -> Option<(AccountStatus, bool)> {
    if raw == PENDING_PROVISIONING {
        return Some((AccountStatus::PendingActivation, true));
    }
    AccountStatus::parse(raw).map(|s| (s, false))
}

/// Semua akun admin Ruang Sehat yang belum dihapus beserta sub-peran aktifnya. Status atau sub-peran yang
/// tidak dikenal membuat baris diabaikan untuk sub-peran (tidak memberi hak), dan status tidak dikenal =
/// galat (CHECK constraint menjamin tidak terjadi).
pub async fn load_census(conn: &mut PgConnection) -> Result<Option<AdminCensus>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT a.id, a.status,
                  COALESCE(array_agg(r.sub_role ORDER BY r.sub_role)
                           FILTER (WHERE r.id IS NOT NULL), '{}') AS "sub_roles!",
                  COALESCE((SELECT array_agg(x.app ORDER BY x.app) FROM app.rs_admin_app_access x
                            WHERE x.account_id = a.id AND x.deleted_at IS NULL), '{}') AS "admin_apps!"
           FROM app.account a
           LEFT JOIN app.rs_admin_role r ON r.account_id = a.id AND r.deleted_at IS NULL
           WHERE a.account_type = 'rs_admin' AND a.deleted_at IS NULL
           GROUP BY a.id, a.status"#
    )
    .fetch_all(conn)
    .await?;
    let mut accounts = Vec::with_capacity(rows.len());
    for r in rows {
        let Some((status, provisioning)) = admin_status(&r.status) else {
            return Ok(None);
        };
        accounts.push(AdminAccount {
            id: r.id,
            status,
            provisioning,
            sub_roles: r
                .sub_roles
                .iter()
                .filter_map(|s| AdminSubRole::parse(s))
                .collect(),
            apps: parse_apps(&r.admin_apps),
        });
    }
    Ok(Some(AdminCensus { accounts }))
}

/// Kode aplikasi dari database; kode tidak dikenal diabaikan (tidak memberi hak, sama dengan resolver akun).
fn parse_apps(codes: &[String]) -> std::collections::BTreeSet<AdminApp> {
    codes.iter().filter_map(|c| AdminApp::parse(c)).collect()
}

/// Subjek Keycloak akun admin (untuk operasi Keycloak setelah commit).
pub async fn admin_subject(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT idp_subject FROM app.account \
         WHERE id = $1 AND account_type = 'rs_admin' AND deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(conn)
    .await?;
    // `idp_subject` kosong hanya pada `pending_provisioning` (ADR-030): akun undangan yang belum dibuat worker IdP.
    Ok(row.and_then(|r| r.idp_subject))
}

/// Akun admin baru berstatus menunggu aktivasi.
pub struct NewAdmin<'a> {
    /// `account.id` (UUIDv7).
    pub id: Uuid,
    /// ID pengguna Keycloak realm `admin`.
    pub idp_subject: &'a str,
    /// Email (salinan untuk notifikasi, KEPUTUSAN-45).
    pub email: &'a str,
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Pembuat; `None` = bootstrap (aktor sistem).
    pub created_by: Option<Uuid>,
    /// Waktu server.
    pub now: OffsetDateTime,
}

/// Menyisipkan akun admin `pending_activation`.
pub async fn insert_admin(conn: &mut PgConnection, a: &NewAdmin<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.account (id, created_by, updated_by, account_type, idp_realm, idp_subject, \
           email, status, status_changed_at, full_name, created_at, updated_at) \
         VALUES ($1, $2, $2, 'rs_admin', 'admin', $3, $4, 'pending_activation', $5, $6, $5, $5)",
        a.id,
        a.created_by,
        a.idp_subject,
        a.email,
        a.now,
        a.full_name,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Memberi satu sub-peran.
pub async fn grant_role(
    conn: &mut PgConnection,
    id: Uuid,
    account_id: Uuid,
    role: AdminSubRole,
    by: Option<Uuid>,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.rs_admin_role (id, created_by, updated_by, account_id, sub_role, created_at, updated_at) \
         VALUES ($1, $2, $2, $3, $4, $5, $5)",
        id,
        by,
        account_id,
        role.as_str(),
        now,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Memberi akses satu aplikasi Back Office (CR-063). Pemanggil wajib sudah memegang [`lock_admin_roles`].
pub async fn grant_app(
    conn: &mut PgConnection,
    id: Uuid,
    account_id: Uuid,
    app: AdminApp,
    by: Option<Uuid>,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.rs_admin_app_access (id, created_by, updated_by, account_id, app, created_at, updated_at) \
         VALUES ($1, $2, $2, $3, $4, $5, $5)",
        id,
        by,
        account_id,
        app.as_str(),
        now,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Mencabut akses satu aplikasi Back Office (soft delete, ADR-003; CR-063). `false` bila tidak ada baris aktif.
pub async fn revoke_app(
    conn: &mut PgConnection,
    account_id: Uuid,
    app: AdminApp,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.rs_admin_app_access SET deleted_at = $4, deleted_by = $3, delete_reason = $5, \
           updated_at = $4, updated_by = $3 \
         WHERE account_id = $1 AND app = $2 AND deleted_at IS NULL",
        account_id,
        app.as_str(),
        by,
        now,
        reason,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Mencabut satu sub-peran (soft delete, ADR-003). `false` bila tidak ada baris aktif.
pub async fn revoke_role(
    conn: &mut PgConnection,
    account_id: Uuid,
    role: AdminSubRole,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.rs_admin_role SET deleted_at = $4, deleted_by = $3, delete_reason = $5, \
           updated_at = $4, updated_by = $3 \
         WHERE account_id = $1 AND sub_role = $2 AND deleted_at IS NULL",
        account_id,
        role.as_str(),
        by,
        now,
        reason,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Menyimpan (atau mengosongkan dengan `None`) blind index NIK staf akun admin (US-201 AC8,
/// KEPUTUSAN-294). Blind index saja; NIK staf tidak pernah disimpan dalam bentuk yang dapat dibaca kembali.
pub async fn set_staff_nik(
    conn: &mut PgConnection,
    account_id: Uuid,
    nik: Option<(&[u8], i16)>,
    by: Option<Uuid>,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account \
         SET staff_nik_bidx = $2, staff_nik_bidx_key_version = $3, updated_at = $5, updated_by = $4 \
         WHERE id = $1 AND account_type = 'rs_admin' AND deleted_at IS NULL",
        account_id,
        nik.map(|n| n.0),
        nik.map(|n| n.1),
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Blind index NIK staf akun admin aktif maupun tidak (`None` bila akun tidak ada atau tanpa NIK staf).
pub async fn staff_nik(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<(Vec<u8>, i16)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT staff_nik_bidx, staff_nik_bidx_key_version FROM app.account \
         WHERE id = $1 AND account_type = 'rs_admin' AND deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(
        row.and_then(|r| match (r.staff_nik_bidx, r.staff_nik_bidx_key_version) {
            (Some(b), Some(v)) => Some((b, v)),
            _ => None,
        }),
    )
}

/// Menonaktifkan akun admin. `false` bila akun tidak ada atau sudah nonaktif.
pub async fn deactivate(
    conn: &mut PgConnection,
    account_id: Uuid,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_reason = $3, status_changed_at = $4, \
           updated_at = $4, updated_by = $2 \
         WHERE id = $1 AND account_type = 'rs_admin' AND status <> 'inactive' AND deleted_at IS NULL",
        account_id,
        by,
        reason,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Kode alasan undangan admin yang ditinggalkan karena worker IdP gagal permanen membuat pengguna Keycloak (US-208
/// TD-653; akun sudah dihapus lunak worker, ADR-030 butir 5): `rs_admin_role.delete_reason`.
pub const INVITATION_ABANDONED: &str = "admin_invitation_abandoned";

/// Keadaan akun admin sasaran pembatalan undangan, dibaca dengan kunci baris (`FOR UPDATE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvitationRow {
    /// `account.status` apa adanya (termasuk `pending_provisioning`).
    pub status: String,
    /// `account.status_reason`.
    pub status_reason: Option<String>,
    /// Sudah dihapus lunak.
    pub deleted: bool,
    /// `account.delete_reason`.
    pub delete_reason: Option<String>,
    /// Subjek Keycloak (kosong hanya pada `pending_provisioning`).
    pub idp_subject: Option<String>,
    /// Blind index NIK staf tersimpan.
    pub has_staff_nik: bool,
}

/// Mengunci baris akun admin `account_id` (termasuk yang sudah dihapus lunak) sampai akhir transaksi. Kunci baris ini
/// berurutan dengan aktivasi login pertama ([`activate_pending_admin`]) dan adopsi pengguna Keycloak oleh worker IdP
/// (keduanya `UPDATE` baris yang sama dengan penjaga status), sehingga pembatalan dan penerimaan undangan pada saat
/// yang sama tidak keduanya berhasil. `None` bila bukan akun admin Ruang Sehat.
pub async fn lock_invitation(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<InvitationRow>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT status, status_reason, deleted_at IS NOT NULL AS "deleted!", delete_reason, idp_subject,
                  staff_nik_bidx IS NOT NULL AS "has_staff_nik!"
             FROM app.account
            WHERE id = $1 AND account_type = 'rs_admin'
            FOR UPDATE"#,
        account_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| InvitationRow {
        status: r.status,
        status_reason: r.status_reason,
        deleted: r.deleted,
        delete_reason: r.delete_reason,
        idp_subject: r.idp_subject,
        has_staff_nik: r.has_staff_nik,
    }))
}

/// Niat `create_user` yang berhasil untuk akun `account_id` (paling banyak satu, `uqp_idp_intent_account_id_create_user`).
/// `None` untuk akun yang dibuat tanpa worker IdP (bootstrap AC4 atau sebelum TD-102).
pub async fn succeeded_create_intent(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT i.id FROM app.idp_provisioning_intent i \
           JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id \
          WHERE i.account_id = $1 AND i.operation = 'create_user' AND s.status = 'succeeded'",
        account_id,
    )
    .fetch_optional(conn)
    .await
}

/// Undangan `pending_activation` → `inactive` dengan alasan [`INVITATION_CANCELLED`] (akses backend tertutup seketika,
/// aktivasi login pertama tidak lagi berlaku). `false` bila akun tidak lagi menunggu aktivasi.
pub async fn cancel_pending_activation(
    conn: &mut PgConnection,
    account_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_reason = $3, status_changed_at = $4, \
           updated_at = $4, updated_by = $2 \
         WHERE id = $1 AND account_type = 'rs_admin' AND status = 'pending_activation' AND deleted_at IS NULL",
        account_id,
        by,
        INVITATION_CANCELLED,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Undangan yang belum disediakan worker IdP (`pending_provisioning`, tanpa pengguna Keycloak) dihapus lunak dengan
/// alasan [`INVITATION_CANCELLED`] (ADR-003); email bebas lagi. Job `create_user` yang masih antre atau sedang berjalan
/// ditolak worker karena akunnya terhapus, dan worker mencatat kompensasinya sendiri (ADR-030 butir 5). `false` bila
/// akun tidak lagi menunggu penyediaan.
pub async fn cancel_pending_provisioning(
    conn: &mut PgConnection,
    account_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET deleted_at = $3, deleted_by = $2, delete_reason = $4, updated_at = $3, updated_by = $2 \
         WHERE id = $1 AND account_type = 'rs_admin' AND status = 'pending_provisioning' AND deleted_at IS NULL",
        account_id,
        by,
        now,
        INVITATION_CANCELLED,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Akun `account_id` adalah undangan admin yang dibatalkan dan masih menunggu worker IdP (`inactive` dengan alasan
/// [`INVITATION_CANCELLED`], belum terhapus). Penjaga worker sebelum menghapus pengguna Keycloak (US-208 TD-653):
/// akun admin yang dinonaktifkan biasa tidak pernah kehilangan pengguna Keycloak-nya lewat niat pembatalan.
pub(super) async fn is_cancelled_invitation(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.account
            WHERE id = $1 AND account_type = 'rs_admin' AND status = 'inactive' AND status_reason = $2
              AND deleted_at IS NULL) AS "found!""#,
        account_id,
        INVITATION_CANCELLED,
    )
    .fetch_one(conn)
    .await?;
    Ok(found)
}

/// Hasil worker IdP untuk niat pembatalan undangan (US-208 TD-653): sesudah pengguna Keycloak terhapus (atau memang
/// tidak ada), akun undangan yang dibatalkan dihapus lunak oleh sistem (`deleted_by` NULL), sehingga emailnya baru
/// bebas ketika pengguna Keycloak sudah tiada (pola KEPUTUSAN-526). `false` bila akun bukan undangan yang dibatalkan.
pub(super) async fn finalize_cancelled_invitation(
    conn: &mut PgConnection,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET deleted_at = $2, delete_reason = $3, updated_at = $2, updated_by = NULL \
         WHERE id = $1 AND account_type = 'rs_admin' AND status = 'inactive' AND status_reason = $3 \
           AND deleted_at IS NULL",
        account_id,
        now,
        INVITATION_CANCELLED,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Undangan admin yang ditinggalkan worker IdP (US-208 TD-653): semua sub-peran aktifnya dicabut (soft delete, pelaku
/// sistem) dan blind index NIK staf dikosongkan (data minimal), juga bila akunnya sudah dihapus lunak. Mengembalikan
/// sub-peran yang dicabut dan apakah NIK staf dikosongkan. Pemanggil wajib sudah memegang [`lock_admin_roles`].
pub(super) async fn release_abandoned_invitation(
    conn: &mut PgConnection,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<(Vec<String>, bool), sqlx::Error> {
    let roles = sqlx::query_scalar!(
        "UPDATE app.rs_admin_role SET deleted_at = $2, deleted_by = NULL, delete_reason = $3, \
           updated_at = $2, updated_by = NULL \
         WHERE account_id = $1 AND deleted_at IS NULL \
         RETURNING sub_role",
        account_id,
        now,
        INVITATION_ABANDONED,
    )
    .fetch_all(&mut *conn)
    .await?;
    let nik = sqlx::query!(
        "UPDATE app.account SET staff_nik_bidx = NULL, staff_nik_bidx_key_version = NULL, updated_at = $2 \
         WHERE id = $1 AND account_type = 'rs_admin' AND staff_nik_bidx IS NOT NULL",
        account_id,
        now,
    )
    .execute(&mut *conn)
    .await?;
    Ok((roles, nik.rows_affected() == 1))
}

/// Aktivasi pertama admin (`pending_activation` → `active`) setelah login pertama yang berhasil di realm
/// `admin` (password + TOTP wajib, ADR-011). `false` bila akun bukan admin menunggu aktivasi.
pub async fn activate_pending_admin(
    conn: &mut PgConnection,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'active', status_changed_at = $2, updated_at = $2 \
         WHERE id = $1 AND account_type = 'rs_admin' AND status = 'pending_activation' \
           AND deleted_at IS NULL",
        account_id,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Satu baris daftar akun admin untuk layar kelola admin (US-208).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminListRow {
    /// `account.id`.
    pub id: Uuid,
    /// Email (salinan di aplikasi).
    pub email: String,
    /// Nama lengkap (wajib untuk akun admin).
    pub full_name: String,
    /// Status akun (`pending_provisioning` dibaca sebagai menunggu aktivasi dengan `provisioning`).
    pub status: AccountStatus,
    /// Undangan masih diproses worker IdP (pengguna Keycloak belum dibuat, email undangan belum dikirim).
    pub provisioning: bool,
    /// Sub-peran aktif.
    pub sub_roles: std::collections::BTreeSet<AdminSubRole>,
    /// Aplikasi Back Office aktif (CR-063).
    pub apps: std::collections::BTreeSet<AdminApp>,
    /// Undangan dibatalkan Super Admin; worker IdP sedang menghapus pengguna Keycloak-nya, sesudah itu akun hilang
    /// dari daftar (US-208 TD-653). Hanya pada status nonaktif.
    pub invitation_cancelled: bool,
}

/// Semua akun admin Ruang Sehat yang belum dihapus beserta sub-peran aktifnya, urut nama lalu ID. `None` bila
/// ada status yang tidak dikenal (gagal-tertutup, sama dengan [`load_census`]).
pub async fn list_admins(
    conn: &mut PgConnection,
) -> Result<Option<Vec<AdminListRow>>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT a.id, a.email, a.full_name AS "full_name?", a.status,
                  (a.status = 'inactive' AND a.status_reason IS NOT DISTINCT FROM $1) AS "invitation_cancelled!",
                  COALESCE(array_agg(r.sub_role ORDER BY r.sub_role)
                           FILTER (WHERE r.id IS NOT NULL), '{}') AS "sub_roles!",
                  COALESCE((SELECT array_agg(x.app ORDER BY x.app) FROM app.rs_admin_app_access x
                            WHERE x.account_id = a.id AND x.deleted_at IS NULL), '{}') AS "admin_apps!"
           FROM app.account a
           LEFT JOIN app.rs_admin_role r ON r.account_id = a.id AND r.deleted_at IS NULL
           WHERE a.account_type = 'rs_admin' AND a.deleted_at IS NULL
           GROUP BY a.id, a.email, a.full_name, a.status, a.status_reason
           ORDER BY lower(a.full_name), a.id"#,
        INVITATION_CANCELLED,
    )
    .fetch_all(conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let Some((status, provisioning)) = admin_status(&r.status) else {
            return Ok(None);
        };
        out.push(AdminListRow {
            id: r.id,
            email: r.email,
            full_name: r.full_name.unwrap_or_default(),
            status,
            provisioning,
            sub_roles: r
                .sub_roles
                .iter()
                .filter_map(|s| AdminSubRole::parse(s))
                .collect(),
            apps: parse_apps(&r.admin_apps),
            invitation_cancelled: r.invitation_cancelled,
        });
    }
    Ok(Some(out))
}

/// Alamat email akun admin `account_id` bila akun itu saat ini penerima pemberitahuan admin (US-208 AC8): admin Ruang
/// Sehat `active`, belum dihapus, tidak dianonimkan, dan memegang sub-peran Super Admin atau Auditor yang belum dicabut.
/// `None` untuk akun lain.
pub async fn notice_recipient_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT a.email FROM app.account a
           WHERE a.id = $1 AND a.account_type = 'rs_admin' AND a.status = 'active'
             AND a.deleted_at IS NULL AND a.anonymized_at IS NULL
             AND EXISTS (SELECT 1 FROM app.rs_admin_role r
                         WHERE r.account_id = a.id AND r.deleted_at IS NULL
                           AND r.sub_role IN ('super_admin', 'auditor'))"#,
        account_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.email))
}

/// Alamat email akun `account_id` bila akun itu SAAT INI Super Admin aktif (belum dihapus, tidak dianonimkan); selain itu
/// `None`. Untuk email pemberitahuan yang hanya untuk Super Admin (eskalasi klaim refund, US-807 AC5, TD-2894).
pub async fn super_admin_notice_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT a.email FROM app.account a
           WHERE a.id = $1 AND a.account_type = 'rs_admin' AND a.status = 'active'
             AND a.deleted_at IS NULL AND a.anonymized_at IS NULL
             AND EXISTS (SELECT 1 FROM app.rs_admin_role r
                         WHERE r.account_id = a.id AND r.deleted_at IS NULL
                           AND r.sub_role = 'super_admin')"#,
        account_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.email))
}

/// Semua akun Super Admin aktif (syarat sama dengan [`super_admin_notice_email`]), urut ID, di transaksi pemanggil.
pub async fn active_super_admin_ids(
    conn: &mut sqlx::PgConnection,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT a.id FROM app.account a
           WHERE a.account_type = 'rs_admin' AND a.status = 'active'
             AND a.deleted_at IS NULL AND a.anonymized_at IS NULL
             AND EXISTS (SELECT 1 FROM app.rs_admin_role r
                         WHERE r.account_id = a.id AND r.deleted_at IS NULL
                           AND r.sub_role = 'super_admin')
           ORDER BY a.id"#,
    )
    .fetch_all(conn)
    .await
}

/// Satu baris pemberian sub-peran (`rs_admin_role`) beserta nama dan email penerima dan pemberinya, untuk email
/// pemberitahuan pemberian sub-peran sensitif (US-208 AC8). Baris dibaca walaupun sub-perannya sudah dicabut atau
/// akunnya sudah dihapus lunak: pemberitahuan menyangkut pemberian yang sudah terjadi.
pub struct GrantRow {
    /// `rs_admin_role.sub_role`.
    pub sub_role: String,
    /// `rs_admin_role.created_at`.
    pub granted_at: OffsetDateTime,
    /// Penerima sub-peran: nama dan email; `None` bila bukan akun admin Ruang Sehat, tanpa nama, atau dianonimkan.
    pub granted_to: Option<(String, String)>,
    /// `rs_admin_role.created_by` (`None` = perintah bootstrap, aktor sistem).
    pub granted_by_id: Option<Uuid>,
    /// Pemberi: nama dan email; `None` bila `granted_by_id` kosong, bukan akun admin Ruang Sehat, tanpa nama, atau
    /// dianonimkan.
    pub granted_by: Option<(String, String)>,
}

/// Nama dan email satu pihak; `None` bila tanpa nama, tanpa email, atau dianonimkan.
fn grant_party(
    name: Option<String>,
    email: Option<String>,
    anonymized: Option<OffsetDateTime>,
) -> Option<(String, String)> {
    match (name, email, anonymized) {
        (Some(n), Some(e), None) => Some((n, e)),
        _ => None,
    }
}

/// Baris pemberian `grant_id`; `None` bila tidak ada.
pub async fn grant_row(
    pool: &sqlx::PgPool,
    grant_id: Uuid,
) -> Result<Option<GrantRow>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT r.sub_role, r.created_at, r.created_by,
                  t.full_name AS "to_name?", t.email AS "to_email?", t.anonymized_at AS "to_anonymized?",
                  g.id AS "by_id?", g.full_name AS "by_name?", g.email AS "by_email?",
                  g.anonymized_at AS "by_anonymized?"
           FROM app.rs_admin_role r
           LEFT JOIN app.account t ON t.id = r.account_id AND t.account_type = 'rs_admin'
           LEFT JOIN app.account g ON g.id = r.created_by AND g.account_type = 'rs_admin'
           WHERE r.id = $1"#,
        grant_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| GrantRow {
        sub_role: r.sub_role,
        granted_at: r.created_at,
        granted_to: grant_party(r.to_name, r.to_email, r.to_anonymized),
        granted_by_id: r.created_by,
        granted_by: r
            .by_id
            .and_then(|_| grant_party(r.by_name, r.by_email, r.by_anonymized)),
    }))
}
