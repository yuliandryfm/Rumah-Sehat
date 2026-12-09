//! Pengajuan perubahan nama badan usaha, NIB, dan NPWP oleh Super Admin HR (CR-054 P2 Bagian B; jawaban pemilik Q4,
//! KEPUTUSAN-1600). `POST /v1/corporate/company-profile/legal-change-upload-slots` dan
//! `POST /v1/corporate/company-profile/legal-change-requests`; status pengajuan terakhir dibaca Profil perusahaan.
//!
//! - **Kebijakan**: rute `Policy::corporate_super_admin` (HR biasa `403`, perusahaan belum Aktif `403`). Di transaksi:
//!   baris perusahaan dikunci `FOR UPDATE` (status wajib Aktif), peran pemanggil dibaca ulang `FOR SHARE` pada baris
//!   keanggotaannya, lalu pengajuan terbuka diperiksa (`409` `3135`, satu pengajuan terbuka per perusahaan; dua
//!   pengajuan bersamaan diserialkan kunci baris perusahaan).
//! - **Data lama tetap berlaku** (Q4): pengajuan tidak mengubah `corporate_client`; perusahaan tetap Aktif. Isian yang
//!   sama dengan data tersimpan dibuang; tanpa perubahan nyata = `422` `no_change`.
//! - **Dokumen** (ADR-018): 1-3 berkas, satu per jenis (`nib`, `npwp`, `authority_proof`), lewat slot unggah tujuan
//!   `CorporateDocument` milik akun pemanggil. Isi diperiksa sebelum transaksi; berkas dicatat `stored_file` di transaksi
//!   pengajuan. Transaksi gagal = semua berkas tervalidasi dibuang. Jenis dokumen yang wajib per field
//!   `[TIDAK DIKETAHUI]` (pertanyaan ke pemilik); Verifikator yang menilai kecukupannya (pola Q9).
//! - **Audit** (ADR-005): E-10 `corporate_legal_change_requested` atas objek pengajuan, bertenant perusahaan: nama baru
//!   sebagai teks pendek yang disaring pustaka, NIB/NPWP baru hanya 4 digit terakhir (pola KEPUTUSAN-416), jumlah
//!   dokumen. Penolakan aturan dicatat E-10 hasil gagal; unggahan yang ditolak isinya E-10 gagal tanpa data berkas.

use super::domain::{self, Current, RawRequest, RequestStatus, ValidRequest};
use super::repo;
use super::{
    AuditWork, CLIENT_POLICY, LEGAL_REQUEST_POLICY, audit_code, digits_value, record_failed,
};
use crate::modules::corporate::correction::masked_last4;
use crate::modules::corporate::domain::{
    DOCUMENT_SLOT_WINDOW, DOCUMENT_SLOTS_PER_WINDOW, DocumentKind,
};
use crate::modules::corporate::error::CorporateError;
use crate::modules::platform::api::{
    self as files, FileError, FileStorage, UploadPurpose, UploadSlotRequest, UploadTicket,
    ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Value, in_audited_tx,
};
use authz::{CorporateClientStatus, CorporateMemberRole, CorporateScope};
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security;
use sqlx::{PgConnection, PgPool};
use std::net::IpAddr;
use std::sync::Arc;
use time::OffsetDateTime;

/// Rute untuk security log.
pub(super) const SLOT_ROUTE: &str = "/v1/corporate/company-profile/legal-change-upload-slots";
pub(super) const SUBMIT_ROUTE: &str = "/v1/corporate/company-profile/legal-change-requests";

/// Aksi E-10 pengajuan.
pub(super) const REQUESTED_ACTION: &str = "corporate_legal_change_requested";

/// Pengajuan untuk HR (Profil perusahaan). NPWP baru selalu tersamar.
#[derive(Debug)]
pub(in crate::modules::corporate) struct HrRequestView {
    pub(super) id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) decided_at: Option<OffsetDateTime>,
    pub(super) reason_code: Option<String>,
    pub(super) new_legal_name: Option<String>,
    pub(super) new_nib: Option<String>,
    pub(super) new_npwp_masked: Option<String>,
    pub(super) document_kinds: Vec<DocumentKind>,
}

fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    CorporateError::Database
}

/// Gerbang cepat dari cakupan sesi (middleware `corporate_super_admin` sudah menolak; pertahanan berlapis).
fn gate(scope: &CorporateScope) -> Result<(), CorporateError> {
    if scope.client_status() == CorporateClientStatus::Active
        && scope.member_role() == CorporateMemberRole::SuperAdmin
    {
        Ok(())
    } else {
        Err(CorporateError::Forbidden)
    }
}

fn client_ip(scope: &CorporateScope, route: &str) -> Result<IpAddr, CorporateError> {
    scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

fn actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
    let p = scope.principal();
    Ok(Actor::account(
        p.account_id(),
        audit_code(p.account_type().as_str())?,
        Vec::new(),
    ))
}

