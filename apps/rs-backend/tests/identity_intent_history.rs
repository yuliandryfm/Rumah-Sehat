//! Riwayat dan proyeksi status niat penyediaan identitas di PostgreSQL sungguhan (A32-T14 perbaikan review B0–B2,
//! T1): rantai versi ketat pada trigger `tg_idp_intent_event_terminal_final` (review keamanan K-2, K-3; review DBA S1;
//! KEPUTUSAN-1031) dan proyeksi maju saja `tg_idp_intent_state_forward_only` (review keamanan K-1; KEPUTUSAN-1032).
//! Database dari `scripts/db-ephemeral.sh` dengan role runtime `rs_api` (anggota `rs_app`), dua koneksi untuk
//! skenario balapan. Tanpa database, test GAGAL.
//!
//! SQL di sini meniru `IntentStatusStore::append`/`project` (`identity/idp_repo.rs`), yang `pub(super)`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // berkas test

use foundation::{Uuid, new_id};
use observability::EnvSource;
use sqlx::postgres::{PgConnection, PgPoolOptions};
use sqlx::{Connection, PgPool};

async fn app_pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!(
                "RS_TEST_DB_APP_URL tidak diset: test riwayat niat wajib dijalankan lewat \
                 `bash scripts/db-ephemeral.sh cargo test ...` (dipakai scripts/verify.sh)"
            )
        });
    PgPoolOptions::new()
        .max_connections(6)
        .connect(url.expose())
        .await
        .unwrap_or_else(|_| panic!("koneksi RS_TEST_DB_APP_URL gagal"))
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Akun pasien aktif dan niat `disable_user` tanpa riwayat. Email domain contoh RFC 2606.
async fn new_bare_intent(pool: &PgPool) -> Uuid {
    let account = new_id();
    let subject = format!("uji-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
    )
    .bind(account)
    .bind(&subject)
    .bind(format!("{subject}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    let intent = new_id();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) \
         VALUES ($1, $2, 'pasien', 'disable_user', 'account_deactivation', $3)",
    )
    .bind(intent)
    .bind(account)
    .bind(new_id())
    .execute(pool)
    .await
    .unwrap();
    intent
}

/// Niat dengan riwayat v1 `pending` dan proyeksi v1, seperti saat api mencatat niat.
async fn new_pending_intent(pool: &PgPool) -> Uuid {
    let intent = new_bare_intent(pool).await;
    let mut conn = pool.acquire().await.unwrap();
    append(&mut conn, intent, 1, None, "pending", false)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent_state (idp_provisioning_intent_id, status, version) \
         VALUES ($1, 'pending', 1)",
    )
    .bind(intent)
    .execute(&mut *conn)
    .await
    .unwrap();
    intent
}

/// Menyisipkan event riwayat; `on_conflict` = bentuk `IntentStatusStore::append` (AB-36).
async fn append(
    conn: &mut PgConnection,
    intent: Uuid,
    version: i32,
    from: Option<&str>,
    to: &str,
    on_conflict: bool,
) -> Result<u64, sqlx::Error> {
    let reason = matches!(to, "rejected" | "failed").then_some("idp_unavailable");
    let query = if on_conflict {
        sqlx::query(
            "INSERT INTO app.idp_provisioning_intent_status_event \
                 (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, \
                  correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, 'system', $7) \
             ON CONFLICT ON CONSTRAINT uq_idp_intent_event_intent_id_version DO NOTHING",
        )
    } else {
        sqlx::query(
            "INSERT INTO app.idp_provisioning_intent_status_event \
                 (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, \
                  correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, 'system', $7)",
        )
    };
    Ok(query
        .bind(new_id())
        .bind(intent)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(reason)
        .bind(new_id())
        .execute(conn)
        .await?
        .rows_affected())
}

