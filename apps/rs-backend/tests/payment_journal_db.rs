//! US-803 irisan 1 (T1: jurnal, ADR-004, ADR-015 butir 4): inti jurnal berpasangan terhadap PostgreSQL 18 sekali
//! pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`; pemilik skema lewat `RS_TEST_DB_OWNER_URL`). Tanpa
//! variabel `RS_TEST_DB_*` test GAGAL. Data sintetis.
//!
//! Membuktikan lapis 2 keseimbangan DD A13.3 saat **COMMIT sungguhan** (constraint trigger DEFERRABLE INITIALLY
//! DEFERRED, KEPUTUSAN-700, SRC-1140): draf dari crate `ledger` lolos, sedangkan kepala tanpa baris, baris timpang
//! (sisa pembulatan Rp1), dan baris tambahan pada jurnal lama ditolak saat commit tanpa meninggalkan data. Juga:
//! jurnal pembalik dari baris tersimpan, pembalik atas pembalik ditolak pustaka (KEPUTUSAN-702), pembalik kedua
//! ditolak index unik, kunci idempotensi mencegah jurnal ganda, dan UPDATE/DELETE ditolak (ADR-004).
//!
//! SQL di berkas ini hanya untuk test (repository jurnal modul `payment` dibuat di irisan 2).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

use foundation::{Idr, Uuid, new_id};
use ledger::{
    EntryDraft, EntryKind, EntryType, JournalError, Line, LineDraft, PostedEntry, References, Side,
    Source, new_entry, reversal_of,
};
use observability::EnvSource;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Postgres, Row, Transaction};
use time::OffsetDateTime;
use time::macros::datetime;

const AT: OffsetDateTime = datetime!(2026-12-01 03:00 UTC);
const LATER: OffsetDateTime = datetime!(2026-12-02 02:00 UTC);

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
}

struct Accounts {
    patient_funds: Uuid,
    margin_revenue: Uuid,
    partner_share: Uuid,
}

/// Akun platform (satu per tujuan di seluruh database, dipakai bersama antar-test) dan sub-akun bagian rekanan
/// untuk rekanan sintetis baru. Kode akun sintetis: kode sungguhan [TIDAK DIKETAHUI] (TD-130).
async fn accounts(db: &PgPool) -> Accounts {
    let platform = |purpose: &'static str, class: &'static str| async move {
        sqlx::query(
            "INSERT INTO journal_account (id, code, name, account_class, normal_side, purpose_code) \
             VALUES ($1, $2, $3, $4, 'credit', $5) \
             ON CONFLICT DO NOTHING",
        )
        .bind(new_id())
        .bind(format!("UJI-{purpose}"))
        .bind(format!("Akun uji {purpose}"))
        .bind(class)
        .bind(purpose)
        .execute(db)
        .await
        .unwrap();
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM journal_account \
             WHERE purpose_code = $1 AND partner_id IS NULL AND deleted_at IS NULL",
        )
        .bind(purpose)
        .fetch_one(db)
        .await
        .unwrap()
    };
    let patient_funds = platform("patient_funds", "liability").await;
    let margin_revenue = platform("margin_revenue", "revenue").await;

    let partner = new_id();
    sqlx::query(
        "INSERT INTO partner (id, legal_name, display_name, partner_type, address_line, province_name, \
         city_name, time_zone, system_source, lifecycle_status, integration_status, \
         integration_status_changed_at) VALUES ($1, 'PT Klinik Uji', 'Klinik Uji', 'clinic', 'Jl. Uji', \
         'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .execute(db)
    .await
    .unwrap();
    let partner_share = new_id();
    sqlx::query(
        "INSERT INTO journal_account (id, code, name, account_class, normal_side, purpose_code, partner_id) \
         VALUES ($1, $2, 'Bagian rekanan uji', 'liability', 'credit', 'partner_share', $3)",
    )
    .bind(partner_share)
    .bind(format!("UJI-PS-{partner}"))
    .bind(partner)
    .execute(db)
    .await
    .unwrap();
    Accounts {
        patient_funds,
        margin_revenue,
        partner_share,
    }
}

async fn insert_header(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    d: &EntryDraft,
) -> Result<u64, sqlx::Error> {
    insert_header_keyed(tx, id, d, d.idempotency_key().as_str()).await
}

