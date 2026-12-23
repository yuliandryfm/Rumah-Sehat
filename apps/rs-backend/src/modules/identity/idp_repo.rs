//! Query penyediaan identitas (ADR-030; migrasi 20261125100000): akun `pending_provisioning`, niat
//! (`idp_provisioning_intent`, kelas T), riwayat status (R) dan proyeksinya (P) lewat [`IntentStatusStore`]
//! (jalur tulis status ADR-008, crate status-flow), serta kunci advisory transaksi per (realm, email). Tabel niat
//! hanya `INSERT`; status hanya lewat `status_flow::transition`.

use super::domain::IdpRealm;
use super::idp_domain::{
    EMAIL_LOCK_NAMESPACE, IdpJobKind, IntentPurpose, IntentStatus, email_lock_key, normalize_email,
};
use foundation::{CorrelationId, Uuid};
use sqlx::PgConnection;
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat query (tanpa pesan database).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoError {
    /// Galat database (SQLSTATE bila ada).
    Database(Option<String>),
    /// Nilai kolom di luar daftar yang dikenal kode.
    Corrupt,
}

impl std::fmt::Display for RepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(Some(s)) => write!(f, "database (SQLSTATE {s})"),
            Self::Database(None) => f.write_str("database"),
            Self::Corrupt => f.write_str("nilai kolom tidak dikenal"),
        }
    }
}

pub(super) fn map_db(e: sqlx::Error) -> RepoError {
    RepoError::Database(
        e.as_database_error()
            .and_then(|d| d.code())
            .map(|c| c.into_owned()),
    )
}

