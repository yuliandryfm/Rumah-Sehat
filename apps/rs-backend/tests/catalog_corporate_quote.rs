//! CR-047 Paket 1 (T1: harga dan margin, ADR-015): tanda kena/bebas PPN per jenis layanan (KEPUTUSAN-674, D2 =
//! KEPUTUSAN-1140) lewat endpoint Keuangan, dan ringkasan harga pesanan korporat `catalog::api::corporate_quote`
//! (KEPUTUSAN-736/737, PPN KEPUTUSAN-675/676), terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`). Tanpa
//! variabel `RS_TEST_DB_*` test GAGAL. Data dan tarif sintetis (bukan tarif PPN sungguhan; tarif diisi Keuangan).
//!
//! `tax_rate` satu deret untuk seluruh platform (KEPUTUSAN-683), dan database dipakai bersama test lain. Supaya hasil
//! deterministik dan tidak meninggalkan tarif berlaku bagi test lain, skenario harga berjalan di transaksi pada
//! koneksi pemilik skema (`RS_TEST_DB_OWNER_URL`, hanya untuk menyiapkan keadaan: menghapus deret tarif di dalam
//! transaksi lalu menyisipkan tarif sintetis) yang selalu di-ROLLBACK, diserialkan dengan advisory lock khusus test
//! lalu `LOCK TABLE app.tax_rate IN SHARE ROW EXCLUSIVE MODE` (aturan: setiap test yang mengosongkan atau mengisi
//! deret tarif bersama wajib memegang kunci tabel ini sampai ROLLBACK, supaya penulis lain tidak menyisip di tengah).
//! Hak role runtime atas query ringkasan dibuktikan terpisah lewat `rs_api` (`RS_TEST_DB_APP_URL`).
//!
//! Negatif yang dicakup: tanda PPN hanya Keuangan (Super Admin dan sub-peran lain 403 tanpa efek, tanpa token/realm
//! lain/akun nonaktif 401), nilai di luar daftar 422, objek tidak ada atau terhapus 404; ringkasan ditolak bila layanan
//! belum ditandai, tarif belum diatur (juga untuk bebas PPN), jumlah tidak sah, atau melebihi maksimal; butir yang
//! tidak memenuhi syarat katalog tidak dapat diringkas; deret mendatang tidak dipakai.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use authz::AdminSubRole;
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::catalog::api::{
    self, CorporateQuoteError, MarginSource, PpnSplit, QuoteRejection, TaxTreatment,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgConnection, PgPool};
use std::net::SocketAddr;
use std::sync::Arc;

const SERVICE_TYPES: &str = "/backoffice/v1/service-types";

/// Kunci advisory khusus test ini (ruang satu bigint, terpisah dari kunci dua-int modul di physical schema §6.4).
const TEST_LOCK: i64 = -1_140;

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(6)
        .connect(url.expose())
        .await
        .unwrap()
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------- penyiapan data (koneksi apa pun)

async fn insert_partner(conn: &mut PgConnection, lifecycle: &str) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'lab', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', $3, 'active', now())",
        id,
        format!("Lab Harga {}", random_hex(4)),
        lifecycle,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

/// Margin berlaku `offset_secs` detik dari `now()` (0 = awal transaksi/sekarang; positif = mendatang).
async fn insert_margin(
    conn: &mut PgConnection,
    partner: Uuid,
    percent_bp: Option<i32>,
    fixed_idr: Option<i64>,
    offset_secs: i64,
) -> Uuid {
    let id = new_id();
    let kind = if percent_bp.is_some() {
        "percent"
    } else {
        "fixed"
    };
    sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) \
         VALUES ($1, $2, $3, $4, $5, now() + ($6::bigint * interval '1 second'))",
        id,
        partner,
        kind,
        percent_bp,
        fixed_idr,
        offset_secs,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

async fn insert_service_type(
    conn: &mut PgConnection,
    kind: Option<&str>,
    tax_treatment: Option<&str>,
) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment) \
         VALUES ($1, $2, $3, 'Isi paket sintetis', $4, $5)",
        id,
        format!("mcu_{}", random_hex(3)),
        format!("Paket MCU {}", random_hex(3)),
        kind,
        tax_treatment,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

async fn insert_offer(conn: &mut PgConnection, partner: Uuid, service_type: Uuid) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
        id,
        partner,
        service_type,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

async fn insert_price(
    conn: &mut PgConnection,
    offer: Uuid,
    price: i64,
    min: i32,
    max: i32,
    offset_secs: i64,
) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         VALUES ($1, $2, $3, $4, $5, now() + ($6::bigint * interval '1 second'))",
        id,
        offer,
        price,
        min,
        max,
        offset_secs,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

async fn insert_tax_rate(conn: &mut PgConnection, rate_bp: i32, offset_secs: i64) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) \
         VALUES ($1, 'ppn', $2, now() + ($3::bigint * interval '1 second'))",
        id,
        rate_bp,
        offset_secs,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