/// Kepala dengan kunci pilihan test: pustaka hanya membentuk satu kunci per jurnal asal (KEPUTUSAN-709), jadi
/// pembalik kedua dengan kunci lain hanya dapat ditulis di luar pustaka.
async fn insert_header_keyed(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    d: &EntryDraft,
    key: &str,
) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "INSERT INTO journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, \
         total_debit_idr, total_credit_idr, idempotency_key) VALUES ($1, $2, $3, $4, $5, $6, $6, $7) \
         ON CONFLICT ON CONSTRAINT uq_journal_entry_idempotency_key DO NOTHING",
    )
    .bind(id)
    .bind(d.kind().entry_type_str())
    .bind(d.kind().reverses())
    .bind(d.occurred_at())
    .bind(d.description())
    .bind(d.total().get())
    .bind(key)
    .execute(&mut **tx)
    .await
    .map(|r| r.rows_affected())
}

async fn insert_line(
    tx: &mut Transaction<'_, Postgres>,
    entry_id: Uuid,
    occurred_at: OffsetDateTime,
    l: &Line,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, \
         occurred_at) VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(new_id())
    .bind(entry_id)
    .bind(l.line_no)
    .bind(l.account_id)
    .bind(l.side.as_str())
    .bind(l.amount.get())
    .bind(occurred_at)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

/// Menulis kepala dan baris draf dalam satu transaksi lalu commit; mengembalikan ID jurnal.
async fn post(db: &PgPool, d: &EntryDraft) -> Result<Uuid, sqlx::Error> {
    let id = new_id();
    let mut tx = db.begin().await?;
    assert_eq!(insert_header(&mut tx, id, d).await?, 1);
    for l in d.lines() {
        insert_line(&mut tx, id, d.occurred_at(), l).await?;
    }
    tx.commit().await?;
    Ok(id)
}

async fn read_posted(db: &PgPool, id: Uuid) -> PostedEntry {
    let h = sqlx::query(
        "SELECT entry_type, reverses_journal_entry_id, total_debit_idr, occurred_at FROM journal_entry WHERE id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap();
    let entry_type: String = h.get(0);
    let kind = match h.get::<Option<Uuid>, _>(1) {
        Some(of) => EntryKind::Reversal { of },
        None => EntryKind::Original(EntryType::parse(&entry_type).unwrap()),
    };
    let lines = sqlx::query(
        "SELECT line_no, journal_account_id, side, amount_idr FROM journal_line \
         WHERE journal_entry_id = $1 ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(db)
    .await
    .unwrap()
    .into_iter()
    .map(|r| Line {
        line_no: r.get(0),
        account_id: r.get(1),
        side: Side::parse(r.get::<&str, _>(2)).unwrap(),
        amount: Idr::new(r.get(3)),
    })
    .collect();
    PostedEntry {
        id,
        kind,
        occurred_at: h.get(3),
        total: Idr::new(h.get(2)),
        references: References::default(),
        lines,
    }
}

fn assert_db_error(e: &sqlx::Error, code: &str, pattern: &str) {
    let db = e
        .as_database_error()
        .unwrap_or_else(|| panic!("bukan galat database: {e}"));
    assert_eq!(db.code().as_deref(), Some(code), "{}", db.message());
    assert!(db.message().contains(pattern), "{}", db.message());
}

async fn entry_count(db: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM journal_entry WHERE id = $1")
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap()
}

/// Rujukan sintetis: SQL berkas ini menulis kepala tanpa kolom rujukan, jadi UUID tidak perlu merujuk baris yang ada
/// (FK rujukan diuji di payment_journal_api.rs dan db/test/tabel-app-a14-refund.sql).
fn capture() -> Source {
    Source::Capture {
        patient_order_id: new_id(),
        payment_capture_id: new_id(),
    }
}

fn payment_draft(a: &Accounts) -> EntryDraft {
    new_entry(
        EntryType::PaymentReceived,
        capture(),
        AT,
        "Pembayaran diterima (uji)",
        &[
            LineDraft::debit(a.patient_funds, Idr::new(110_000)),
            LineDraft::credit(a.partner_share, Idr::new(100_000)),
            LineDraft::credit(a.margin_revenue, Idr::new(10_000)),
        ],
    )
    .unwrap()
}

// trace: US-803 AC3 (koreksi = entri pembalik, catatan asal tidak berubah), ADR-004, ADR-015 butir 4
#[tokio::test]
async fn balanced_entry_and_its_reversal_commit_and_round_trip() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    let id = post(&db, &draft).await.unwrap();

    let stored = read_posted(&db, id).await;
    assert_eq!(stored.kind, EntryKind::Original(EntryType::PaymentReceived));
    assert_eq!(stored.total, Idr::new(110_000));
    assert_eq!(stored.lines, draft.lines());

    let rev = reversal_of(&stored, LATER, "Koreksi pembayaran (uji)").unwrap();
    let rev_id = post(&db, &rev).await.unwrap();
    let stored_rev = read_posted(&db, rev_id).await;
    assert_eq!(stored_rev.kind, EntryKind::Reversal { of: id });
    assert_eq!(stored_rev.total, stored.total);
    for (r, o) in stored_rev.lines.iter().zip(&stored.lines) {
        assert_eq!(
            (r.account_id, r.amount, r.side),
            (o.account_id, o.amount, o.side.opposite())
        );
    }

    // Saldo per akun dari jurnal asal + pembalik = nol (laporan memperhitungkan pembalik, ADR-004).
    let net: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT journal_account_id, sum(CASE side WHEN 'debit' THEN amount_idr ELSE -amount_idr END)::bigint \
         FROM journal_line WHERE journal_entry_id IN ($1, $2) GROUP BY 1",
    )
    .bind(id)
    .bind(rev_id)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(net.len(), 3);
    assert!(net.iter().all(|(_, n)| *n == 0), "{net:?}");

    // Pembalik atas pembalik ditolak pustaka (KEPUTUSAN-702).
    assert_eq!(
        reversal_of(&stored_rev, LATER, "x").unwrap_err(),
        JournalError::ReversalOfReversal { entry_id: rev_id }
    );
    // Pembalik kedua atas jurnal yang sama ditolak index unik (satu pembalik per jurnal).
    let second = reversal_of(&stored, LATER, "Koreksi kedua (uji)").unwrap();
    let mut tx = db.begin().await.unwrap();
    let key = format!("uji:pembalik-kedua:{}", new_id());
    let e = insert_header_keyed(&mut tx, new_id(), &second, &key)
        .await
        .unwrap_err();
    assert_db_error(&e, "23505", "uqp_journal_entry_reverses_journal_entry_id");
}

