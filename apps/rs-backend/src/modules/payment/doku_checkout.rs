//! Adaptor DOKU Checkout: pembuatan pembayaran dan cek status (CR-057 Paket 2B, TD-127; ADR-015 butir 2,
//! ADR-033 butir 10, ADR-036 butir 1, 6). Implementasi [`PaymentGateway`] di atas transport HTTPS yang
//! disuntikkan ([`DokuTransport`]); test memakai tiruan transport dan tidak pernah memanggil DOKU sungguhan.
//!
//! Mekanisme menurut dokumentasi resmi DOKU:
//! - Pembuatan: `POST /checkout/v1/payment` di `api-sandbox.doku.com` (sandbox) atau `api.doku.com` (production);
//!   header `Client-Id`, `Request-Id` ("to protect duplicate request", maks. 128), `Request-Timestamp` (UTC ISO 8601),
//!   `Signature`; `order.amount` Rupiah tanpa desimal maks. 12 digit; `order.invoice_number` maks. 30 bila kanal kartu
//!   aktif; `payment.payment_due_date` dalam menit `[SRC-1124]` `[SRC-1947]`. Jawaban sukses HTTP 200 dengan URL
//!   halaman di `response.payment.url`, `response.payment.token_id`, dan `response.payment.expired_date`
//!   (`yyyyMMddHHmmss`, UTC+7) `[SRC-1957]`.
//! - Idempotensi: kunci = `Request-Id`; permintaan ulang dengan ID dan badan sama mendapat respons yang sama dengan
//!   HTTP 409 `[SRC-1125]`, sehingga 409 dibaca sebagai jawaban ulang ([`CreatedPayment::replayed`]).
//! - `payment.payment_method_types` berisi satu metode terpilih `[SRC-1947]` (ADR-036 butir 6).
//! - Pembagian dana `additional_info.settlement[]` (array objek `bank_account_settlement_id`, `value`, `type` =
//!   `FIX`) `[SRC-1946]` `[SRC-1958]`.
//! - Tanda tangan permintaan keluar: lima komponen yang sama dengan notifikasi `[SRC-1122]`; `Request-Target` = path
//!   API DOKU yang dipanggil, dan `Digest` hanya untuk metode `POST` `[SRC-1959]`; cek status (GET) tanpa `Digest`
//!   `[SRC-1960]`.
//! - Cek status: `GET /orders/v1/status/{order.invoice_number}` `[SRC-1129]`; nilai `transaction.status`: `PENDING`,
//!   `SUCCESS`, `FAILED`, `EXPIRED`, `REFUNDED`, `TIMEOUT`, `REDIRECT` `[SRC-1960]`.
//!
//! `[TIDAK DIKETAHUI]`, dibuat dapat dikonfigurasi atau gagal-tertutup:
//! - tipe JSON `settlement[].value`: tabel parameter menulis `string`, sampel memakai angka `[SRC-1958]`
//!   ([`SettlementValueEncoding`], bawaan mengikuti tabel parameter; dipastikan di sandbox, TD-125);
//! - masa berlaku maksimum per metode (PT-36, PB-26): [`DokuCheckoutConfig::max_due_minutes`];
//! - batas jumlah rekening tujuan 8 `[SRC-1946]` atau 10 `[SRC-1948]` (PT-36): [`DokuCheckoutConfig::max_settlement_lines`];
//! - batas waktu panggilan dan ukuran jawaban DOKU: nilai konfigurasi;
//! - arti `TIMEOUT` dan `REDIRECT` pada cek status: [`GatewayPaymentStatus::Unknown`] (tidak final, tidak dibayar);
//! - jawaban cek status untuk referensi yang tidak dikenal DOKU (HTTP 404 atau lainnya): galat, bukan status;
//! - pembatalan instruksi Checkout lewat API: tidak ditemukan di sumber terdaftar, jadi [`GatewayError::Unsupported`];
//! - field DOKU yang unik per transaksi (TD-125d): `transaction.original_request_id` hanya kandidat.
//!
//! Panggilan tidak pernah di dalam transaksi database (KEPUTUSAN-125). URL halaman pembayaran bertipe `Sensitive`
//! dan tidak masuk log (ADR-036 butir 12).

use super::doku::{PROVIDER, header_value_ok, parse_amount, raw_field, safe_text};
use super::gateway::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayPaymentStatus,
    GatewayStatusReport, InvalidPaymentRequest, MAX_ORDER_AMOUNT_IDR, PaymentGateway,
    PaymentInstruction,
};
use super::json_text::object_members;
use super::reference::GatewayOrderRef;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::{HmacSha256Key, sha256};
use foundation::{Clock, Idr, Sensitive, new_id};
use serde_json::{Value as Json, json};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// Path pembuatan pembayaran Checkout `[SRC-1124]`.
pub const CHECKOUT_PATH: &str = "/checkout/v1/payment";
/// Awalan path cek status `[SRC-1129]`.
pub const STATUS_PATH_PREFIX: &str = "/orders/v1/status/";
/// Batas bawaan ukuran jawaban DOKU yang dibaca (pertahanan; ukuran jawaban DOKU `[TIDAK DIKETAHUI]`).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 64 * 1024;
/// Batas bawaan waktu satu panggilan (KU-08; batas DOKU `[TIDAK DIKETAHUI]`).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// Batas atas konfigurasi batas waktu.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(30);
/// Batas bawaan jumlah baris pembagian dana: 8 per transaksi `[SRC-1946]` (angka 10 di `[SRC-1948]`; PT-36).
pub const DEFAULT_MAX_SETTLEMENT_LINES: usize = 8;
/// Batas bawaan masa berlaku instruksi: bawaan DOKU 60 menit `[SRC-1947]`. Batas maksimum per metode
/// `[TIDAK DIKETAHUI]` (PT-36); nilai lebih besar dipasang lewat konfigurasi setelah diuji di sandbox (TD-125).
pub const DEFAULT_MAX_DUE_MINUTES: u32 = 60;
/// Panjang maksimum URL halaman pembayaran yang diterima (pertahanan).
const MAX_URL_CHARS: usize = 2048;
/// Panjang maksimum `token_id` yang diterima (pertahanan; panjang resmi `[TIDAK DIKETAHUI]`).
const MAX_TOKEN_CHARS: usize = 256;
/// Awalan algoritma header `Signature` `[SRC-1122]`.
const SIGNATURE_PREFIX: &str = "HMACSHA256=";

