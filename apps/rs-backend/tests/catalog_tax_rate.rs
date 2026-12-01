//! EN-24 (CR-013; T1 harga dan margin, ADR-015): pembacaan tarif pajak PB-21 yang berlaku (`tax_rate`, DD A6.8) lewat
//! `catalog::api::effective_tax_rate` terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Tarif di sini nilai sintetis, bukan tarif pajak sungguhan
//! (sisa PT-28).
//!
//! `tax_rate` satu deret untuk seluruh platform (KEPUTUSAN-683) dan database dipakai bersama test lain, sehingga test
//! ini menulis baris pada waktu berlaku jauh di masa depan dengan selisih acak dan membaca pada instan di antara
//! barisnya sendiri; tidak bergantung pada urutan atau isi test lain.
//!
//! Negatif yang dicakup: belum ada tarif berlaku = `None` (pemanggil gagal-tertutup, KEPUTUSAN-682), tarif mendatang
//! belum berlaku, tarif mendatang yang dibatalkan (hapus lunak) tidak dipakai, dan database tidak tersedia menjadi
//! `Database` (503), bukan tarif tebakan. Kunci baris yang sudah berlaku, tanggal mundur, dan hak role diuji di
//! `db/test/tabel-app-a6.sql` (test ini tidak menulis baris yang berlaku sekarang supaya deret bersama tetap kosong
//! bagi test gagal-tertutup lain).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

use foundation::{Uuid, new_id};
use observability::EnvSource;
use rs_backend::modules::catalog::api::{self, CatalogError, TaxBasis, TaxRounding, TaxRule};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::{Duration, OffsetDateTime, macros::datetime};

async fn pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_APP_URL tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`")
        });
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
}

/// Selisih detik acak 10-60 tahun ke depan, supaya deret tarif test ini tidak berpotongan dengan baris lain.
fn far_future_offset_secs() -> i64 {
    let r = i64::from(new_id().as_bytes()[15]) * 256 + i64::from(new_id().as_bytes()[14]);
    (3_650 + r % 18_000) * 86_400
}

/// Tarif berlaku `offset_secs` detik dari `now()` database; mengembalikan ID dan waktu berlakunya.
async fn insert_tax(
    pool: &PgPool,
    offset_secs: i64,
    rate_bp: i32,
    rounding: &str,
    basis: &str,
) -> (Uuid, OffsetDateTime) {
    let id = new_id();
    let from = sqlx::query_scalar!(
        "INSERT INTO app.tax_rate (id, tax_code, display_label, rate_bp, rounding_mode, calculation_basis, effective_from) \
         VALUES ($1, 'uji_pajak', 'Pajak uji', $2, $3, $4, now() + ($5::bigint * interval '1 second')) \
         RETURNING effective_from",
        id,
        rate_bp,
        rounding,
        basis,
        offset_secs,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (id, from)
}

// trace: EN-24, DD A6.8, §0.8 butir 1-2, KEPUTUSAN-680, KEPUTUSAN-682
#[tokio::test]
async fn effective_rate_follows_effective_from_and_ignores_cancelled_future_rows() {
    let pool = pool().await;
    let base = far_future_offset_secs();
    let (a, a_from) = insert_tax(&pool, base, 7_777, "half_up", "per_order").await;
    let (b, b_from) = insert_tax(&pool, base + 86_400, 3_333, "ceiling", "per_unit").await;

    // Sebelum baris pertama yang pernah ada (semua baris berlaku >= saat dibuat): belum diatur = None.
    assert_eq!(
        api::effective_tax_rate(&pool, datetime!(2000-01-01 0:00 UTC))
            .await
            .unwrap(),
        None
    );

    // Di antara A dan B: A, lengkap dengan kode, label, dan aturan dari kolomnya (tanpa nilai bawaan).
    let got = api::effective_tax_rate(&pool, a_from + Duration::hours(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.id, a);
    assert_eq!(got.tax_code, "uji_pajak");
    assert_eq!(got.display_label, "Pajak uji");
    assert_eq!(got.effective_from, a_from);
    assert_eq!(
        got.rule,
        TaxRule::new(7_777, TaxRounding::HalfUp, TaxBasis::PerOrder).unwrap()
    );
    // Tepat pada effective_from sudah berlaku; sedetik sebelumnya belum.
    assert_eq!(
        api::effective_tax_rate(&pool, a_from)
            .await
            .unwrap()
            .unwrap()
            .id,
        a
    );
    let before = api::effective_tax_rate(&pool, a_from - Duration::seconds(1))
        .await
        .unwrap();
    assert_ne!(before.map(|t| t.id), Some(a));

    // Sesudah B: B dengan aturannya sendiri.
    let got_b = api::effective_tax_rate(&pool, b_from + Duration::hours(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got_b.id, b);
    assert_eq!(
        got_b.rule,
        TaxRule::new(3_333, TaxRounding::Ceiling, TaxBasis::PerUnit).unwrap()
    );

    // B dibatalkan sebelum berlaku (hapus lunak, DD §0.8 butir 2): A berlaku lagi setelah waktu B.
    let n = sqlx::query!(
        "UPDATE app.tax_rate SET deleted_at = now(), delete_reason = 'batal uji' WHERE id = $1",
        b,
    )
    .execute(&pool)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(n, 1);
    assert_eq!(
        api::effective_tax_rate(&pool, b_from + Duration::hours(1))
            .await
            .unwrap()
            .unwrap()
            .id,
        a
    );
}

// trace: EN-24, KEPUTUSAN-682 (gagal-tertutup: database tidak tersedia bukan "tanpa pajak")
#[tokio::test]
async fn unavailable_database_is_an_error_not_a_missing_rate() {
    let pool = pool().await;
    pool.close().await;
    let r = api::effective_tax_rate(&pool, OffsetDateTime::UNIX_EPOCH).await;
    assert!(matches!(r, Err(CatalogError::Database)), "{r:?}");
}
