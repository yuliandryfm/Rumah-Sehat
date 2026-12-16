//! Job pemroses notifikasi payment gateway (CR-057 Paket 2C; ADR-033 butir 10, ADR-036 butir 7; TD-127) di atas
//! PostgreSQL efemeral (`bash scripts/db-ephemeral.sh cargo test ...`) dengan role runtime `rs_api`. Notifikasi
//! dimasukkan lewat use case sungguhan (verifikator DOKU dengan Secret Key sintetis); DOKU diganti tiruan
//! [`PaymentGateway`] yang mencatat cek status, dan penerima kanal diganti tiruan yang mencatat konfirmasi.
//!
//! Skenario: pembayaran korporat terkonfirmasi hanya sesudah cek status `SUCCESS` dengan nominal sama; nominal beda,
//! status `FAILED`/`EXPIRED`/`REFUNDED` tidak pernah sampai ke penerima; status belum final dan DOKU tidak
//! terjangkau dicoba ulang; referensi `KP-` yang formatnya salah tidak memanggil DOKU; referensi pasien tetap tanpa
//! efek (penerima pasien belum dibangun); notifikasi ganda (Request-Id berbeda) sampai dua kali dan penerima
//! idempoten; job antre diproses pekerja sampai `succeeded` atau `failed` dengan kode.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod files;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::{HmacSha256Key, sha256};
use foundation::{FixedClock, Idr, Sensitive, Uuid, new_id};
use platform_jobs::{Backoff, WorkerConfig, WorkerId};
use rs_backend::modules::payment::api::{
    ConfirmedPayment, CreatePayment, CreatedPayment, DokuNotificationConfig,
    DokuNotificationVerifier, FreshnessWindow, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationHeaders, NotificationProcessor,
    NotificationRequest, PaymentConfirmationSink, PaymentGateway, ProcessOutcome, SinkFuture,
    SinkOutcome, ingest_notification, notification_job_types,
};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;

const NOW: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);
const CLIENT: &str = "MCH-0001-10791114622547";
const SECRET: &str = "SK-sintetis-uji-job-notifikasi";
const PATH: &str = "/webhook/doku/payment-notifications";

/// Jawaban cek status tiruan: status dan nominal, atau galat transport.
type StatusAnswer = Result<(GatewayPaymentStatus, Option<i64>), GatewayError>;

/// Tiruan DOKU: jawaban cek status per referensi; selain itu `PENDING`.
#[derive(Default)]
struct FakeDoku {
    answers: Mutex<HashMap<String, StatusAnswer>>,
    asked: Mutex<Vec<String>>,
}

impl FakeDoku {
    fn answer(&self, r: &str, a: StatusAnswer) {
        self.answers.lock().unwrap().insert(r.to_owned(), a);
    }

    fn asked_for(&self, r: &str) -> usize {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|x| *x == r)
            .count()
    }
}

impl PaymentGateway for FakeDoku {
    fn provider(&self) -> &'static str {
        "doku"
    }

    fn create_payment<'a>(&'a self, _r: &'a CreatePayment) -> GatewayFuture<'a, CreatedPayment> {
        Box::pin(async { Err(GatewayError::Unsupported) })
    }

    fn cancel_payment<'a>(&'a self, _r: &'a GatewayOrderRef) -> GatewayFuture<'a, ()> {
        Box::pin(async { Err(GatewayError::Unsupported) })
    }

    fn payment_status<'a>(
        &'a self,
        payment_ref: &'a GatewayOrderRef,
    ) -> GatewayFuture<'a, GatewayStatusReport> {
        self.asked
            .lock()
            .unwrap()
            .push(payment_ref.as_str().to_owned());
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get(payment_ref.as_str())
            .copied()
            .unwrap_or(Ok((GatewayPaymentStatus::Pending, None)));
        let r = payment_ref.clone();
        Box::pin(async move {
            let (status, amount) = answer?;
            Ok(GatewayStatusReport {
                payment_ref: r,
                status,
                amount: amount.map(Idr::new),
                transaction_ref: Some("15022aab-444f-4b04-afa8-ddfce89432ec".into()),
            })
        })
    }
}

/// Tiruan penerima kanal yang idempoten per referensi.
#[derive(Default)]
struct RecordingSink {
    seen: Mutex<Vec<ConfirmedPayment>>,
    applied: Mutex<HashSet<String>>,
}

