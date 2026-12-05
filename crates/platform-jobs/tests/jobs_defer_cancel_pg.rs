//! A32-T13b: penundaan job tanpa menghabiskan percobaan ([`platform_jobs::defer`]) dan pembatalan job antre
//! berdasarkan kunci deduplikasi ([`platform_jobs::cancel_queued`], review kode A32-T13a R9). PostgreSQL 18
//! sekali pakai dari `scripts/db-ephemeral.sh`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use foundation::{Clock, new_id};
use platform_jobs::{
    BatchReport, ClaimRequest, DedupeKey, ErrorCode, JobOutcome, LeaseOutcome, NewJob,
    RetryOutcome, WorkerId, cancel_queued, claim, complete, defer, enqueue, fail, retry_or_fail,
    run_batch,
};
use time::Duration;

#[tokio::test]
async fn deferred_job_returns_to_queue_without_consuming_an_attempt() {
    let pool = app_pool().await;
    let jt = unique_type("defer");
    let clock = clock();
    let id = enqueue_at(&pool, &jt, clock.now(), 1).await;
    let cfg = config(&jt, 10);
    for round in 1..=3_i64 {
        let later = clock.now() + Duration::hours(1);
        let p = pool.clone();
        let c = &clock;
        let r = run_batch(&pool, &cfg, &clock, |job| {
            let p = p.clone();
            async move { JobOutcome::Deferred(defer(&p, job.lease(), later, c).await.unwrap()) }
        })
        .await
        .unwrap();
        assert_eq!(
            r,
            BatchReport {
                claimed: 1,
                requeued: 1,
                ..BatchReport::default()
            },
            "putaran {round}"
        );
        let row = job_row(&pool, id).await;
        assert_eq!(row.status, "queued");
        assert_eq!(row.attempt_count, 0, "percobaan tidak dihabiskan");
        assert_eq!(row.run_at, later);
        assert_eq!(row.locked_by, None);
        assert_eq!(row.locked_until, None);
        // Sebelum run_at, job tidak diambil.
        let none = run_batch(&pool, &cfg, &clock, |_job| async { JobOutcome::Succeeded })
            .await
            .unwrap();
        assert_eq!(none.claimed, 0);
        clock.advance(Duration::hours(1));
    }
    // max_attempts = 1 masih utuh: job diambil lagi dan dapat selesai.
    let r = run_batch(&pool, &cfg, &clock, |_job| async { JobOutcome::Succeeded })
        .await
        .unwrap();
    assert_eq!(r.succeeded, 1);
    assert_eq!(job_row(&pool, id).await.status, "succeeded");
}

#[tokio::test]
async fn defer_rejects_past_run_at_and_is_fenced_by_the_lease() {
    let pool = app_pool().await;
    let jt = unique_type("defer_fence");
    let clock = clock();
    let id = enqueue_at(&pool, &jt, clock.now(), 3).await;
    let cfg = config(&jt, 10);
    let p = pool.clone();
    let c = &clock;
    run_batch(&pool, &cfg, &clock, |job| {
        let p = p.clone();
        async move {
            // run_at sekarang atau lampau = galat konfigurasi (mencegah putaran tanpa jeda).
            assert!(defer(&p, job.lease(), c.now(), c).await.is_err());
            // Sewa diambil alih: defer tidak mengubah apa pun.
            sqlx::query("UPDATE app.job SET locked_by = 'pekerja-lain' WHERE id = $1")
                .bind(job.id().as_uuid())
                .execute(&p)
                .await
                .unwrap();
            let out = defer(&p, job.lease(), c.now() + Duration::minutes(5), c)
                .await
                .unwrap();
            assert_eq!(out, LeaseOutcome::LeaseLost);
            JobOutcome::Deferred(out)
        }
    })
    .await
    .unwrap();
    let row = job_row(&pool, id).await;
    assert_eq!(row.status, "running");
    assert_eq!(row.attempt_count, 1);
}