/// Proyeksi seperti `IntentStatusStore::project` untuk versi > 1.
async fn project(
    conn: &mut PgConnection,
    intent: Uuid,
    version: i32,
    to: &str,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE app.idp_provisioning_intent_state SET status = $2, version = $3, updated_at = now() \
         WHERE idp_provisioning_intent_id = $1 AND version = $3 - 1",
    )
    .bind(intent)
    .bind(to)
    .bind(version)
    .execute(conn)
    .await?
    .rows_affected())
}

/// UPDATE mentah proyeksi sebagai `rs_api` (pemanggil yang diretas, tidak lewat `project()`): baris niat `intent`
/// ditimpa menjadi (`target`, `status`, `version`).
async fn overwrite(
    conn: &mut PgConnection,
    intent: Uuid,
    target: Uuid,
    status: &str,
    version: i32,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE app.idp_provisioning_intent_state \
         SET idp_provisioning_intent_id = $2, status = $3, version = $4 \
         WHERE idp_provisioning_intent_id = $1",
    )
    .bind(intent)
    .bind(target)
    .bind(status)
    .bind(version)
    .execute(conn)
    .await?
    .rows_affected())
}

/// SQLSTATE dan nama constraint galat database.
fn refusal(r: Result<u64, sqlx::Error>) -> (String, String) {
    match r {
        Err(sqlx::Error::Database(e)) => (
            e.code().map(|c| c.into_owned()).unwrap_or_default(),
            e.constraint().unwrap_or_default().to_owned(),
        ),
        other => panic!("diharapkan galat database, didapat {other:?}"),
    }
}

fn check(constraint: &str) -> (String, String) {
    ("23514".to_owned(), constraint.to_owned())
}

const CHAIN: &str = "ck_idp_intent_event_version_chain";
const FORWARD: &str = "ck_idp_intent_state_forward_only";

// trace: review kode B0-B2 ulang R1, review keamanan ulang C-3, AB-36, KEPUTUSAN-1031 (NEGATIF): dua transaksi READ
// COMMITTED yang SAMA-SAMA masih berjalan menyisipkan versi yang sama. Trigger pihak kedua belum melihat baris pihak
// pertama (belum di-commit) sehingga lolos rantai versi, lalu UQ (niat, versi) menahan sisipan itu sampai pihak pertama
// selesai; sesudah commit, ON CONFLICT DO NOTHING memberi 0 baris (Appended::Lost), bukan 23514 atau baris kedua.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_in_flight_appends_of_the_same_version_resolve_to_one_row() {
    let pool = app_pool().await;
    let intent = new_pending_intent(&pool).await;
    let mut first = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *first).await.unwrap();
    assert_eq!(
        append(&mut first, intent, 2, Some("pending"), "succeeded", true)
            .await
            .unwrap(),
        1
    );
    let second_pool = pool.clone();
    let second = tokio::spawn(async move {
        let mut conn = second_pool.acquire().await.unwrap();
        sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
        let n = append(&mut conn, intent, 2, Some("pending"), "failed", true).await;
        sqlx::query("COMMIT").execute(&mut *conn).await.unwrap();
        n
    });
    // Pihak kedua tertahan UQ selama pihak pertama belum selesai.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !second.is_finished(),
        "sisipan kedua harus menunggu pihak pertama"
    );
    sqlx::query("COMMIT").execute(&mut *first).await.unwrap();
    let n = tokio::time::timeout(std::time::Duration::from_secs(10), second)
        .await
        .expect("pihak kedua selesai sesudah commit")
        .unwrap()
        .expect("ON CONFLICT DO NOTHING, bukan galat");
    assert_eq!(n, 0, "Appended::Lost");
    let rows: Vec<(i32, String)> = sqlx::query_as(
        "SELECT version, to_status FROM app.idp_provisioning_intent_status_event \
         WHERE idp_provisioning_intent_id = $1 ORDER BY version",
    )
    .bind(intent)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [(1, "pending".to_owned()), (2, "succeeded".to_owned())]
    );
}

