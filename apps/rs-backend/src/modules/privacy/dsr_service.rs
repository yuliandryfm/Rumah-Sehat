//! Use case permintaan hak subjek data sisi pasien (US-1602; DD A17.1-A17.3; T1 EP-16).
//!
//! - Pengajuan ([`submit`]): akun pasien, autentikasi ulang `auth_time` ≤ 5 menit (aturan bersama
//!   `corporate::api::require_recent_authentication`, KEPUTUSAN-910; `401` `2008` tanpa efek), penerima layanan milik
//!   akun pemanggil (KU-03; milik akun lain = `404` identik dengan tidak ada), keterangan opsional dienkripsi DEK
//!   wadah `data_subject_request`. Permintaan, riwayat versi 1 "Diterima", proyeksi, dan event audit E-13 ditulis
//!   di satu `audit::in_audited_tx` (ADR-009 butir 2); panggilan Transit (DEK) sebelum transaksi (KEPUTUSAN-125).
//!   Batas waktu = waktu pengajuan + 3 x 24 jam (US-1603 AC1, AC4).
//! - Daftar dan detail ([`list_own`], [`own_request`]): hanya permintaan pasien akun pemanggil; detail memuat
//!   tahap penanganan (riwayat status, US-1602 AC2) dan tanggapan tertulis Petugas PDP bila sudah diputuskan (US-1603
//!   AC3: tanggapan diterima pasien di aplikasi). Permintaan milik pasien lain = `404` dan penolakannya dicatat
//!   E-05 hasil gagal (data pribadi, KU-03).
//!
//! Tidak pernah mencatat isi keterangan, nomor permintaan, atau ID subjek di application log.

use super::dsr_domain::{
    Actor, DataSubjectRequestType, REQUEST_NUMBER_ATTEMPTS, RequestRules, RequestStatus, due_at,
    normalize_detail, request_number,
};
use super::dsr_repo::{
    self as repo, EventDetails, NewRequest, RepoError, RequestHeader, RequestStatusStore,
};
use super::dsr_staff_repo as staff_repo;
use super::error::RequestError;
use crate::modules::corporate::api as corporate;
use crate::modules::profile::api::{self as profile, ProfileError};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange,
    FieldRule, ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value,
    in_audited_tx,
};
use authz::{
    AccountType, Principal, SensitiveTarget, Sensitivity, care_recipient_access,
    visible_sensitive_object,
};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, DataKeyring, EncryptionContext, fill_random,
    insert_data_key, load_data_key,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid, new_id};
use status_flow::TransitionError;
use std::fmt;
use time::OffsetDateTime;

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Pola rute untuk catatan penolakan (bukan URL berisi ID).
const ROUTE_SUBMIT: &str = "/patient/v1/data-subject-requests";
const ROUTE_DETAIL: &str = "/patient/v1/data-subject-requests/{request_id}";

/// Objek audit E-13 permintaan hak subjek data: hanya jenis dan status (kode), tanpa keterangan (PII).
pub(super) static DATA_SUBJECT_REQUEST_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "data_subject_request",
    &[
        FieldRule::value("request_type"),
        FieldRule::value("status"),
        FieldRule::value("reason_code"),
        FieldRule::value("evidence_file_id"),
    ],
);

/// Ketergantungan satu pemanggilan use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a sqlx::PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) keyring: &'a dyn DataKeyring,
}

pub(super) fn repo_error(e: RepoError) -> RequestError {
    match e {
        RepoError::Unavailable => RequestError::Unavailable,
        RepoError::Corrupt => RequestError::Internal("corrupt_row"),
        RepoError::Database => RequestError::Internal("database"),
    }
}

impl From<RepoError> for RequestError {
    fn from(e: RepoError) -> Self {
        repo_error(e)
    }
}

pub(super) fn crypto_error(e: CryptoError) -> RequestError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            RequestError::Unavailable
        }
        _ => RequestError::Internal("crypto"),
    }
}

pub(super) fn profile_error(e: ProfileError) -> RequestError {
    match e {
        ProfileError::Database => RequestError::Unavailable,
        _ => RequestError::Internal("profile_lookup"),
    }
}

pub(super) fn audited_error(e: AuditedTxError<RequestError>) -> RequestError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => RequestError::Internal("audit"),
        AuditedTxError::Database { .. } => RequestError::Unavailable,
    }
}

fn transition_error(e: TransitionError<RequestStatus, RepoError>) -> RequestError {
    match e {
        TransitionError::Store(e) => repo_error(e),
        // Permintaan baru tidak mungkin sudah berstatus; selain galat penyimpanan semuanya kesalahan program.
        _ => RequestError::Internal("status_transition"),
    }
}

pub(super) fn audit_code(v: &str) -> Result<Code, RequestError> {
    Code::new(v).map_err(|_| RequestError::Internal("audit_code"))
}