async fn set_tax_treatment(conn: &mut PgConnection, st: Uuid, v: Option<&str>) {
    sqlx::query!(
        "UPDATE app.service_type SET tax_treatment = $2 WHERE id = $1",
        st,
        v
    )
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// Paket korporat siap dipesan: rekanan Aktif bermargin, jenis layanan paket bertanda PPN, harga dan kapasitas.
/// Mengembalikan (pilihan layanan, jenis layanan, harga, margin).
async fn package(
    conn: &mut PgConnection,
    partner_price: i64,
    margin_bp: i32,
    min: i32,
    max: i32,
    treatment: Option<&str>,
) -> (Uuid, Uuid, Uuid, Uuid) {
    let partner = insert_partner(conn, "active").await;
    set_partner_tax(conn, partner, true).await;
    let margin = insert_margin(conn, partner, Some(margin_bp), None, 0).await;
    let st = insert_service_type(conn, Some("mass_mcu"), treatment).await;
    let offer = insert_offer(conn, partner, st).await;
    let price = insert_price(conn, offer, partner_price, min, max, 0).await;
    (offer, st, price, margin)
}

/// Transaksi pemilik skema yang diserialkan dan dikosongkan dari deret tarif (dibatalkan saat di-drop/ROLLBACK).
async fn isolated_tx(owner: &PgPool) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = owner.begin().await.unwrap();
    sqlx::query_scalar!(
        r#"SELECT true AS "ok!" FROM pg_advisory_xact_lock($1)"#,
        TEST_LOCK
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    // Advisory lock hanya menyerialkan test berkas ini; test lain yang menulis `tax_rate` tidak memegangnya. Kunci
    // tabel memblokir penulis lain sampai ROLLBACK (review DBA C-3, KEPUTUSAN-1148).
    sqlx::query!("LOCK TABLE app.tax_rate IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .unwrap();
    // Hanya di transaksi ini (selalu ROLLBACK): deret tarif bersama kosong supaya skenario tidak bergantung test lain.
    sqlx::query!("DELETE FROM app.tax_rate")
        .execute(&mut *tx)
        .await
        .unwrap();
    // Deret margin default (KEPUTUSAN-1310) juga satu deret bersama, berisi nilai awal migrasi: aturan kunci
    // sama dengan tarif. Dikosongkan supaya skenario memasang default miliknya sendiri; ROLLBACK memulihkan nilai awal.
    sqlx::query!("LOCK TABLE app.default_margin IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query!("DELETE FROM app.default_margin")
        .execute(&mut *tx)
        .await
        .unwrap();
    // CR-057 Paket 1B: profil pajak Ruang Sehat dan perlakuan PPN biaya platform juga deret bersama (aturan kunci sama).
    // Dikosongkan lalu diisi nilai sintetis (PKP, biaya platform kena PPN); ROLLBACK memulihkan deret semula.
    sqlx::query!(
        "LOCK TABLE app.platform_tax_profile, app.corporate_fee_tax_treatment IN SHARE ROW EXCLUSIVE MODE"
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!("DELETE FROM app.platform_tax_profile")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query!("DELETE FROM app.corporate_fee_tax_treatment")
        .execute(&mut *tx)
        .await
        .unwrap();
    set_platform_tax(&mut tx, true, "taxable").await;
    tx
}

/// Profil pajak Ruang Sehat dan perlakuan PPN biaya platform sintetis yang berlaku sekarang (hanya di [`isolated_tx`]).
async fn set_platform_tax(conn: &mut PgConnection, is_pkp: bool, fee_treatment: &str) {
    sqlx::query!(
        "INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from) \
         VALUES ($1, $2, CASE WHEN $2 THEN '0000000000000000' END, now())",
        new_id(),
        is_pkp,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) \
         VALUES ($1, 'platform_fee', $2, now())",
        new_id(),
        fee_treatment,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// Perlakuan PPN biaya platform sintetis yang berlaku sekarang (hanya di [`isolated_tx`]).
async fn set_fee_treatment(conn: &mut PgConnection, treatment: &str) {
    sqlx::query!(
        "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) \
         VALUES ($1, 'platform_fee', $2, now())",
        new_id(),
        treatment,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// Profil pajak klinik sintetis yang berlaku sekarang (NPWP dummy nol bila PKP).
async fn set_partner_tax(conn: &mut PgConnection, partner: Uuid, is_pkp: bool) {
    sqlx::query!(
        "INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from) \
         VALUES ($1, $2, $3, CASE WHEN $3 THEN '0000000000000000' END, now())",
        new_id(),
        partner,
        is_pkp,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// Margin default berlaku `offset_secs` detik dari `now()` (hanya di [`isolated_tx`]).
async fn insert_default_margin(conn: &mut PgConnection, percent_bp: i32, offset_secs: i64) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.default_margin (id, percent_bp, effective_from) \
         VALUES ($1, $2, now() + ($3::bigint * interval '1 second'))",
        id,
        percent_bp,
        offset_secs,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    id
}

/// Paket korporat bertanda kena PPN tanpa `margin_rule`. Mengembalikan (rekanan, pilihan layanan).
async fn package_without_rule(conn: &mut PgConnection, partner_price: i64) -> (Uuid, Uuid) {
    let partner = insert_partner(conn, "active").await;
    set_partner_tax(conn, partner, true).await;
    let st = insert_service_type(conn, Some("mass_mcu"), Some("taxable")).await;
    let offer = insert_offer(conn, partner, st).await;
    insert_price(conn, offer, partner_price, 1, 50, 0).await;
    (partner, offer)
}

// trace: KEPUTUSAN-1310, KEPUTUSAN-1311 (`[USER]` 2026-12-06 margin default 5% hanya tanpa margin_rule
// berlaku; aturan berlaku menang termasuk 0%), AB-11a (persen dibulatkan per peserta setengah ke atas), KEPUTUSAN-552
// (tanpa margin sama sekali gagal-tertutup), TD-123 R-4 (deret mendatang tidak dipakai)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn default_margin_applies_only_without_an_effective_rule() {
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let mut tx = isolated_tx(&owner).await;
    insert_tax_rate(&mut tx, 1_000, 0).await;
    let (partner, offer) = package_without_rule(&mut tx, 10_010).await;

    // Tanpa margin_rule dan tanpa default berlaku (hanya default mendatang): tidak tersedia, gagal-tertutup.
    insert_default_margin(&mut tx, 700, 3_600).await;
    let r = api::corporate_quote(&mut tx, offer, 4).await;
    assert!(matches!(r, Err(CorporateQuoteError::NotAvailable)), "{r:?}");

    // Default berlaku 5%: 10.010 × 5% = 500,5 -> 501 per peserta (AB-11a); default mendatang 7% belum dipakai.
    let default = insert_default_margin(&mut tx, 500, 0).await;
    let q = api::corporate_quote(&mut tx, offer, 4).await.unwrap();
    assert_eq!(q.margin_source, MarginSource::Default(default));
    assert_eq!(q.margin, api::MarginTerms::PercentBp(500));
    assert_eq!(
        (q.partner_unit_price_idr, q.unit_price_idr, q.subtotal_idr),
        (10_010, 10_511, 42_044)
    );
    // PPN 10%: 4.204,4 -> 4.204; mitra 40.040 × 10% = 4.004; Ruang Sehat 200.
    assert_eq!(
        q.ppn,
        PpnSplit {
            tax_idr: 4_204,
            partner_tax_idr: 4_004,
            platform_tax_idr: 200
        }
    );
    assert_eq!(q.total_idr, 46_248);

    // margin_rule mendatang belum berlaku: tetap default.
    insert_margin(&mut tx, partner, Some(2_000), None, 3_600).await;
    let q = api::corporate_quote(&mut tx, offer, 4).await.unwrap();
    assert_eq!(q.margin_source, MarginSource::Default(default));

    // margin_rule berlaku 0% (nilai sah, US-809 AC3): aturan menang, default tidak dipakai.
    let zero = insert_margin(&mut tx, partner, Some(0), None, 0).await;
    let q = api::corporate_quote(&mut tx, offer, 4).await.unwrap();
    assert_eq!(q.margin_source, MarginSource::Rule(zero));
    assert_eq!(q.margin, api::MarginTerms::PercentBp(0));
    assert_eq!(q.unit_price_idr, 10_010);

    // Rekanan lain dengan margin_rule nominal berlaku: aturan menang.
    let (p2, o2) = package_without_rule(&mut tx, 10_010).await;
    let fixed = insert_margin(&mut tx, p2, None, Some(3), 0).await;
    let q = api::corporate_quote(&mut tx, o2, 4).await.unwrap();
    assert_eq!(
        (q.margin_source, q.margin, q.unit_price_idr),
        (
            MarginSource::Rule(fixed),
            api::MarginTerms::FixedIdr(3),
            10_013
        )
    );
    tx.rollback().await.unwrap();
}

fn rejected(r: Result<api::CorporateQuote, CorporateQuoteError>) -> QuoteRejection {
    match r {
        Err(CorporateQuoteError::Rejected(x)) => x,
        other => panic!("diharapkan Rejected, didapat {other:?}"),
    }
}

// ---------------------------------------------------------------- ringkasan harga

// trace: KEPUTUSAN-736, KEPUTUSAN-737, KEPUTUSAN-675, KEPUTUSAN-676, TD-123 R-3/R-4 (satu snapshot, jam database)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quote_prices_per_participant_from_one_snapshot_at_database_time() {
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let mut tx = isolated_tx(&owner).await;
    let (offer, st, price, margin) =
        package(&mut tx, 100_000, 1_000, 10, 50, Some("taxable")).await;
    let rate = insert_tax_rate(&mut tx, 1_100, 0).await;
    // Deret mendatang (harga, margin, tarif) belum berlaku sehingga tidak dipakai.
    insert_price(&mut tx, offer, 999, 1, 2, 3_600).await;
    let partner = sqlx::query_scalar!(
        "SELECT partner_id FROM app.partner_service_offer WHERE id = $1",
        offer
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    insert_margin(&mut tx, partner, Some(9_000), None, 3_600).await;
    insert_tax_rate(&mut tx, 5_000, 3_600).await;
    // Instan ringkasan dari jam pernyataan, bukan awal transaksi (now()).
    let tx_start = sqlx::query_scalar!(r#"SELECT now() AS "t!""#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query_scalar!(r#"SELECT true AS "ok!" FROM pg_sleep(0.05)"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();

    let q = api::corporate_quote(&mut tx, offer, 12).await.unwrap();
    let after = sqlx::query_scalar!(r#"SELECT clock_timestamp() AS "t!""#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(
        q.at > tx_start && q.at <= after,
        "{} {} {}",
        tx_start,
        q.at,
        after
    );
    assert_eq!(
        (
            q.offer_id,
            q.service_type_id,
            q.partner_id,
            q.partner_service_price_id,
            q.margin_source,
            q.tax_rate_id
        ),
        (offer, st, partner, price, MarginSource::Rule(margin), rate)
    );
    assert_eq!(
        (q.tax_treatment, q.tax_rate_bp),
        (TaxTreatment::Taxable, 1_100)
    );
    // 100.000 + 10% = 110.000 per peserta; 12 peserta = 1.320.000; PPN 11% = 145.200;
    // mitra 1.200.000 × 11% = 132.000; Ruang Sehat 13.200.
    assert_eq!(
        (q.unit_price_idr, q.partner_unit_price_idr),
        (110_000, 100_000)
    );
    assert_eq!((q.requested_participants, q.billed_participants), (12, 12));
    assert_eq!((q.min_participants, q.max_participants), (10, 50));
    assert_eq!((q.subtotal_idr, q.tax_base_idr), (1_320_000, 1_320_000));
    assert_eq!(
        q.ppn,
        PpnSplit {
            tax_idr: 145_200,
            partner_tax_idr: 132_000,
            platform_tax_idr: 13_200
        }
    );
    assert_eq!(q.total_idr, 1_465_200);
    assert!(!q.billed_at_minimum());

    // Kurang dari minimal: ditagih minimal (KEPUTUSAN-737).
    let q = api::corporate_quote(&mut tx, offer, 3).await.unwrap();
    assert_eq!((q.billed_participants, q.subtotal_idr), (10, 1_100_000));
    assert!(q.billed_at_minimum());
    // Tepat maksimal boleh; melebihi maksimal dan jumlah tidak sah ditolak.
    assert_eq!(
        api::corporate_quote(&mut tx, offer, 50)
            .await
            .unwrap()
            .billed_participants,
        50
    );
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 51).await),
        QuoteRejection::AboveMaximum
    );
    for qty in [0, -5] {
        assert_eq!(
            rejected(api::corporate_quote(&mut tx, offer, qty).await),
            QuoteRejection::InvalidQuantity
        );
    }

    // PPN per pihak dibulatkan sendiri (KEPUTUSAN-676; CR-057 Paket 1B, ADR-036 butir 4: tiap pihak menerbitkan
    // tagihannya sendiri): mitra 145, margin nominal 5 -> 150; 10%: klinik 14,5 -> 15; Ruang Sehat 0,5 -> 1; total 16.
    let p2 = insert_partner(&mut tx, "active").await;
    set_partner_tax(&mut tx, p2, true).await;
    insert_margin(&mut tx, p2, None, Some(5), 0).await;
    let st2 = insert_service_type(&mut tx, Some("mass_lab"), Some("taxable")).await;
    let o2 = insert_offer(&mut tx, p2, st2).await;
    insert_price(&mut tx, o2, 145, 1, 5, 0).await;
    sqlx::query!("DELETE FROM app.tax_rate")
        .execute(&mut *tx)
        .await
        .unwrap();
    insert_tax_rate(&mut tx, 1_000, 0).await;
    let q = api::corporate_quote(&mut tx, o2, 1).await.unwrap();
    assert_eq!(q.unit_price_idr, 150);
    assert_eq!(
        q.ppn,
        PpnSplit {
            tax_idr: 16,
            partner_tax_idr: 15,
            platform_tax_idr: 1
        }
    );
    tx.rollback().await.unwrap();
}

// trace: KEPUTUSAN-674, KEPUTUSAN-1140 (belum ditandai tidak dapat dipesan), KEPUTUSAN-673 butir 5, KEPUTUSAN-682,
// KEPUTUSAN-1142 (tanpa tarif ditolak, juga bebas PPN), TD-120 (bebas berbeda dari tarif 0%)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quote_is_refused_without_tax_mark_or_rate_and_exempt_has_no_ppn() {
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let mut tx = isolated_tx(&owner).await;
    let (offer, st, _, _) = package(&mut tx, 100_000, 1_000, 10, 50, None).await;

    // Belum ditandai: ditolak walau tarif belum diatur juga (tanda dinilai lebih dulu).
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 12).await),
        QuoteRejection::TaxTreatmentNotSet
    );
    set_tax_treatment(&mut tx, st, Some("taxable")).await;
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 12).await),
        QuoteRejection::TaxRateNotSet
    );
    set_tax_treatment(&mut tx, st, Some("exempt")).await;
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 12).await),
        QuoteRejection::TaxRateNotSet
    );
    // Tarif mendatang belum berlaku: tetap ditolak.
    insert_tax_rate(&mut tx, 1_100, 3_600).await;
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 12).await),
        QuoteRejection::TaxRateNotSet
    );

    // Tarif berlaku + layanan bebas PPN: PPN klinik 0; biaya platform mengikuti perlakuannya sendiri (kena PPN,
    // US-1926 AC1): 12 x margin 10.000 = 120.000 x 11% = 13.200.
    let rate = insert_tax_rate(&mut tx, 1_100, 0).await;
    let q = api::corporate_quote(&mut tx, offer, 12).await.unwrap();
    assert_eq!(
        (q.tax_treatment, q.tax_rate_id, q.tax_rate_bp),
        (TaxTreatment::Taxable, rate, 1_100)
    );
    assert_eq!(
        (
            q.partner_tax.tax_treatment,
            q.partner_tax.tax_base_idr,
            q.partner_tax.tax_idr
        ),
        (TaxTreatment::Exempt, 0, 0)
    );
    assert_eq!(
        (q.platform_tax.tax_base_idr, q.platform_tax.tax_idr),
        (120_000, 13_200)
    );
    assert_eq!(
        (q.subtotal_idr, q.tax_base_idr, q.total_idr),
        (1_320_000, 120_000, 1_333_200)
    );

    // Biaya platform juga bebas PPN: tanpa PPN sama sekali, total = subtotal (bebas berbeda dari tarif 0%, TD-120).
    sqlx::query!("DELETE FROM app.corporate_fee_tax_treatment")
        .execute(&mut *tx)
        .await
        .unwrap();
    set_fee_treatment(&mut tx, "exempt").await;
    let q = api::corporate_quote(&mut tx, offer, 12).await.unwrap();
    assert_eq!(q.tax_treatment, TaxTreatment::Exempt);
    assert_eq!(
        (q.subtotal_idr, q.tax_base_idr, q.total_idr),
        (1_320_000, 0, 1_320_000)
    );
    assert_eq!(
        q.ppn,
        PpnSplit {
            tax_idr: 0,
            partner_tax_idr: 0,
            platform_tax_idr: 0
        }
    );

    // Kembali belum ditandai (hanya lewat database; API tidak menyediakannya): tidak dapat dipesan lagi.
    set_tax_treatment(&mut tx, st, None).await;
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 12).await),
        QuoteRejection::TaxTreatmentNotSet
    );

    // Tarif 0 yang diisi Keuangan pada layanan kena PPN: baris PPN 0, dasar = bagian klinik (biaya platform bebas).
    set_tax_treatment(&mut tx, st, Some("taxable")).await;
    sqlx::query!("DELETE FROM app.tax_rate")
        .execute(&mut *tx)
        .await
        .unwrap();
    insert_tax_rate(&mut tx, 0, 0).await;
    let q = api::corporate_quote(&mut tx, offer, 12).await.unwrap();
    assert_eq!(
        (q.tax_base_idr, q.ppn.tax_idr, q.total_idr),
        (1_200_000, 0, 1_320_000)
    );
    tx.rollback().await.unwrap();
}

