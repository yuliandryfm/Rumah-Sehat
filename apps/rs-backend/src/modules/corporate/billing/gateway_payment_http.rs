//! Handler pembayaran invoice korporat lewat payment gateway untuk HR (CR-057 Paket 3, US-1921):
//! `GET /v1/corporate/invoices/{b2b_invoice_id}/payment-options`, `POST .../payment-attempts`, dan
//! `POST .../payment-instruction-resumes`. Kebijakan `policy::hr_orders`; perusahaan dari keanggotaan sesi; invoice
//! perusahaan lain = `404` `3001` tanpa efek (harness `tests/corporate_isolation.rs`). Respons `no-store` (tautan
//! halaman pembayaran DOKU hanya ada di respons, tidak disimpan dan tidak dicatat).

use super::gateway_payment::{
    self as svc, AttemptView, MethodOption, PaymentOptions, StartInput, StartedPayment,
};
use super::gateway_payment_domain::AttemptStatus;
use super::gateway_payment_sim::{self as sim, SimulationView};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::modules::payment::api::SimulatedOutcome;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{CorporateScope, PolicyRouter};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(payment_options))
        .routes(policy::hr_orders(), routes!(start_payment))
        .routes(policy::hr_orders(), routes!(resume_payment))
        .routes(policy::hr_orders(), routes!(simulation_view))
        .routes(policy::hr_orders(), routes!(simulation_outcome))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_invoice_payment_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CorporateError::BadRequest,
    }
}

fn rfc3339(t: time::OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp_format"))
}

/// Status percobaan pembayaran untuk HR.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporatePaymentAttemptStatusDto {
    /// Sedang dibuat di payment gateway.
    Created,
    /// Halaman pembayaran tersedia; menunggu pembayaran.
    InstructionIssued,
    /// Dana diterima dan invoice dilunasi.
    Captured,
    /// Masa berlaku instruksi habis tanpa pembayaran.
    Expired,
    /// Payment gateway menolak pembuatan pembayaran.
    Failed,
    /// Dibatalkan karena HR mengganti metode pembayaran, atau karena invoice sudah dilunasi lewat instruksi lain; jangan
    /// bayar ke instruksi ini.
    Cancelled,
}

impl From<AttemptStatus> for CorporatePaymentAttemptStatusDto {
    fn from(s: AttemptStatus) -> Self {
        match s {
            AttemptStatus::Created => Self::Created,
            AttemptStatus::InstructionIssued => Self::InstructionIssued,
            AttemptStatus::Captured => Self::Captured,
            AttemptStatus::Expired => Self::Expired,
            AttemptStatus::Failed => Self::Failed,
            AttemptStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// Satu metode pembayaran yang dapat dipilih, dengan biaya dan nominal yang dihitung server dari tarif berlaku.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporatePaymentMethodDto {
    /// Tarif yang dipakai (dikirim kembali saat membayar; tarif berubah = `3155`).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8061")]
    payment_method_fee_id: String,
    #[schema(example = "QRIS")]
    method_code: String,
    display_name: String,
    /// Biaya layanan pembayaran yang dibayar perusahaan (Rp0 untuk QRIS).
    fee_idr: i64,
    /// Nominal yang dibayar = total invoice + biaya.
    amount_idr: i64,
}

impl From<MethodOption> for CorporatePaymentMethodDto {
    fn from(m: MethodOption) -> Self {
        Self {
            payment_method_fee_id: m.fee_id.hyphenated().to_string(),
            method_code: m.method_code,
            display_name: m.display_name,
            fee_idr: m.fee_idr,
            amount_idr: m.amount_idr,
        }
    }
}

/// Percobaan pembayaran (tanpa referensi penyedia).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporatePaymentAttemptDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8062")]
    b2b_payment_attempt_id: String,
    method_code: String,
    /// Nama tampilan tarif terkunci percobaan ini; tetap ada walau metode tidak lagi ditawarkan.
    #[schema(example = "Virtual Account Bank Contoh")]
    method_display_name: String,
    invoice_amount_idr: i64,
    fee_idr: i64,
    amount_idr: i64,
    /// Status efektif: instruksi yang lewat masa berlaku tampil `expired`.
    status: CorporatePaymentAttemptStatusDto,
    #[schema(format = DateTime)]
    created_at: String,
    /// Batas waktu pembayaran instruksi (tidak pernah melewati akhir hari jatuh tempo invoice, WIB).
    #[schema(format = DateTime)]
    expires_at: String,
}

impl CorporatePaymentAttemptDto {
    fn from_view(v: AttemptView) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_payment_attempt_id: v.id.hyphenated().to_string(),
            method_code: v.method_code,
            method_display_name: v.method_display_name,
            invoice_amount_idr: v.invoice_amount_idr,
            fee_idr: v.fee_idr,
            amount_idr: v.amount_idr,
            status: v.status.into(),
            created_at: rfc3339(v.created_at)?,
            expires_at: rfc3339(v.expires_at)?,
        })
    }
}

