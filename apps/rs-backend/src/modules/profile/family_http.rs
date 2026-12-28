//! Handler anggota keluarga (`/patient/v1`, US-108, US-109). Setiap rute berkebijakan akun pasien (`policy.rs`);
//! token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum handler. Handler hanya mengurai DTO,
//! memanggil satu fungsi `api`, dan memetakan hasil ke envelope ADR-034. ID anggota keluarga milik akun lain, ID
//! pemilik akun sendiri, dan ID yang tidak ada dijawab `404` yang sama (KU-03).

use super::api::{
    FamilyMemberView, NewFamilyMemberInput, ProfileError, add_family_member, delete_family_member,
    family_member_requirements, get_family_member, list_family_members, list_history_recipients,
    update_family_member,
};
use super::family_dto::{
    AddFamilyMemberRequest, FamilyMemberCreatedEnvelope, FamilyMemberDto, FamilyMemberEnvelope,
    FamilyMemberListDto, FamilyMemberListEnvelope, FamilyRequirementsDto,
    FamilyRequirementsEnvelope, FamilyRequirementsParams, HistoryRecipientListDto,
    HistoryRecipientListEnvelope, UpdateFamilyMemberRequest,
};
use super::http::{body_error, care_recipient_id as parse_id, fail};
use super::policy;
use crate::app::AppState;
use crate::http_support::ApiSuccess;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

/// Pola rute untuk security log dan audit (bukan URL berisi ID).
const MEMBERS_ROUTE: &str = "/patient/v1/family-members";
const MEMBER_ROUTE: &str = "/patient/v1/family-members/{care_recipient_id}";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(family_requirements))
        .routes(policy::patient(), routes!(history_recipients))
        .routes(policy::patient(), routes!(family_list, family_add))
        .routes(
            policy::patient(),
            routes!(family_get, family_update, family_delete),
        )
}