// trace: US-1926 AC1/AC2, KEPUTUSAN-1628 (pengaturan pajak tiap pihak wajib berlaku; tanpanya ditolak, tidak pernah 0%
// diam-diam), status bukan PKP = tanpa PPN pihak itu dengan alasan tercatat
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quote_is_refused_until_every_party_tax_setting_is_in_effect() {
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let mut tx = isolated_tx(&owner).await;
    insert_tax_rate(&mut tx, 1_100, 0).await;
    let partner = insert_partner(&mut tx, "active").await;
    insert_margin(&mut tx, partner, Some(1_000), None, 0).await;
    let st = insert_service_type(&mut tx, Some("mass_mcu"), Some("taxable")).await;
    let offer = insert_offer(&mut tx, partner, st).await;
    insert_price(&mut tx, offer, 100_000, 1, 50, 0).await;

    // Profil pajak klinik belum diisi, lalu hanya profil mendatang: ditolak.
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 10).await),
        QuoteRejection::TaxSettingsNotSet
    );
    sqlx::query!(
        "INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from) \
         VALUES ($1, $2, true, '0000000000000000', now() + interval '1 hour')",
        new_id(),
        partner,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 10).await),
        QuoteRejection::TaxSettingsNotSet
    );

    // Klinik bukan PKP berlaku sekarang: PPN klinik 0 dengan dasar 0; biaya platform tetap kena PPN.
    set_partner_tax(&mut tx, partner, false).await;
    let q = api::corporate_quote(&mut tx, offer, 10).await.unwrap();
    assert!(!q.partner_tax.profile.is_pkp);
    assert_eq!((q.partner_tax.tax_base_idr, q.partner_tax.tax_idr), (0, 0));
    assert_eq!(
        (q.platform_tax.tax_base_idr, q.platform_tax.tax_idr),
        (100_000, 11_000)
    );
    assert_eq!((q.tax_base_idr, q.total_idr), (100_000, 1_111_000));

    // Profil pajak Ruang Sehat atau perlakuan biaya platform hilang: ditolak lagi.
    sqlx::query!("DELETE FROM app.corporate_fee_tax_treatment")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 10).await),
        QuoteRejection::TaxSettingsNotSet
    );
    set_fee_treatment(&mut tx, "taxable").await;
    assert!(api::corporate_quote(&mut tx, offer, 10).await.is_ok());
    sqlx::query!("DELETE FROM app.platform_tax_profile")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        rejected(api::corporate_quote(&mut tx, offer, 10).await),
        QuoteRejection::TaxSettingsNotSet
    );
    tx.rollback().await.unwrap();
}