impl RecordingSink {
    fn count_for(&self, r: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.payment_ref().as_str() == r)
            .count()
    }
}

impl PaymentConfirmationSink for RecordingSink {
    fn confirm<'a>(&'a self, payment: &'a ConfirmedPayment) -> SinkFuture<'a> {
        self.seen.lock().unwrap().push(payment.clone());
        let fresh = self
            .applied
            .lock()
            .unwrap()
            .insert(payment.payment_ref().as_str().to_owned());
        Box::pin(async move {
            Ok(if fresh {
                SinkOutcome::Applied
            } else {
                SinkOutcome::AlreadyApplied
            })
        })
    }
}

struct World {
    db: PgPool,
    doku: Arc<FakeDoku>,
    corporate: Arc<RecordingSink>,
    processor: NotificationProcessor,
}

async fn world() -> World {
    let db = files::app_pool().await;
    let doku = Arc::new(FakeDoku::default());
    let corporate = Arc::new(RecordingSink::default());
    let processor =
        NotificationProcessor::new(db.clone(), Arc::clone(&doku) as Arc<dyn PaymentGateway>)
            .with_corporate_sink(Arc::clone(&corporate) as Arc<dyn PaymentConfirmationSink>);
    World {
        db,
        doku,
        corporate,
        processor,
    }
}

fn random_suffix() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

fn corporate_ref() -> String {
    format!("KP-270110-{}", random_suffix())
}

fn body(invoice: &str, amount: i64, status: &str) -> String {
    format!(
        r#"{{"transaction":{{"status":"{status}","date":"2027-01-10T02:58:00Z"}},
            "order":{{"invoice_number":"{invoice}","amount":{amount}}},"service":{{"id":"QRIS"}}}}"#
    )
}

fn sign(request_id: &str, ts: &str, body: &[u8]) -> String {
    let digest = STANDARD.encode(sha256(body));
    let component = format!(
        "Client-Id:{CLIENT}\nRequest-Id:{request_id}\nRequest-Timestamp:{ts}\nRequest-Target:{PATH}\nDigest:{digest}"
    );
    let key = HmacSha256Key::for_external_secret(SECRET.as_bytes()).unwrap();
    format!(
        "HMACSHA256={}",
        STANDARD.encode(key.sign(component.as_bytes()))
    )
}

/// Memasukkan satu notifikasi sah lewat use case; mengembalikan ID barisnya.
async fn notify(db: &PgPool, invoice: &str, amount: i64, status: &str) -> Uuid {
    let verifier = DokuNotificationVerifier::new(DokuNotificationConfig {
        client_id: CLIENT.into(),
        secret_key: Sensitive::new(SECRET.into()),
        notification_path: PATH.into(),
        freshness: FreshnessWindow::default(),
    })
    .unwrap();
    let rid = format!("req-{}", new_id());
    let ts = (NOW - time::Duration::seconds(30))
        .format(&Rfc3339)
        .unwrap();
    let b = body(invoice, amount, status);
    let headers = NotificationHeaders {
        client_id: Some(CLIENT.into()),
        request_id: Some(rid.clone()),
        request_timestamp: Some(ts.clone()),
        signature: Some(Sensitive::new(sign(&rid, &ts, b.as_bytes()))),
    };
    ingest_notification(
        db,
        &verifier,
        &FixedClock::new(NOW),
        PATH,
        NotificationRequest {
            headers: &headers,
            body: b.as_bytes(),
        },
    )
    .await
    .unwrap()
    .notification_id
}

