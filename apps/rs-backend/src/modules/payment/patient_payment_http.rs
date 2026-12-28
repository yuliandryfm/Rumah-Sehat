//! Handler pembayaran pesanan pendaftaran klinik/lab oleh pasien (US-802 slice 2, US-801 AC1/AC5):
//! `GET /patient/v1/clinic-lab-registrations/{order_id}/payment-options`, `POST .../payment-attempts`, dan halaman bayar
//! simulasi `GET /patient/v1/payment-simulations/{gateway_order_ref}` + `POST .../outcomes` (hanya mode simulasi), dan
//! bukti pembayaran `GET /patient/v1/clinic-lab-registrations/{order_id}/payment-receipt` (US-804 AC1).
//! Kebijakan `policy::patient`; token, status akun, dan sesi ditegakkan middleware `authz`. Pesanan pasien lain = `404`
//! `3001` tanpa efek (KU-03). Respons `no-store` (tautan halaman pembayaran hanya ada di respons, tidak disimpan dan
//! tidak dicatat).

use super::doku_simulation::SimulatedOutcome;
use super::domain::AttemptStatus;
use super::error::PatientPaymentError as E;
use super::patient_payment::{
    self as svc, AttemptView, MethodOption, PaymentOptions, SimulationView, StartInput,
    StartedPayment,
};
use super::patient_payment_receipt::{self as receipt_svc, PaymentReceiptView};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::ordering::api::{CancellationTerms, PayableKind};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Header kunci idempotensi dari aplikasi (KU-05): UUID per tindakan "Bayar", dipakai ulang saat mengirim ulang.
const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(payment_options))
        .routes(policy::patient(), routes!(start_payment))
        .routes(policy::patient(), routes!(simulation_view))
        .routes(policy::patient(), routes!(simulation_outcome))
        .routes(policy::patient(), routes!(payment_receipt))
        .routes(policy::patient(), routes!(consultation_payment_options))
        .routes(policy::patient(), routes!(consultation_payment_start))
        .routes(policy::patient(), routes!(consultation_payment_receipt))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: E) -> Response {
    if let E::Internal(what) = &e {
        tracing::error!(error = *what, "patient_payment_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> E {
    match e {
        e if crate::http_support::json_body_too_large(e) => E::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => E::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => E::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => E::BadRequest,
    }
}

fn rfc3339(t: time::OffsetDateTime) -> Result<String, E> {
    t.format(&Rfc3339)
        .map_err(|_| E::Internal("timestamp_format"))
}

/// ID pesanan di path: bukan UUID = `404` (sama dengan tidak ada, KU-03).
fn order_id(raw: &str) -> Result<Uuid, E> {
    Uuid::parse_str(raw).map_err(|_| E::NotFound)
}

/// Tepat satu header `Idempotency-Key` berisi UUID; selain itu `1003`.
fn idempotency_key(headers: &HeaderMap) -> Result<Uuid, E> {
    let mut values = headers.get_all(IDEMPOTENCY_KEY_HEADER).iter();
    let (Some(v), None) = (values.next(), values.next()) else {
        return Err(E::BadRequest);
    };
    v.to_str()
        .ok()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or(E::BadRequest)
}

/// Status percobaan pembayaran untuk pasien.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentAttemptStatusDto {
    /// Menunggu pembayaran di halaman pembayaran.
    Pending,
    /// Dana diterima dan pesanan dikonfirmasi.
    Succeeded,
    /// Pembayaran gagal; pilih metode lagi selama batas bayar belum habis.
    Failed,
    /// Masa berlaku instruksi habis tanpa pembayaran.
    Expired,
    /// Dibatalkan karena pasien berganti metode atau pesanan sudah dibayar lewat instruksi lain.
    Cancelled,
}

impl From<AttemptStatus> for PaymentAttemptStatusDto {
    fn from(s: AttemptStatus) -> Self {
        match s {
            AttemptStatus::Pending => Self::Pending,
            AttemptStatus::Succeeded => Self::Succeeded,
            AttemptStatus::Failed => Self::Failed,
            AttemptStatus::Expired => Self::Expired,
            AttemptStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// Satu metode pembayaran yang dapat dipilih, dengan biaya transaksi dan total yang dihitung server (US-801 AC1).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentMethodDto {
    /// Tarif yang dipakai (dikirim kembali saat membayar; tarif berubah = `3212`).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8061")]
    payment_method_fee_id: String,
    #[schema(example = "VIRTUAL_ACCOUNT_BCA")]
    method_code: String,
    display_name: String,
    /// Biaya transaksi metode ini (Rp0 untuk QRIS, AB-12).
    transaction_fee_idr: i64,
    /// Total yang dibayar = harga layanan + PPN + biaya transaksi.
    total_idr: i64,
}

impl From<MethodOption> for PatientPaymentMethodDto {
    fn from(m: MethodOption) -> Self {
        Self {
            payment_method_fee_id: m.fee_id.hyphenated().to_string(),
            method_code: m.method_code,
            display_name: m.display_name,
            transaction_fee_idr: m.transaction_fee_idr,
            total_idr: m.total_idr,
        }
    }
}

/// Percobaan pembayaran (tanpa referensi penyedia).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentAttemptDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8062")]
    payment_attempt_id: String,
    method_code: String,
    /// Nominal yang dibayar (total terkunci).
    amount_idr: i64,
    /// Status efektif: instruksi yang lewat masa berlaku tampil `expired`.
    status: PaymentAttemptStatusDto,
    #[schema(format = DateTime)]
    created_at: String,
    /// Batas waktu pembayaran instruksi (tidak pernah melewati batas penahanan slot).
    #[schema(format = DateTime)]
    expires_at: String,
}

impl PatientPaymentAttemptDto {
    fn from_view(v: AttemptView) -> Result<Self, E> {
        Ok(Self {
            payment_attempt_id: v.id.hyphenated().to_string(),
            method_code: v.method_code,
            amount_idr: v.amount_idr,
            status: v.status.into(),
            created_at: rfc3339(v.created_at)?,
            expires_at: rfc3339(v.expires_at)?,
        })
    }
}

/// Ringkasan aturan pembatalan pesanan terjadwal (US-801 AC3; RF-01, RF-02, RF-03, PB-01). Teks aturan dirender
/// aplikasi: batal paling lambat `refund_cutoff_at` = refund harga layanan (biaya transaksi non-QRIS tidak kembali,
/// RF-01); sesudahnya tanpa refund (RF-02); tidak hadir tanpa refund (RF-03). Untuk klinik dan lab, aplikasi juga
/// menampilkan bahwa harga hanya mencakup layanan yang tercantum dan tindakan tambahan dibayar di luar aplikasi (AB-16).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientCancellationPolicyDto {
    /// PB-01 untuk jenis layanan ini (jam sebelum jadwal): yang berlaku sekarang selama pesanan menunggu pembayaran,
    /// nilai yang dikunci saat pembayaran dibuat sesudah pesanan dibayar.
    #[schema(example = 24)]
    refund_window_hours: i64,
    /// Batas pembatalan berbayar-kembali (mulai jadwal dikurangi PB-01).
    #[schema(format = DateTime)]
    refund_cutoff_at: String,
    /// Batas itu sudah lewat menurut jam server: pembatalan tidak lagi mendapat refund (RF-02).
    refund_cutoff_passed: bool,
}

impl PatientCancellationPolicyDto {
    fn from_terms(t: CancellationTerms) -> Result<Self, E> {
        Ok(Self {
            refund_window_hours: t.refund_window_hours,
            refund_cutoff_at: rfc3339(t.refund_cutoff_at)?,
            refund_cutoff_passed: t.refund_cutoff_passed,
        })
    }
}

/// Ringkasan pembayaran satu pesanan pendaftaran (US-801 AC1, AC3).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentOptionsDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    order_id: String,
    /// Pesanan "Menunggu pembayaran", batas bayar belum habis, dan pembayaran dapat dibuat. Juga `false` bila
    /// persetujuan pemrosesan data pasien ditarik, pemrosesan dibatasi, atau versi teks berlaku belum disetujui (keadaan
    /// dari `GET /patient/v1/consent-status`).
    payable: bool,
    /// Harga layanan (satu angka); kosong bila pembayaran belum dapat dibuat.
    service_price_idr: Option<i64>,
    /// PPN; Rp0 untuk layanan bebas PPN. Kosong bila pembayaran belum dapat dibuat.
    tax_idr: Option<i64>,
    /// Ongkos kirim (selalu Rp0 untuk pendaftaran klinik/lab).
    shipping_fee_idr: i64,
    /// Metode yang dapat dipilih; kosong = belum dapat dibayar.
    methods: Vec<PatientPaymentMethodDto>,
    /// Batas bayar (penahanan slot PB-07); kosong bila pesanan tidak lagi menunggu pembayaran.
    #[schema(format = DateTime)]
    payment_due_at: Option<String>,
    /// Percobaan terakhir, bila ada.
    attempt: Option<PatientPaymentAttemptDto>,
    /// Ringkasan aturan pembatalan (US-801 AC3). Saat pesanan "Menunggu pembayaran" memakai PB-01 yang berlaku
    /// sekarang; sesudah pesanan dibayar memakai nilai yang mengikat pesanan, yaitu yang dikunci saat pembayaran dibuat
    /// (AB-17), bukan nilai sekarang. `null` bila pesanan tidak pernah dibayar dan tidak lagi menunggu pembayaran, atau
    /// bila nilai PB-01 tidak tersedia atau tidak sah.
    #[schema(required)]
    cancellation_policy: Option<PatientCancellationPolicyDto>,
}

