//! DOKU tiruan untuk demo (KEPUTUSAN-1773, CR-057 Paket 3): pembayaran invoice korporat memakai simulasi dulu, belum
//! integrasi langsung. Adaptor ini mengimplementasikan port yang sama dengan DOKU Checkout ([`PaymentGateway`],
//! ADR-015 butir 2), sehingga use case pembayaran tidak tahu sedang memakai simulasi.
//!
//! Batas keamanan:
//! - Dipilih hanya lewat konfigurasi eksplisit (`CORPORATE_PAYMENT_GATEWAY=simulation`); konfigurasi itu ditolak saat
//!   start di `DEPLOY_ENV=production` (`config.rs`). Kode penyedia `doku_simulation` tersimpan di setiap percobaan
//!   (`b2b_payment_attempt.gateway_provider`), sehingga baris simulasi selalu dapat dibedakan.
//! - Notifikasi simulasi melewati jalur yang sama dengan notifikasi DOKU asli: badan berformat notifikasi DOKU,
//!   ditandatangani HMAC-SHA256 dengan komponen `[SRC-1122]`, lalu diverifikasi [`DokuNotificationVerifier`] dan
//!   disimpan lewat use case penerimaan yang sama (`service::ingest_notification`). Kunci penandatangan dibuat acak
//!   saat proses start, hanya ada di memori proses, dan hanya dipakai verifikator milik simulasi; verifikator rute
//!   webhook asli (Secret Key dari OpenBao) tidak berubah dan tidak pernah menerima kunci ini.
//! - Cek status ([`PaymentGateway::payment_status`]) dibaca dari notifikasi simulasi terakhir untuk referensi itu
//!   (`Request-Id` berawalan [`REQUEST_ID_PREFIX`]): itulah "catatan sisi DOKU" tiruan. Tanpa notifikasi = `Pending`.
//!   Karena dibaca dari database, proses `api` dan `worker` melihat jawaban yang sama.
//! - URL halaman bayar tiruan = `<halaman simulasi>/<referensi KP->`; halaman itu (web korporat) berlabel SIMULASI.

use super::doku::{
    DokuConfigError, DokuNotificationConfig, DokuNotificationVerifier, FreshnessWindow, PROVIDER,
};
use super::error::PaymentError;
use super::gateway::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayPaymentStatus,
    GatewayStatusReport, InvalidPaymentRequest, MAX_ORDER_AMOUNT_IDR, NotificationHeaders,
    NotificationRequest, PaymentGateway, PaymentInstruction,
};
use super::http::DOKU_NOTIFICATION_ROUTE;
use super::reference::GatewayOrderRef;
use super::repo;
use super::service::{self, Ingested};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::{HmacSha256Key, fill_random, sha256};
use foundation::{Clock, Idr, Sensitive, new_id};
use serde_json::json;
use sqlx::PgPool;
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Kode penyedia simulasi (`b2b_payment_attempt.gateway_provider`, CHECK `ck_b2b_pay_attempt_gateway_provider`).
pub const SIMULATION_PROVIDER: &str = "doku_simulation";
/// Awalan `Request-Id` notifikasi simulasi (`gateway_event_id` = `doku:SIM-<uuid>`).
pub const REQUEST_ID_PREFIX: &str = "SIM-";
/// `Client-Id` tiruan (bukan merchant DOKU).
const CLIENT_ID: &str = "SIMULASI-RUANG-SEHAT";
/// Rute untuk security log notifikasi simulasi (bukan rute HTTP publik).
const SIMULATION_ROUTE: &str = "simulation:doku_payment_notification";
/// Batas baris pembagian dana, sama dengan bawaan adaptor Checkout `[SRC-1946]`.
const MAX_SETTLEMENT_LINES: usize = 8;

/// Hasil pembayaran yang dipilih pengguna demo di halaman bayar tiruan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimulatedOutcome {
    /// Pembayaran berhasil (`transaction.status` `SUCCESS`).
    Paid,
    /// Pembayaran gagal (`FAILED`).
    Failed,
    /// Instruksi kedaluwarsa (`EXPIRED`).
    Expired,
}