// trace: ADR-015 butir 4 (keseimbangan dengan constraint database), DD A13.3 lapis 2
#[tokio::test]
async fn header_without_lines_is_rejected_at_commit() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    let id = new_id();
    let mut tx = db.begin().await.unwrap();
    // Pernyataan INSERT sendiri berhasil: pemeriksaan ditunda ke akhir transaksi.
    assert_eq!(insert_header(&mut tx, id, &draft).await.unwrap(), 1);
    let e = tx.commit().await.unwrap_err();
    assert_db_error(&e, "23514", "journal_unbalanced");
    assert_eq!(entry_count(&db, id).await, 0);
}

// trace: ADR-015 butir 1 dan 4 (Rupiah bulat, jurnal seimbang), DD A13.3 lapis 2
#[tokio::test]
async fn rounding_residue_written_around_the_library_is_rejected_at_commit() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    // Kepala 100000, baris kredit 33333 x 3 = 99999 (sisa pembulatan Rp1). Pustaka menolak bentuk ini
    // (JournalError::Unbalanced); di sini baris ditulis langsung untuk membuktikan lapis database.
    let lines = [
        LineDraft::debit(a.patient_funds, Idr::new(100_000)),
        LineDraft::credit(a.partner_share, Idr::new(33_333)),
        LineDraft::credit(a.margin_revenue, Idr::new(33_333)),
        LineDraft::credit(a.margin_revenue, Idr::new(33_333)),
    ];
    assert_eq!(
        new_entry(EntryType::SplitReported, capture(), AT, "x", &lines).unwrap_err(),
        JournalError::Unbalanced {
            debit: Idr::new(100_000),
            credit: Idr::new(99_999)
        }
    );
    let header = new_entry(
        EntryType::SplitReported,
        capture(),
        AT,
        "Pembagian dana (uji)",
        &[
            LineDraft::debit(a.patient_funds, Idr::new(100_000)),
            LineDraft::credit(a.partner_share, Idr::new(100_000)),
        ],
    )
    .unwrap();
    let id = new_id();
    let mut tx = db.begin().await.unwrap();
    insert_header(&mut tx, id, &header).await.unwrap();
    for (l, line_no) in lines.iter().zip(1_i16..) {
        let line = Line {
            line_no,
            account_id: l.account_id,
            side: l.side,
            amount: l.amount,
        };
        insert_line(&mut tx, id, AT, &line).await.unwrap();
    }
    let e = tx.commit().await.unwrap_err();
    assert_db_error(&e, "23514", "journal_unbalanced");
    assert_eq!(entry_count(&db, id).await, 0);
}