/// Lingkungan DOKU dengan host tetap (`[SRC-1124]`, `[SRC-1129]`). Host tidak pernah berasal dari data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DokuEnvironment {
    /// `api-sandbox.doku.com`.
    Sandbox,
    /// `api.doku.com`.
    Production,
}

impl DokuEnvironment {
    /// Host API.
    pub const fn host(self) -> &'static str {
        match self {
            Self::Sandbox => "api-sandbox.doku.com",
            Self::Production => "api.doku.com",
        }
    }
}

/// Tipe JSON `additional_info.settlement[].value` (`[TIDAK DIKETAHUI]`, `[SRC-1958]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettlementValueEncoding {
    /// String angka, misalnya `"100000"` (tabel parameter DOKU). Bawaan.
    #[default]
    String,
    /// Angka JSON, misalnya `100000` (sampel DOKU).
    Number,
}

/// Konfigurasi adaptor Checkout. Client-Id dan Secret Key dari OpenBao (ADR-025, TD-129), tidak di repo.
pub struct DokuCheckoutConfig {
    /// `Client-Id` merchant.
    pub client_id: String,
    /// Secret Key.
    pub secret_key: Sensitive<String>,
    /// Batas waktu satu panggilan (1 ms sampai [`MAX_TIMEOUT`]).
    pub timeout: Duration,
    /// Masa berlaku instruksi maksimum yang boleh dikirim (menit).
    pub max_due_minutes: u32,
    /// Jumlah baris pembagian dana maksimum per transaksi.
    pub max_settlement_lines: usize,
    /// Tipe JSON nilai pembagian dana.
    pub settlement_value_encoding: SettlementValueEncoding,
    /// Ukuran jawaban maksimum yang diterima.
    pub max_response_bytes: usize,
    /// Host halaman pembayaran yang boleh diteruskan ke pembayar (cocok persis, huruf kecil, tanpa port dan
    /// userinfo). Sampel sandbox memakai `sandbox.doku.com` `[SRC-1957]`; host production `[TIDAK DIKETAHUI]`,
    /// diisi dari konfigurasi per lingkungan sesudah uji sandbox (TD-125).
    pub payment_url_hosts: Vec<String>,
}

impl fmt::Debug for DokuCheckoutConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DokuCheckoutConfig")
            .field("client_id", &self.client_id)
            .field("secret_key", &"[REDACTED]")
            .field("timeout", &self.timeout)
            .field("max_due_minutes", &self.max_due_minutes)
            .field("max_settlement_lines", &self.max_settlement_lines)
            .field("settlement_value_encoding", &self.settlement_value_encoding)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("payment_url_hosts", &self.payment_url_hosts)
            .finish()
    }
}

/// Konfigurasi adaptor Checkout tidak valid (pesan statis, tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DokuCheckoutConfigError {
    /// `client_id` kosong atau memuat karakter kendali.
    ClientId,
    /// Secret Key kosong.
    SecretKey,
    /// Batas waktu di luar 1 ms..=30 dtk.
    Timeout,
    /// Masa berlaku maksimum di luar 1..=999999.
    MaxDueMinutes,
    /// Batas baris pembagian 0 atau lebih dari 10 (`[SRC-1948]`).
    MaxSettlementLines,
    /// Ukuran jawaban 0 atau lebih dari 1 MiB.
    MaxResponseBytes,
    /// Daftar host halaman pembayaran kosong, terlalu panjang, atau memuat nama host tidak valid.
    PaymentUrlHosts,
}

impl fmt::Display for DokuCheckoutConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ClientId => "client_id DOKU Checkout tidak valid",
            Self::SecretKey => "secret key DOKU Checkout kosong",
            Self::Timeout => "batas waktu DOKU Checkout tidak valid",
            Self::MaxDueMinutes => "masa berlaku maksimum DOKU Checkout tidak valid",
            Self::MaxSettlementLines => "batas baris pembagian dana DOKU tidak valid",
            Self::MaxResponseBytes => "batas ukuran jawaban DOKU tidak valid",
            Self::PaymentUrlHosts => "daftar host halaman pembayaran DOKU tidak valid",
        })
    }
}

/// Metode HTTP permintaan keluar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DokuMethod {
    /// `GET`.
    Get,
    /// `POST`.
    Post,
}

/// Permintaan keluar ke DOKU. Host bukan bagian permintaan: transport memegang host tetap lingkungannya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DokuHttpRequest {
    /// Metode.
    pub method: DokuMethod,
    /// Path absolut (tanpa query).
    pub path: String,
    /// Header (nama tetap dari kode).
    pub headers: Vec<(&'static str, String)>,
    /// Badan (kosong untuk GET).
    pub body: Vec<u8>,
}

/// Jawaban DOKU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DokuHttpResponse {
    /// Status HTTP.
    pub status: u16,
    /// Badan (dibatasi transport).
    pub body: Vec<u8>,
}

/// Galat transport (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    /// Batas waktu transport habis.
    Timeout,
    /// Koneksi, TLS, atau protokol gagal.
    Unavailable,
    /// Jawaban melebihi batas ukuran.
    ResponseTooLarge,
}

/// Future transport.
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<DokuHttpResponse, TransportError>> + Send + 'a>>;

/// Transport HTTPS ke host DOKU lingkungan terpilih. Kontrak implementasi production (TD-127 G2): host tetap
/// [`DokuEnvironment::host`], HTTPS dengan verifikasi sertifikat, tanpa mengikuti redirect, berbatas waktu, dan
/// berhenti membaca jawaban di atas batas ukuran.
pub trait DokuTransport: Send + Sync {
    /// Mengirim satu permintaan.
    fn send(&self, request: DokuHttpRequest) -> TransportFuture<'_>;
}