// trace: KEPUTUSAN-552 (syarat tampil = syarat dapat diringkas), KEPUTUSAN-1310 (tanpa margin_rule maupun default gagal-tertutup), KU-04;
// hak role runtime rs_api atas query ringkasan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn items_outside_the_catalogue_cannot_be_quoted_by_the_runtime_role() {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let mut c = app.acquire().await.unwrap();
    let unknown = new_id();
    // Rekanan nonaktif.
    let inactive = insert_partner(&mut c, "inactive").await;
    insert_margin(&mut c, inactive, Some(1_000), None, 0).await;
    let st_a = insert_service_type(&mut c, Some("mass_mcu"), Some("taxable")).await;
    let o_inactive = insert_offer(&mut c, inactive, st_a).await;
    insert_price(&mut c, o_inactive, 1_000, 1, 10, 0).await;
    // Tanpa margin_rule maupun margin default berlaku: diuji di
    // `default_margin_applies_only_without_an_effective_rule` (deret default bersama berisi nilai awal
    // migrasi, KEPUTUSAN-1310, sehingga tidak dapat dikosongkan lewat rs_api).
    // Tanpa harga berlaku (hanya harga mendatang).
    let p = insert_partner(&mut c, "active").await;
    insert_margin(&mut c, p, Some(1_000), None, 0).await;
    let st_c = insert_service_type(&mut c, Some("mass_mcu"), Some("taxable")).await;
    let o_no_price = insert_offer(&mut c, p, st_c).await;
    insert_price(&mut c, o_no_price, 1_000, 1, 10, 3_600).await;
    // Bukan paket korporat.
    let st_d = insert_service_type(&mut c, None, Some("taxable")).await;
    let o_not_package = insert_offer(&mut c, p, st_d).await;
    insert_price(&mut c, o_not_package, 1_000, 1, 10, 0).await;
    // Pilihan layanan terhapus.
    let st_e = insert_service_type(&mut c, Some("mass_lab"), Some("taxable")).await;
    let o_deleted = insert_offer(&mut c, p, st_e).await;
    insert_price(&mut c, o_deleted, 1_000, 1, 10, 0).await;
    sqlx::query!(
        "UPDATE app.partner_service_offer SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        o_deleted
    )
    .execute(&mut *c)
    .await
    .unwrap();

    for (offer, label) in [
        (unknown, "tidak ada"),
        (o_inactive, "rekanan tidak aktif"),
        (o_no_price, "tanpa harga berlaku"),
        (o_not_package, "bukan paket korporat"),
        (o_deleted, "pilihan layanan terhapus"),
    ] {
        let r = api::corporate_quote(&mut c, offer, 5).await;
        assert!(
            matches!(r, Err(CorporateQuoteError::NotAvailable)),
            "{label}: {r:?}"
        );
    }
}