impl SimulatedOutcome {
    /// Nilai `transaction.status` notifikasi DOKU tiruan.
    const fn doku_status(self) -> &'static str {
        match self {
            Self::Paid => "SUCCESS",
            Self::Failed => "FAILED",
            Self::Expired => "EXPIRED",
        }
    }
}

/// Konfigurasi simulasi tidak valid (pesan statis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DokuSimulationError {
    /// URL halaman bayar tiruan bukan URL http(s) absolut tanpa query atau fragmen.
    PageUrl,
    /// Kunci acak tidak dapat dibuat.
    Random,
    /// Verifikator tidak dapat dirakit.
    Verifier(DokuConfigError),
}

impl fmt::Display for DokuSimulationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PageUrl => "URL halaman bayar simulasi tidak valid",
            Self::Random => "kunci simulasi tidak dapat dibuat",
            Self::Verifier(_) => "verifikator notifikasi simulasi tidak valid",
        })
    }
}

/// Memvalidasi URL halaman bayar tiruan: `http://` atau `https://`, tanpa spasi, query, atau fragmen.
pub fn valid_page_url(raw: &str) -> bool {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"));
    rest.is_some_and(|r| {
        !r.is_empty()
            && !r.starts_with('/')
            && r.bytes().all(|b| b.is_ascii_graphic())
            && !r.contains('?')
            && !r.contains('#')
    })
}

/// DOKU tiruan. Lihat dokumentasi modul.
pub struct DokuSimulation {
    pool: PgPool,
    key: HmacSha256Key,
    verifier: DokuNotificationVerifier,
    page_url: String,
}

impl fmt::Debug for DokuSimulation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DokuSimulation")
            .field("page_url", &self.page_url)
            .finish_non_exhaustive()
    }
}

impl DokuSimulation {
    /// Merakit simulasi dengan kunci penandatangan acak 32 byte per proses.
    pub fn new(pool: PgPool, page_url: &str) -> Result<Self, DokuSimulationError> {
        if !valid_page_url(page_url) {
            return Err(DokuSimulationError::PageUrl);
        }
        let mut raw = [0u8; 32];
        fill_random(&mut raw).map_err(|_| DokuSimulationError::Random)?;
        let secret = STANDARD.encode(raw);
        let key = HmacSha256Key::for_external_secret(secret.as_bytes())
            .map_err(|_| DokuSimulationError::Random)?;
        let verifier = DokuNotificationVerifier::new(DokuNotificationConfig {
            client_id: CLIENT_ID.to_owned(),
            secret_key: Sensitive::new(secret),
            notification_path: DOKU_NOTIFICATION_ROUTE.to_owned(),
            freshness: FreshnessWindow::default(),
        })
        .map_err(DokuSimulationError::Verifier)?;
        Ok(Self {
            pool,
            key,
            verifier,
            page_url: page_url.trim_end_matches('/').to_owned(),
        })
    }

    /// Notifikasi DOKU tiruan bertanda tangan (header dan badan) untuk `payment_ref` pada instan `now`.
    fn signed_notification(
        &self,
        now: OffsetDateTime,
        payment_ref: &GatewayOrderRef,
        amount: Idr,
        outcome: SimulatedOutcome,
    ) -> Result<(NotificationHeaders, Vec<u8>), PaymentError> {
        let at = now
            .replace_nanosecond(0)
            .unwrap_or(now)
            .format(&Rfc3339)
            .map_err(|_| PaymentError::Database)?;
        let body = json!({
            "order": {"invoice_number": payment_ref.as_str(), "amount": amount.get()},
            "transaction": {"type": "SALE", "status": outcome.doku_status(), "date": at},
            "service": {"id": "SIMULATION"},
        })
        .to_string()
        .into_bytes();
        let request_id = format!("{REQUEST_ID_PREFIX}{}", new_id().hyphenated());
        let digest = STANDARD.encode(sha256(&body));
        let component = format!(
            "Client-Id:{CLIENT_ID}\nRequest-Id:{request_id}\nRequest-Timestamp:{at}\nRequest-Target:{DOKU_NOTIFICATION_ROUTE}\nDigest:{digest}"
        );
        let signature = format!(
            "HMACSHA256={}",
            STANDARD.encode(self.key.sign(component.as_bytes()))
        );
        let headers = NotificationHeaders {
            client_id: Some(CLIENT_ID.to_owned()),
            request_id: Some(request_id),
            request_timestamp: Some(at),
            signature: Some(Sensitive::new(signature)),
        };
        Ok((headers, body))
    }