impl PatientPaymentOptionsDto {
    fn from_view(v: PaymentOptions) -> Result<Self, E> {
        Ok(Self {
            order_id: v.order_id.hyphenated().to_string(),
            payable: v.payable,
            service_price_idr: v.service_price_idr,
            tax_idr: v.tax_idr,
            shipping_fee_idr: 0,
            methods: v.methods.into_iter().map(Into::into).collect(),
            payment_due_at: v.payment_due_at.map(rfc3339).transpose()?,
            attempt: v
                .attempt
                .map(PatientPaymentAttemptDto::from_view)
                .transpose()?,
            cancellation_policy: v
                .cancellation
                .map(PatientCancellationPolicyDto::from_terms)
                .transpose()?,
        })
    }
}

/// Isian pembuatan percobaan pembayaran.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientPaymentAttemptRequest {
    #[schema(example = "QRIS")]
    method_code: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8061")]
    payment_method_fee_id: String,
    /// Total yang ditampilkan dan disetujui pasien (US-801 AC5: berbeda dari perhitungan server = `3212`).
    total_idr: i64,
}

impl PatientPaymentAttemptRequest {
    fn into_input(self, key: Uuid) -> Result<StartInput, E> {
        let mut errors = Vec::new();
        let method_ok = !self.method_code.is_empty()
            && self.method_code.len() <= 64
            && self
                .method_code
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if !method_ok {
            errors.push(FieldError::new(
                "method_code",
                "invalid_format",
                "Format tidak valid",
            ));
        }
        let fee_id = Uuid::parse_str(&self.payment_method_fee_id).ok();
        if fee_id.is_none() {
            errors.push(FieldError::new(
                "payment_method_fee_id",
                "invalid_format",
                "Format tidak valid",
            ));
        }
        if !(1..=999_999_999_999).contains(&self.total_idr) {
            errors.push(FieldError::new(
                "total_idr",
                "out_of_range",
                "Nilai di luar batas",
            ));
        }
        match fee_id {
            Some(fee_id) if errors.is_empty() => Ok(StartInput {
                idempotency_key: key,
                method_code: self.method_code,
                payment_method_fee_id: fee_id,
                total_idr: self.total_idr,
            }),
            _ => Err(E::Validation(errors)),
        }
    }
}