// ---------------------------------------------------------------- endpoint tanda PPN (Keuangan)

async fn admin(pool: &PgPool, status: &str, roles: &[&str]) -> String {
    let id = new_id();
    let sub = format!("uji-admin-{}", id.simple());
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, $4, now(), 'Admin Sintetis')",
        id,
        sub,
        format!("{sub}@example.com"),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    for r in roles {
        sqlx::query!(
            "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            new_id(),
            id,
            *r,
        )
        .execute(pool)
        .await
        .unwrap();
    }
    sub
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        relay,
    }
}

impl World {
    fn admin_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<&Value>,
    ) -> Resp {
        let headers: Vec<&str> = bearer.into_iter().collect();
        match body {
            Some(b) => common::request_json(self.addr, method, path, &headers, b).await,
            None => common::request(self.addr, method, path, &headers).await,
        }
    }

    async fn admin_call(&self, sub: &str, method: &str, path: &str, body: Option<&Value>) -> Resp {
        self.call(method, path, Some(&self.admin_bearer(sub)), body)
            .await
    }

    async fn service_type(&self) -> Uuid {
        let mut c = self.app.acquire().await.unwrap();
        insert_service_type(&mut c, Some("mass_mcu"), None).await
    }

    async fn stored(&self, id: Uuid) -> Option<String> {
        sqlx::query_scalar!(
            "SELECT tax_treatment FROM app.service_type WHERE id = $1",
            id
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Event audit untuk objek `id`, urut waktu.
    async fn events(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn tax_path(id: Uuid) -> String {
    format!("{SERVICE_TYPES}/{id}/tax-treatment")
}

/// Nama kolom di `changed_fields` event audit.
fn changed(ev: &Value) -> Vec<String> {
    ev["changed_fields"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// trace: KEPUTUSAN-674, KEPUTUSAN-1140, KEPUTUSAN-1141, E-14 (ADR-009 butir 2), KU-05 (permintaan identik tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_marks_a_service_taxable_or_exempt_with_audit_and_idempotence() {
    let w = world().await;
    let finance = admin(&w.app, "active", &["finance"]).await;
    let manager = admin(&w.app, "active", &["super_admin"]).await;
    let st = w.service_type().await;

    // Daftar master menampilkan tanda kosong (belum ditandai).
    let r = w.admin_call(&manager, "GET", SERVICE_TYPES, None).await;
    let row = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["service_type_id"] == st.hyphenated().to_string())
        .cloned()
        .unwrap();
    assert!(row["tax_treatment"].is_null(), "{row}");

    let r = w
        .admin_call(
            &finance,
            "PUT",
            &tax_path(st),
            Some(&json!({"tax_treatment": "taxable"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["tax_treatment"], "taxable");
    assert_eq!(w.stored(st).await.as_deref(), Some("taxable"));
    // Permintaan identik: sukses tanpa event baru.
    let r = w
        .admin_call(
            &finance,
            "PUT",
            &tax_path(st),
            Some(&json!({"tax_treatment": "taxable"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .admin_call(
            &finance,
            "PUT",
            &tax_path(st),
            Some(&json!({"tax_treatment": "exempt"})),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["data"]["tax_treatment"].as_str()),
        (200, Some("exempt"))
    );
    assert_eq!(w.stored(st).await.as_deref(), Some("exempt"));

    let events = w.events(st).await;
    assert_eq!(events.len(), 2, "{events:?}");
    for e in &events {
        audit_support::assert_event_complete(e, e["event_code"].as_str().unwrap());
        assert_eq!(e["event_code"], "e_14");
        assert_eq!(e["action_name"], "service_type_tax_treatment_set");
        assert_eq!(e["actor_account_type"], "rs_admin");
    }
    assert!(events[0]["before_values"]["tax_treatment"].is_null());
    assert_eq!(events[0]["after_values"]["tax_treatment"], "taxable");
    assert_eq!(events[1]["before_values"]["tax_treatment"], "taxable");
    assert_eq!(events[1]["after_values"]["tax_treatment"], "exempt");

    common::assert_sukses(
        "PUT",
        "/backoffice/v1/service-types/{service_type_id}/tax-treatment",
    );
}

// trace: KEPUTUSAN-1150 (Q4 = A: ubah jenis paket atau deskripsi mengosongkan tanda PPN; nama saja tidak), E-14
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_edit_of_kind_or_description_resets_the_tax_mark_with_audit() {
    let w = world().await;
    let finance = admin(&w.app, "active", &["finance"]).await;
    let manager = admin(&w.app, "active", &["super_admin"]).await;
    let st = w.service_type().await;
    let mark = |v: &'static str| json!({ "tax_treatment": v });
    let st_path = format!("{SERVICE_TYPES}/{st}");
    let r = w
        .admin_call(&finance, "PUT", &tax_path(st), Some(&mark("exempt")))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Nama saja: tanda tetap (nama tidak mengubah isi layanan yang dinilai Keuangan).
    let r = w
        .admin_call(
            &manager,
            "PUT",
            &st_path,
            Some(&json!({"name": "Nama baru", "description": "Isi paket sintetis", "package_kind": "mass_mcu"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["tax_treatment"], "exempt");
    assert_eq!(w.stored(st).await.as_deref(), Some("exempt"));
    let ev = w.events(st).await.pop().unwrap();
    assert_eq!(ev["action_name"], "service_type_updated");
    assert!(ev["after_values"].get("tax_treatment").is_none(), "{ev}");
    assert!(!changed(&ev).contains(&"tax_treatment".to_string()), "{ev}");

    // Deskripsi berubah: tanda kosong di transaksi yang sama, tercatat di perubahan E-14.
    let r = w.admin_call(&manager, "PUT", &st_path, Some(&json!({"name": "Nama baru", "description": "Isi paket baru", "package_kind": "mass_mcu"}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["tax_treatment"].is_null(), "{}", r.body);
    assert_eq!(w.stored(st).await, None);
    let ev = w.events(st).await.pop().unwrap();
    audit_support::assert_event_complete(&ev, "e_14");
    assert_eq!(ev["action_name"], "service_type_updated");
    assert_eq!(ev["before_values"]["tax_treatment"], "exempt");
    assert!(ev["after_values"]["tax_treatment"].is_null(), "{ev}");
    assert!(changed(&ev).contains(&"tax_treatment".to_string()), "{ev}");

    // Jenis paket berubah: tanda kosong lagi.
    let r = w
        .admin_call(&finance, "PUT", &tax_path(st), Some(&mark("taxable")))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.admin_call(&manager, "PUT", &st_path, Some(&json!({"name": "Nama baru", "description": "Isi paket baru", "package_kind": "mass_lab"}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["tax_treatment"].is_null(), "{}", r.body);
    assert_eq!(w.stored(st).await, None);
    let ev = w.events(st).await.pop().unwrap();
    assert_eq!(ev["action_name"], "service_type_updated");
    assert_eq!(ev["before_values"]["tax_treatment"], "taxable");
    assert!(ev["after_values"]["tax_treatment"].is_null(), "{ev}");
    assert_eq!(ev["after_values"]["package_kind"], "mass_lab");

    // Tanpa tanda: ubah deskripsi tidak mencatat perubahan tanda yang tidak terjadi.
    let r = w.admin_call(&manager, "PUT", &st_path, Some(&json!({"name": "Nama baru", "description": "Isi lain", "package_kind": "mass_lab"}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ev = w.events(st).await.pop().unwrap();
    assert!(ev["after_values"].get("tax_treatment").is_none(), "{ev}");
    assert!(!changed(&ev).contains(&"tax_treatment".to_string()), "{ev}");
}

// trace: KEPUTUSAN-1141 (hanya Keuangan; Super Admin tanpa Keuangan ditolak), ADR-012 butir 1, KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_can_set_the_tax_mark_and_denials_leave_no_effect() {
    let w = world().await;
    let st = w.service_type().await;
    let body = json!({"tax_treatment": "taxable"});
    for role in AdminSubRole::ALL {
        if role == AdminSubRole::Finance {
            continue;
        }
        let sub = admin(&w.app, "active", &[role.as_str()]).await;
        let r = w.admin_call(&sub, "PUT", &tax_path(st), Some(&body)).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (403, "2003"),
            "{role}: {}",
            r.body
        );
    }
    let inactive = admin(&w.app, "inactive", &["finance"]).await;
    let finance = admin(&w.app, "active", &["finance"]).await;
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien")
    );
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "uji-hr")
    );
    let wrong_aud = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, "rs-portal-api", &finance)
    );
    let inactive_bearer = w.admin_bearer(&inactive);
    for (bearer, label) in [
        (None, "tanpa token"),
        (Some(pasien.as_str()), "realm pasien"),
        (Some(hr.as_str()), "realm korporat"),
        (Some(wrong_aud.as_str()), "audience lain"),
        (Some(inactive_bearer.as_str()), "akun nonaktif"),
    ] {
        let r = w.call("PUT", &tax_path(st), bearer, Some(&body)).await;
        assert_eq!(r.status, 401, "{label}: {}", r.body);
    }
    assert_eq!(
        w.stored(st).await,
        None,
        "penolakan tidak meninggalkan efek"
    );
    assert!(w.events(st).await.is_empty());
}

// trace: KEPUTUSAN-1140 (hanya taxable/exempt; kembali ke kosong tidak disediakan), ADR-003 (terhapus = 404)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tax_mark_input_is_validated_and_missing_or_deleted_services_are_not_found() {
    let w = world().await;
    let finance = admin(&w.app, "active", &["finance"]).await;
    let st = w.service_type().await;
    for bad in [
        json!({"tax_treatment": "zero"}),
        json!({"tax_treatment": "Taxable"}),
        json!({}),
        json!({"tax_treatment": "taxable", "rate_bp": 1100}),
    ] {
        let r = w
            .admin_call(&finance, "PUT", &tax_path(st), Some(&bad))
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }
    // `null` untuk enum dikategorikan serde_json sebagai galat sintaks (ExpectedSomeValue), jadi 400 `1003`; tetap
    // ditolak tanpa efek (kembali ke "belum ditandai" tidak disediakan, KEPUTUSAN-1140).
    let r = w
        .admin_call(
            &finance,
            "PUT",
            &tax_path(st),
            Some(&json!({"tax_treatment": null})),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (400, "1003"), "{}", r.body);
    let body = json!({"tax_treatment": "exempt"});
    let r = w
        .admin_call(&finance, "PUT", &tax_path(new_id()), Some(&body))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .admin_call(
            &finance,
            "PUT",
            &format!("{SERVICE_TYPES}/bukan-uuid/tax-treatment"),
            Some(&body),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let deleted = w.service_type().await;
    sqlx::query!(
        "UPDATE app.service_type SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        deleted
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w
        .admin_call(&finance, "PUT", &tax_path(deleted), Some(&body))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(w.stored(st).await, None);
    assert_eq!(w.stored(deleted).await, None);
    assert!(w.events(st).await.is_empty() && w.events(deleted).await.is_empty());
}