fn member_response(
    state: &AppState,
    cid: CorrelationId,
    created: bool,
    r: Result<FamilyMemberView, ProfileError>,
) -> Response {
    let dto = r.and_then(|v| {
        FamilyMemberDto::from_view(v).map_err(|_| ProfileError::Internal("family_dto"))
    });
    match dto {
        Ok(d) => {
            let success = if created {
                Success::created(d)
            } else {
                Success::ok(d)
            };
            ApiSuccess(success.with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(state, cid, e),
    }
}

fn list_response(
    state: &AppState,
    cid: CorrelationId,
    r: Result<Vec<FamilyMemberView>, ProfileError>,
) -> Response {
    let dto = r.and_then(|v| {
        FamilyMemberListDto::from_views(v).map_err(|_| ProfileError::Internal("family_dto"))
    });
    match dto {
        Ok(d) => ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(state, cid, e),
    }
}

fn uuid_field(raw: &str, field: &str, message: &str) -> Result<Uuid, FieldError> {
    Uuid::parse_str(raw).map_err(|_| FieldError::new(field, "invalid_format", message))
}

/// Dokumen dan teks persetujuan yang diminta untuk anggota keluarga bertanggal lahir tertentu (US-108 AC6): alur
/// dewasa (foto KTP + pernyataan pemilik akun) atau anak (foto Kartu Keluarga + persetujuan orang tua/wali)
/// ditentukan sistem, bukan dipilih pasien: dewasa mulai genap 17 tahun menurut tanggal WIB (KEPUTUSAN-2804). Tampilkan
/// teks ini dan kirim versi serta butir yang dipilih saat menambah.
#[utoipa::path(
    get,
    path = "/patient/v1/family-member-requirements",
    tag = "profile",
    operation_id = "family_member_requirements_get",
    security(("bearer" = [])),
    params(FamilyRequirementsParams),
    responses(
        (status = 200, description = "Persyaratan.", body = FamilyRequirementsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Tanggal lahir tidak sah, di masa depan, atau lebih dari 120 tahun lalu (1001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia, termasuk belum ada teks persetujuan yang berlaku.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn family_requirements(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
    params: Result<Query<FamilyRequirementsParams>, QueryRejection>,
) -> Response {
    let Query(p) = match params {
        Ok(p) => p,
        Err(_) => {
            return fail(
                &state,
                cid,
                ProfileError::Validation(vec![FieldError::new(
                    "$query",
                    "invalid_format",
                    "Parameter tidak valid",
                )]),
            );
        }
    };
    let r = family_member_requirements(
        state.identity(),
        state.consent_draft_policy(),
        &p.birth_date,
    )
    .await
    .and_then(|v| {
        FamilyRequirementsDto::from_view(v).map_err(|_| ProfileError::Internal("family_dto"))
    });
    match r {
        Ok(d) => ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Daftar anggota keluarga aktif akun pemanggil beserta status identitasnya (AB-05). Anggota yang dihapus tidak
/// tampil (US-109 AC3). `ktp_required` menandai anak terdaftar dengan Kartu Keluarga yang kini genap 17 tahun
/// (KEPUTUSAN-2808); pemesanan untuknya tetap berjalan.
#[utoipa::path(
    get,
    path = "/patient/v1/family-members",
    tag = "profile",
    operation_id = "family_member_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar anggota keluarga.", body = FamilyMemberListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn family_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = list_family_members(state.identity(), &principal).await;
    list_response(&state, cid, r)
}

/// Penerima layanan akun pemanggil untuk pilihan "Tampilkan untuk" di riwayat konsultasi dan hasil lab (TD-1641):
/// pemilik akun, anggota keluarga aktif (urut ditambahkan), lalu anggota keluarga yang sudah dihapus (`is_deleted`,
/// US-310 AC3) yang punya riwayat layanan (pesanan konsultasi atau hasil lab). Anggota yang dihapus hanya untuk
/// saringan riwayat, tidak untuk pemesanan. Daftar ringkas tanpa NIK dan data klinis.
#[utoipa::path(
    get,
    path = "/patient/v1/history-recipients",
    tag = "profile",
    operation_id = "history_recipient_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar penerima layanan untuk saringan riwayat.", body = HistoryRecipientListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn history_recipients(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = list_history_recipients(state.identity(), &principal)
        .await
        .and_then(|v| {
            HistoryRecipientListDto::from_views(v)
                .map_err(|_| ProfileError::Internal("history_recipient_dto"))
        });
    match r {
        Ok(d) => ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Tambah anggota keluarga (US-108 AC1-AC6). Satu permintaan membawa data diri, NIK, slot foto dokumen (KTP untuk
/// dewasa, Kartu Keluarga untuk anak, sesuai `document_type` persyaratan), serta pernyataan dewasa atau persetujuan
/// orang tua/wali. Anggota keluarga, dokumen, dan bukti persetujuan tersimpan bersama dengan status identitas
/// "Menunggu verifikasi"; verifikasi manual oleh Verifikator.
#[utoipa::path(
    post,
    path = "/patient/v1/family-members",
    tag = "profile",
    operation_id = "family_member_create",
    security(("bearer" = [])),
    request_body(content = AddFamilyMemberRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Anggota keluarga ditambahkan; status identitas Menunggu verifikasi.", body = FamilyMemberCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Slot unggah tidak ada atau bukan milik akun ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3104: versi teks persetujuan sudah berganti, muat ulang persyaratan. 3206: data diri pendaftaran belum dikonfirmasi. 3216: NIK sudah tercatat untuk pemilik akun atau anggota keluarga lain di akun ini (US-108 AC4, AC5). 3218: jumlah anggota keluarga mencapai batas. 3228: persetujuan pemrosesan data ditarik (US-1601 AC2). 3229: pemrosesan data dibatasi (US-1603 AC6).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi 5.242.880 byte, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas menurut isinya bukan JPG/PNG, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid per field (1001), termasuk pernyataan atau persetujuan wajib yang tidak dipilih (`accepted_consent_item_ids`, US-108 AC3); slot tidak valid atau berkas belum diunggah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn family_add(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<AddFamilyMemberRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let mut errors = Vec::new();
    let slot = uuid_field(
        &req.upload_slot_id,
        "upload_slot_id",
        "ID slot unggah tidak valid",
    )
    .map_err(|e| errors.push(e))
    .ok();
    let version = uuid_field(
        &req.consent_text_version_id,
        "consent_text_version_id",
        "ID versi teks persetujuan tidak valid",
    )
    .map_err(|e| errors.push(e))
    .ok();
    let items: Option<Vec<Uuid>> = req
        .accepted_consent_item_ids
        .iter()
        .map(|i| Uuid::parse_str(i).ok())
        .collect();
    if items.is_none() {
        errors.push(FieldError::new(
            "accepted_consent_item_ids",
            "invalid_format",
            "ID butir persetujuan tidak valid",
        ));
    }
    let (Some(slot), Some(version), Some(items)) = (slot, version, items) else {
        return fail(&state, cid, ProfileError::Validation(errors));
    };
    let input = NewFamilyMemberInput {
        full_name: &req.full_name,
        relationship: req.relationship(),
        birth_date: &req.birth_date,
        sex: req.sex.as_str(),
        nik: &req.nik,
        upload_slot_id: slot,
        consent_text_version_id: version,
        accepted_consent_item_ids: &items,
    };
    let r = add_family_member(
        state.identity(),
        state.consent_draft_policy(),
        &principal,
        MEMBERS_ROUTE,
        &input,
    )
    .await;
    member_response(&state, cid, true, r)
}

/// Satu anggota keluarga milik pemanggil.
#[utoipa::path(
    get,
    path = "/patient/v1/family-members/{care_recipient_id}",
    tag = "profile",
    operation_id = "family_member_get",
    security(("bearer" = [])),
    params(("care_recipient_id" = String, Path, description = "ID penerima layanan anggota keluarga (UUID).")),
    responses(
        (status = 200, description = "Anggota keluarga.", body = FamilyMemberEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Anggota keluarga tidak ada, sudah dihapus, atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn family_get(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = match parse_id(&raw) {
        Ok(id) => id,
        Err(e) => return fail(&state, cid, e),
    };
    let r = get_family_member(state.identity(), &principal, MEMBER_ROUTE, id).await;
    member_response(&state, cid, false, r)
}

/// Ubah data diri anggota keluarga (US-109 AC1, penggantian penuh). Nama atau tanggal lahir yang berubah saat status
/// "Disetujui" mengembalikan status ke "Menunggu verifikasi". NIK dan foto dokumen diganti lewat pengajuan identitas
/// (`identity-submissions`). Simpan tanpa perubahan tidak mencatat event.
#[utoipa::path(
    put,
    path = "/patient/v1/family-members/{care_recipient_id}",
    tag = "profile",
    operation_id = "family_member_update",
    security(("bearer" = [])),
    params(("care_recipient_id" = String, Path, description = "ID penerima layanan anggota keluarga (UUID).")),
    request_body(content = UpdateFamilyMemberRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Tersimpan; data dan status identitas sesudahnya.", body = FamilyMemberEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Anggota keluarga tidak ada, sudah dihapus, atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3217: tanggal lahir baru memindahkan anggota keluarga antara alur dewasa (KTP) dan anak (Kartu Keluarga); hapus lalu tambahkan kembali. 3005: transisi status kalah oleh keputusan lain. 3228: persetujuan pemrosesan data ditarik (US-1601 AC2). 3229: pemrosesan data dibatasi (US-1603 AC6).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid per field (1001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn family_update(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<UpdateFamilyMemberRequest>, JsonRejection>,
) -> Response {
    let id = match parse_id(&raw) {
        Ok(id) => id,
        Err(e) => return fail(&state, cid, e),
    };
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r =
        update_family_member(state.identity(), &principal, MEMBER_ROUTE, id, &req.input()).await;
    member_response(&state, cid, false, r)
}

/// Hapus anggota keluarga (US-109 AC3, soft delete): tidak tampil lagi, riwayat dan bukti tetap tersimpan.
/// Menambahkan kembali NIK yang sama kemudian menjadi entri baru (US-109 AC4). Respons memuat daftar sesudahnya.
/// Ditolak selama anggota keluarga masih punya pesanan terjadwal terbayar yang belum selesai (US-109 AC2).
#[utoipa::path(
    delete,
    path = "/patient/v1/family-members/{care_recipient_id}",
    tag = "profile",
    operation_id = "family_member_delete",
    security(("bearer" = [])),
    params(("care_recipient_id" = String, Path, description = "ID penerima layanan anggota keluarga (UUID).")),
    responses(
        (status = 200, description = "Dihapus; daftar anggota keluarga sesudahnya.", body = FamilyMemberListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Anggota keluarga tidak ada, sudah dihapus, atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3219: anggota keluarga masih punya pesanan terjadwal yang sudah dibayar dan belum selesai (Terkonfirmasi atau Check-in); hapus setelah pesanan selesai atau dibatalkan (US-109 AC2). Tanpa efek.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn family_delete(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = match parse_id(&raw) {
        Ok(id) => id,
        Err(e) => return fail(&state, cid, e),
    };
    let r = delete_family_member(state.identity(), &principal, MEMBER_ROUTE, id).await;
    list_response(&state, cid, r)
}