/// Pengajuan terbaru perusahaan `client_id` untuk HR; `None` bila belum pernah mengajukan.
pub(super) async fn latest(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<HrRequestView>, CorporateError> {
    let Some(r) = repo::latest_request(conn, client_id).await.map_err(db)? else {
        return Ok(None);
    };
    let status = RequestStatus::from_decision(r.decision.as_deref())
        .ok_or(CorporateError::Internal("legal_change_decision_invalid"))?;
    let docs = repo::documents(conn, r.id).await.map_err(db)?;
    let document_kinds = docs
        .iter()
        .map(|d| {
            DocumentKind::parse(&d.document_kind)
                .ok_or(CorporateError::Internal("legal_change_document_kind"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(HrRequestView {
        id: r.id,
        status,
        submitted_at: r.created_at,
        decided_at: r.decided_at,
        reason_code: r.reason_code,
        new_legal_name: r.new_legal_name,
        new_nib: r.new_nib,
        new_npwp_masked: r.new_npwp.as_deref().map(masked_last4),
        document_kinds,
    }))
}

/// Slot unggah dokumen pendukung untuk akun Super Admin pemanggil (kuota bersama slot dokumen perusahaan).
pub(super) async fn create_slot(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    scope: &CorporateScope,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CorporateError> {
    gate(scope)?;
    let account_id = scope.account_id();
    let recent = files::count_recent_upload_slots(
        pool,
        clock,
        account_id,
        UploadPurpose::CorporateDocument,
        DOCUMENT_SLOT_WINDOW,
    )
    .await
    .map_err(CorporateError::File)?;
    if recent >= DOCUMENT_SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), SLOT_ROUTE);
        return Err(CorporateError::RateLimited);
    }
    files::create_upload_slot(
        pool,
        clock,
        storage,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::CorporateDocument,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(CorporateError::File)
}

/// Pelanggaran aturan di transaksi pengajuan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    NotActive,
    NotSuperAdmin,
    Open,
    NoChange,
}

impl Rule {
    fn reason(self) -> &'static str {
        match self {
            Self::NotActive => "company_not_active",
            Self::NotSuperAdmin => "actor_not_super_admin",
            Self::Open => "legal_change_open",
            Self::NoChange => "no_change",
        }
    }

    fn error(self) -> CorporateError {
        match self {
            Self::NotActive | Self::NotSuperAdmin => CorporateError::Forbidden,
            Self::Open => CorporateError::LegalChangeOpen,
            Self::NoChange => CorporateError::Validation(vec![envelope::FieldError::new(
                "$",
                "no_change",
                "Nama badan usaha, NIB, dan NPWP sama dengan data tersimpan",
            )]),
        }
    }
}

fn base_event(
    scope: &CorporateScope,
    ctx: &AuditContext,
    object: ObjectRef,
    outcome: Outcome,
) -> Result<AuditEvent, CorporateError> {
    Ok(AuditEvent::new(
        EventCode::E10,
        audit_code(REQUESTED_ACTION)?,
        actor(scope)?,
        object,
    )
    .tenant(scope.corporate_client_id())
    .outcome(outcome)
    .context(ctx))
}

/// E-10 hasil gagal atas perusahaan pemanggil (belum ada objek pengajuan), dicatat di transaksi tersendiri.
async fn record_refused(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    ctx: &AuditContext,
    reason: &str,
) {
    let object = ObjectRef::with_uuid(&CLIENT_POLICY, scope.corporate_client_id());
    match audit_code(reason).and_then(|r| base_event(scope, ctx, object, Outcome::failure(r))) {
        Ok(ev) => record_failed(pool, clock, ev).await,
        Err(_) => tracing::error!("failed_outcome_audit_not_built"),
    }
}

async fn discard_all(clock: &dyn Clock, storage: &FileStorage, uploads: Vec<Arc<ValidatedUpload>>) {
    for u in uploads {
        match Arc::try_unwrap(u) {
            Ok(u) => {
                if files::discard_validated(clock, storage, u).await.is_err() {
                    // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                    tracing::warn!("corporate_legal_change_discard_failed");
                }
            }
            Err(_) => tracing::error!("corporate_legal_change_upload_still_shared"),
        }
    }
}

/// Alasan tertutup untuk audit penolakan unggahan; hanya penolakan isi (bukan galat infrastruktur).
fn rejection_reason(e: &FileError) -> Option<&'static str> {
    match e {
        FileError::TooLarge => Some("file_too_large"),
        FileError::UnsupportedType => Some("file_type_rejected"),
        _ => None,
    }
}