/// Pilihan pembayaran satu invoice.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoicePaymentOptionsDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    b2b_invoice_id: String,
    invoice_amount_idr: i64,
    /// Invoice Terbit, belum lewat jatuh tempo, dan pesanannya Menunggu pembayaran.
    payable: bool,
    /// Metode yang dapat dipilih; kosong = invoice belum dapat dibayar lewat payment gateway.
    methods: Vec<CorporatePaymentMethodDto>,
    /// Percobaan terakhir, bila ada.
    attempt: Option<CorporatePaymentAttemptDto>,
}

impl CorporateInvoicePaymentOptionsDto {
    fn from_view(v: PaymentOptions) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_invoice_id: v.invoice_id.hyphenated().to_string(),
            invoice_amount_idr: v.invoice_amount_idr,
            payable: v.payable,
            methods: v.methods.into_iter().map(Into::into).collect(),
            attempt: v
                .attempt
                .map(CorporatePaymentAttemptDto::from_view)
                .transpose()?,
        })
    }
}

/// Isian pembuatan percobaan pembayaran.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporatePaymentAttemptRequest {
    /// UUID dibuat klien per tindakan "Bayar". Kiriman ulang dengan kunci dan isian sama mengembalikan instruksi yang
    /// sama; isian berbeda = `3006`.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8063")]
    idempotency_key: String,
    #[schema(example = "QRIS")]
    method_code: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8061")]
    payment_method_fee_id: String,
    /// Biaya yang ditampilkan dan disetujui HR.
    fee_idr: i64,
    /// Ganti metode: ID percobaan aktif yang hendak diganti (dari `attempt` pilihan pembayaran). Percobaan itu
    /// dibatalkan di transaksi yang sama dengan pembuatan instruksi baru. Tanpa field ini, atau bila percobaan aktif
    /// bukan yang dirujuk, instruksi aktif yang masih berlaku = `3152`.
    #[serde(default)]
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8070")]
    replaces_b2b_payment_attempt_id: Option<String>,
}

fn parse_uuid(field: &'static str, raw: &str) -> Result<Uuid, CorporateError> {
    Uuid::parse_str(raw).map_err(|_| {
        CorporateError::Validation(vec![FieldError::new(
            field,
            "invalid_format",
            "Format tidak valid",
        )])
    })
}

impl CorporatePaymentAttemptRequest {
    fn into_input(self) -> Result<StartInput, CorporateError> {
        let method_ok = !self.method_code.is_empty()
            && self.method_code.len() <= 64
            && self
                .method_code
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if !method_ok {
            return Err(CorporateError::Validation(vec![FieldError::new(
                "method_code",
                "invalid_format",
                "Format tidak valid",
            )]));
        }
        if !(0..=999_999_999_999).contains(&self.fee_idr) {
            return Err(CorporateError::Validation(vec![FieldError::new(
                "fee_idr",
                "out_of_range",
                "Nilai di luar batas",
            )]));
        }
        Ok(StartInput {
            idempotency_key: parse_uuid("idempotency_key", &self.idempotency_key)?,
            payment_method_fee_id: parse_uuid(
                "payment_method_fee_id",
                &self.payment_method_fee_id,
            )?,
            method_code: self.method_code,
            fee_idr: self.fee_idr,
            replaces_attempt_id: self
                .replaces_b2b_payment_attempt_id
                .as_deref()
                .map(|v| parse_uuid("replaces_b2b_payment_attempt_id", v))
                .transpose()?,
        })
    }
}

/// Instruksi pembayaran: tautan halaman pembayaran DOKU (jangan disimpan atau dicatat).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporatePaymentInstructionDto {
    attempt: CorporatePaymentAttemptDto,
    /// Tautan halaman pembayaran DOKU Checkout.
    #[schema(example = "https://sandbox.doku.com/checkout-link-v2/contoh")]
    redirect_url: String,
}