/// Adaptor DOKU Checkout.
pub struct DokuCheckout {
    client_id: String,
    key: HmacSha256Key,
    timeout: Duration,
    max_due_minutes: u32,
    max_settlement_lines: usize,
    settlement_value_encoding: SettlementValueEncoding,
    max_response_bytes: usize,
    payment_url_hosts: Vec<String>,
    transport: Arc<dyn DokuTransport>,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for DokuCheckout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DokuCheckout")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

impl DokuCheckout {
    /// Membuat adaptor; gagal cepat bila konfigurasi tidak valid.
    pub fn new(
        config: DokuCheckoutConfig,
        transport: Arc<dyn DokuTransport>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, DokuCheckoutConfigError> {
        if !header_value_ok(&config.client_id, 256) {
            return Err(DokuCheckoutConfigError::ClientId);
        }
        let key = HmacSha256Key::for_external_secret(config.secret_key.expose().as_bytes())
            .map_err(|_| DokuCheckoutConfigError::SecretKey)?;
        if config.timeout.is_zero() || config.timeout > MAX_TIMEOUT {
            return Err(DokuCheckoutConfigError::Timeout);
        }
        if !(1..=super::gateway::MAX_DUE_MINUTES_FIELD).contains(&config.max_due_minutes) {
            return Err(DokuCheckoutConfigError::MaxDueMinutes);
        }
        if !(1..=10).contains(&config.max_settlement_lines) {
            return Err(DokuCheckoutConfigError::MaxSettlementLines);
        }
        if !(1..=1024 * 1024).contains(&config.max_response_bytes) {
            return Err(DokuCheckoutConfigError::MaxResponseBytes);
        }
        if config.payment_url_hosts.is_empty()
            || config.payment_url_hosts.len() > MAX_PAYMENT_URL_HOSTS
            || !config.payment_url_hosts.iter().all(|h| valid_host(h))
        {
            return Err(DokuCheckoutConfigError::PaymentUrlHosts);
        }
        Ok(Self {
            client_id: config.client_id,
            key,
            timeout: config.timeout,
            max_due_minutes: config.max_due_minutes,
            max_settlement_lines: config.max_settlement_lines,
            settlement_value_encoding: config.settlement_value_encoding,
            max_response_bytes: config.max_response_bytes,
            payment_url_hosts: config.payment_url_hosts,
            transport,
            clock,
        })
    }

    /// Header bertanda tangan untuk satu permintaan `[SRC-1122]` `[SRC-1959]`.
    fn signed_headers(
        &self,
        request_id: &str,
        target: &str,
        body: Option<&[u8]>,
    ) -> Vec<(&'static str, String)> {
        // `Request-Timestamp` UTC tanpa pecahan detik (bentuk sampel `2020-08-11T08:45:42Z` `[SRC-1124]`).
        let now = self.clock.now().to_offset(UtcOffset::UTC);
        let timestamp = now
            .replace_nanosecond(0)
            .unwrap_or(now)
            .format(&Rfc3339)
            .unwrap_or_default();
        let mut component = format!(
            "Client-Id:{}\nRequest-Id:{request_id}\nRequest-Timestamp:{timestamp}\nRequest-Target:{target}",
            self.client_id
        );
        if let Some(b) = body {
            component.push_str("\nDigest:");
            component.push_str(&STANDARD.encode(sha256(b)));
        }
        let signature = format!(
            "{SIGNATURE_PREFIX}{}",
            STANDARD.encode(self.key.sign(component.as_bytes()))
        );
        let mut headers = vec![
            ("Client-Id", self.client_id.clone()),
            ("Request-Id", request_id.to_owned()),
            ("Request-Timestamp", timestamp),
            ("Signature", signature),
        ];
        if body.is_some() {
            headers.push(("Content-Type", "application/json".to_owned()));
        }
        headers
    }

    /// Mengirim lewat transport dengan batas waktu dan batas ukuran adaptor.
    async fn call(&self, request: DokuHttpRequest) -> Result<DokuHttpResponse, GatewayError> {
        let response = match tokio::time::timeout(self.timeout, self.transport.send(request)).await
        {
            Err(_) | Ok(Err(TransportError::Timeout)) => return Err(GatewayError::Timeout),
            Ok(Err(TransportError::Unavailable)) => return Err(GatewayError::Unavailable),
            Ok(Err(TransportError::ResponseTooLarge)) => {
                return Err(GatewayError::InvalidResponse);
            }
            Ok(Ok(r)) => r,
        };
        if response.body.len() > self.max_response_bytes {
            return Err(GatewayError::InvalidResponse);
        }
        Ok(response)
    }

    /// Memeriksa permintaan sebelum DOKU dipanggil (ADR-036 butir 2 bagian struktural; penjaga biaya dan
    /// rekening ada di Paket 3).
    fn validate(&self, r: &CreatePayment) -> Result<(), InvalidPaymentRequest> {
        if !(1..=MAX_ORDER_AMOUNT_IDR).contains(&r.amount.get()) {
            return Err(InvalidPaymentRequest::Amount);
        }
        if r.due_minutes.get() > self.max_due_minutes {
            return Err(InvalidPaymentRequest::DueMinutes);
        }
        if r.settlement.len() > self.max_settlement_lines {
            return Err(InvalidPaymentRequest::SettlementExceeds);
        }
        let total = r
            .settlement
            .iter()
            .try_fold(0_i64, |acc, s| acc.checked_add(s.value().get()))
            .ok_or(InvalidPaymentRequest::SettlementExceeds)?;
        // Bagian rekanan harus muat dalam nominal; nominal sama atau lebih = pembagian tidak dijalankan DOKU dan
        // seluruh dana jatuh ke rekening utama `[SRC-1946]`.
        if !r.settlement.is_empty() && total >= r.amount.get() {
            return Err(InvalidPaymentRequest::SettlementExceeds);
        }
        Ok(())
    }

    fn checkout_body(&self, r: &CreatePayment) -> Vec<u8> {
        let mut body = json!({
            "order": {
                "amount": r.amount.get(),
                "invoice_number": r.payment_ref.as_str(),
            },
            "payment": {
                "payment_due_date": r.due_minutes.get(),
                "payment_method_types": [r.method.as_str()],
            },
        });
        if !r.settlement.is_empty() {
            let lines: Vec<Json> = r
                .settlement
                .iter()
                .map(|s| {
                    let value = match self.settlement_value_encoding {
                        SettlementValueEncoding::String => {
                            Json::String(s.value().get().to_string())
                        }
                        SettlementValueEncoding::Number => Json::from(s.value().get()),
                    };
                    json!({
                        "bank_account_settlement_id": s.bank_account_settlement_id(),
                        "value": value,
                        "type": "FIX",
                    })
                })
                .collect();
            if let Some(obj) = body.as_object_mut() {
                obj.insert("additional_info".to_owned(), json!({ "settlement": lines }));
            }
        }
        body.to_string().into_bytes()
    }

    async fn create(&self, r: &CreatePayment) -> Result<CreatedPayment, GatewayError> {
        self.validate(r).map_err(GatewayError::InvalidRequest)?;
        let body = self.checkout_body(r);
        let request_id = r.idempotency_key.hyphenated().to_string();
        let request = DokuHttpRequest {
            method: DokuMethod::Post,
            path: CHECKOUT_PATH.to_owned(),
            headers: self.signed_headers(&request_id, CHECKOUT_PATH, Some(&body)),
            body,
        };
        let response = self.call(request).await?;
        let replayed = match response.status {
            200 => false,
            409 => true,
            400..=499 => return Err(GatewayError::Rejected),
            500..=599 => return Err(GatewayError::Unavailable),
            _ => return Err(GatewayError::InvalidResponse),
        };
        parse_checkout_response(&response.body, replayed, &self.payment_url_hosts)
    }

    async fn status(
        &self,
        payment_ref: &GatewayOrderRef,
    ) -> Result<GatewayStatusReport, GatewayError> {
        // `GatewayOrderRef` hanya `[A-Za-z0-9_-]` (G2): aman digabung ke path tanpa pengodean.
        let path = format!("{STATUS_PATH_PREFIX}{}", payment_ref.as_str());
        let request_id = new_id().hyphenated().to_string();
        let request = DokuHttpRequest {
            method: DokuMethod::Get,
            headers: self.signed_headers(&request_id, &path, None),
            path,
            body: Vec::new(),
        };
        let response = self.call(request).await?;
        match response.status {
            200 => {}
            400..=499 => return Err(GatewayError::Rejected),
            500..=599 => return Err(GatewayError::Unavailable),
            _ => return Err(GatewayError::InvalidResponse),
        }
        parse_status_response(&response.body, payment_ref)
    }
}

/// `yyyyMMddHHmmss` waktu UTC+7 `[SRC-1957]`.
fn parse_expired_date(text: &str) -> Option<OffsetDateTime> {
    if text.len() != 14 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num = |a: usize, b: usize| text.get(a..b).and_then(|s| s.parse::<u16>().ok());
    let year = i32::from(num(0, 4)?);
    let month = Month::try_from(u8::try_from(num(4, 6)?).ok()?).ok()?;
    let day = u8::try_from(num(6, 8)?).ok()?;
    let hour = u8::try_from(num(8, 10)?).ok()?;
    let minute = u8::try_from(num(10, 12)?).ok()?;
    let second = u8::try_from(num(12, 14)?).ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let time = Time::from_hms(hour, minute, second).ok()?;
    let wib = UtcOffset::from_hms(7, 0, 0).ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_offset(wib))
}

/// Jumlah host halaman pembayaran maksimum di konfigurasi.
const MAX_PAYMENT_URL_HOSTS: usize = 8;

/// Nama host DNS huruf kecil: label `[a-z0-9-]` 1..=63 tanpa `-` di tepi, minimal dua label, total <= 253.
fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').count() >= 2
        && host.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Host URL `https://` bila otoritasnya hanya nama host (tanpa userinfo dan port).
fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest.get(..end)?;
    valid_host(host).then_some(host)
}