/// Kunci advisory transaksi per (realm, email ternormalisasi) (ADR-030 butir 5, KEPUTUSAN-305). Dilepas saat
/// transaksi selesai.
pub(super) async fn lock_email(
    conn: &mut PgConnection,
    realm: IdpRealm,
    email: &str,
) -> Result<(), RepoError> {
    sqlx::query_scalar!(
        r#"SELECT 1::int4 AS "locked!" FROM pg_advisory_xact_lock($1::int4, $2::int4)"#,
        EMAIL_LOCK_NAMESPACE,
        email_lock_key(realm, email),
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Ada akun belum terhapus dengan email yang sama (ternormalisasi) di realm itu.
pub(super) async fn live_account_with_email(
    conn: &mut PgConnection,
    realm: IdpRealm,
    email: &str,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.account
              WHERE idp_realm = $1 AND lower(email) = $2 AND deleted_at IS NULL
           ) AS "exists!""#,
        realm.as_str(),
        normalize_email(email),
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Akun baru berstatus `pending_provisioning` tanpa `idp_subject`.
pub(super) struct NewPendingAccount<'a> {
    pub(super) id: Uuid,
    pub(super) account_type: &'a str,
    pub(super) realm: IdpRealm,
    pub(super) email: &'a str,
    pub(super) full_name: Option<&'a str>,
    pub(super) created_by: Option<Uuid>,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_pending_account(
    conn: &mut PgConnection,
    a: &NewPendingAccount<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.account (id, created_by, updated_by, account_type, idp_realm, idp_subject, email, \
                                  status, status_changed_at, full_name) \
         VALUES ($1, $2, $2, $3, $4, NULL, $5, 'pending_provisioning', $6, $7)",
        a.id,
        a.created_by,
        a.account_type,
        a.realm.as_str(),
        normalize_email(a.email),
        a.now,
        a.full_name,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Niat baru.
pub(super) struct NewIntent {
    pub(super) id: Uuid,
    pub(super) created_by: Option<Uuid>,
    pub(super) account_id: Uuid,
    pub(super) realm: IdpRealm,
    pub(super) kind: IdpJobKind,
    pub(super) purpose: IntentPurpose,
    pub(super) origin_intent_id: Option<Uuid>,
    pub(super) correlation_id: CorrelationId,
}

pub(super) async fn insert_intent(conn: &mut PgConnection, i: &NewIntent) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.idp_provisioning_intent \
             (id, created_by, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        i.id,
        i.created_by,
        i.account_id,
        i.realm.as_str(),
        i.kind.operation(),
        i.purpose.as_str(),
        i.origin_intent_id,
        i.correlation_id.as_uuid(),
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Niat `send_wa_reenroll` asal `i.origin_intent_id` (rancangan A32-T14 §3.2 "Hasil", KEPUTUSAN-990): `INSERT ... ON
/// CONFLICT (origin_intent_id) WHERE operation = 'send_wa_reenroll' DO NOTHING` terhadap indeks
/// `uqp_idp_intent_origin_intent_id_send_wa_reenroll` (migrasi 20261205700000), sehingga niat reenroll yang sudah ada
/// untuk niat asal yang sama tidak membatalkan transaksi hasil (review keamanan ulang e348cf8 C-1, TD-264).
/// `false` = tidak disisipkan (sudah ada).
pub(super) async fn insert_reenroll_intent(
    conn: &mut PgConnection,
    i: &NewIntent,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.idp_provisioning_intent \
             (id, created_by, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
         VALUES ($1, $2, $3, $4, 'send_wa_reenroll', $5, $6, $7) \
         ON CONFLICT (origin_intent_id) WHERE operation = 'send_wa_reenroll' DO NOTHING",
        i.id,
        i.created_by,
        i.account_id,
        i.realm.as_str(),
        i.purpose.as_str(),
        i.origin_intent_id,
        i.correlation_id.as_uuid(),
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Niat beserta status dan keadaan akunnya, seperti tersimpan.
#[derive(Debug, Clone)]
pub(super) struct IntentRow {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) realm: String,
    pub(super) operation: String,
    pub(super) purpose: String,
    pub(super) origin_intent_id: Option<Uuid>,
    pub(super) correlation_id: Uuid,
    pub(super) status: Option<String>,
    pub(super) account_status: String,
    /// Realm akun; sama dengan `realm` niat menurut FK komposit, diperiksa lagi worker sebelum memanggil Keycloak.
    pub(super) account_realm: String,
    pub(super) account_deleted: bool,
    pub(super) idp_subject: Option<String>,
}

pub(super) async fn load_intent(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<IntentRow>, RepoError> {
    sqlx::query_as!(
        IntentRow,
        r#"SELECT i.id, i.account_id, i.idp_realm AS realm, i.operation, i.purpose, i.origin_intent_id,
                  i.correlation_id, s.status AS "status?", a.status AS account_status,
                  a.idp_realm AS account_realm,
                  (a.deleted_at IS NOT NULL) AS "account_deleted!", a.idp_subject
             FROM app.idp_provisioning_intent i
             JOIN app.account a ON a.id = i.account_id
             LEFT JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
            WHERE i.id = $1"#,
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Akun pasien belum terhapus dengan email tertentu: bahan kirim ulang verifikasi (F1-T51) dan email
/// "sudah punya akun" (US-101 AC3).
#[derive(Debug, Clone)]
pub(super) struct PatientAccountRow {
    pub(super) account_id: Uuid,
    pub(super) status: String,
    /// Niat `create_user` terakhir yang berhasil (asal niat `send_activation`, ADR-030 butir 3).
    pub(super) origin_intent_id: Option<Uuid>,
}

pub(super) async fn live_patient_account_by_email(
    pool: &sqlx::PgPool,
    email: &str,
) -> Result<Option<PatientAccountRow>, RepoError> {
    sqlx::query_as!(
        PatientAccountRow,
        r#"SELECT a.id AS account_id, a.status,
                  (SELECT i.id FROM app.idp_provisioning_intent i
                     JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
                    WHERE i.account_id = a.id AND i.operation = 'create_user' AND s.status = 'succeeded'
                    ORDER BY i.id DESC LIMIT 1) AS "origin_intent_id?"
             FROM app.account a
            WHERE a.idp_realm = 'pasien' AND a.account_type = 'patient'
              AND lower(a.email) = $1 AND a.deleted_at IS NULL"#,
        normalize_email(email),
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Akun tenaga kesehatan (realm `nakes`) belum terhapus dengan email tertentu: bahan kirim ulang tautan aktivasi saat
/// email yang sama didaftarkan lagi (US-202 B1; pola US-101 AC3). Bentuk baris sama dengan akun pasien.
pub(super) async fn live_health_worker_account_by_email(
    pool: &sqlx::PgPool,
    email: &str,
) -> Result<Option<PatientAccountRow>, RepoError> {
    sqlx::query_as!(
        PatientAccountRow,
        r#"SELECT a.id AS account_id, a.status,
                  (SELECT i.id FROM app.idp_provisioning_intent i
                     JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
                    WHERE i.account_id = a.id AND i.operation = 'create_user' AND s.status = 'succeeded'
                    ORDER BY i.id DESC LIMIT 1) AS "origin_intent_id?"
             FROM app.account a
            WHERE a.idp_realm = 'nakes' AND a.account_type = 'health_worker'
              AND lower(a.email) = $1 AND a.deleted_at IS NULL"#,
        normalize_email(email),
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Niat `create_user` terakhir yang berhasil untuk akun `account_id` (asal niat penghapusan kedaluwarsa dan
/// kirim ulang; ADR-030 butir 3).
pub(super) async fn latest_succeeded_create_intent(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT i.id AS "id!" FROM app.idp_provisioning_intent i
             JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
            WHERE i.account_id = $1 AND i.operation = 'create_user' AND s.status = 'succeeded'
            ORDER BY i.id DESC LIMIT 1"#,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Email akun pasien belum terhapus `account_id` (tujuan email aplikasi; tidak pernah ditulis ke log).
pub(super) async fn live_patient_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.account \
          WHERE id = $1 AND idp_realm = 'pasien' AND account_type = 'patient' AND deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Fakta pengikatan akun ↔ pengguna Keycloak (KEPUTUSAN-986): realm, `idp_subject`, dan niat `create_user` akun yang
/// riwayat append-only-nya memuat `succeeded` (bukan proyeksi yang dapat diubah `rs_app`). `None` bila akun tidak
/// ada, terhapus lunak, atau dianonimkan. Paling banyak satu niat menurut indeks `uqp_idp_intent_account_id_create_user`
/// (KEPUTUSAN-1045); pemeriksa pengikatan ([`super::idp_domain::KcUserFacts::bound_to`]) tetap menolak lebih dari satu.
pub(super) struct BindingFacts {
    pub(super) idp_realm: String,
    pub(super) idp_subject: Option<String>,
    pub(super) create_intents: Vec<Uuid>,
}

pub(super) async fn binding_facts(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<BindingFacts>, RepoError> {
    sqlx::query_as!(
        BindingFacts,
        r#"SELECT a.idp_realm, a.idp_subject,
                  ARRAY(SELECT i.id FROM app.idp_provisioning_intent i
                         WHERE i.account_id = a.id AND i.operation = 'create_user'
                           AND EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e
                                        WHERE e.idp_provisioning_intent_id = i.id AND e.to_status = 'succeeded')
                         ORDER BY i.id) AS "create_intents!"
             FROM app.account a
            WHERE a.id = $1 AND a.deleted_at IS NULL AND a.anonymized_at IS NULL"#,
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Status riwayat append-only niat `intent_id` urut versi (KEPUTUSAN-1024): sumber keputusan "sudah terminal" handler
/// reset, bukan proyeksi `idp_provisioning_intent_state` (INSERT proyeksi tidak dijaga trigger; TD-265).
pub(super) async fn intent_history(
    conn: &mut PgConnection,
    intent_id: Uuid,
) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT to_status FROM app.idp_provisioning_intent_status_event \
          WHERE idp_provisioning_intent_id = $1 ORDER BY version",
        intent_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Pemulihan lama `prior` akun `account_id` sudah selesai menurut riwayat append-only (KEPUTUSAN-1051): niat
/// `reset_wa_factor` akun ini yang riwayatnya memuat `succeeded`, dan niat `send_wa_reenroll` asal niat itu ada dengan
/// riwayat berstatus terminal. Selain itu `false` (nilai `rs_wa_reset_pending` tidak boleh ditimpa).
pub(super) async fn reset_settled(
    pool: &sqlx::PgPool,
    account_id: Uuid,
    prior: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.idp_provisioning_intent r
              WHERE r.id = $2 AND r.account_id = $1 AND r.operation = 'reset_wa_factor'
                AND EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e
                             WHERE e.idp_provisioning_intent_id = r.id AND e.to_status = 'succeeded')
                AND EXISTS (SELECT 1 FROM app.idp_provisioning_intent n
                             WHERE n.origin_intent_id = r.id AND n.operation = 'send_wa_reenroll'
                               AND EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e2
                                            WHERE e2.idp_provisioning_intent_id = n.id
                                              AND e2.to_status IN ('succeeded', 'rejected', 'failed')))
           ) AS "settled!""#,
        account_id,
        prior,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Hasil penerimaan batas harian reset lapis IdP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Admission {
    /// Niat ini boleh berjalan (diterima sekarang, atau sudah diterima di percobaan sebelumnya).
    Admitted,
    /// Batas harian tercapai: job ditunda.
    Limited,
}

/// Batas harian reset lapis IdP dengan reservasi di transaksi berkunci (KEPUTUSAN-1051, KEPUTUSAN-1191, TD-259; review
/// DBA bagian 3 D1, review keamanan L-C). Di transaksi pemanggil, sesudah `pg_advisory_xact_lock(102, 1)`:
/// 1. niat yang sudah punya tiket penerimaan (`idp_wa_reset_admission`) = lanjutan percobaan sebelumnya, diterima tanpa
///    dihitung ulang (urutan tulis yang sudah mulai tidak pernah ditahan batas di tengah jalan);
/// 2. selain itu dihitung himpunan niat lain (gabungan, tanpa ganda) yang `succeeded` dalam 24 jam ATAU punya tiket
///    penerimaan dalam 24 jam yang riwayatnya belum `rejected`/`failed`; ≥ [`WA_RESET_DAILY_LIMIT`] = ditunda;
/// 3. bila `reserve`, tiket penerimaan niat ini disisipkan di transaksi berkunci yang sama, sehingga job serentak
///    berikutnya ikut menghitungnya sebelum hasil `succeeded` tercatat.
///
/// Tanpa `reserve` (sakelar tulis mati, KEPUTUSAN-1190) hanya menghitung. Semua waktu jam server (`created_at` tiket
/// diisi trigger).
///
/// Sejak US-207 AC5 batas dihitung **per realm** niat (kunci kedua [`super::idp_domain::wa_reset_daily_lock_key`]):
/// reset faktor pasien tidak menghabiskan kuota pemulihan akses HR, dan sebaliknya.
pub(super) async fn wa_reset_admission(
    conn: &mut PgConnection,
    intent: Uuid,
    reserve: bool,
) -> Result<Admission, RepoError> {
    let realm = sqlx::query_scalar!(
        "SELECT idp_realm FROM app.idp_provisioning_intent WHERE id = $1",
        intent,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    sqlx::query_scalar!(
        r#"SELECT 1::int4 AS "locked!" FROM pg_advisory_xact_lock($1::int4, $2::int4)"#,
        super::idp_domain::WA_RESET_DAILY_LOCK_NAMESPACE,
        super::idp_domain::wa_reset_daily_lock_key(&realm),
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    let admitted = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.idp_wa_reset_admission WHERE intent_id = $1) AS "admitted!""#,
        intent,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    if admitted {
        return Ok(Admission::Admitted);
    }
    let n = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM (
             SELECT i.id FROM app.idp_provisioning_intent i
               JOIN app.idp_provisioning_intent_status_event e ON e.idp_provisioning_intent_id = i.id
              WHERE i.operation = 'reset_wa_factor' AND e.to_status = 'succeeded'
                AND e.created_at > now() - interval '24 hours' AND i.id <> $1 AND i.idp_realm = $2
             UNION
             SELECT a.intent_id FROM app.idp_wa_reset_admission a
               JOIN app.idp_provisioning_intent ai ON ai.id = a.intent_id
              WHERE a.created_at > now() - interval '24 hours' AND a.intent_id <> $1 AND ai.idp_realm = $2
                AND NOT EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e
                                 WHERE e.idp_provisioning_intent_id = a.intent_id
                                   AND e.to_status IN ('rejected', 'failed'))
           ) x"#,
        intent,
        realm,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    if n >= super::idp_domain::WA_RESET_DAILY_LIMIT {
        return Ok(Admission::Limited);
    }
    if reserve {
        sqlx::query!(
            "INSERT INTO app.idp_wa_reset_admission (id, intent_id) VALUES ($1, $2)",
            foundation::new_id(),
            intent,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_db)?;
    }
    Ok(Admission::Admitted)
}

/// Fakta niat asal reenroll dari riwayat append-only (TD-264 butir 2-3): operasi, akun, dan status per versi (urut).
pub(super) struct OriginHistory {
    pub(super) operation: String,
    pub(super) account_id: Uuid,
    pub(super) statuses: Vec<String>,
}

pub(super) async fn origin_history(
    conn: &mut PgConnection,
    origin: Uuid,
) -> Result<Option<OriginHistory>, RepoError> {
    sqlx::query_as!(
        OriginHistory,
        r#"SELECT i.operation, i.account_id,
                  ARRAY(SELECT e.to_status FROM app.idp_provisioning_intent_status_event e
                         WHERE e.idp_provisioning_intent_id = i.id ORDER BY e.version) AS "statuses!"
             FROM app.idp_provisioning_intent i WHERE i.id = $1"#,
        origin,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Email akun pasien yang boleh menerima notifikasi (US-1001): penyaring [`live_patient_email`] ditambah akun sudah
/// diaktivasi (`active`) dan belum dianonimkan. Satu pernyataan, hanya SELECT; tidak pernah ditulis ke log.
pub(super) async fn active_patient_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.account \
          WHERE id = $1 AND idp_realm = 'pasien' AND account_type = 'patient' AND deleted_at IS NULL \
            AND status = 'active' AND anonymized_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Email akun tenaga kesehatan yang boleh menerima notifikasi (US-1003, TD-1003): jenis `health_worker` realm `nakes`,
/// `active`, belum dihapus lunak dan belum dianonimkan. Satu pernyataan, hanya SELECT; tidak pernah ditulis ke log.
pub(super) async fn active_health_worker_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.account \
          WHERE id = $1 AND idp_realm = 'nakes' AND account_type = 'health_worker' AND deleted_at IS NULL \
            AND status = 'active' AND anonymized_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Akun `account_id` adalah tenaga kesehatan realm `nakes` yang belum dihapus lunak dan belum dianonimkan (status
/// aktivasi apa pun), dibaca di transaksi pemanggil; hanya SELECT.
pub(super) async fn health_worker_account_exists(
    conn: &mut sqlx::PgConnection,
    account_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.account
                           WHERE id = $1 AND idp_realm = 'nakes' AND account_type = 'health_worker'
                             AND deleted_at IS NULL AND anonymized_at IS NULL) AS "exists!""#,
        account_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Email akun HR korporat yang boleh menerima email aplikasi korporat (CR-047 Paket 4, KEPUTUSAN-1290): jenis
/// `corporate_admin` realm `korporat`, `active`, belum dihapus lunak dan belum dianonimkan. Satu pernyataan, hanya
/// SELECT; tidak pernah ditulis ke log.
pub(super) async fn active_corporate_hr_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.account \
          WHERE id = $1 AND idp_realm = 'korporat' AND account_type = 'corporate_admin' \
            AND deleted_at IS NULL AND status = 'active' AND anonymized_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Dari `ids`, akun HR korporat yang memenuhi syarat [`active_corporate_hr_email`] (tanpa membaca alamat), urut ID.
pub(super) async fn active_corporate_hr_ids(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.account \
          WHERE id = ANY($1) AND idp_realm = 'korporat' AND account_type = 'corporate_admin' \
            AND deleted_at IS NULL AND status = 'active' AND anonymized_at IS NULL \
          ORDER BY id",
        ids,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Dari `ids`, akun tenaga kesehatan realm `nakes` yang aktif (belum terhapus, tidak dianonimkan), urut ID; hanya baca.
pub(super) async fn active_health_worker_ids(
    pool: &sqlx::PgPool,
    ids: &[Uuid],
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.account \
          WHERE id = ANY($1) AND idp_realm = 'nakes' AND account_type = 'health_worker' \
            AND deleted_at IS NULL AND status = 'active' AND anonymized_at IS NULL \
          ORDER BY id",
        ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Akun `account_id` adalah akun tenaga kesehatan aktif (syarat sama dengan [`active_health_worker_ids`]), di koneksi
/// atau transaksi pemanggil.
pub(super) async fn health_worker_account_active(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.account
                  WHERE id = $1 AND idp_realm = 'nakes' AND account_type = 'health_worker'
                    AND deleted_at IS NULL AND status = 'active' AND anonymized_at IS NULL) AS "active!""#,
        account_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Akun HR korporat aktif dengan email `email` (bentuk ternormalisasi `normalize_hr_email`); hanya baca.
pub(super) async fn active_corporate_hr_by_email(
    pool: &sqlx::PgPool,
    email: &str,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.account \
          WHERE email = $1 AND idp_realm = 'korporat' AND account_type = 'corporate_admin' \
            AND deleted_at IS NULL AND status = 'active' AND anonymized_at IS NULL \
          ORDER BY id LIMIT 1",
        email,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Email akun (salinan, KEPUTUSAN-45) untuk `POST users`/pencarian; dibaca saat dibutuhkan, tidak disalin ke niat
/// atau job.
pub(super) async fn account_email(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!("SELECT email FROM app.account WHERE id = $1", account_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_db)
}

/// Status akun aplikasi saat ini (`active`, `inactive`, ...) bila akun belum terhapus. Dibaca ulang worker sesudah
/// `PUT users/{id}` `enabled=true` (US-207 AC4): akun yang sudah dinonaktifkan lagi selama job berjalan dikembalikan ke
/// `enabled=false` (gagal-tertutup).
pub(super) async fn live_account_status(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT status FROM app.account WHERE id = $1 AND deleted_at IS NULL",
        account_id
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Akun belum terhapus pada realm `realm` yang memegang pengguna Keycloak `subject` (`idp_subject`). Pagar worker:
/// pengguna yang dipegang akun hidup lain tidak pernah dihapus lewat niat milik akun lama (pendaftaran ulang email
/// yang sama, review F1-T50 putaran 2).
pub(super) async fn live_account_holding_subject(
    conn: &mut PgConnection,
    realm: &str,
    subject: &str,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.account WHERE idp_realm = $1 AND idp_subject = $2 AND deleted_at IS NULL",
        realm,
        subject,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Operasi dan status niat asal.
pub(super) async fn origin_state(
    conn: &mut PgConnection,
    origin: Uuid,
) -> Result<Option<(String, Option<String>)>, RepoError> {
    let row = sqlx::query!(
        r#"SELECT i.operation, s.status AS "status?"
             FROM app.idp_provisioning_intent i
             LEFT JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
            WHERE i.id = $1"#,
        origin,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(row.map(|r| (r.operation, r.status)))
}

/// `pending_provisioning` → `pending_activation` dengan `idp_subject` (ADR-030 butir 5). `false` bila akun tidak
/// lagi menunggu penyediaan.
pub(super) async fn adopt_subject(
    conn: &mut PgConnection,
    account_id: Uuid,
    subject: &str,
    now: OffsetDateTime,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "UPDATE app.account \
            SET idp_subject = $2, status = 'pending_activation', status_changed_at = $3, updated_at = now() \
          WHERE id = $1 AND status = 'pending_provisioning' AND idp_subject IS NULL AND deleted_at IS NULL",
        account_id,
        subject,
        now,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Hapus lunak akun yang masih `pending_provisioning` (penyediaan gagal atau email sudah dipakai; ADR-030 butir
/// 5, ADR-003). Email kembali dapat dipakai mendaftar.
pub(super) async fn abandon_pending_account(
    conn: &mut PgConnection,
    account_id: Uuid,
    reason: &str,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "UPDATE app.account SET deleted_at = now(), delete_reason = $2, updated_at = now() \
          WHERE id = $1 AND status = 'pending_provisioning' AND deleted_at IS NULL",
        account_id,
        reason,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// CR-048 B48-T5 (KEPUTUSAN-1352): sisipkan penyangga nomor terenkripsi untuk niat `create_user` (transaksi pendaftaran).
pub(super) async fn insert_phone_pending(
    conn: &mut PgConnection,
    intent_id: Uuid,
    sealed: &super::phone_pending::SealedPhone,
    expires_at: OffsetDateTime,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
        foundation::new_id(),
        intent_id,
        sealed.ciphertext.expose(),
        sealed.key_version,
        expires_at,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Penyangga nomor niat yang belum kedaluwarsa menurut jam aplikasi (KEPUTUSAN-131); `None` bila tidak ada.
pub(super) async fn load_phone_pending(
    conn: &mut PgConnection,
    intent_id: Uuid,
    now: OffsetDateTime,
) -> Result<Option<super::phone_pending::SealedPhone>, RepoError> {
    let row = sqlx::query!(
        "SELECT ciphertext, key_version FROM app.idp_phone_pending WHERE intent_id = $1 AND expires_at > $2",
        intent_id,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(row.map(|r| super::phone_pending::SealedPhone {
        ciphertext: foundation::Sensitive::new(r.ciphertext),
        key_version: r.key_version,
    }))
}

/// Hapus penyangga nomor niat (sesudah dipakai atau saat niat berakhir). Jumlah baris terhapus.
pub(super) async fn delete_phone_pending(
    conn: &mut PgConnection,
    intent_id: Uuid,
) -> Result<u64, RepoError> {
    Ok(sqlx::query!(
        "DELETE FROM app.idp_phone_pending WHERE intent_id = $1",
        intent_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected())
}

/// Penyapu bertahap (ADR-032 butir 12 bagian 1): hapus paling banyak `limit` baris yang kedaluwarsa menurut jam
/// aplikasi. Tanpa `FOR UPDATE SKIP LOCKED`: itu menuntut hak UPDATE yang sengaja tidak diberikan (KEPUTUSAN-1352);
/// dua worker yang menyapu bersamaan hanya saling menunggu sebentar lalu menghapus sisa. Jumlah baris terhapus.
pub(super) async fn delete_expired_phone_pending(
    conn: &mut PgConnection,
    now: OffsetDateTime,
    limit: i64,
) -> Result<u64, RepoError> {
    Ok(sqlx::query!(
        "DELETE FROM app.idp_phone_pending WHERE id IN ( \
           SELECT id FROM app.idp_phone_pending WHERE expires_at <= $1 \
            ORDER BY expires_at LIMIT $2)",
        now,
        limit,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected())
}

/// Isi event riwayat selain status.
#[derive(Debug, Clone)]
pub(super) struct IntentEventDetails {
    pub(super) event_id: Uuid,
    pub(super) reason_code: Option<&'static str>,
    pub(super) actor_type: &'static str,
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) correlation_id: Uuid,
}

/// Riwayat dan proyeksi status satu niat di transaksi pemanggil.
pub(super) struct IntentStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) intent_id: Uuid,
    pub(super) details: IntentEventDetails,
}

impl StatusStore<IntentStatus> for IntentStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<IntentStatus>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.idp_provisioning_intent_state \
             WHERE idp_provisioning_intent_id = $1",
            self.intent_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: IntentStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<IntentStatus>) -> Result<Appended, RepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan; status-flow mengevaluasi ulang.
        let n = sqlx::query!(
            "INSERT INTO app.idp_provisioning_intent_status_event \
                 (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, \
                  actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_idp_intent_event_intent_id_version DO NOTHING",
            self.details.event_id,
            self.intent_id,
            step.version,
            step.from.map(IntentStatus::as_str),
            step.to.as_str(),
            self.details.reason_code,
            self.details.actor_type,
            self.details.actor_account_id,
            self.details.correlation_id,
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<IntentStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.idp_provisioning_intent_state (idp_provisioning_intent_id, status, version) \
                 VALUES ($1, $2, 1)",
                self.intent_id,
                step.to.as_str(),
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.idp_provisioning_intent_state \
                 SET status = $2, version = $3, updated_at = now() \
                 WHERE idp_provisioning_intent_id = $1 AND version = $3 - 1",
                self.intent_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}