/// Instruksi pembayaran: tautan halaman pembayaran (jangan disimpan atau dicatat).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentInstructionDto {
    attempt: PatientPaymentAttemptDto,
    /// Tautan halaman pembayaran payment gateway (mode simulasi: halaman bayar tiruan berlabel SIMULASI).
    #[schema(example = "https://sandbox.doku.com/checkout-link-v2/contoh")]
    payment_url: String,
}

impl PatientPaymentInstructionDto {
    fn from_started(s: StartedPayment) -> Result<Self, E> {
        Ok(Self {
            attempt: PatientPaymentAttemptDto::from_view(s.attempt)?,
            payment_url: s.payment_url.expose().clone(),
        })
    }
}

/// Rincian halaman bayar simulasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentSimulationDto {
    /// Referensi pembayaran (`PP-YYMMDD-XXXXXX`).
    #[schema(example = "PP-270301-01Z0ZH")]
    gateway_order_ref: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    order_id: String,
    #[schema(example = "RS-270301-01Z0ZH")]
    order_number: String,
    attempt: PatientPaymentAttemptDto,
}

impl PatientPaymentSimulationDto {
    fn from_view(v: SimulationView) -> Result<Self, E> {
        Ok(Self {
            gateway_order_ref: v.gateway_order_ref,
            order_id: v.order_id.hyphenated().to_string(),
            order_number: v.order_number,
            attempt: PatientPaymentAttemptDto::from_view(v.attempt)?,
        })
    }
}