// trace: ADR-033 butir 10, ADR-036 butir 7 (notifikasi sah + cek status cocok + nominal sama)
#[tokio::test]
async fn corporate_payment_is_confirmed_only_after_matching_status_check() {
    let w = world().await;
    let invoice = corporate_ref();
    w.doku
        .answer(&invoice, Ok((GatewayPaymentStatus::Paid, Some(1_050_000))));
    let id = notify(&w.db, &invoice, 1_050_000, "SUCCESS").await;
    assert_eq!(
        w.processor.process(id).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(w.doku.asked_for(&invoice), 1);
    let seen = w.corporate.seen.lock().unwrap().clone();
    let c = seen
        .iter()
        .find(|c| c.payment_ref().as_str() == invoice)
        .unwrap();
    assert_eq!(c.amount(), Idr::new(1_050_000));
    assert_eq!(c.notification_id(), Some(id));
    assert_eq!(c.provider(), "doku");
}

// trace: ADR-036 butir 7 (nominal berbeda tidak pernah melunasi), TD-127 G1
#[tokio::test]
async fn amount_differing_from_status_check_never_reaches_the_sink() {
    let w = world().await;
    for answer in [Some(1_049_999), Some(1_050_001), None] {
        let invoice = corporate_ref();
        w.doku
            .answer(&invoice, Ok((GatewayPaymentStatus::Paid, answer)));
        let id = notify(&w.db, &invoice, 1_050_000, "SUCCESS").await;
        assert_eq!(
            w.processor.process(id).await,
            ProcessOutcome::Rejected("status_check_amount_mismatch"),
            "{answer:?}"
        );
        assert_eq!(w.corporate.count_for(&invoice), 0);
    }
}

// trace: ADR-033 butir 10 (status DOKU tidak cocok: notifikasi saja tidak pernah mengonfirmasi)
#[tokio::test]
async fn status_that_contradicts_the_notification_is_rejected_without_effect() {
    let w = world().await;
    for status in [
        GatewayPaymentStatus::Failed,
        GatewayPaymentStatus::Expired,
        GatewayPaymentStatus::Refunded,
        GatewayPaymentStatus::Cancelled,
    ] {
        let invoice = corporate_ref();
        w.doku.answer(&invoice, Ok((status, Some(1_050_000))));
        let id = notify(&w.db, &invoice, 1_050_000, "SUCCESS").await;
        assert_eq!(
            w.processor.process(id).await,
            ProcessOutcome::Rejected("status_check_not_paid"),
            "{status:?}"
        );
        assert_eq!(w.corporate.count_for(&invoice), 0);
    }
}

// trace: ADR-033 butir 10 (DOKU tidak terjangkau atau belum final: tidak pernah lunas, coba lagi)
#[tokio::test]
async fn pending_or_unreachable_doku_is_retried_later() {
    let w = world().await;
    for answer in [
        Ok((GatewayPaymentStatus::Pending, Some(1_050_000))),
        Ok((GatewayPaymentStatus::Unknown, Some(1_050_000))),
        Err(GatewayError::Timeout),
        Err(GatewayError::Unavailable),
        Err(GatewayError::InvalidResponse),
    ] {
        let invoice = corporate_ref();
        w.doku.answer(&invoice, answer);
        let id = notify(&w.db, &invoice, 1_050_000, "SUCCESS").await;
        assert!(
            matches!(w.processor.process(id).await, ProcessOutcome::RetryLater(_)),
            "{answer:?}"
        );
        assert_eq!(w.corporate.count_for(&invoice), 0);
    }
}

// trace: ADR-036 butir 7 (referensi tidak dikenal disimpan sebagai bukti saja)
#[tokio::test]
async fn malformed_corporate_reference_is_evidence_only_without_asking_doku() {
    let w = world().await;
    for invoice in ["KP-270110-5M8RT", "KP-2701X0-5M8RTQ", "KP-270110-5M8RTI"] {
        let id = notify(&w.db, invoice, 1_050_000, "SUCCESS").await;
        assert_eq!(
            w.processor.process(id).await,
            ProcessOutcome::UnknownReference
        );
        assert_eq!(w.doku.asked_for(invoice), 0, "{invoice}");
    }
}

// trace: CR-057 Paket 2C (perilaku pembayaran pasien tidak berubah: penerima pasien belum dibangun)
#[tokio::test]
async fn patient_reference_goes_to_the_patient_channel_without_effect() {
    let w = world().await;
    let invoice = format!("RS-270110-{}", random_suffix());
    w.doku
        .answer(&invoice, Ok((GatewayPaymentStatus::Paid, Some(150_000))));
    let id = notify(&w.db, &invoice, 150_000, "SUCCESS").await;
    assert_eq!(
        w.processor.process(id).await,
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::NotAvailable
        }
    );
    assert_eq!(w.corporate.count_for(&invoice), 0);
}