    /// Mengirim notifikasi DOKU tiruan untuk `payment_ref` lewat jalur penerimaan notifikasi yang sama dengan rute
    /// webhook (verifikasi HMAC, penyimpanan idempoten, job pemroses untuk pembayaran berhasil).
    pub async fn notify(
        &self,
        clock: &dyn Clock,
        payment_ref: &GatewayOrderRef,
        amount: Idr,
        outcome: SimulatedOutcome,
    ) -> Result<Ingested, PaymentError> {
        let (headers, body) =
            self.signed_notification(clock.now(), payment_ref, amount, outcome)?;
        service::ingest_notification(
            &self.pool,
            &self.verifier,
            clock,
            SIMULATION_ROUTE,
            NotificationRequest {
                headers: &headers,
                body: &body,
            },
        )
        .await
    }

    /// Validasi struktural sama dengan adaptor Checkout (nominal, baris split muat dalam nominal).
    fn validate(r: &CreatePayment) -> Result<(), InvalidPaymentRequest> {
        if !(1..=MAX_ORDER_AMOUNT_IDR).contains(&r.amount.get()) {
            return Err(InvalidPaymentRequest::Amount);
        }
        if r.settlement.len() > MAX_SETTLEMENT_LINES {
            return Err(InvalidPaymentRequest::SettlementExceeds);
        }
        let total = r
            .settlement
            .iter()
            .try_fold(0_i64, |acc, s| acc.checked_add(s.value().get()))
            .ok_or(InvalidPaymentRequest::SettlementExceeds)?;
        if !r.settlement.is_empty() && total >= r.amount.get() {
            return Err(InvalidPaymentRequest::SettlementExceeds);
        }
        Ok(())
    }

    async fn status(
        &self,
        payment_ref: &GatewayOrderRef,
    ) -> Result<GatewayStatusReport, GatewayError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| GatewayError::Unavailable)?;
        let prefix = format!("{PROVIDER}:{REQUEST_ID_PREFIX}");
        let last = repo::latest_notification_for_ref(&mut conn, payment_ref.as_str(), &prefix)
            .await
            .map_err(|_| GatewayError::Unavailable)?;
        let (status, amount) = match last {
            None => (GatewayPaymentStatus::Pending, None),
            Some(n) => {
                let status = match n.transaction_status.as_deref() {
                    Some("SUCCESS") => GatewayPaymentStatus::Paid,
                    Some("FAILED") => GatewayPaymentStatus::Failed,
                    Some("EXPIRED") => GatewayPaymentStatus::Expired,
                    _ => GatewayPaymentStatus::Unknown,
                };
                (status, n.amount_idr.filter(|a| *a > 0).map(Idr::new))
            }
        };
        Ok(GatewayStatusReport {
            payment_ref: payment_ref.clone(),
            status,
            amount,
            transaction_ref: None,
        })
    }
}

