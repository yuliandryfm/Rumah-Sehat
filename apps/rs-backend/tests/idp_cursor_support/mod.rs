//! Pengaman posisi baca pengambil event Keycloak di DB test bersama (TD-2300).
//!
//! `app.idp_event_cursor` satu baris per realm (UNIQUE `idp_realm`, daftar realm tetap), jadi suite yang memakai
//! posisi baca realm yang sama tidak dapat diberi kunci sendiri tanpa mengubah skema. Setiap suite yang mengubah
//! atau bergantung pada posisi baca dan tanda terima (`identity_keycloak_events`, `identity_password_reset_sessions`,
//! `identity_registration`) memegang kunci advisory sesi khusus test ini sejak sebelum membersihkan barisnya sampai
//! asersi terakhir, dan hanya menghapus baris realm yang dipakainya. Binary test yang berjalan paralel menunggu
//! giliran (`pg_advisory_lock` memblokir, tidak gagal), sehingga tidak ada suite yang menghapus posisi baca suite
//! lain di tengah jalan.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)] // pembantu test

use sqlx::{Connection, PgConnection};

/// Kunci advisory khusus test (ruang satu bigint, terpisah dari registri kunci 7001xxx `platform-jobs` dan dari
/// kunci dua-int modul di physical schema §6.4; nilai negatif = khusus test, seperti `catalog_corporate_quote`).
pub const IDP_CURSOR_TEST_LOCK: i64 = -2_300;

/// Kunci dipegang selama nilai ini hidup (koneksi khusus di luar pool; lepas saat koneksi ditutup).
pub struct CursorGuard {
    _conn: PgConnection,
}

/// Menunggu lalu memegang kunci posisi baca test di database `url`.
pub async fn hold(url: &str) -> CursorGuard {
    let mut conn = PgConnection::connect(url)
        .await
        .expect("koneksi kunci posisi baca test");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(IDP_CURSOR_TEST_LOCK)
        .execute(&mut conn)
        .await
        .expect("pg_advisory_lock posisi baca test");
    CursorGuard { _conn: conn }
}

/// Menghapus posisi baca dan tanda terima hanya untuk `realms` (dipanggil sambil memegang [`hold`]).
pub async fn clear_realms(app: &sqlx::PgPool, realms: &[&str]) {
    let realms: Vec<String> = realms.iter().map(ToString::to_string).collect();
    sqlx::query("DELETE FROM app.idp_event_cursor WHERE idp_realm = ANY($1)")
        .bind(&realms)
        .execute(app)
        .await
        .unwrap();
    sqlx::query("DELETE FROM app.idp_event_receipt WHERE idp_realm = ANY($1)")
        .bind(&realms)
        .execute(app)
        .await
        .unwrap();
}