fn parse_checkout_response(
    body: &[u8],
    replayed: bool,
    allowed_hosts: &[String],
) -> Result<CreatedPayment, GatewayError> {
    let v: Json = serde_json::from_slice(body).map_err(|_| GatewayError::InvalidResponse)?;
    let payment = v
        .get("response")
        .and_then(|r| r.get("payment"))
        .ok_or(GatewayError::InvalidResponse)?;
    let url = payment
        .get("url")
        .and_then(Json::as_str)
        .filter(|u| {
            u.len() <= MAX_URL_CHARS
                && u.bytes().all(|b| b.is_ascii_graphic())
                && https_host(u).is_some_and(|h| allowed_hosts.iter().any(|a| a == h))
        })
        .ok_or(GatewayError::InvalidResponse)?;
    let token = payment
        .get("token_id")
        .and_then(Json::as_str)
        .filter(|t| header_value_ok(t, MAX_TOKEN_CHARS) && !t.contains(' '))
        .ok_or(GatewayError::InvalidResponse)?;
    let expires_at = payment
        .get("expired_date")
        .and_then(Json::as_str)
        .and_then(parse_expired_date);
    Ok(CreatedPayment {
        gateway_session_ref: token.to_owned(),
        instruction: PaymentInstruction::RedirectUrl(Sensitive::new(url.to_owned())),
        expires_at,
        replayed,
    })
}

/// Pemetaan `transaction.status` cek status `[SRC-1960]`; `TIMEOUT`, `REDIRECT`, dan nilai lain tidak final.
fn map_status(status: &str) -> GatewayPaymentStatus {
    match status {
        "PENDING" => GatewayPaymentStatus::Pending,
        "SUCCESS" => GatewayPaymentStatus::Paid,
        "FAILED" => GatewayPaymentStatus::Failed,
        "EXPIRED" => GatewayPaymentStatus::Expired,
        "REFUNDED" => GatewayPaymentStatus::Refunded,
        _ => GatewayPaymentStatus::Unknown,
    }
}