/// Hasil pembayaran simulasi pilihan pengguna demo.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientPaymentSimulationOutcomeDto {
    /// Pembayaran berhasil.
    Paid,
    /// Pembayaran gagal.
    Failed,
    /// Instruksi kedaluwarsa.
    Expired,
}

/// Isian hasil simulasi.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientPaymentSimulationOutcomeRequest {
    outcome: PatientPaymentSimulationOutcomeDto,
}

/// Bukti pembayaran pesanan pendaftaran (US-804 AC1; tanpa data klinis). Aplikasi menampilkan bersama pernyataan bahwa
/// Ruang Sehat berperan sebagai platform yang menghubungkan pasien dengan rekanan pemberi layanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentReceiptDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    order_id: String,
    /// Nomor transaksi (nomor pesanan).
    #[schema(example = "RS-270301-01Z0ZH")]
    transaction_number: String,
    /// Waktu pembayaran diterima.
    #[schema(format = DateTime)]
    paid_at: String,
    /// Nama rekanan pemberi layanan.
    partner_name: String,
    #[schema(example = "QRIS")]
    method_code: String,
    /// Nama metode pembayaran.
    method_name: String,
    /// Harga layanan (satu angka).
    service_price_idr: i64,
    /// PPN; Rp0 untuk layanan bebas PPN (sama dengan ringkasan pembayaran).
    tax_idr: i64,
    /// Ongkos kirim (Rp0 untuk pendaftaran klinik/lab).
    shipping_fee_idr: i64,
    /// Biaya transaksi metode (Rp0 untuk QRIS).
    transaction_fee_idr: i64,
    /// Total yang dibayar = harga layanan + PPN + ongkos kirim + biaya transaksi.
    total_paid_idr: i64,
}