// trace: review DBA S1, keamanan K-3, AB-36, KEPUTUSAN-1031 (NEGATIF): transaksi yang kalah balapan sesudah lawan
// meng-commit hasil terminal pada versi yang sama mendapat 0 baris dari ON CONFLICT DO NOTHING (Appended::Lost),
// bukan 23514 yang menggagalkan transaksi; INSERT biasa versi yang sama tetap 23505
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_race_on_an_existing_version_is_a_noop_not_a_check_violation() {
    let pool = app_pool().await;
    let intent = new_pending_intent(&pool).await;
    let mut loser = pool.acquire().await.unwrap();
    let mut tx = loser.begin().await.unwrap();
    // Pihak kalah membaca proyeksi v1 pending (StatusStore::current) lalu memutuskan v2.
    let v: i32 = sqlx::query_scalar(
        "SELECT version FROM app.idp_provisioning_intent_state WHERE idp_provisioning_intent_id = $1",
    )
    .bind(intent)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(v, 1);
    // Pemenang meng-commit v2 succeeded lebih dulu.
    let mut winner = pool.acquire().await.unwrap();
    assert_eq!(
        append(&mut winner, intent, 2, Some("pending"), "succeeded", true)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        append(&mut tx, intent, 2, Some("pending"), "failed", true)
            .await
            .expect("versi yang sudah ada diputuskan ON CONFLICT, bukan trigger"),
        0
    );
    assert_eq!(
        refusal(append(&mut tx, intent, 2, Some("pending"), "failed", false).await),
        (
            "23505".to_owned(),
            "uq_idp_intent_event_intent_id_version".to_owned()
        )
    );
    tx.rollback().await.unwrap();
}

// trace: review keamanan K-2, KEPUTUSAN-1031 (NEGATIF): snapshot REPEATABLE READ lama tidak melihat hasil terminal
// yang sudah di-commit; rantai versi ketat memaksa versi berikutnya = max+1 dari snapshot itu, sehingga sisipan
// "sesudah terminal" selalu bertabrakan dengan UQ (niat, versi) atau ditolak trigger, tidak pernah tersimpan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_repeatable_read_snapshot_cannot_append_after_a_committed_terminal_status() {
    let pool = app_pool().await;
    let intent = new_pending_intent(&pool).await;
    let mut c1 = pool.acquire().await.unwrap();
    let mut c2 = pool.acquire().await.unwrap();
    let mut stale = Vec::new();
    for conn in [&mut c1, &mut c2] {
        sqlx::query("BEGIN ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut **conn)
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.idp_provisioning_intent_status_event WHERE idp_provisioning_intent_id = $1",
        )
        .bind(intent)
        .fetch_one(&mut **conn)
        .await
        .unwrap();
        stale.push(n);
    }
    assert_eq!(stale, [1, 1], "snapshot diambil sebelum hasil terminal");
    let mut winner = pool.acquire().await.unwrap();
    append(&mut winner, intent, 2, Some("pending"), "succeeded", false)
        .await
        .unwrap();
    // Versi 3 "sesudah" pending yang terlihat di snapshot lama: bukan max+1 menurut snapshot itu.
    assert_eq!(
        refusal(append(&mut c1, intent, 3, Some("pending"), "failed", false).await),
        check(CHAIN)
    );
    // Versi 2 lolos rantai menurut snapshot lama, tetapi bertabrakan dengan hasil yang sudah di-commit.
    assert_eq!(
        refusal(append(&mut c2, intent, 2, Some("pending"), "failed", false).await).0,
        "23505"
    );
    for conn in [&mut c1, &mut c2] {
        sqlx::query("ROLLBACK").execute(&mut **conn).await.unwrap();
    }
    let rows: Vec<(i32, String)> = sqlx::query_as(
        "SELECT version, to_status FROM app.idp_provisioning_intent_status_event \
         WHERE idp_provisioning_intent_id = $1 ORDER BY version",
    )
    .bind(intent)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [(1, "pending".to_owned()), (2, "succeeded".to_owned())]
    );
}

