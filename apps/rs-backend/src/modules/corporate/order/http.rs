//! Handler pesanan korporat untuk HR (CR-047 Paket 2 dan 3): `GET /v1/corporate/orders`,
//! `GET /v1/corporate/orders/{corporate_order_id}`, `POST /v1/corporate/order-quotes` (ringkasan), dan
//! `POST /v1/corporate/orders` (konfirmasi dengan harga terkunci). CR-051 P4: `POST /v1/corporate/order-participant-previews`
//! (pratinjau peserta pilihan grup) dan `GET /v1/corporate/orders/{corporate_order_id}/participants` (peserta beku
//! pesanan). CR-051 P6: `POST /v1/corporate/orders/{corporate_order_id}/cancel` (pembatalan sebelum dibayar, US-1920).
//! Kebijakan `policy::hr_orders` (HR perusahaan Aktif; perusahaan
//! Menunggu verifikasi/Ditolak `403`, Nonaktif `401` `2004`, token realm lain `401`, oleh middleware). Perusahaan selalu
//! dari keanggotaan sesi. ID bukan UUID, tidak ada, atau milik perusahaan lain = `404` `3001`. Semua rute terdaftar di
//! harness isolasi `tests/corporate_isolation.rs` (H-18). Respons `no-store` (data perusahaan).

