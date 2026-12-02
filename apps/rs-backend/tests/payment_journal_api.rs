//! US-803 irisan 2 (T1): posting jurnal lewat crate `ledger-store` di dalam `audit::in_audited_tx` terhadap
//! PostgreSQL sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Gerbang kolom rujukan (TD-131) dibuka
//! fitur `testing` dari dev-dependencies. Data sintetis.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;

use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Source, SourceComponent, in_audited_tx,
};
use audit_support::assert_event_complete;
use foundation::{CorrelationId, Idr, SystemClock, Uuid, new_id};
use ledger::{EntryDraft, EntryType, JournalError, LineDraft, PostedEntry, new_entry, reversal_of};
use ledger_store::{
    AccountPurpose, PostError, Posting, PostingContext, post_entry, resolve_account, reverse_entry,
};
use observability::EnvSource;
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use time::macros::datetime;

// Nanodetik sengaja lebih halus dari presisi PostgreSQL.
const AT: OffsetDateTime = datetime!(2026-12-01 03:00:00.123456789 UTC);
const LATER: OffsetDateTime = datetime!(2026-12-02 03:00 UTC);

type Outcome = Result<Posting, AuditedTxError<PostError>>;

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

async fn app() -> PgPool {
    pool("RS_TEST_DB_APP_URL").await
}

fn ctx() -> PostingContext {
    PostingContext {
        actor: Actor::system(),
        created_by: None,
        audit: AuditContext::new(
            CorrelationId::new(),
            Source::component(SourceComponent::Worker),
        ),
        subject: None,
    }
}

/// Rekanan baru dengan dua sub-akun sendiri, sehingga test paralel tidak berebut akun platform. Kode akun
/// sintetis: kode sungguhan `[TIDAK DIKETAHUI]` (TD-130).
struct Accounts {
    partner: Uuid,
    funds: Uuid,
    share: Uuid,
}

async fn accounts(db: &PgPool) -> Accounts {
    let a = Accounts {
        partner: new_id(),
        funds: new_id(),
        share: new_id(),
    };
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
         city_name, time_zone, system_source, lifecycle_status, integration_status, \
         integration_status_changed_at) VALUES ($1, 'PT Uji', 'Uji', 'clinic', 'Jl. Uji', 'DKI Jakarta', \
         'Jakarta', 'Asia/Jakarta', 'own_system', 'active', 'active', now())",
    )
    .bind(a.partner)
    .execute(db)
    .await
    .unwrap();
    for (id, purpose) in [
        (a.funds, "partner_refund_obligation"),
        (a.share, "partner_share"),
    ] {
        sqlx::query(
            "INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code, \
             partner_id) VALUES ($1, $2, 'Uji', 'liability', 'credit', $3, $4)",
        )
        .bind(id)
        .bind(format!("UJI-{id}"))
        .bind(purpose)
        .bind(a.partner)
        .execute(db)
        .await
        .unwrap();
    }
    a
}