// trace: review keamanan K-2, KEPUTUSAN-1031 (NEGATIF): riwayat hanya bertambah satu versi berurutan dengan
// from_status = to_status pendahulu; event pertama wajib versi 1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn version_gaps_and_forged_from_status_are_refused() {
    let pool = app_pool().await;
    let mut conn = pool.acquire().await.unwrap();
    let bare = new_bare_intent(&pool).await;
    assert_eq!(
        refusal(append(&mut conn, bare, 2, Some("pending"), "pending", false).await),
        check(CHAIN),
        "event pertama bukan versi 1"
    );
    let intent = new_pending_intent(&pool).await;
    assert_eq!(
        refusal(append(&mut conn, intent, 3, Some("pending"), "succeeded", false).await),
        check(CHAIN),
        "versi melompat"
    );
    assert_eq!(
        refusal(append(&mut conn, intent, 2, Some("approved"), "succeeded", false).await),
        check(CHAIN),
        "from_status bukan to_status pendahulu"
    );
    // Kontrol positif: rantai yang benar diterima.
    assert_eq!(
        append(&mut conn, intent, 2, Some("pending"), "succeeded", false)
            .await
            .unwrap(),
        1
    );
}

// trace: review keamanan K-1, KEPUTUSAN-1032 (NEGATIF): proyeksi status niat hanya maju satu versi dari status
// non-terminal dan tidak berpindah niat, walau riwayat versi sasaran ada (FK komposit lolos); jalur project() tetap
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_projection_only_moves_forward_from_a_non_terminal_status() {
    let pool = app_pool().await;
    let mut conn = pool.acquire().await.unwrap();
    let done = new_pending_intent(&pool).await;
    append(&mut conn, done, 2, Some("pending"), "succeeded", false)
        .await
        .unwrap();
    assert_eq!(project(&mut conn, done, 2, "succeeded").await.unwrap(), 1);
    assert_eq!(
        refusal(overwrite(&mut conn, done, done, "pending", 1).await),
        check(FORWARD),
        "kembali dari succeeded ke pending v1"
    );
    // Riwayat v1..v3 pending (rantai sah), proyeksi v1: lompatan, versi tetap, dan mundur ditolak.
    let open = new_pending_intent(&pool).await;
    for v in [2, 3] {
        append(&mut conn, open, v, Some("pending"), "pending", false)
            .await
            .unwrap();
    }
    for (version, why) in [(3, "versi melompat"), (1, "versi tidak naik")] {
        assert_eq!(
            refusal(overwrite(&mut conn, open, open, "pending", version).await),
            check(FORWARD),
            "{why}"
        );
    }
    assert_eq!(project(&mut conn, open, 2, "pending").await.unwrap(), 1);
    assert_eq!(
        refusal(overwrite(&mut conn, open, open, "pending", 1).await),
        check(FORWARD),
        "mundur ke v1"
    );
    // Berpindah niat: proyeksi niat `open` (v2) dipindah ke niat `other` yang punya riwayat v3 pending tetapi belum
    // punya proyeksi (PK dan FK komposit lolos; hanya trigger yang menolak).
    let other = new_bare_intent(&pool).await;
    append(&mut conn, other, 1, None, "pending", false)
        .await
        .unwrap();
    for v in [2, 3] {
        append(&mut conn, other, v, Some("pending"), "pending", false)
            .await
            .unwrap();
    }
    assert_eq!(
        refusal(overwrite(&mut conn, open, other, "pending", 3).await),
        check(FORWARD),
        "berpindah niat"
    );
    // Jalur project() tetap: v2 -> v3.
    assert_eq!(project(&mut conn, open, 3, "pending").await.unwrap(), 1);
}