/// Akun pasien beserta ID pasiennya; akun tanpa data pasien = `404`.
async fn require_patient(ctx: &Ctx<'_>, p: &Principal) -> Result<Uuid, RequestError> {
    if p.account_type() != AccountType::Patient {
        return Err(RequestError::NotFound);
    }
    profile::patient_id_of_account(ctx.pool, p.account_id())
        .await
        .map_err(profile_error)?
        .ok_or(RequestError::NotFound)
}

/// Pengajuan yang diterima.
#[derive(Debug, Clone)]
pub(super) struct RequestSubmitted {
    pub(super) id: Uuid,
    pub(super) request_number: String,
    pub(super) request_type: DataSubjectRequestType,
    pub(super) care_recipient_id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) due_at: OffsetDateTime,
}

/// Masukan pengajuan. `Debug` manual: keterangan (PII) tidak pernah tercetak.
pub(super) struct SubmitInput<'a> {
    pub(super) request_type: DataSubjectRequestType,
    pub(super) care_recipient_id: Uuid,
    pub(super) detail: Option<&'a str>,
}

impl fmt::Debug for SubmitInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmitInput")
            .field("request_type", &self.request_type)
            .finish_non_exhaustive()
    }
}

/// US-1602 AC1: pasien mengajukan permintaan untuk dirinya atau anggota keluarganya setelah autentikasi ulang.
/// Permintaan berstatus "Diterima" dan batas waktunya dikembalikan.
pub(super) async fn submit(
    ctx: &Ctx<'_>,
    principal: &Principal,
    input: SubmitInput<'_>,
) -> Result<RequestSubmitted, RequestError> {
    let now = ctx.clock.now();
    let patient_id = require_patient(ctx, principal).await?;
    // Autentikasi ulang sebelum apa pun yang menyentuh data subjek (aplikasi memicu login ulang max_age=0).
    corporate::require_recent_authentication(principal, now)
        .map_err(|_| RequestError::ReauthRequired)?;
    let reauthenticated_at = principal
        .auth()
        .auth_time()
        .ok_or(RequestError::ReauthRequired)?;
    // KU-03: penerima layanan milik akun pemanggil; milik akun lain atau tidak ada = 404 yang sama.
    let owner = profile::care_recipient_owner(ctx.pool, input.care_recipient_id)
        .await
        .map_err(profile_error)?;
    care_recipient_access(
        principal,
        ROUTE_SUBMIT,
        input.care_recipient_id,
        owner,
        Sensitivity::NonSensitive,
    )
    .map_err(|_| RequestError::NotFound)?;
    let detail = normalize_detail(input.detail).map_err(|e| RequestError::Validation(vec![e]))?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_SUBMIT, "client_ip_missing");
        RequestError::Internal("client_ip_missing")
    })?;

    let request_id = new_id();
    let (key_row, key) = ctx
        .keyring
        .create_data_key(Container::new(
            ContainerType::DataSubjectRequest,
            request_id,
        ))
        .await
        .map_err(crypto_error)?;
    let detail_enc = match &detail {
        Some(d) => Some(
            key.seal(
                EncryptionContext::DATA_SUBJECT_REQUEST_DETAIL,
                request_id,
                d.as_bytes(),
            )
            .map_err(crypto_error)?,
        ),
        None => None,
    };
    let data_key_id = key.id();
    drop((key, detail));
    let mut numbers = Vec::with_capacity(REQUEST_NUMBER_ATTEMPTS);
    for _ in 0..REQUEST_NUMBER_ATTEMPTS {
        let mut random = [0u8; 6];
        fill_random(&mut random).map_err(crypto_error)?;
        numbers.push(request_number(now, random));
    }

    let account_id = principal.account_id();
    let care_recipient_id = input.care_recipient_id;
    let request_type = input.request_type;
    let due = due_at(now);
    let correlation_id = principal.correlation_id();
    let audit_ctx = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let actor = AuditActor::account(account_id, audit_code("patient")?, Vec::new());
    let number = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            insert_data_key(&mut *conn, &key_row)
                .await
                .map_err(crypto_error)?;
            // Nomor bentrok tidak menggagalkan transaksi (ON CONFLICT DO NOTHING): coba nomor berikutnya (skema §8).
            let mut chosen = None;
            for number in numbers {
                let inserted = repo::insert_request(
                    &mut *conn,
                    &NewRequest {
                        id: request_id,
                        created_at: now,
                        created_by: account_id,
                        request_number: &number,
                        patient_id,
                        care_recipient_id,
                        request_type: request_type.as_str(),
                        detail_enc: detail_enc.as_deref(),
                        data_key_id,
                        reauthenticated_at,
                        due_at: due,
                    },
                )
                .await?;
                if inserted {
                    chosen = Some(number);
                    break;
                }
            }
            let Some(number) = chosen else {
                return Err(RequestError::Internal("request_number_exhausted"));
            };
            let mut store = RequestStatusStore {
                conn: &mut *conn,
                request_id,
                details: EventDetails {
                    event_id: new_id(),
                    actor: Actor::Patient,
                    actor_account_id: account_id,
                    correlation_id,
                    at: now,
                    reason_code: None,
                },
            };
            status_flow::transition(
                &mut store,
                &RequestRules::new(Actor::Patient),
                RequestStatus::Received,
            )
            .await
            .map_err(transition_error)?;
            let event = AuditEvent::new(
                EventCode::E13,
                audit_code("data_subject_request_submitted")?,
                actor,
                ObjectRef::with_uuid(&DATA_SUBJECT_REQUEST_OBJECT, request_id),
            )
            .subject(Subject::care_recipient(care_recipient_id))
            .change(FieldChange::new(
                "request_type",
                None,
                Some(
                    Value::code(request_type.as_str())
                        .map_err(|_| RequestError::Internal("audit_value"))?,
                ),
            ))
            .change(FieldChange::new(
                "status",
                None,
                Some(
                    Value::code(RequestStatus::Received.as_str())
                        .map_err(|_| RequestError::Internal("audit_value"))?,
                ),
            ))
            .outcome(Outcome::success())
            .context(&audit_ctx);
            Ok((number, vec![event]))
        })
    })
    .await
    .map_err(audited_error)?;
    Ok(RequestSubmitted {
        id: request_id,
        request_number: number,
        request_type,
        care_recipient_id,
        status: RequestStatus::Received,
        created_at: now,
        due_at: due,
    })
}