impl PaymentGateway for DokuSimulation {
    fn provider(&self) -> &'static str {
        SIMULATION_PROVIDER
    }

    fn create_payment<'a>(
        &'a self,
        request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment> {
        Box::pin(async move {
            Self::validate(request).map_err(GatewayError::InvalidRequest)?;
            Ok(CreatedPayment {
                gateway_session_ref: format!(
                    "{REQUEST_ID_PREFIX}{}",
                    request.idempotency_key.hyphenated()
                ),
                instruction: PaymentInstruction::RedirectUrl(Sensitive::new(format!(
                    "{}/{}",
                    self.page_url,
                    request.payment_ref.as_str()
                ))),
                expires_at: None,
                replayed: false,
            })
        })
    }

    fn cancel_payment<'a>(&'a self, _payment_ref: &'a GatewayOrderRef) -> GatewayFuture<'a, ()> {
        Box::pin(async { Err(GatewayError::Unsupported) })
    }

    fn payment_status<'a>(
        &'a self,
        payment_ref: &'a GatewayOrderRef,
    ) -> GatewayFuture<'a, GatewayStatusReport> {
        Box::pin(self.status(payment_ref))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: KEPUTUSAN-1773 (halaman bayar tiruan hanya URL absolut tanpa query)
    #[test]
    fn page_url_must_be_absolute_http_without_query() {
        for ok in [
            "http://localhost:3002/tagihan/simulasi-pembayaran",
            "https://korporat.demo.invalid/tagihan/simulasi-pembayaran/",
        ] {
            assert!(valid_page_url(ok), "{ok}");
        }
        for bad in [
            "",
            "/tagihan/simulasi",
            "ftp://x/y",
            "https://",
            "https:///x",
            "https://x/y?a=1",
            "https://x/y#z",
            "https://x/ y",
            "javascript:alert(1)",
        ] {
            assert!(!valid_page_url(bad), "{bad}");
        }
    }

    fn lazy_pool() -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://simulasi@127.0.0.1:9/tidak_dipakai")
            .unwrap()
    }

    // trace: KEPUTUSAN-1773 (notifikasi tiruan lolos verifikator DOKU miliknya sendiri, tetapi kunci acak per proses
    // tidak pernah diterima verifikator rute webhook dengan Secret Key lain; badan yang diubah ditolak)
    #[tokio::test]
    async fn simulated_notifications_verify_only_with_the_simulation_key() {
        use super::super::gateway::NotificationVerifier;
        let sim = DokuSimulation::new(
            lazy_pool(),
            "http://localhost:3002/tagihan/simulasi-pembayaran",
        )
        .unwrap();
        let now = foundation::SystemClock.now();
        let reference = GatewayOrderRef::parse("KP-270310-ABCDEF").unwrap();
        let (headers, body) = sim
            .signed_notification(now, &reference, Idr::new(1_221_000), SimulatedOutcome::Paid)
            .unwrap();
        let ok = sim.verifier.authenticate(
            NotificationRequest {
                headers: &headers,
                body: &body,
            },
            now,
        );
        let ok = ok.unwrap();
        assert!(ok.gateway_event_id.starts_with("doku:SIM-"));
        // Verifikator lain (misalnya rute webhook dengan Secret Key dari OpenBao) menolak.
        let other = DokuSimulation::new(lazy_pool(), "http://localhost:3002/x").unwrap();
        assert!(
            other
                .verifier
                .authenticate(
                    NotificationRequest {
                        headers: &headers,
                        body: &body
                    },
                    now
                )
                .is_err()
        );
        let mut tampered = body.clone();
        if let Some(b) = tampered.iter_mut().find(|b| **b == b'1') {
            *b = b'9';
        }
        assert!(
            sim.verifier
                .authenticate(
                    NotificationRequest {
                        headers: &headers,
                        body: &tampered
                    },
                    now
                )
                .is_err()
        );
        let real = DokuNotificationVerifier::new(DokuNotificationConfig {
            client_id: CLIENT_ID.to_owned(),
            secret_key: Sensitive::new("rahasia-lain-".repeat(3)),
            notification_path: DOKU_NOTIFICATION_ROUTE.to_owned(),
            freshness: FreshnessWindow::default(),
        })
        .unwrap();
        assert!(
            real.authenticate(
                NotificationRequest {
                    headers: &headers,
                    body: &body
                },
                now
            )
            .is_err()
        );
    }

    #[test]
    fn outcomes_map_to_doku_statuses() {
        assert_eq!(SimulatedOutcome::Paid.doku_status(), "SUCCESS");
        assert_eq!(SimulatedOutcome::Failed.doku_status(), "FAILED");
        assert_eq!(SimulatedOutcome::Expired.doku_status(), "EXPIRED");
        assert_eq!(SIMULATION_PROVIDER, "doku_simulation");
    }
}