fn parse_status_response(
    body: &[u8],
    asked: &GatewayOrderRef,
) -> Result<GatewayStatusReport, GatewayError> {
    let bad = || GatewayError::InvalidResponse;
    let text = std::str::from_utf8(body).map_err(|_| bad())?;
    // JSON sah dulu, lalu nilai mentah dibaca tanpa lewat f64 (nominal, KEPUTUSAN-698).
    serde_json::from_str::<Json>(text).map_err(|_| bad())?;
    let root = object_members(text).ok_or_else(bad)?;
    let text_field = |parent: &str, child: &str| -> Result<Option<String>, GatewayError> {
        match raw_field(&root, parent, child).map_err(|()| bad())? {
            None | Some("null") => Ok(None),
            Some(raw) => safe_text(raw).map(Some).map_err(|()| bad()),
        }
    };
    let invoice = text_field("order", "invoice_number")?.ok_or_else(bad)?;
    if invoice != asked.as_str() {
        return Err(bad());
    }
    let status = text_field("transaction", "status")?.ok_or_else(bad)?;
    let amount = match raw_field(&root, "order", "amount").map_err(|()| bad())? {
        None | Some("null") => None,
        Some(raw) => Some(parse_amount(raw).map_err(|()| bad())?),
    };
    let transaction_ref = text_field("transaction", "original_request_id")?;
    Ok(GatewayStatusReport {
        payment_ref: asked.clone(),
        status: map_status(&status),
        amount: amount.filter(|a: &Idr| a.get() >= 0),
        transaction_ref,
    })
}