use super::cancel;
use super::confirm::{self, ConfirmInput, ConfirmOutcome};
use super::dto::{
    CorporateOrderConfirmRequest, CorporateOrderCreatedEnvelope, CorporateOrderDetailDto,
    CorporateOrderEnvelope, CorporateOrderPageDto, CorporateOrderPageEnvelope,
    CorporateOrderParticipantListEnvelope, CorporateOrderParticipantListParams,
    CorporateOrderParticipantPageDto, CorporateOrderParticipantPreviewDto,
    CorporateOrderParticipantPreviewEnvelope, CorporateOrderParticipantPreviewRequest,
    CorporateOrderQuoteDto, CorporateOrderQuoteEnvelope, CorporateOrderQuoteRequest,
    CorporateOrderSearchParams,
};
use super::participants::{self, OrderParticipantQuery, PreviewInput};
use super::quote::RawOrderRequest;
use super::selection::RawSelection;
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(list_orders))
        .routes(policy::hr_orders(), routes!(get_order))
        .routes(policy::hr_orders(), routes!(quote_order))
        .routes(policy::hr_orders(), routes!(confirm_order))
        .routes(policy::hr_orders(), routes!(preview_participants))
        .routes(policy::hr_orders(), routes!(list_order_participants))
        .routes(policy::hr_orders(), routes!(cancel_order))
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

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_order_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Daftar pesanan perusahaan Anda, terbaru dulu (CR-047 Paket 2; status UP-80), dapat disaring menurut status
/// (TD-854) dan dicari menurut nomor pesanan (TD-910), beserta jumlah per status seluruh pesanan perusahaan untuk tab
/// status. Tanpa harga: harga terkunci ada di detail pesanan.
#[utoipa::path(
    get,
    path = "/v1/corporate/orders",
    tag = "corporate-orders",
    operation_id = "corporate_order_list",
    security(("bearer" = [])),
    params(CorporateOrderSearchParams),
    responses(
        (status = 200, description = "Daftar pesanan perusahaan Anda dan jumlah per status.", body = CorporateOrderPageEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor, limit, status tidak dikenal, atau `q` bukan nomor pesanan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_orders(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    params: Result<Query<CorporateOrderSearchParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        let cursor = match p.cursor.as_deref().map(QueueCursor::parse) {
            None => None,
            Some(Some(c)) => Some(c),
            Some(None) => {
                return Err(CorporateError::Validation(vec![FieldError::new(
                    "cursor",
                    "invalid_format",
                    "Cursor tidak valid",
                )]));
            }
        };
        let number = service::parse_order_number_query(p.q.as_deref())?;
        let page = service::list(
            state.pool(),
            &scope,
            p.status.map(Into::into),
            number.as_deref(),
            cursor,
            p.limit,
        )
        .await?;
        CorporateOrderPageDto::from_page(page)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail satu pesanan perusahaan Anda: ringkasan, harga terkunci saat konfirmasi, dan linimasa status. Pesanan perusahaan lain dijawab sama dengan
/// pesanan yang tidak ada (US-1904 AC3, KU-03).
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}",
    tag = "corporate-orders",
    operation_id = "corporate_order_get",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Detail pesanan.", body = CorporateOrderEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn get_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = service::detail(state.pool(), state.clock(), &scope, id).await?;
        CorporateOrderDetailDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ringkasan pesanan sebelum konfirmasi (US-1906 AC1): harga per peserta, jumlah ditagih (minimal paket bila dipesan
/// kurang), PPN sebagai baris terpisah, dan total. Tidak menyimpan apa pun; harga dikunci saat konfirmasi.
#[utoipa::path(
    post,
    path = "/v1/corporate/order-quotes",
    tag = "corporate-orders",
    operation_id = "corporate_order_quote",
    security(("bearer" = [])),
    request_body(content = CorporateOrderQuoteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Ringkasan pesanan.", body = CorporateOrderQuoteEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Paket tidak ada atau tidak tersedia untuk perusahaan (termasuk paket yang belum siap dijual), atau grup peserta tidak ada, terhapus, atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3121: jumlah peserta melebihi maksimal paket. 3122: pengaturan pajak belum lengkap (tarif, profil pajak klinik atau Ruang Sehat, perlakuan biaya platform). 3131: daftar peserta berubah sejak pratinjau; tinjau daftar terbaru.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (paket, lokasi tidak tersedia untuk paket, alamat, pilihan peserta, sidik peserta), grup terpilih tanpa anggota (`empty_group`), pilihan tanpa peserta (`empty_selection`), atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn quote_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateOrderQuoteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let raw = RawOrderRequest {
        offer_id: &req.catalog_item_id,
        location_kind: req.location_kind.into(),
        onsite_address: req.onsite_address.as_deref(),
        selection: RawSelection {
            group_ids: req.participant_group_ids.as_deref(),
            all_participants: req.all_participants,
        },
        participant_set_version: &req.participant_set_version,
    };
    let r = async {
        let v = confirm::quote(state.pool(), &scope, &raw).await?;
        CorporateOrderQuoteDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Konfirmasi pesanan (US-1906 AC2-AC4): menghitung ulang ringkasan, membuat pesanan berstatus Menunggu pembayaran,
/// dan mengunci harganya dalam satu transaksi beraudit. Kiriman ulang dengan `quote_id` dan isian yang sama
/// mengembalikan pesanan yang sama (`200`, KU-05).
#[utoipa::path(
    post,
    path = "/v1/corporate/orders",
    tag = "corporate-orders",
    operation_id = "corporate_order_confirm",
    security(("bearer" = [])),
    request_body(content = CorporateOrderConfirmRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pesanan dibuat dengan harga terkunci.", body = CorporateOrderCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang: pesanan yang sudah dibuat dengan `quote_id` ini.", body = CorporateOrderEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Paket tidak ada atau tidak lagi tersedia untuk perusahaan, atau grup peserta tidak ada, terhapus, atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3121: jumlah peserta melebihi maksimal paket. 3122: pengaturan pajak belum lengkap (tarif, profil pajak klinik atau Ruang Sehat, perlakuan biaya platform). 3123: harga, pajak, atau ketersediaan berubah sejak ringkasan; tinjau ringkasan terbaru. 3131: daftar peserta berubah sejak pratinjau; tinjau daftar terbaru. 3006: `quote_id` sudah dipakai dengan isian berbeda. 3005: status pesanan sedang diubah bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (rujukan atau versi ringkasan, paket, lokasi, alamat, pilihan peserta, sidik peserta), grup terpilih tanpa anggota (`empty_group`), pilihan tanpa peserta (`empty_selection`), atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn confirm_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateOrderConfirmRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = ConfirmInput {
        order: RawOrderRequest {
            offer_id: &req.catalog_item_id,
            location_kind: req.location_kind.into(),
            onsite_address: req.onsite_address.as_deref(),
            selection: RawSelection {
                group_ids: req.participant_group_ids.as_deref(),
                all_participants: req.all_participants,
            },
            participant_set_version: &req.participant_set_version,
        },
        quote_id: &req.quote_id,
        quote_version: &req.quote_version,
    };
    let r = async {
        let outcome = confirm::confirm(
            state.pool(),
            state.shared_clock(),
            state.corporate_billing(),
            &scope,
            &input,
        )
        .await?;
        let created = matches!(outcome, ConfirmOutcome::Created(_));
        let v = service::detail(state.pool(), state.clock(), &scope, outcome.order_id()).await?;
        Ok::<_, CorporateError>((created, CorporateOrderDetailDto::from_view(v)?))
    }
    .await;
    match r {
        Ok((true, d)) => {
            no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
        }
        Ok((false, d)) => {
            no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Pratinjau peserta pesanan (US-1906 AC1b-AC1e, CR-051 P4): gabungan unik anggota grup terpilih (atau semua peserta
/// aktif), jumlah orang dengan penanda terhadap minimal/maksimal paket, dan `participant_set_version` yang dibawa ke
/// ringkasan dan konfirmasi. Kontak tersamar. Tidak menyimpan apa pun.
#[utoipa::path(
    post,
    path = "/v1/corporate/order-participant-previews",
    tag = "corporate-orders",
    operation_id = "corporate_order_participant_preview",
    security(("bearer" = [])),
    request_body(content = CorporateOrderParticipantPreviewRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pratinjau peserta.", body = CorporateOrderParticipantPreviewEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Paket tidak ada atau tidak tersedia untuk perusahaan, atau grup peserta tidak ada, terhapus, atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (paket, pilihan peserta, cursor, limit) atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn preview_participants(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateOrderParticipantPreviewRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = PreviewInput {
        offer_id: &req.catalog_item_id,
        selection: RawSelection {
            group_ids: req.participant_group_ids.as_deref(),
            all_participants: req.all_participants,
        },
        cursor: req.cursor.as_deref(),
        limit: req.limit,
    };
    match participants::preview(state.pool(), &scope, &input).await {
        Ok(v) => no_store(
            ApiSuccess(
                Success::ok(CorporateOrderParticipantPreviewDto::from_view(v))
                    .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Peserta beku satu pesanan perusahaan Anda (US-1906 AC2, tab Peserta detail pesanan), urut nama; peserta yang tidak
/// lagi terdaftar di akhir, urut ID peserta. Kontak tersamar.
/// Setiap peserta membawa status undangannya (US-1908 AC6-AC8) tanpa data akun pasien. `invitation_counts` = jumlah
/// peserta seluruh pesanan per status undangan, tidak dipengaruhi saringan dan halaman, hanya di halaman pertama (tanpa
/// `cursor`; halaman lanjutan tanpa field ini, TD-2762); `invitation_status` menyaring
/// daftar menurut status undangan, `needs_action` = gagal kirim dan kedaluwarsa (TD-1360).
/// Peserta yang datanya sudah dihapus atau dianonimkan dikirim tanpa nama, kontak, dan nomor induk, tanpa kirim ulang
/// undangan (`registered: false`).
/// Pesanan perusahaan lain dijawab sama dengan pesanan yang tidak ada (KU-03). Pesanan tanpa snapshot = daftar kosong.
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}/participants",
    tag = "corporate-orders",
    operation_id = "corporate_order_participant_list",
    security(("bearer" = [])),
    params(
        ("corporate_order_id" = String, Path, description = "ID pesanan (UUID)."),
        CorporateOrderParticipantListParams
    ),
    responses(
        (status = 200, description = "Peserta pesanan dan ringkasan status undangan.", body = CorporateOrderParticipantListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid: limit, status undangan, atau cursor yang bukan dari `data.next_cursor` daftar dan pesanan ini (dirusak, dari pesanan atau daftar lain, atau bentuk lama berisi ID peserta saja; TD-2240).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_order_participants(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    params: Result<Query<CorporateOrderParticipantListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let page = params
            .as_ref()
            .map(|Query(p)| OrderParticipantQuery {
                cursor: p.cursor.as_deref(),
                limit: p.limit,
                filter: p.invitation_status.map(Into::into),
            })
            .map_err(|_| {
                CorporateError::Validation(vec![FieldError::new(
                    "$query",
                    "invalid_format",
                    "Parameter tidak valid",
                )])
            });
        let page = participants::order_participants(
            state.pool(),
            state.clock(),
            state.corporate_invitations().settings(),
            &scope,
            id,
            page,
        )
        .await?;
        CorporateOrderParticipantPageDto::from_page(page)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Batalkan pesanan perusahaan Anda yang masih Menunggu pembayaran (US-1920 AC1): pesanan dan invoice berlakunya
/// dibatalkan dalam satu transaksi beraudit, tanpa invoice pengganti, dan tidak dapat dikembalikan. Kiriman ulang atas
/// pesanan yang sudah dibatalkan dijawab pesanan yang sama tanpa efek (`200`, KU-05). Pesanan perusahaan lain dijawab
/// sama dengan pesanan yang tidak ada (US-1904 AC3, KU-03). Tanpa badan permintaan.
#[utoipa::path(
    post,
    path = "/v1/corporate/orders/{corporate_order_id}/cancel",
    tag = "corporate-orders",
    operation_id = "corporate_order_cancel",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Pesanan Dibatalkan (baru dibatalkan, atau sudah dibatalkan sebelumnya).", body = CorporateOrderEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak), atau keanggotaan HR berakhir saat permintaan diproses.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pesanan tidak lagi Menunggu pembayaran (Lunas, terjadwal, atau selesai) atau invoicenya baru saja diubah; hubungi Layanan Pelanggan. 3133: invoice pesanan sudah menerima pembayaran (termasuk sebagian); hubungi Layanan Pelanggan. 3152: masih ada instruksi pembayaran aktif untuk invoice pesanan; lanjutkan instruksi itu atau tunggu sampai berakhir (US-1920 AC10).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let outcome = cancel::cancel(state.pool(), state.clock(), &scope, id).await?;
        let v = service::detail(state.pool(), state.clock(), &scope, id).await?;
        Ok::<_, CorporateError>((outcome, CorporateOrderDetailDto::from_view(v)?))
    }
    .await;
    match r {
        // Baru dibatalkan dan kiriman ulang dijawab sama (AC5, KU-05).
        Ok((_, d)) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