impl PatientPaymentReceiptDto {
    fn from_view(v: PaymentReceiptView) -> Result<Self, E> {
        Ok(Self {
            order_id: v.order_id.hyphenated().to_string(),
            transaction_number: v.transaction_number,
            paid_at: rfc3339(v.paid_at)?,
            partner_name: v.partner_name,
            method_code: v.method_code,
            method_name: v.method_name,
            service_price_idr: v.service_price_idr,
            tax_idr: v.tax_idr,
            shipping_fee_idr: v.shipping_fee_idr,
            transaction_fee_idr: v.transaction_fee_idr,
            total_paid_idr: v.total_paid_idr,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons bukti pembayaran pesanan.
    PatientPaymentReceiptEnvelope {
        data: PatientPaymentReceiptDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons ringkasan pembayaran pesanan.
    PatientPaymentOptionsEnvelope {
        data: PatientPaymentOptionsDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons instruksi pembayaran pesanan.
    PatientPaymentInstructionEnvelope {
        data: PatientPaymentInstructionDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons halaman bayar simulasi.
    PatientPaymentSimulationEnvelope {
        data: PatientPaymentSimulationDto
    }
);

const R401: &str = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.";
const R403: &str = "Bukan akun pasien.";

/// Ringkasan pembayaran pendaftaran klinik/lab Anda (US-801 AC1, AC3): harga layanan, PPN, ongkos kirim, metode yang
/// dapat dipilih beserta biaya transaksi dan total yang dihitung server (QRIS tanpa biaya transaksi), batas bayar,
/// percobaan terakhir, dan batas pembatalan berbayar-kembali (PB-01) selama pesanan menunggu pembayaran. Metode yang
/// belum dapat dipakai tidak ditampilkan.
#[utoipa::path(
    get,
    path = "/patient/v1/clinic-lab-registrations/{order_id}/payment-options",
    tag = "payment",
    operation_id = "clinic_lab_registration_payment_options",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan pendaftaran (UUID).")),
    responses(
        (status = 200, description = "Ringkasan pembayaran.", body = PatientPaymentOptionsEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn payment_options(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    options_response(&state, cid, &principal, &raw, PayableKind::Registration).await
}

async fn options_response(
    state: &AppState,
    cid: CorrelationId,
    principal: &Principal,
    raw: &str,
    kind: PayableKind,
) -> Response {
    let r = async {
        let v = svc::options(
            state.pool(),
            state.clock(),
            state.patient_payments(),
            state.consent_draft_policy(),
            principal,
            order_id(raw)?,
            kind,
        )
        .await?;
        PatientPaymentOptionsDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(state, cid, e),
    }
}

/// Bayar pendaftaran klinik/lab Anda dengan metode terpilih (US-802 AC1, AC4; US-801 AC5): harga dikunci, pembayaran
/// dibuat di payment gateway dengan nominal sama dengan total yang disetujui, lalu aplikasi diarahkan ke halaman
/// pembayaran. Instruksi aktif sebelumnya ditutup (berganti metode). Kiriman ulang dengan `Idempotency-Key` dan isian
/// yang sama mengembalikan instruksi yang sama. Pembayaran baru ditolak tanpa efek bila persetujuan pemrosesan data
/// ditarik, pemrosesan dibatasi, atau versi teks berlaku belum disetujui (gerbang yang sama dengan pemesanan).
#[utoipa::path(
    post,
    path = "/patient/v1/clinic-lab-registrations/{order_id}/payment-attempts",
    tag = "payment",
    operation_id = "clinic_lab_registration_payment_start",
    security(("bearer" = [])),
    params(
        ("order_id" = String, Path, description = "ID pesanan pendaftaran (UUID)."),
        ("Idempotency-Key" = String, Header, description = "UUID per tindakan Bayar; dipakai ulang hanya untuk mengirim ulang isian yang sama (KU-05).")
    ),
    request_body(content = PatientPaymentAttemptRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Instruksi pembayaran (baru atau kiriman ulang dengan kunci yang sama).", body = PatientPaymentInstructionEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: Idempotency-Key tidak ada/bukan UUID, atau badan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3210: pesanan tidak dapat dibayar (bukan Menunggu pembayaran atau batas bayar habis). 3211: metode tidak tersedia. 3212: total berubah; tampilkan total terbaru dan minta persetujuan. 3213: pembayaran belum dapat dibuat. 3220: versi teks persetujuan pemrosesan data yang berlaku belum disetujui (US-104 AC5). 3221: persetujuan ditarik (US-1601 AC2). 3222: pemrosesan dibatasi (US-1603 AC6). 3006: kunci idempotensi dipakai dengan isian berbeda. 3005: status berubah bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: payment gateway menolak atau tidak menjawab dengan benar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: payment gateway melewati batas waktu; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn start_payment(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    headers: HeaderMap,
    body: Result<Json<PatientPaymentAttemptRequest>, JsonRejection>,
) -> Response {
    start_response(
        &state,
        cid,
        &principal,
        &raw,
        &headers,
        body,
        PayableKind::Registration,
    )
    .await
}

async fn start_response(
    state: &AppState,
    cid: CorrelationId,
    principal: &Principal,
    raw: &str,
    headers: &HeaderMap,
    body: Result<Json<PatientPaymentAttemptRequest>, JsonRejection>,
    kind: PayableKind,
) -> Response {
    let r = async {
        let id = order_id(raw)?;
        // Isian dinilai SETELAH kepemilikan (di `svc::start`): pesanan pasien lain selalu `404`.
        let input = idempotency_key(headers).and_then(|key| {
            body.map_err(|e| body_error(&e))
                .and_then(|Json(req)| req.into_input(key))
        });
        let s = svc::start(
            state.pool(),
            state.clock(),
            state.patient_payments(),
            state.consent_draft_policy(),
            principal,
            id,
            kind,
            input,
        )
        .await?;
        PatientPaymentInstructionDto::from_started(s)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(state, cid, e),
    }
}

/// Rincian halaman bayar simulasi (mode simulasi saja, KEPUTUSAN-1773/1797; di luar itu `404`).
#[utoipa::path(
    get,
    path = "/patient/v1/payment-simulations/{gateway_order_ref}",
    tag = "payment",
    operation_id = "patient_payment_simulation_view",
    security(("bearer" = [])),
    params(("gateway_order_ref" = String, Path, description = "Referensi pembayaran (PP-YYMMDD-XXXXXX).")),
    responses(
        (status = 200, description = "Rincian pembayaran simulasi.", body = PatientPaymentSimulationEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: mode simulasi tidak aktif atau referensi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn simulation_view(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let v = svc::simulation_view(
            state.pool(),
            state.clock(),
            state.patient_payments(),
            &principal,
            &raw,
        )
        .await?;
        PatientPaymentSimulationDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Pilih hasil pembayaran simulasi (mode simulasi saja). Hasil berjalan lewat jalur notifikasi dan cek status yang sama
/// dengan payment gateway asli: berhasil mengonfirmasi pesanan; gagal atau kedaluwarsa menutup percobaan sehingga metode
/// lain dapat dipilih.
#[utoipa::path(
    post,
    path = "/patient/v1/payment-simulations/{gateway_order_ref}/outcomes",
    tag = "payment",
    operation_id = "patient_payment_simulation_outcome",
    security(("bearer" = [])),
    params(("gateway_order_ref" = String, Path, description = "Referensi pembayaran (PP-YYMMDD-XXXXXX).")),
    request_body(content = PatientPaymentSimulationOutcomeRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Hasil diterapkan; rincian terbaru.", body = PatientPaymentSimulationEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: mode simulasi tidak aktif atau referensi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3210: percobaan tidak lagi menunggu pembayaran.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: cek status payment gateway gagal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: cek status payment gateway melewati batas waktu.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn simulation_outcome(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PatientPaymentSimulationOutcomeRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let outcome = body
            .map_err(|e| body_error(&e))
            .map(|Json(req)| match req.outcome {
                PatientPaymentSimulationOutcomeDto::Paid => SimulatedOutcome::Paid,
                PatientPaymentSimulationOutcomeDto::Failed => SimulatedOutcome::Failed,
                PatientPaymentSimulationOutcomeDto::Expired => SimulatedOutcome::Expired,
            });
        let v = svc::simulate(
            state.pool(),
            state.clock(),
            state.patient_payments(),
            &principal,
            &raw,
            outcome,
        )
        .await?;
        PatientPaymentSimulationDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Bukti pembayaran pendaftaran klinik/lab Anda (US-804 AC1): nomor transaksi, waktu bayar, rincian harga (harga layanan,
/// PPN, ongkos kirim, biaya transaksi, total), metode, dan nama rekanan pemberi layanan. Tersedia setelah pesanan dibayar,
/// termasuk bila pesanan kemudian dibatalkan atau selesai.
#[utoipa::path(
    get,
    path = "/patient/v1/clinic-lab-registrations/{order_id}/payment-receipt",
    tag = "payment",
    operation_id = "clinic_lab_registration_payment_receipt",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan pendaftaran (UUID).")),
    responses(
        (status = 200, description = "Bukti pembayaran.", body = PatientPaymentReceiptEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3214: pesanan belum dibayar sehingga bukti pembayaran belum ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn payment_receipt(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    receipt_response(&state, cid, &principal, &raw, PayableKind::Registration).await
}

async fn receipt_response(
    state: &AppState,
    cid: CorrelationId,
    principal: &Principal,
    raw: &str,
    kind: PayableKind,
) -> Response {
    let r = async {
        let v = receipt_svc::receipt(state.pool(), principal, order_id(raw)?, kind).await?;
        PatientPaymentReceiptDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(state, cid, e),
    }
}

/// Ringkasan pembayaran sesi konsultasi Anda (US-304 AC2, US-801 AC1/AC3; ADR-038 butir 4): sama dengan ringkasan
/// pendaftaran klinik/lab. Harga = tarif tenaga kesehatan yang berlaku sekarang + margin klinik; batas bayar = penahanan
/// slot. Tidak dapat dibayar (tanpa metode) bila tenaga kesehatan tidak lagi siap melayani atau PPN profesinya belum
/// "Bebas PPN".
#[utoipa::path(
    get,
    path = "/patient/v1/consultation-bookings/{order_id}/payment-options",
    tag = "payment",
    operation_id = "consultation_booking_payment_options",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    responses(
        (status = 200, description = "Ringkasan pembayaran.", body = PatientPaymentOptionsEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan konsultasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn consultation_payment_options(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    options_response(&state, cid, &principal, &raw, PayableKind::Consultation).await
}

/// Bayar sesi konsultasi Anda dengan metode terpilih (US-304 AC2, US-802 AC1/AC4; ADR-038 butir 3.1, 3.6, 4): sama
/// dengan pendaftaran klinik/lab. Instruksi berakhir paling lambat 1 menit sebelum batas bayar. Di transaksi pembuatan,
/// tenaga kesehatan dan PPN profesi diperiksa ulang; harga terkunci menyalin PB-01/PB-02/PB-03 yang berlaku.
#[utoipa::path(
    post,
    path = "/patient/v1/consultation-bookings/{order_id}/payment-attempts",
    tag = "payment",
    operation_id = "consultation_booking_payment_start",
    security(("bearer" = [])),
    params(
        ("order_id" = String, Path, description = "ID pesanan konsultasi (UUID)."),
        ("Idempotency-Key" = String, Header, description = "UUID per tindakan Bayar; dipakai ulang hanya untuk mengirim ulang isian yang sama (KU-05).")
    ),
    request_body(content = PatientPaymentAttemptRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Instruksi pembayaran (baru atau kiriman ulang dengan kunci yang sama).", body = PatientPaymentInstructionEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: Idempotency-Key tidak ada/bukan UUID, atau badan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan konsultasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3210: pesanan tidak dapat dibayar (bukan Menunggu pembayaran, sisa batas bayar kurang dari satu menit sesudah jarak 1 menit, atau tenaga kesehatan tidak lagi siap melayani). 3211: metode tidak tersedia. 3212: total berubah; tampilkan total terbaru dan minta persetujuan. 3213: pembayaran belum dapat dibuat (termasuk PPN profesi belum Bebas PPN). 3220/3221/3222: gerbang persetujuan. 3006: kunci idempotensi dipakai dengan isian berbeda. 3005: status berubah bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: payment gateway menolak atau tidak menjawab dengan benar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan atau parameter tidak tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: payment gateway melewati batas waktu; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn consultation_payment_start(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    headers: HeaderMap,
    body: Result<Json<PatientPaymentAttemptRequest>, JsonRejection>,
) -> Response {
    start_response(
        &state,
        cid,
        &principal,
        &raw,
        &headers,
        body,
        PayableKind::Consultation,
    )
    .await
}

/// Bukti pembayaran sesi konsultasi Anda (US-804 AC1): sama dengan pendaftaran klinik/lab; nama rekanan = klinik
/// penaung tenaga kesehatan.
#[utoipa::path(
    get,
    path = "/patient/v1/consultation-bookings/{order_id}/payment-receipt",
    tag = "payment",
    operation_id = "consultation_booking_payment_receipt",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    responses(
        (status = 200, description = "Bukti pembayaran.", body = PatientPaymentReceiptEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = R403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan konsultasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3214: pesanan belum dibayar sehingga bukti pembayaran belum ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn consultation_payment_receipt(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    receipt_response(&state, cid, &principal, &raw, PayableKind::Consultation).await
}