/// Ringkasan satu permintaan (daftar dan detail). Tanpa keterangan.
#[derive(Debug, Clone)]
pub(super) struct RequestSummary {
    pub(super) id: Uuid,
    pub(super) request_number: String,
    pub(super) request_type: DataSubjectRequestType,
    pub(super) care_recipient_id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) due_at: OffsetDateTime,
    pub(super) status_since: OffsetDateTime,
}

pub(super) fn summary(h: &RequestHeader) -> Result<RequestSummary, RequestError> {
    Ok(RequestSummary {
        id: h.id,
        request_number: h.request_number.clone(),
        request_type: DataSubjectRequestType::parse(&h.request_type)
            .ok_or(RequestError::Internal("corrupt_row"))?,
        care_recipient_id: h.care_recipient_id,
        status: RequestStatus::parse(&h.status).ok_or(RequestError::Internal("corrupt_row"))?,
        created_at: h.created_at,
        due_at: h.due_at,
        status_since: h.status_since,
    })
}

pub(super) fn page_size(limit: Option<i64>) -> Result<i64, RequestError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(RequestError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// US-1602 AC2: permintaan milik pemanggil, terbaru lebih dulu.
pub(super) async fn list_own(
    ctx: &Ctx<'_>,
    principal: &Principal,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<RequestSummary>, Meta), RequestError> {
    let patient_id = require_patient(ctx, principal).await?;
    let limit = page_size(limit)?;
    let mut rows =
        repo::owned_requests(ctx.pool, patient_id, cursor, limit.saturating_add(1)).await?;
    let keep = usize::try_from(limit).map_err(|_| RequestError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|h| h.id.hyphenated().to_string())
    } else {
        None
    };
    let items = rows.iter().map(summary).collect::<Result<Vec<_>, _>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Satu tahap penanganan (riwayat status).
#[derive(Debug, Clone)]
pub(super) struct StageView {
    pub(super) status: RequestStatus,
    pub(super) reason_code: Option<String>,
    pub(super) at: OffsetDateTime,
}

/// Tanggapan tertulis Petugas PDP (US-1603 AC3, AC7). `Debug` manual: isi tanggapan (PII) tidak pernah tercetak.
#[derive(Clone)]
pub(super) struct ResponseView {
    /// Isi tanggapan; `None` bila DEK sudah dimusnahkan sesuai retensi.
    pub(super) text: Option<String>,
    pub(super) responded_at: OffsetDateTime,
}

impl fmt::Debug for ResponseView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseView")
            .field("responded_at", &self.responded_at)
            .finish_non_exhaustive()
    }
}

/// Detail permintaan untuk pasien. `Debug` manual: keterangan (PII) tidak pernah tercetak.
#[derive(Clone)]
pub(super) struct RequestView {
    pub(super) summary: RequestSummary,
    /// Keterangan pemohon; `None` bila tidak diisi atau DEK sudah dimusnahkan.
    pub(super) detail: Option<String>,
    pub(super) stages: Vec<StageView>,
    /// Tanggapan Petugas PDP; `None` selama belum diputuskan.
    pub(super) response: Option<ResponseView>,
}