async fn delete_account(db: &PgPool, id: Uuid) {
    sqlx::query(
        "UPDATE app.journal_account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(id)
    .execute(db)
    .await
    .unwrap();
}

fn draft(a: &Accounts, source: Uuid, amount: i64, at: OffsetDateTime) -> EntryDraft {
    draft_described(a, source, amount, at, "Uji")
}

fn draft_described(
    a: &Accounts,
    source: Uuid,
    amount: i64,
    at: OffsetDateTime,
    description: &'static str,
) -> EntryDraft {
    new_entry(
        EntryType::PartnerObligationRecorded,
        source,
        at,
        description,
        &[
            LineDraft::debit(a.funds, Idr::new(amount)),
            LineDraft::credit(a.share, Idr::new(amount)),
        ],
    )
    .unwrap()
}

/// Meniru pemanggil (KEPUTUSAN-705, KEPUTUSAN-706): event diteruskan bila jurnal baru; posting ulang tidak punya
/// event, jadi transaksi dibatalkan dan ID lama dikembalikan.
enum Work {
    Replay(Uuid),
    Failed(PostError),
}

fn finish(r: Result<Posting, PostError>) -> Result<(Uuid, Vec<AuditEvent>), Work> {
    match r.map_err(Work::Failed)? {
        Posting::Posted { entry_id, event } => Ok((entry_id, vec![*event])),
        Posting::AlreadyPosted { entry_id } => Err(Work::Replay(entry_id)),
    }
}

fn settle(r: Result<Uuid, AuditedTxError<Work>>) -> Outcome {
    match r {
        Ok(entry_id) => Ok(Posting::AlreadyPosted { entry_id }),
        Err(AuditedTxError::Work(Work::Replay(entry_id))) => {
            Ok(Posting::AlreadyPosted { entry_id })
        }
        Err(AuditedTxError::Work(Work::Failed(e))) => Err(AuditedTxError::Work(e)),
        Err(AuditedTxError::Audit(e)) => Err(AuditedTxError::Audit(e)),
        Err(AuditedTxError::Database { sqlstate }) => Err(AuditedTxError::Database { sqlstate }),
    }
}

async fn post(db: &PgPool, d: &EntryDraft) -> Outcome {
    let d = d.clone();
    settle(
        in_audited_tx(db, &SystemClock, move |c| {
            Box::pin(async move { finish(post_entry(c, &ctx(), &d).await) })
        })
        .await,
    )
}

async fn reverse(db: &PgPool, original: Uuid, at: OffsetDateTime) -> Outcome {
    settle(
        in_audited_tx(db, &SystemClock, move |c| {
            Box::pin(
                async move { finish(reverse_entry(c, &ctx(), original, at, "Pembalik uji").await) },
            )
        })
        .await,
    )
}

fn id(r: Outcome) -> Uuid {
    match r.unwrap() {
        Posting::AlreadyPosted { entry_id } | Posting::Posted { entry_id, .. } => entry_id,
    }
}

fn failure(r: Outcome) -> PostError {
    match r {
        Err(AuditedTxError::Work(e)) => e,
        Err(e) => panic!("bukan galat posting: {e:?}"),
        Ok(p) => panic!("diharapkan galat, hasil: {p:?}"),
    }
}

/// (jumlah kepala, jumlah baris) berkunci `key`.
async fn counts(db: &PgPool, key: &str) -> (i64, i64) {
    sqlx::query_as(
        "SELECT count(DISTINCT e.id), count(l.id) FROM app.journal_entry e \
         LEFT JOIN app.journal_line l ON l.journal_entry_id = e.id WHERE e.idempotency_key = $1",
    )
    .bind(key)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn events(entry: Uuid) -> Vec<Value> {
    sqlx::query_scalar("SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1")
        .bind(entry.to_string())
        .fetch_all(&pool("RS_TEST_DB_RELAY_URL").await)
        .await
        .unwrap()
}

// trace: US-803 AC3, E-08, KEPUTUSAN-705
#[tokio::test]
async fn posting_and_reversal_commit_with_complete_e08() {
    let db = app().await;
    let a = accounts(&db).await;
    let d = draft(&a, new_id(), 5_000, AT);
    let entry = id(post(&db, &d).await);
    assert_eq!(counts(&db, d.idempotency_key().as_str()).await, (1, 2));
    let e = events(entry).await;
    assert_eq!(e.len(), 1);
    assert_event_complete(&e[0], "e_08");
    assert_eq!(
        e[0]["after_values"]["entry_type"],
        "partner_obligation_recorded"
    );
    assert_eq!(e[0]["after_values"]["total_idr"], 5_000);
    let text = e[0].to_string();
    assert!(!text.contains(d.idempotency_key().as_str()), "{text}");
    assert!(!text.contains("\"Uji\""), "{text}");

    let reversal = id(reverse(&db, entry, LATER).await);
    let e = events(reversal).await;
    assert_eq!(e.len(), 1);
    assert_event_complete(&e[0], "e_08");
    assert_eq!(
        e[0]["after_values"]["reverses_journal_entry_id"],
        entry.to_string()
    );
}

// trace: KEPUTUSAN-706, DD A13.2 (kunci idempotensi)
#[tokio::test]
async fn replay_returns_the_same_entry_without_a_new_event_even_after_the_account_is_deleted() {
    let db = app().await;
    let a = accounts(&db).await;
    let d = draft(&a, new_id(), 5_000, AT);
    let first = id(post(&db, &d).await);
    assert_eq!(id(post(&db, &d).await), first);
    delete_account(&db, a.funds).await;
    assert_eq!(id(post(&db, &d).await), first);
    assert_eq!(counts(&db, d.idempotency_key().as_str()).await, (1, 2));
    assert_eq!(events(first).await.len(), 1);
}

// trace: KEPUTUSAN-706 (isi berbeda = galat keras), review kode US-803 (c)
#[tokio::test]
async fn same_source_with_different_content_is_rejected() {
    let db = app().await;
    let a = accounts(&db).await;
    let source = new_id();
    let d = draft(&a, source, 5_000, AT);
    id(post(&db, &d).await);
    for other in [
        draft(&a, source, 5_001, AT),
        draft(&a, source, 5_000, AT + time::Duration::microseconds(1)),
        draft_described(&a, source, 5_000, AT, "Uji lain"),
    ] {
        let e = failure(post(&db, &other).await);
        assert!(matches!(e, PostError::IdempotencyConflict), "{e:?}");
    }
    // Nanodetik di bawah presisi PostgreSQL bukan perbedaan isi.
    let same = draft(&a, source, 5_000, AT + time::Duration::nanoseconds(1));
    id(post(&db, &same).await);
    assert_eq!(counts(&db, d.idempotency_key().as_str()).await, (1, 2));
}

// trace: KEPUTUSAN-706, review kode US-803 (c) konkuren
#[tokio::test]
async fn concurrent_posts_of_one_source_write_one_entry_and_reject_different_content() {
    let db = app().await;
    let a = accounts(&db).await;
    let source = new_id();
    let d = draft(&a, source, 5_000, AT);
    let (x, y, z) = tokio::join!(post(&db, &d), post(&db, &d), post(&db, &d));
    let (x, y, z) = (id(x), id(y), id(z));
    assert!(x == y && y == z);
    assert_eq!(counts(&db, d.idempotency_key().as_str()).await, (1, 2));
    assert_eq!(events(x).await.len(), 1);

    let source = new_id();
    let (p, q) = (draft(&a, source, 7, AT), draft(&a, source, 8, AT));
    let (r1, r2) = tokio::join!(post(&db, &p), post(&db, &q));
    let (won, lost) = if r1.is_ok() { (r1, r2) } else { (r2, r1) };
    id(won);
    assert!(matches!(failure(lost), PostError::IdempotencyConflict));
    assert_eq!(counts(&db, p.idempotency_key().as_str()).await, (1, 2));
}

// trace: DD A13.1 (hapus lunak mencegah pemakaian baru), review kode US-803 (b)
#[tokio::test]
async fn deleted_or_unknown_account_is_rejected_for_new_entries() {
    let db = app().await;
    let mut a = accounts(&db).await;
    delete_account(&db, a.share).await;
    for _ in 0..2 {
        let d = draft(&a, new_id(), 1, AT);
        let e = failure(post(&db, &d).await);
        assert!(matches!(e, PostError::AccountInactive), "{e:?}");
        assert_eq!(counts(&db, d.idempotency_key().as_str()).await, (0, 0));
        a.share = new_id();
    }
}

// trace: review DBA US-803 N3 (b) FOR SHARE
#[tokio::test]
async fn account_cannot_be_soft_deleted_while_a_posting_is_open() {
    let db = app().await;
    let a = accounts(&db).await;
    let d = draft(&a, new_id(), 1, AT);
    let mut tx = db.begin().await.unwrap();
    let open = post_entry(&mut tx, &ctx(), &d).await.unwrap();
    assert!(matches!(open, Posting::Posted { .. }));
    let mut other = db.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '300ms'")
        .execute(&mut *other)
        .await
        .unwrap();
    let e = sqlx::query(
        "UPDATE app.journal_account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(a.funds)
    .execute(&mut *other)
    .await
    .unwrap_err();
    assert_eq!(e.as_database_error().unwrap().code().unwrap(), "55P03");
}

// trace: TD-130 (gagal-tertutup bila akun belum ditetapkan)
#[tokio::test]
async fn unconfigured_account_fails_closed() {
    let db = app().await;
    let a = accounts(&db).await;
    let mut c = db.acquire().await.unwrap();
    let share = resolve_account(&mut c, AccountPurpose::PartnerShare, Some(a.partner)).await;
    assert_eq!(share.unwrap(), a.share);
    let none = resolve_account(&mut c, AccountPurpose::GatewayFee, Some(a.partner)).await;
    assert!(matches!(none, Err(PostError::AccountNotConfigured)));
    delete_account(&db, a.share).await;
    let gone = resolve_account(&mut c, AccountPurpose::PartnerShare, Some(a.partner)).await;
    assert!(matches!(gone, Err(PostError::AccountNotConfigured)));
}

// trace: US-803 AC3, ADR-004, review DBA US-803 N3 (a), KEPUTUSAN-702, KEPUTUSAN-708
#[tokio::test]
async fn reversal_rules_hold() {
    let db = app().await;
    let a = accounts(&db).await;
    let entry = id(post(&db, &draft(&a, new_id(), 5_000, AT)).await);
    // Akun jurnal asal sudah dihapus lunak: pembalik tetap boleh (koreksi satu-satunya jalan).
    delete_account(&db, a.funds).await;
    let e = failure(reverse(&db, entry, AT - time::Duration::seconds(1)).await);
    assert!(
        matches!(
            e,
            PostError::Rule(JournalError::ReversalBeforeOriginal { .. })
        ),
        "{e:?}"
    );
    let reversal = id(reverse(&db, entry, LATER).await);
    assert_eq!(id(reverse(&db, entry, LATER).await), reversal);
    assert_eq!(events(reversal).await.len(), 1);
    let e = failure(reverse(&db, entry, LATER + time::Duration::seconds(1)).await);
    assert!(matches!(e, PostError::IdempotencyConflict), "{e:?}");
    let e = failure(reverse(&db, reversal, LATER).await);
    assert!(
        matches!(e, PostError::Rule(JournalError::ReversalOfReversal { .. })),
        "{e:?}"
    );
    let e = failure(reverse(&db, new_id(), LATER).await);
    assert!(matches!(e, PostError::OriginalNotFound), "{e:?}");
}

// trace: KEPUTUSAN-706 (pembalik konkuren berkunci sama)
#[tokio::test]
async fn concurrent_reversals_write_one() {
    let db = app().await;
    let a = accounts(&db).await;
    let entry = id(post(&db, &draft(&a, new_id(), 5_000, AT)).await);
    let (x, y) = tokio::join!(reverse(&db, entry, LATER), reverse(&db, entry, LATER));
    let (x, y) = (id(x), id(y));
    assert_eq!(x, y);
    assert_eq!(counts(&db, &format!("reversal:{entry}")).await, (1, 2));
}

// trace: DD A13.2 uqp satu pembalik per jurnal, PostError::AlreadyReversed
#[tokio::test]
async fn reversal_written_around_the_crate_blocks_a_second_one() {
    let db = app().await;
    let a = accounts(&db).await;
    let entry = id(post(&db, &draft(&a, new_id(), 5_000, AT)).await);
    // Pembalik dengan kunci lain hanya dapat ditulis di luar crate (SQL test sebagai pemilik baris).
    let other = new_id();
    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, \
         total_debit_idr, total_credit_idr, idempotency_key) VALUES ($1, 'reversal', $2, $3, 'x', 5000, 5000, $4)",
    )
    .bind(other)
    .bind(entry)
    .bind(LATER)
    .bind(format!("uji:{other}"))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (no, account, side) in [(1_i16, a.funds, "credit"), (2, a.share, "debit")] {
        sqlx::query(
            "INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, \
             occurred_at) VALUES ($1, $2, $3, $4, $5, 5000, $6)",
        )
        .bind(new_id())
        .bind(other)
        .bind(no)
        .bind(account)
        .bind(side)
        .bind(LATER)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let e = failure(reverse(&db, entry, LATER).await);
    assert!(matches!(e, PostError::AlreadyReversed), "{e:?}");
}

// trace: ADR-004 (pembalik hanya lewat reverse_entry)
#[tokio::test]
async fn reversal_draft_cannot_bypass_reverse_entry() {
    let db = app().await;
    let a = accounts(&db).await;
    let d = draft(&a, new_id(), 5_000, AT);
    let fake = PostedEntry {
        id: new_id(),
        kind: d.kind(),
        occurred_at: AT,
        total: d.total(),
        lines: d.lines().to_vec(),
    };
    let forged = reversal_of(&fake, AT, "Uji").unwrap();
    let e = failure(post(&db, &forged).await);
    assert!(matches!(e, PostError::ReversalNotAllowedHere), "{e:?}");
}

// trace: ADR-009 butir 2 (transaksi pemanggil gagal = tidak ada jurnal)
#[tokio::test]
async fn caller_rollback_after_posting_leaves_no_journal() {
    let db = app().await;
    let a = accounts(&db).await;
    let d = draft(&a, new_id(), 5_000, AT);
    let mut tx = db.begin().await.unwrap();
    let posted = post_entry(&mut tx, &ctx(), &d).await.unwrap();
    assert!(matches!(posted, Posting::Posted { .. }));
    tx.rollback().await.unwrap();
    assert_eq!(counts(&db, d.idempotency_key().as_str()).await, (0, 0));
}