// trace: US-803 AC3 (catatan asal tidak diubah), ADR-004
#[tokio::test]
async fn extra_lines_on_a_committed_entry_are_rejected_at_commit() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    let id = post(&db, &draft).await.unwrap();
    // Pasangan debit + kredit sama besar tetap mengubah jumlah per sisi terhadap total kepala.
    let mut tx = db.begin().await.unwrap();
    for (side, line_no) in [(Side::Debit, 4_i16), (Side::Credit, 5)] {
        let line = Line {
            line_no,
            account_id: a.margin_revenue,
            side,
            amount: Idr::new(1),
        };
        insert_line(&mut tx, id, AT, &line).await.unwrap();
    }
    let e = tx.commit().await.unwrap_err();
    assert_db_error(&e, "23514", "journal_unbalanced");
    assert_eq!(read_posted(&db, id).await.lines, draft.lines());
}

// trace: DD A13.2 (idempotency_key: job yang diulang tidak membuat jurnal ganda)
#[tokio::test]
async fn idempotency_key_prevents_a_duplicate_journal() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    post(&db, &draft).await.unwrap();
    // Job yang diulang dengan kunci sama: kepala tidak tersisip (0 baris), tanpa galat yang membatalkan transaksi.
    let mut tx = db.begin().await.unwrap();
    assert_eq!(insert_header(&mut tx, new_id(), &draft).await.unwrap(), 0);
    tx.commit().await.unwrap();
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM journal_entry WHERE idempotency_key = $1")
            .bind(draft.idempotency_key().as_str())
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(n, 1);
}

// trace: US-803 AC3 (catatan asal tidak diubah), ADR-004 (tanpa UPDATE/DELETE)
#[tokio::test]
async fn update_and_delete_are_rejected_for_app_and_owner() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let a = accounts(&db).await;
    let id = post(&db, &payment_draft(&a)).await.unwrap();
    for (sql, table) in [
        (
            "UPDATE journal_entry SET description = 'ubah' WHERE id = $1",
            "journal_entry",
        ),
        ("DELETE FROM journal_entry WHERE id = $1", "journal_entry"),
        (
            "UPDATE journal_line SET amount_idr = 1 WHERE journal_entry_id = $1",
            "journal_line",
        ),
        (
            "DELETE FROM journal_line WHERE journal_entry_id = $1",
            "journal_line",
        ),
    ] {
        let e = sqlx::query(sql).bind(id).execute(&db).await.unwrap_err();
        assert_db_error(&e, "42501", &format!("permission denied for table {table}"));
        // Pemilik skema punya hak tabel penuh; penolakannya datang dari trigger penolak (search_path tingkat
        // database `app, ext` juga berlaku untuk role migrasi dinamis, physical schema §2.1 butir 5).
        let e = sqlx::query(sql).bind(id).execute(&owner).await.unwrap_err();
        assert_db_error(&e, "42501", "immutable_violation");
    }
    assert_eq!(read_posted(&db, id).await.total, Idr::new(110_000));
}

async fn extra_line(
    tx: &mut Transaction<'_, Postgres>,
    entry: Uuid,
    account: Uuid,
    side: Side,
    line_no: i16,
) -> Result<(), sqlx::Error> {
    let line = Line {
        line_no,
        account_id: account,
        side,
        amount: Idr::new(1),
    };
    insert_line(tx, entry, AT, &line).await
}

// trace: DD A13.3 lapis 2, review DBA US-803 N9 (dua koneksi nyata)
#[tokio::test]
async fn another_session_cannot_add_lines_before_or_after_the_entry_commits() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    let id = new_id();
    let mut first = db.begin().await.unwrap();
    insert_header(&mut first, id, &draft).await.unwrap();
    for l in draft.lines() {
        insert_line(&mut first, id, AT, l).await.unwrap();
    }
    // Kepala belum commit: FK komposit menolak baris dari sesi lain.
    let mut second = db.begin().await.unwrap();
    let e = extra_line(&mut second, id, a.margin_revenue, Side::Debit, 4)
        .await
        .unwrap_err();
    assert_db_error(&e, "23503", "fk_journal_line_journal_entry_id_occurred_at");
    second.rollback().await.unwrap();
    first.commit().await.unwrap();
    let mut third = db.begin().await.unwrap();
    for (side, no) in [(Side::Debit, 4), (Side::Credit, 5)] {
        extra_line(&mut third, id, a.margin_revenue, side, no)
            .await
            .unwrap();
    }
    let e = third.commit().await.unwrap_err();
    assert_db_error(&e, "23514", "journal_unbalanced");
    assert_eq!(read_posted(&db, id).await.lines, draft.lines());
}