impl fmt::Debug for RequestView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestView")
            .field("summary", &self.summary)
            .field("stages", &self.stages)
            .field("response", &self.response)
            .finish_non_exhaustive()
    }
}

/// US-1602 AC2: detail permintaan milik pemanggil beserta tahap penanganannya.
pub(super) async fn own_request(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<RequestView, RequestError> {
    let patient_id = require_patient(ctx, principal).await?;
    let Some(header) = repo::owned_request(ctx.pool, request_id, patient_id).await? else {
        deny_foreign(ctx, principal, request_id).await?;
        return Err(RequestError::NotFound);
    };
    let summary = summary(&header)?;
    let stages = repo::status_events(ctx.pool, request_id)
        .await?
        .into_iter()
        .map(|e| {
            Ok(StageView {
                status: RequestStatus::parse(&e.to_status)
                    .ok_or(RequestError::Internal("corrupt_row"))?,
                reason_code: e.reason_code,
                at: e.created_at,
            })
        })
        .collect::<Result<Vec<_>, RequestError>>()?;
    let detail = open_detail(ctx, request_id).await?;
    let response = open_response(ctx, request_id).await?;
    Ok(RequestView {
        summary,
        detail,
        stages,
        response,
    })
}

/// Permintaan yang ada tetapi milik pasien lain: penolakan dicatat E-05 hasil gagal lewat antrean penolakan
/// `authz` (KU-03). Permintaan yang tidak ada tidak dicatat. Jawaban tetap `404` untuk keduanya.
async fn deny_foreign(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<(), RequestError> {
    let found = repo::request_owner(ctx.pool, request_id).await?;
    let _ = visible_sensitive_object(
        principal,
        ROUTE_DETAIL,
        found,
        |_| false,
        |o| SensitiveTarget {
            object_type: "data_subject_request",
            object_id: request_id,
            subject_care_recipient_id: o.care_recipient_id,
        },
    );
    Ok(())
}

/// Membuka tanggapan Petugas PDP (`None` bila belum ada); isinya `None` bila DEK sudah dimusnahkan. AAD = ID baris
/// tanggapan.
pub(super) async fn open_response(
    ctx: &Ctx<'_>,
    request_id: Uuid,
) -> Result<Option<ResponseView>, RequestError> {
    let Some(row) = staff_repo::response(ctx.pool, request_id).await? else {
        return Ok(None);
    };
    let text = match open_key(ctx, request_id, row.data_key_id).await? {
        None => None,
        Some(key) => {
            let plain = key
                .open(
                    EncryptionContext::DATA_SUBJECT_REQUEST_RESPONSE,
                    row.id,
                    &row.response_enc,
                )
                .map_err(crypto_error)?;
            Some(
                String::from_utf8(plain.expose().to_vec())
                    .map_err(|_| RequestError::Internal("response_utf8"))?,
            )
        }
    };
    Ok(Some(ResponseView {
        text,
        responded_at: row.created_at,
    }))
}

/// Membuka keterangan terenkripsi (`None` bila tidak diisi atau DEK sudah dimusnahkan).
pub(super) async fn open_detail(
    ctx: &Ctx<'_>,
    request_id: Uuid,
) -> Result<Option<String>, RequestError> {
    let row = repo::detail(ctx.pool, request_id).await?;
    let Some(enc) = row.detail_enc else {
        return Ok(None);
    };
    let Some(key) = open_key(ctx, request_id, row.data_key_id).await? else {
        return Ok(None);
    };
    let plain = key
        .open(
            EncryptionContext::DATA_SUBJECT_REQUEST_DETAIL,
            request_id,
            &enc,
        )
        .map_err(crypto_error)?;
    String::from_utf8(plain.expose().to_vec())
        .map(Some)
        .map_err(|_| RequestError::Internal("detail_utf8"))
}

/// DEK wadah permintaan (`None` bila sudah dimusnahkan). Panggilan Transit dilakukan di luar transaksi
/// (KEPUTUSAN-125).
pub(super) async fn open_key(
    ctx: &Ctx<'_>,
    request_id: Uuid,
    data_key_id: Uuid,
) -> Result<Option<DataKey>, RequestError> {
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let record = load_data_key(&mut conn, data_key_id)
        .await
        .map_err(crypto_error)?
        .ok_or(RequestError::Internal("data_key_missing"))?;
    drop(conn);
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(None);
    }
    let key = ctx
        .keyring
        .open_data_key(
            &record,
            Container::new(ContainerType::DataSubjectRequest, request_id),
        )
        .await
        .map_err(crypto_error)?;
    Ok(Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_subject_request_audit_policy_is_valid() {
        assert!(DATA_SUBJECT_REQUEST_OBJECT.validate().is_ok());
    }

    // trace: coding-standards §5.1 (batas halaman)
    #[test]
    fn page_size_defaults_and_bounds() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
    }
}