// trace: CR-057 Paket 2C (stub korporat sampai Paket 3)
#[tokio::test]
async fn corporate_channel_without_sink_has_no_effect() {
    let db = files::app_pool().await;
    let doku = Arc::new(FakeDoku::default());
    let processor =
        NotificationProcessor::new(db.clone(), Arc::clone(&doku) as Arc<dyn PaymentGateway>);
    let invoice = corporate_ref();
    doku.answer(&invoice, Ok((GatewayPaymentStatus::Paid, Some(9_000))));
    let id = notify(&db, &invoice, 9_000, "SUCCESS").await;
    assert_eq!(
        processor.process(id).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::NotAvailable
        }
    );
}

// trace: US-802 AC2, SRC-1120 (FAILED Checkout tidak dinilai)
#[tokio::test]
async fn failed_notification_is_evidence_only_and_doku_is_not_asked() {
    let w = world().await;
    let invoice = corporate_ref();
    let id = notify(&w.db, &invoice, 1_050_000, "FAILED").await;
    assert_eq!(w.processor.process(id).await, ProcessOutcome::EvidenceOnly);
    assert_eq!(w.doku.asked_for(&invoice), 0);
    assert_eq!(
        w.processor.process(new_id()).await,
        ProcessOutcome::Rejected("notification_missing")
    );
}

// trace: SRC-1120 (notifikasi dapat datang lebih dari sekali dengan Request-Id berbeda; penerima idempoten)
#[tokio::test]
async fn double_notification_for_one_payment_is_applied_once() {
    let w = world().await;
    let invoice = corporate_ref();
    w.doku
        .answer(&invoice, Ok((GatewayPaymentStatus::Paid, Some(500_000))));
    let a = notify(&w.db, &invoice, 500_000, "SUCCESS").await;
    let b = notify(&w.db, &invoice, 500_000, "SUCCESS").await;
    assert_ne!(a, b);
    assert_eq!(
        w.processor.process(a).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.processor.process(b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::AlreadyApplied
        }
    );
    assert_eq!(w.doku.asked_for(&invoice), 2);
}

async fn job_state(db: &PgPool, id: Uuid) -> (String, Option<String>) {
    sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT status, last_error FROM app.job WHERE dedupe_key = $1",
    )
    .bind(format!("payment_notification:{}", id.hyphenated()))
    .fetch_one(db)
    .await
    .unwrap()
}

fn worker() -> WorkerConfig {
    WorkerConfig::new(
        WorkerId::new("payment_notification_test").unwrap(),
        notification_job_types().unwrap(),
        100,
        time::Duration::minutes(5),
        Backoff::new(time::Duration::seconds(5), time::Duration::minutes(10)).unwrap(),
    )
    .unwrap()
}

// trace: CR-057 Paket 2C (job antre diproses pekerja; dibantah = failed dengan kode; tidak sebelum 60 detik)
#[tokio::test]
async fn queued_jobs_run_after_the_delay_and_end_succeeded_or_failed() {
    let w = world().await;
    let ok_invoice = corporate_ref();
    let bad_invoice = corporate_ref();
    w.doku
        .answer(&ok_invoice, Ok((GatewayPaymentStatus::Paid, Some(77_000))));
    w.doku
        .answer(&bad_invoice, Ok((GatewayPaymentStatus::Paid, Some(1))));
    let ok = notify(&w.db, &ok_invoice, 77_000, "SUCCESS").await;
    let bad = notify(&w.db, &bad_invoice, 77_000, "SUCCESS").await;
    assert_eq!(job_state(&w.db, ok).await.0, "queued");

    // Sebelum 60 detik, job belum diambil dan DOKU belum ditanya.
    w.processor
        .run_batch(
            &worker(),
            &FixedClock::new(NOW + time::Duration::seconds(30)),
        )
        .await
        .unwrap();
    assert_eq!(w.doku.asked_for(&ok_invoice), 0);
    assert_eq!(job_state(&w.db, ok).await.0, "queued");

    w.processor
        .run_batch(
            &worker(),
            &FixedClock::new(NOW + time::Duration::seconds(61)),
        )
        .await
        .unwrap();
    assert_eq!(job_state(&w.db, ok).await, ("succeeded".to_owned(), None));
    assert_eq!(w.corporate.count_for(&ok_invoice), 1);
    assert_eq!(
        job_state(&w.db, bad).await,
        (
            "failed".to_owned(),
            Some("status_check_amount_mismatch".to_owned())
        )
    );
    assert_eq!(w.corporate.count_for(&bad_invoice), 0);
}