impl PaymentGateway for DokuCheckout {
    fn provider(&self) -> &'static str {
        PROVIDER
    }

    fn create_payment<'a>(
        &'a self,
        request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment> {
        Box::pin(self.create(request))
    }

    fn cancel_payment<'a>(&'a self, _payment_ref: &'a GatewayOrderRef) -> GatewayFuture<'a, ()> {
        // Endpoint pembatalan instruksi Checkout tidak ada di sumber terdaftar (`[TIDAK DIKETAHUI]`).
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
    use super::super::gateway::{DueMinutes, PaymentMethodCode, SettlementInstruction};
    use super::*;
    use foundation::{FixedClock, Uuid};
    use std::sync::Mutex;
    use time::macros::datetime;

    const CLIENT: &str = "MCH-0001-10791114622547";
    const SECRET: &str = "SK-sintetis-uji-checkout-bukan-rahasia";
    const NOW: OffsetDateTime = datetime!(2027-03-01 03:00:00.123 UTC);
    const TS: &str = "2027-03-01T03:00:00Z";

    /// Tiruan DOKU: mencatat permintaan dan menjawab dengan jawaban yang disiapkan.
    struct FakeDoku {
        seen: Mutex<Vec<DokuHttpRequest>>,
        reply: Mutex<Result<DokuHttpResponse, TransportError>>,
        delay: Option<Duration>,
    }

    impl FakeDoku {
        fn replying(status: u16, body: &str) -> Arc<Self> {
            Arc::new(Self {
                seen: Mutex::new(Vec::new()),
                reply: Mutex::new(Ok(DokuHttpResponse {
                    status,
                    body: body.as_bytes().to_vec(),
                })),
                delay: None,
            })
        }

        fn failing(e: TransportError) -> Arc<Self> {
            Arc::new(Self {
                seen: Mutex::new(Vec::new()),
                reply: Mutex::new(Err(e)),
                delay: None,
            })
        }

        fn requests(&self) -> Vec<DokuHttpRequest> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl DokuTransport for FakeDoku {
        fn send(&self, request: DokuHttpRequest) -> TransportFuture<'_> {
            self.seen.lock().unwrap().push(request);
            let reply = self.reply.lock().unwrap().clone();
            let delay = self.delay;
            Box::pin(async move {
                if let Some(d) = delay {
                    tokio::time::sleep(d).await;
                }
                reply
            })
        }
    }

    fn config(encoding: SettlementValueEncoding) -> DokuCheckoutConfig {
        DokuCheckoutConfig {
            client_id: CLIENT.into(),
            secret_key: Sensitive::new(SECRET.into()),
            timeout: Duration::from_millis(200),
            max_due_minutes: 1_440,
            max_settlement_lines: DEFAULT_MAX_SETTLEMENT_LINES,
            settlement_value_encoding: encoding,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            payment_url_hosts: vec!["sandbox.doku.com".into()],
        }
    }

    fn adapter_with(fake: &Arc<FakeDoku>, encoding: SettlementValueEncoding) -> DokuCheckout {
        DokuCheckout::new(
            config(encoding),
            Arc::clone(fake) as Arc<dyn DokuTransport>,
            Arc::new(FixedClock::new(NOW)),
        )
        .unwrap()
    }

    fn adapter(fake: &Arc<FakeDoku>) -> DokuCheckout {
        adapter_with(fake, SettlementValueEncoding::String)
    }

    fn key() -> Uuid {
        Uuid::parse_str("01936f8e-7a2b-7c3d-9e4f-5a6b7c8d9e0f").unwrap()
    }

    fn request(settlement: Vec<SettlementInstruction>) -> CreatePayment {
        CreatePayment {
            attempt_id: key(),
            idempotency_key: key(),
            payment_ref: GatewayOrderRef::parse("KP-270301-5M8RTQ").unwrap(),
            amount: Idr::new(1_050_000),
            method: PaymentMethodCode::parse("VIRTUAL_ACCOUNT_BCA").unwrap(),
            due_minutes: DueMinutes::new(720).unwrap(),
            settlement,
        }
    }

    fn clinic_share(value: i64) -> SettlementInstruction {
        SettlementInstruction::fix("SBA-0001-123123123", Idr::new(value)).unwrap()
    }

    const CREATED: &str = r#"{"message":["SUCCESS"],"response":{"order":{"amount":"1050000",
        "invoice_number":"KP-270301-5M8RTQ"},"payment":{"payment_method_types":["VIRTUAL_ACCOUNT_BCA"],
        "payment_due_date":720,"token_id":"tok-sintetis-01",
        "url":"https://sandbox.doku.com/checkout-link-v2/tok-rahasia-01","expired_date":"20270301220000"}}}"#;

    fn header<'a>(r: &'a DokuHttpRequest, name: &str) -> &'a str {
        r.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
            .unwrap()
    }

    /// Tanda tangan dihitung ulang terpisah dari kode yang diuji, mengikuti dokumentasi `[SRC-1122]`.
    fn expected_signature(request_id: &str, target: &str, body: Option<&[u8]>) -> String {
        let mut lines = vec![
            format!("Client-Id:{CLIENT}"),
            format!("Request-Id:{request_id}"),
            format!("Request-Timestamp:{TS}"),
            format!("Request-Target:{target}"),
        ];
        if let Some(b) = body {
            lines.push(format!("Digest:{}", STANDARD.encode(sha256(b))));
        }
        let k = HmacSha256Key::for_external_secret(SECRET.as_bytes()).unwrap();
        format!(
            "HMACSHA256={}",
            STANDARD.encode(k.sign(lines.join("\n").as_bytes()))
        )
    }

    // trace: TD-127 (adaptor Checkout), ADR-036 butir 1, 6
    #[tokio::test]
    async fn create_sends_one_method_minutes_fix_split_and_idempotency_key() {
        let fake = FakeDoku::replying(200, CREATED);
        let created = adapter(&fake)
            .create_payment(&request(vec![clinic_share(950_000)]))
            .await
            .unwrap();
        assert!(!created.replayed);
        assert_eq!(created.gateway_session_ref, "tok-sintetis-01");
        assert_eq!(created.expires_at, Some(datetime!(2027-03-01 15:00:00 UTC)));
        let PaymentInstruction::RedirectUrl(url) = &created.instruction;
        assert!(url.expose().starts_with("https://sandbox.doku.com/"));
        assert!(!format!("{created:?}").contains("tok-rahasia"));

        let reqs = fake.requests();
        assert_eq!(reqs.len(), 1);
        let r = &reqs[0];
        assert_eq!(r.method, DokuMethod::Post);
        assert_eq!(r.path, "/checkout/v1/payment");
        assert_eq!(header(r, "Request-Id"), key().hyphenated().to_string());
        assert_eq!(header(r, "Client-Id"), CLIENT);
        assert_eq!(header(r, "Request-Timestamp"), TS);
        assert_eq!(
            header(r, "Signature"),
            expected_signature(
                &key().hyphenated().to_string(),
                "/checkout/v1/payment",
                Some(&r.body)
            )
        );
        let body: Json = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            body,
            json!({
                "order": {"amount": 1_050_000, "invoice_number": "KP-270301-5M8RTQ"},
                "payment": {"payment_due_date": 720, "payment_method_types": ["VIRTUAL_ACCOUNT_BCA"]},
                "additional_info": {"settlement": [
                    {"bank_account_settlement_id": "SBA-0001-123123123", "value": "950000", "type": "FIX"}
                ]}
            })
        );
    }

    #[tokio::test]
    async fn settlement_value_encoding_is_configurable_and_no_split_omits_additional_info() {
        let fake = FakeDoku::replying(200, CREATED);
        adapter_with(&fake, SettlementValueEncoding::Number)
            .create_payment(&request(vec![clinic_share(950_000)]))
            .await
            .unwrap();
        let body: Json = serde_json::from_slice(&fake.requests()[0].body).unwrap();
        assert_eq!(
            body["additional_info"]["settlement"][0]["value"],
            json!(950_000)
        );

        let fake = FakeDoku::replying(200, CREATED);
        adapter(&fake)
            .create_payment(&request(Vec::new()))
            .await
            .unwrap();
        let body: Json = serde_json::from_slice(&fake.requests()[0].body).unwrap();
        assert!(body.get("additional_info").is_none());
    }

    // trace: ADR-036 butir 2 (gagal-tertutup: DOKU tidak dipanggil)
    #[tokio::test]
    async fn invalid_requests_never_reach_doku() {
        let cases: Vec<(CreatePayment, InvalidPaymentRequest)> = vec![
            (
                request(vec![clinic_share(1_050_000)]),
                InvalidPaymentRequest::SettlementExceeds,
            ),
            (
                request(vec![clinic_share(600_000), clinic_share(500_000)]),
                InvalidPaymentRequest::SettlementExceeds,
            ),
            (
                request((0..9).map(|_| clinic_share(1)).collect()),
                InvalidPaymentRequest::SettlementExceeds,
            ),
            (
                CreatePayment {
                    due_minutes: DueMinutes::new(1_441).unwrap(),
                    ..request(Vec::new())
                },
                InvalidPaymentRequest::DueMinutes,
            ),
            (
                CreatePayment {
                    amount: Idr::new(0),
                    ..request(Vec::new())
                },
                InvalidPaymentRequest::Amount,
            ),
            (
                CreatePayment {
                    amount: Idr::new(MAX_ORDER_AMOUNT_IDR + 1),
                    ..request(Vec::new())
                },
                InvalidPaymentRequest::Amount,
            ),
        ];
        for (req, why) in cases {
            let fake = FakeDoku::replying(200, CREATED);
            let got = adapter(&fake).create_payment(&req).await.unwrap_err();
            assert_eq!(got, GatewayError::InvalidRequest(why));
            assert!(fake.requests().is_empty(), "{why:?}");
        }
    }

    #[test]
    fn instruction_parts_reject_bad_values() {
        assert!(PaymentMethodCode::parse("QRIS").is_ok());
        for bad in ["", "qris", "QRIS,CREDIT_CARD", "QRIS ", &"A".repeat(65)] {
            assert_eq!(
                PaymentMethodCode::parse(bad),
                Err(InvalidPaymentRequest::MethodCode),
                "{bad}"
            );
        }
        assert_eq!(DueMinutes::new(0), Err(InvalidPaymentRequest::DueMinutes));
        assert_eq!(
            DueMinutes::new(1_000_000),
            Err(InvalidPaymentRequest::DueMinutes)
        );
        for bad in ["", "SBA 1", "SBA/1", &"A".repeat(65)] {
            assert_eq!(
                SettlementInstruction::fix(bad, Idr::new(1)),
                Err(InvalidPaymentRequest::SettlementAccount),
                "{bad}"
            );
        }
        assert_eq!(
            SettlementInstruction::fix("SBA-1", Idr::new(0)),
            Err(InvalidPaymentRequest::SettlementValue)
        );
    }

    // trace: SRC-1125 (Request-Id sama = jawaban ulang 409, bukan instruksi kedua)
    #[tokio::test]
    async fn conflict_with_same_response_is_a_replay() {
        let fake = FakeDoku::replying(409, CREATED);
        let created = adapter(&fake)
            .create_payment(&request(Vec::new()))
            .await
            .unwrap();
        assert!(created.replayed);
    }

    #[tokio::test]
    async fn provider_errors_and_unreadable_responses_are_typed() {
        for (status, body, want) in [
            (400, "{}", GatewayError::Rejected),
            (401, "{}", GatewayError::Rejected),
            (503, "", GatewayError::Unavailable),
            (302, "", GatewayError::InvalidResponse),
            (200, "bukan json", GatewayError::InvalidResponse),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t"}}}"#,
                GatewayError::InvalidResponse,
            ),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"http://sandbox.doku.com/x"}}}"#,
                GatewayError::InvalidResponse,
            ),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"javascript:alert(1)"}}}"#,
                GatewayError::InvalidResponse,
            ),
            // Host di luar daftar konfigurasi, userinfo, port, sufiks palsu, atau huruf besar tidak diteruskan.
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"https://evil.example/x"}}}"#,
                GatewayError::InvalidResponse,
            ),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"https://sandbox.doku.com@evil.example/x"}}}"#,
                GatewayError::InvalidResponse,
            ),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"https://sandbox.doku.com:8443/x"}}}"#,
                GatewayError::InvalidResponse,
            ),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"https://sandbox.doku.com.evil.example/x"}}}"#,
                GatewayError::InvalidResponse,
            ),
            (
                200,
                r#"{"response":{"payment":{"token_id":"t","url":"https://SANDBOX.doku.com/x"}}}"#,
                GatewayError::InvalidResponse,
            ),
        ] {
            let fake = FakeDoku::replying(status, body);
            let got = adapter(&fake).create_payment(&request(Vec::new())).await;
            assert_eq!(got.unwrap_err(), want, "{status} {body}");
        }
        let fake = FakeDoku::replying(200, &format!("{{\"x\":\"{}\"}}", "a".repeat(70_000)));
        let got = adapter(&fake).create_payment(&request(Vec::new())).await;
        assert_eq!(got.unwrap_err(), GatewayError::InvalidResponse);
        for (e, want) in [
            (TransportError::Timeout, GatewayError::Timeout),
            (TransportError::Unavailable, GatewayError::Unavailable),
            (
                TransportError::ResponseTooLarge,
                GatewayError::InvalidResponse,
            ),
        ] {
            let fake = FakeDoku::failing(e);
            let got = adapter(&fake).create_payment(&request(Vec::new())).await;
            assert_eq!(got.unwrap_err(), want);
        }
    }

    // trace: coding-standards §5.6 (batas waktu eksplisit)
    #[tokio::test]
    async fn slow_doku_hits_adapter_timeout() {
        let fake = Arc::new(FakeDoku {
            seen: Mutex::new(Vec::new()),
            reply: Mutex::new(Ok(DokuHttpResponse {
                status: 200,
                body: CREATED.as_bytes().to_vec(),
            })),
            delay: Some(Duration::from_secs(5)),
        });
        let got = adapter(&fake).create_payment(&request(Vec::new())).await;
        assert_eq!(got.unwrap_err(), GatewayError::Timeout);
    }

    fn status_body(invoice: &str, amount: &str, status: &str) -> String {
        format!(
            r#"{{"order":{{"invoice_number":"{invoice}","amount":{amount}}},
               "transaction":{{"status":"{status}","date":"2027-03-01T02:58:00Z",
                              "original_request_id":"15022aab-444f-4b04-afa8-ddfce89432ec"}},
               "service":{{"id":"VIRTUAL_ACCOUNT"}},"acquirer":{{"id":"BCA"}},
               "channel":{{"id":"VIRTUAL_ACCOUNT_BCA"}}}}"#
        )
    }

    fn kp() -> GatewayOrderRef {
        GatewayOrderRef::parse("KP-270301-5M8RTQ").unwrap()
    }

    // trace: ADR-033 butir 10, SRC-1129
    #[tokio::test]
    async fn status_check_is_signed_get_without_digest_and_maps_statuses() {
        for (raw, want) in [
            ("PENDING", GatewayPaymentStatus::Pending),
            ("SUCCESS", GatewayPaymentStatus::Paid),
            ("FAILED", GatewayPaymentStatus::Failed),
            ("EXPIRED", GatewayPaymentStatus::Expired),
            ("REFUNDED", GatewayPaymentStatus::Refunded),
            ("TIMEOUT", GatewayPaymentStatus::Unknown),
            ("REDIRECT", GatewayPaymentStatus::Unknown),
            ("PAID", GatewayPaymentStatus::Unknown),
        ] {
            let fake = FakeDoku::replying(200, &status_body("KP-270301-5M8RTQ", "1050000", raw));
            let report = adapter(&fake).payment_status(&kp()).await.unwrap();
            assert_eq!(report.status, want, "{raw}");
            assert_eq!(report.amount, Some(Idr::new(1_050_000)));
            assert_eq!(report.payment_ref, kp());
            assert_eq!(
                report.transaction_ref.as_deref(),
                Some("15022aab-444f-4b04-afa8-ddfce89432ec")
            );
            let r = &fake.requests()[0];
            assert_eq!(r.method, DokuMethod::Get);
            assert_eq!(r.path, "/orders/v1/status/KP-270301-5M8RTQ");
            assert!(r.body.is_empty());
            assert_eq!(
                header(r, "Signature"),
                expected_signature(header(r, "Request-Id"), &r.path, None)
            );
            assert!(r.headers.iter().all(|(k, _)| *k != "Content-Type"));
        }
    }

    #[tokio::test]
    async fn status_requests_use_a_fresh_request_id_each_time() {
        let fake = FakeDoku::replying(200, &status_body("KP-270301-5M8RTQ", "1", "PENDING"));
        let a = adapter(&fake);
        a.payment_status(&kp()).await.unwrap();
        a.payment_status(&kp()).await.unwrap();
        let reqs = fake.requests();
        assert_ne!(
            header(&reqs[0], "Request-Id"),
            header(&reqs[1], "Request-Id")
        );
    }

    // trace: TD-127 G1 (jawaban yang tidak cocok atau tidak terbaca tidak pernah menjadi status)
    #[tokio::test]
    async fn status_for_another_invoice_or_with_unreadable_amount_is_rejected() {
        for body in [
            status_body("KP-270301-AAAAAA", "1050000", "SUCCESS"),
            status_body("KP-270301-5M8RTQ", "1050000.5", "SUCCESS"),
            status_body("KP-270301-5M8RTQ", "\"1050000\"", "SUCCESS"),
            status_body("KP-270301-5M8RTQ", "-1", "SUCCESS"),
            status_body("KP-270301-5M8RTQ", "1e6", "SUCCESS"),
            r#"{"order":{"invoice_number":"KP-270301-5M8RTQ","amount":1},"transaction":{}}"#.to_owned(),
            r#"{"order":{"invoice_number":"KP-270301-5M8RTQ","invoice_number":"KP-270301-5M8RTQ"}}"#
                .to_owned(),
            "[]".to_owned(),
        ] {
            let fake = FakeDoku::replying(200, &body);
            let got = adapter(&fake).payment_status(&kp()).await;
            assert_eq!(got.unwrap_err(), GatewayError::InvalidResponse, "{body}");
        }
        // Nominal desimal nol (sampel QRIS) tetap dibaca utuh.
        let fake = FakeDoku::replying(200, &status_body("KP-270301-5M8RTQ", "20000.00", "SUCCESS"));
        let report = adapter(&fake).payment_status(&kp()).await.unwrap();
        assert_eq!(report.amount, Some(Idr::new(20_000)));
        for (status, want) in [
            (404, GatewayError::Rejected),
            (500, GatewayError::Unavailable),
        ] {
            let fake = FakeDoku::replying(status, "{}");
            assert_eq!(
                adapter(&fake).payment_status(&kp()).await.unwrap_err(),
                want
            );
        }
    }

    #[tokio::test]
    async fn cancel_is_unsupported_and_config_is_validated() {
        let fake = FakeDoku::replying(200, CREATED);
        assert_eq!(
            adapter(&fake).cancel_payment(&kp()).await,
            Err(GatewayError::Unsupported)
        );
        assert!(fake.requests().is_empty());
        let make = |c: DokuCheckoutConfig| {
            DokuCheckout::new(
                c,
                Arc::clone(&fake) as Arc<dyn DokuTransport>,
                Arc::new(FixedClock::new(NOW)),
            )
            .err()
        };
        let base = || config(SettlementValueEncoding::String);
        assert_eq!(
            make(DokuCheckoutConfig {
                client_id: String::new(),
                ..base()
            }),
            Some(DokuCheckoutConfigError::ClientId)
        );
        assert_eq!(
            make(DokuCheckoutConfig {
                secret_key: Sensitive::new(String::new()),
                ..base()
            }),
            Some(DokuCheckoutConfigError::SecretKey)
        );
        assert_eq!(
            make(DokuCheckoutConfig {
                timeout: Duration::ZERO,
                ..base()
            }),
            Some(DokuCheckoutConfigError::Timeout)
        );
        assert_eq!(
            make(DokuCheckoutConfig {
                max_settlement_lines: 11,
                ..base()
            }),
            Some(DokuCheckoutConfigError::MaxSettlementLines)
        );
        assert_eq!(
            make(DokuCheckoutConfig {
                max_due_minutes: 0,
                ..base()
            }),
            Some(DokuCheckoutConfigError::MaxDueMinutes)
        );
        for hosts in [
            Vec::new(),
            vec!["Sandbox.doku.com".to_owned()],
            vec!["doku".to_owned()],
            vec!["sandbox.doku.com:443".to_owned()],
            vec!["-x.doku.com".to_owned()],
            vec!["a.doku.com".to_owned(); 9],
        ] {
            assert_eq!(
                make(DokuCheckoutConfig {
                    payment_url_hosts: hosts.clone(),
                    ..base()
                }),
                Some(DokuCheckoutConfigError::PaymentUrlHosts),
                "{hosts:?}"
            );
        }
        assert!(!format!("{:?}", base()).contains("SK-sintetis"));
    }

    #[test]
    fn expired_date_is_read_as_wib_and_bad_values_are_ignored() {
        assert_eq!(
            parse_expired_date("20270301070000"),
            Some(datetime!(2027-03-01 00:00:00 UTC))
        );
        for bad in ["", "2027030107000", "20271301070000", "2027-03-01T07:00"] {
            assert_eq!(parse_expired_date(bad), None, "{bad}");
        }
    }

    #[test]
    fn hosts_are_fixed_per_environment() {
        assert_eq!(DokuEnvironment::Sandbox.host(), "api-sandbox.doku.com");
        assert_eq!(DokuEnvironment::Production.host(), "api.doku.com");
    }
}