/// Mengajukan perubahan data legal perusahaan pemanggil (lihat dokumentasi modul).
pub(super) async fn submit(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    scope: &CorporateScope,
    raw: RawRequest,
) -> Result<HrRequestView, CorporateError> {
    let input: ValidRequest = domain::validate(raw)?;
    gate(scope)?;
    let ip = client_ip(scope, SUBMIT_ROUTE)?;
    let ctx = AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let client = scope.corporate_client_id();
    let account = scope.account_id();
    let member = scope.corporate_member_id();

    // Isi berkas diperiksa sebelum transaksi (pemeriksa PDF dapat lambat; tidak menahan kunci baris perusahaan).
    let mut uploads: Vec<(DocumentKind, Arc<ValidatedUpload>)> = Vec::new();
    for (kind, slot) in &input.documents {
        match files::validate_upload(
            pool,
            clock,
            storage,
            account,
            *slot,
            UploadPurpose::CorporateDocument,
        )
        .await
        {
            Ok(u) => uploads.push((*kind, Arc::new(u))),
            Err(e) => {
                if let Some(reason) = rejection_reason(&e) {
                    record_refused(pool, clock, scope, &ctx, reason).await;
                }
                discard_all(
                    clock,
                    storage,
                    uploads.into_iter().map(|(_, u)| u).collect(),
                )
                .await;
                return Err(CorporateError::File(e));
            }
        }
    }

    let tx_uploads: Vec<(DocumentKind, Arc<ValidatedUpload>)> =
        uploads.iter().map(|(k, u)| (*k, Arc::clone(u))).collect();
    let tx_scope = scope.clone();
    let tx_ctx = ctx.clone();
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            let current = repo::lock_client(conn, client)
                .await?
                .ok_or(AuditWork::Corporate(CorporateError::NotFound))?;
            if current.status != CorporateClientStatus::Active.as_str() {
                return Err(AuditWork::Rule(Rule::NotActive));
            }
            let role = repo::member_role_for_share(conn, client, member, account).await?;
            if role.as_deref() != Some(CorporateMemberRole::SuperAdmin.as_str()) {
                return Err(AuditWork::Rule(Rule::NotSuperAdmin));
            }
            if repo::open_request_exists(conn, client).await? {
                return Err(AuditWork::Rule(Rule::Open));
            }
            let changes = domain::effective(
                &input,
                &Current {
                    legal_name: &current.legal_name,
                    nib: &current.nib,
                    npwp: &current.npwp,
                },
            )
            .ok_or(AuditWork::Rule(Rule::NoChange))?;
            let id = new_id();
            repo::insert_request(
                conn,
                &repo::NewRequest {
                    id,
                    created_by: account,
                    corporate_member_id: member,
                    corporate_client_id: client,
                    new_legal_name: changes.legal_name.as_deref(),
                    new_nib: changes.nib.as_deref(),
                    new_npwp: changes.npwp.as_deref(),
                    now,
                },
            )
            .await?;
            let mut kinds = Vec::with_capacity(tx_uploads.len());
            for (kind, upload) in &tx_uploads {
                let stored = files::record_stored_file(conn, clock, upload, None)
                    .await
                    .map_err(|e| AuditWork::Corporate(CorporateError::File(e)))?;
                repo::insert_document(
                    conn,
                    new_id(),
                    id,
                    client,
                    kind.as_str(),
                    stored,
                    account,
                    now,
                )
                .await?;
                kinds.push(*kind);
            }
            let mut event = base_event(
                &tx_scope,
                &tx_ctx,
                ObjectRef::with_uuid(&LEGAL_REQUEST_POLICY, id),
                Outcome::success(),
            )
            .map_err(AuditWork::Corporate)?;
            if let Some(n) = &changes.legal_name {
                event = event.change(FieldChange::new(
                    "new_legal_name",
                    None,
                    Some(Value::text(n)),
                ));
            }
            if let Some(n) = &changes.nib {
                event = event.change(FieldChange::new("new_nib", None, Some(digits_value(n))));
            }
            if let Some(n) = &changes.npwp {
                event = event.change(FieldChange::new("new_npwp", None, Some(digits_value(n))));
            }
            event = event.change(FieldChange::new(
                "documents_count",
                None,
                Some(Value::Int(i64::try_from(kinds.len()).unwrap_or(i64::MAX))),
            ));
            kinds.sort_by_key(|k| k.as_str());
            Ok((
                HrRequestView {
                    id,
                    status: RequestStatus::Pending,
                    submitted_at: now,
                    decided_at: None,
                    reason_code: None,
                    new_legal_name: changes.legal_name.clone(),
                    new_nib: changes.nib.clone(),
                    new_npwp_masked: changes.npwp.as_deref().map(masked_last4),
                    document_kinds: kinds,
                },
                vec![event],
            ))
        })
    })
    .await;
    let uploads: Vec<Arc<ValidatedUpload>> = uploads.into_iter().map(|(_, u)| u).collect();
    match result {
        Ok(v) => {
            drop(uploads);
            Ok(v)
        }
        Err(e) => {
            discard_all(clock, storage, uploads).await;
            match e {
                AuditedTxError::Work(AuditWork::Rule(rule)) => {
                    record_refused(pool, clock, scope, &ctx, rule.reason()).await;
                    Err(rule.error())
                }
                AuditedTxError::Work(AuditWork::Corporate(e)) => Err(e),
                AuditedTxError::Audit(_) => Err(CorporateError::Internal("audit")),
                AuditedTxError::Database { .. } => Err(CorporateError::Database),
            }
        }
    }
}