#[tokio::test]
async fn cancel_queued_cancels_only_queued_jobs_with_the_key() {
    let pool = app_pool().await;
    let jt = unique_type("cancel");
    let clock = clock();
    let entity = new_id();
    let key = DedupeKey::for_entity("uji_batal", entity).unwrap();
    let other = DedupeKey::for_entity("uji_batal", new_id()).unwrap();
    for k in [&key, &other] {
        let job = NewJob::new(jt.clone(), payload(entity), clock.now(), attempts(3))
            .dedupe_key(k.clone());
        enqueue(&pool, &job).await.unwrap();
    }
    assert_eq!(cancel_queued(&pool, &key, &clock).await.unwrap(), 1);
    assert_eq!(count_by_status(&pool, &jt, "cancelled").await, 1);
    assert_eq!(count_by_status(&pool, &jt, "queued").await, 1);
    // Kedua kali: tidak ada lagi yang antre dengan kunci itu.
    assert_eq!(cancel_queued(&pool, &key, &clock).await.unwrap(), 0);
    // Job yang sedang berjalan tidak disentuh.
    let cfg = config(&jt, 10);
    let p = pool.clone();
    let c = &clock;
    let running_key = other.clone();
    run_batch(&pool, &cfg, &clock, |_job| {
        let p = p.clone();
        let k = running_key.clone();
        async move {
            assert_eq!(cancel_queued(&p, &k, c).await.unwrap(), 0);
            JobOutcome::Succeeded
        }
    })
    .await
    .unwrap();
    assert_eq!(count_by_status(&pool, &jt, "succeeded").await, 1);
    assert_eq!(count_by_status(&pool, &jt, "cancelled").await, 1);
}

/// TD-248 (review DBA 16e605c butir 3): `defer` mengembalikan `attempt_count`, sehingga sesudah job diambil ulang
/// oleh pekerja yang sama, `(id, locked_by, attempt_count)` sewa lama sama dengan sewa baru. Pagar sewa juga memuat
/// `locked_until`, jadi sewa lama tidak dapat lagi menyelesaikan, menggagalkan, menjadwal ulang, atau menunda job.
#[tokio::test]
async fn stale_lease_after_defer_and_reclaim_is_lost() {
    let pool = app_pool().await;
    let jt = unique_type("defer_reclaim");
    let clock = clock();
    let id = enqueue_at(&pool, &jt, clock.now(), 3).await;
    let worker = WorkerId::new("worker").unwrap();
    let req = ClaimRequest {
        worker: &worker,
        job_types: std::slice::from_ref(&jt),
        limit: 1,
        lease: Duration::minutes(5),
    };
    let first = claim(&pool, &req, &clock).await.unwrap().remove(0);
    let old = first.lease().clone();
    assert_eq!(
        defer(&pool, &old, clock.now() + Duration::minutes(1), &clock)
            .await
            .unwrap(),
        LeaseOutcome::Applied
    );
    clock.advance(Duration::minutes(1));
    let second = claim(&pool, &req, &clock).await.unwrap().remove(0);
    let new = second.lease().clone();
    assert_eq!(new.job_id(), old.job_id());
    assert_eq!(
        new.attempt(),
        old.attempt(),
        "attempt sama: pagar lama tidak cukup"
    );

    let code = ErrorCode::new("uji_galat").unwrap();
    assert_eq!(
        complete(&pool, &old, &clock).await.unwrap(),
        LeaseOutcome::LeaseLost
    );
    assert_eq!(
        fail(&pool, &old, &code, &clock).await.unwrap(),
        LeaseOutcome::LeaseLost
    );
    assert_eq!(
        retry_or_fail(&pool, &old, &code, &backoff(), &clock)
            .await
            .unwrap(),
        RetryOutcome::LeaseLost
    );
    assert_eq!(
        defer(&pool, &old, clock.now() + Duration::minutes(1), &clock)
            .await
            .unwrap(),
        LeaseOutcome::LeaseLost
    );
    let row = job_row(&pool, id).await;
    assert_eq!(row.status, "running", "sewa baru tidak terganggu");
    assert_eq!(row.attempt_count, 1);
    assert_eq!(
        complete(&pool, &new, &clock).await.unwrap(),
        LeaseOutcome::Applied
    );
    assert_eq!(job_row(&pool, id).await.status, "succeeded");
}