// trace: DD A13.3 lapis 2, review DBA US-803 N9 (REPEATABLE READ, snapshot sebelum dan sesudah commit jurnal)
#[tokio::test]
async fn repeatable_read_sessions_cannot_add_lines() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    let mut early = db.begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *early)
        .await
        .unwrap();
    // Pernyataan pertama menetapkan snapshot sebelum jurnal ada.
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM journal_entry WHERE idempotency_key = $1")
            .bind(draft.idempotency_key().as_str())
            .fetch_one(&mut *early)
            .await
            .unwrap();
    assert_eq!(n, 0);
    let id = post(&db, &draft).await.unwrap();

    let mut late = db.begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *late)
        .await
        .unwrap();
    let mut results = Vec::new();
    for mut tx in [early, late] {
        let mut r = Ok(());
        for (side, no) in [(Side::Debit, 4), (Side::Credit, 5)] {
            r = extra_line(&mut tx, id, a.margin_revenue, side, no).await;
            if r.is_err() {
                break;
            }
        }
        results.push(match r {
            Ok(()) => tx.commit().await,
            Err(e) => Err(e),
        });
    }
    let codes: Vec<String> = results
        .into_iter()
        .map(|r| {
            let e = r.unwrap_err();
            e.as_database_error().unwrap().code().unwrap().into_owned()
        })
        .collect();
    // Snapshot lama: FK menolak. Snapshot baru: pemeriksaan keseimbangan saat commit menolak.
    assert_eq!(codes, ["23503", "23514"]);
    assert_eq!(read_posted(&db, id).await.lines, draft.lines());
}

// trace: DD A13.3 lapis 2, SRC-1141, review DBA US-803 N9 (IMMEDIATE, DEFERRED, tambah baris, COMMIT)
#[tokio::test]
async fn lines_added_after_an_early_check_are_still_checked_at_commit() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let draft = payment_draft(&a);
    let id = new_id();
    let mut tx = db.begin().await.unwrap();
    insert_header(&mut tx, id, &draft).await.unwrap();
    for l in draft.lines() {
        insert_line(&mut tx, id, AT, l).await.unwrap();
    }
    for sql in [
        "SET CONSTRAINTS ALL IMMEDIATE",
        "SET CONSTRAINTS ALL DEFERRED",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    for (side, no) in [(Side::Debit, 4), (Side::Credit, 5)] {
        extra_line(&mut tx, id, a.margin_revenue, side, no)
            .await
            .unwrap();
    }
    let e = tx.commit().await.unwrap_err();
    assert_db_error(&e, "23514", "journal_unbalanced");
    assert_eq!(entry_count(&db, id).await, 0);
}

// trace: TD-132, KEPUTUSAN-702, review DBA US-803 N1 (aturan pembalik di database saat COMMIT sungguhan)
#[tokio::test]
async fn reversals_written_around_the_library_are_rejected_at_commit() {
    let db = pool("RS_TEST_DB_APP_URL").await;
    let a = accounts(&db).await;
    let id = post(&db, &payment_draft(&a)).await.unwrap();
    let stored = read_posted(&db, id).await;
    // Pustaka menerima PostedEntry apa pun (field publik): akun yang salah dimuat hanya tertangkap database.
    let mut wrong = stored.clone();
    wrong.lines[1].account_id = a.margin_revenue;
    let draft = reversal_of(&wrong, LATER, "Uji").unwrap();
    let e = post(&db, &draft).await.unwrap_err();
    assert_db_error(&e, "23514", "journal_reversal_mismatch");
    // Slot satu-satunya pembalik tidak termakan oleh percobaan yang ditolak.
    let good = reversal_of(&stored, LATER, "Uji").unwrap();
    let rev_id = post(&db, &good).await.unwrap();
    let mut disguised = read_posted(&db, rev_id).await;
    disguised.kind = EntryKind::Original(EntryType::PaymentReceived);
    let draft = reversal_of(&disguised, LATER, "Uji").unwrap();
    let e = post(&db, &draft).await.unwrap_err();
    assert_db_error(&e, "23514", "journal_reversal_of_reversal");
}