impl CorporatePaymentInstructionDto {
    fn from_started(s: StartedPayment) -> Result<Self, CorporateError> {
        Ok(Self {
            attempt: CorporatePaymentAttemptDto::from_view(s.attempt)?,
            redirect_url: s.redirect_url.expose().clone(),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pilihan pembayaran invoice.
    CorporateInvoicePaymentOptionsEnvelope {
        data: CorporateInvoicePaymentOptionsDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons instruksi pembayaran.
    CorporatePaymentInstructionEnvelope {
        data: CorporatePaymentInstructionDto
    }
);

/// Pilihan pembayaran invoice perusahaan Anda (US-1921 AC1-AC3, AC8): metode yang dapat dipilih beserta biaya dan
/// nominal yang dihitung server, serta status percobaan terakhir. Metode yang belum dapat dipakai tidak ditampilkan
/// (tanpa sebab internal).
#[utoipa::path(
    get,
    path = "/v1/corporate/invoices/{b2b_invoice_id}/payment-options",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_payment_options",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID) atau nomor invoice (IV-YYMMDD-XXXXXX).")),
    responses(
        (status = 200, description = "Pilihan pembayaran.", body = CorporateInvoicePaymentOptionsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn payment_options(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let v = svc::options(
            state.pool(),
            state.clock(),
            state.corporate_payments(),
            &scope,
            &raw,
        )
        .await?;
        CorporateInvoicePaymentOptionsDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Bayar invoice perusahaan Anda dengan metode terpilih (US-1921 AC2-AC9): membuat instruksi pembayaran DOKU dan
/// mengembalikan tautan halaman pembayarannya. Invoice baru Lunas setelah pembayaran dikonfirmasi payment gateway.
/// Selama invoice belum dibayar, HR dapat mengganti metode walau instruksi sebelumnya masih berlaku dengan menyebut
/// `replaces_b2b_payment_attempt_id`: instruksi lama dibatalkan dan tidak boleh dibayar lagi.
#[utoipa::path(
    post,
    path = "/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_payment_start",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID) atau nomor invoice (IV-YYMMDD-XXXXXX).")),
    request_body(content = CorporatePaymentAttemptRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Instruksi pembayaran (baru atau kiriman ulang dengan kunci yang sama).", body = CorporatePaymentInstructionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3151: pembayaran belum dapat dibuat (rekening klinik, perjanjian, tarif, atau konfigurasi pembayaran belum siap). 3150: metode tidak tersedia untuk invoice ini. 3152: masih ada instruksi pembayaran aktif yang tidak dirujuk `replaces_b2b_payment_attempt_id` (ganti metode: kirim ID percobaan aktif itu). 3153: invoice tidak dapat dibayar (Lunas, Dibatalkan, lewat jatuh tempo, digantikan, atau pesanannya Dibatalkan). 3155: biaya metode berubah; periksa rincian terbaru. 3006: kunci idempotensi sudah dipakai dengan isian berbeda. 3005: status sedang berubah bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: payment gateway menolak atau tidak menjawab dengan benar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: payment gateway melewati batas waktu; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn start_payment(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporatePaymentAttemptRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let input = body
            .map_err(|e| body_error(&e))
            .and_then(|Json(req)| req.into_input());
        let s = svc::start(
            state.pool(),
            state.clock(),
            state.corporate_payments(),
            &scope,
            &raw,
            input,
        )
        .await?;
        CorporatePaymentInstructionDto::from_started(s)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Lanjutkan instruksi pembayaran aktif invoice perusahaan Anda (US-1921 AC6): mengambil ulang tautan halaman pembayaran
/// yang sama tanpa membuat instruksi baru.
#[utoipa::path(
    post,
    path = "/v1/corporate/invoices/{b2b_invoice_id}/payment-instruction-resumes",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_payment_resume",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID) atau nomor invoice (IV-YYMMDD-XXXXXX).")),
    responses(
        (status = 200, description = "Instruksi pembayaran aktif.", body = CorporatePaymentInstructionEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: tidak ada instruksi aktif (kedaluwarsa, gagal, atau belum dibuat). 3153: invoice sudah Lunas. 3151: pembayaran belum dapat dibuat.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: payment gateway menolak atau tidak menjawab dengan benar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: payment gateway melewati batas waktu.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn resume_payment(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let s = svc::resume(
            state.pool(),
            state.clock(),
            state.corporate_payments(),
            &scope,
            &raw,
        )
        .await?;
        CorporatePaymentInstructionDto::from_started(s)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Halaman bayar tiruan (KEPUTUSAN-1773): rincian percobaan simulasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporatePaymentSimulationDto {
    /// Referensi pembayaran (`KP-YYMMDD-XXXXXX`).
    #[schema(example = "KP-270310-ABCDEF")]
    gateway_order_ref: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    b2b_invoice_id: String,
    #[schema(example = "IV-270301-ABCDEF")]
    invoice_number: String,
    /// Nama metode seperti di daftar metode yang dipilih HR (nama tampilan tarif terkunci percobaan ini).
    #[schema(example = "Virtual Account Bank Contoh")]
    method_display_name: String,
    attempt: CorporatePaymentAttemptDto,
}

impl CorporatePaymentSimulationDto {
    fn from_view(v: SimulationView) -> Result<Self, CorporateError> {
        Ok(Self {
            gateway_order_ref: v.gateway_order_ref,
            b2b_invoice_id: v.invoice_id.hyphenated().to_string(),
            invoice_number: v.invoice_number,
            method_display_name: v.method_display_name,
            attempt: CorporatePaymentAttemptDto::from_view(v.attempt)?,
        })
    }
}

/// Hasil pembayaran yang dipilih di halaman bayar tiruan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporatePaymentSimulationOutcomeDto {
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
pub(super) struct CorporatePaymentSimulationOutcomeRequest {
    outcome: CorporatePaymentSimulationOutcomeDto,
}

envelope_schema!(
    /// Bentuk dokumentasi respons halaman bayar tiruan.
    CorporatePaymentSimulationEnvelope {
        data: CorporatePaymentSimulationDto
    }
);

/// SIMULASI (demo, KEPUTUSAN-1773): rincian halaman bayar tiruan untuk referensi pembayaran perusahaan Anda. Hanya aktif
/// bila server berjalan dalam mode simulasi pembayaran (tidak pernah di production); selain itu `404`.
#[utoipa::path(
    get,
    path = "/v1/corporate/payment-simulations/{gateway_order_ref}",
    tag = "corporate-invoices",
    operation_id = "corporate_payment_simulation_view",
    security(("bearer" = [])),
    params(("gateway_order_ref" = String, Path, description = "Referensi pembayaran (KP-YYMMDD-XXXXXX).")),
    responses(
        (status = 200, description = "Rincian pembayaran simulasi.", body = CorporatePaymentSimulationEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mode simulasi tidak aktif atau referensi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn simulation_view(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let v = sim::view(
            state.pool(),
            state.clock(),
            state.corporate_payments(),
            &scope,
            &raw,
        )
        .await?;
        CorporatePaymentSimulationDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// SIMULASI (demo, KEPUTUSAN-1773): pilih hasil pembayaran (berhasil, gagal, atau kedaluwarsa). Hasil dijalankan lewat
/// notifikasi bertanda tangan dan cek status yang sama dengan payment gateway sungguhan; invoice Lunas hanya bila
/// pembayaran berhasil terkonfirmasi. Hanya aktif dalam mode simulasi pembayaran; selain itu `404`.
#[utoipa::path(
    post,
    path = "/v1/corporate/payment-simulations/{gateway_order_ref}/outcomes",
    tag = "corporate-invoices",
    operation_id = "corporate_payment_simulation_outcome",
    security(("bearer" = [])),
    params(("gateway_order_ref" = String, Path, description = "Referensi pembayaran (KP-YYMMDD-XXXXXX).")),
    request_body(content = CorporatePaymentSimulationOutcomeRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Hasil diterapkan; rincian terbaru.", body = CorporatePaymentSimulationEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mode simulasi tidak aktif atau referensi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pembayaran tidak lagi menunggu (sudah dibayar, gagal, atau kedaluwarsa).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: cek status payment gateway gagal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: cek status payment gateway melewati batas waktu.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn simulation_outcome(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporatePaymentSimulationOutcomeRequest>, JsonRejection>,
) -> Response {
    let r = async {
        // Isian dinilai SETELAH kepemilikan (di `sim::simulate`): referensi perusahaan lain selalu `404` `3001`,
        // apa pun isiannya (ADR-028, harness H-18).
        let outcome = body
            .map_err(|e| body_error(&e))
            .map(|Json(req)| match req.outcome {
                CorporatePaymentSimulationOutcomeDto::Paid => SimulatedOutcome::Paid,
                CorporatePaymentSimulationOutcomeDto::Failed => SimulatedOutcome::Failed,
                CorporatePaymentSimulationOutcomeDto::Expired => SimulatedOutcome::Expired,
            });
        let v = sim::simulate(
            state.pool(),
            state.clock(),
            state.corporate_payments(),
            &scope,
            &raw,
            outcome,
        )
        .await?;
        CorporatePaymentSimulationDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
