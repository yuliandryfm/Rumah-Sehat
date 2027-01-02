//! Foto bukti klaim refund (US-807 AC1 "alasan dan bukti", DD A14.9 `claim_evidence`; TD-2892; T1 klaim ADR-015,
//! berkas ADR-018, data pribadi ADR-013). Alur tiga langkah ADR-018 (pola lampiran foto keluhan US-1103):
//!
//! 1. Pasien meminta slot unggah ([`create_slot`]): JPG/PNG ≤ 5 MiB (KEPUTUSAN-08), slot milik akun pemanggil, kuota
//!    slot per akun per jam (angka teknis).
//! 2. Klien mengunggah langsung ke object storage.
//! 3. Pasien menyebut ID slot saat mengajukan klaim (`claim::submit`) atau sesudahnya selama klaim masih Diajukan
//!    ([`add_evidence`]), paling banyak [`MAX_EVIDENCE_PER_CLAIM`] foto per klaim. Isi divalidasi modul `platform` di
//!    luar transaksi ([`validate`]: jenis dari isi, foto dikode ulang tanpa metadata), lalu berkas (`stored_file`,
//!    bucket `claim_evidence`, kategori `claim_evidence_photo`, wadah retensi `claim` = ID klaim, pemilik = akun pasien)
//!    dan baris bukti ditulis di transaksi yang sama dengan klaim atau E-08-nya ([`record_in_tx`]). Transaksi gagal =
//!    foto tervalidasi dibuang ([`discard`]). Slot milik akun lain, kedaluwarsa, atau sudah dipakai = `404` yang sama.
//!
//! **Unduh** (ADR-018 butir 3): URL berumur pendek per foto. Pasien hanya untuk klaimnya sendiri (klaim pasien lain =
//! `404` identik dengan tidak ada, dicatat E-05 gagal); modul `platform` memeriksa ulang bahwa berkas milik akun
//! pemanggil (`FileAccess::Owner`, tanpa E-05 karena subjek data sendiri). Layanan Pelanggan dan Super Admin membuka foto
//! di detail klaim dengan E-05 yang di-commit sebelum URL diterbitkan (`FileAccess::Staff`, subjek = penerima layanan
//! pesanan; US-807 "Audit: E-05 (membuka bukti)", DD A14.9).
//!
//! Log tanpa data pribadi: hanya nama peristiwa, tanpa ID pasien, nomor pesanan, atau URL.

use super::claim::{
    Ctx, REFUND_CLAIM_OBJECT, audit_code, audited_error, deny_foreign_claim, ordering_error,
    require_patient,
};
use super::claim_domain::ClaimStatus;
use super::claim_repo::{self as repo};
use super::error::ClaimError;
use crate::modules::ordering::api as ordering;
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileContainer, FileError,
    UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{FixedClock, Uuid, new_id};
use observability::security;
use sqlx::PgConnection;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Foto bukti per klaim (angka teknis: PRD US-807 AC1 hanya mewajibkan minimal satu foto untuk RF-10; batas atas bisnis
/// `[TIDAK DIKETAHUI]`).
pub(super) const MAX_EVIDENCE_PER_CLAIM: usize = 5;
/// Kuota slot unggah foto bukti per akun per jam (angka teknis, pola lampiran keluhan US-1103).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: Duration = Duration::from_secs(3600);
/// Sub-peran yang boleh membuka foto bukti (sama dengan kebijakan rute klaim Back Office `refund_claim_review`).
const STAFF_ROLES: &[AdminSubRole] = &[AdminSubRole::CustomerService, AdminSubRole::SuperAdmin];
/// Nama field ID slot di permintaan.
pub(super) const SLOT_FIELD: &str = "evidence_upload_slot_ids";

/// Satu foto bukti untuk tampilan (tanpa rujukan berkas).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EvidenceRef {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

pub(super) fn file_error(e: FileError) -> ClaimError {
    match e {
        FileError::NotFound => ClaimError::NotFound,
        FileError::TooLarge => ClaimError::PayloadTooLarge,
        FileError::UnsupportedType => ClaimError::UnsupportedMediaType,
        FileError::Validation(v) => ClaimError::Validation(v),
        FileError::StorageUnavailable | FileError::Busy => ClaimError::Unavailable,
        FileError::Internal(what) => ClaimError::Internal(what),
    }
}

fn slots_field(code: &str, message: &str) -> ClaimError {
    ClaimError::Validation(vec![FieldError::new(SLOT_FIELD, code, message)])
}

/// ID slot foto dari permintaan: paling banyak `room` (sisa kuota foto klaim), UUID, tanpa duplikat (`422` per field).
pub(super) fn parse_slots(raw: &[String], room: usize) -> Result<Vec<Uuid>, ClaimError> {
    if raw.len() > room {
        return Err(slots_field(
            "too_many",
            "Paling banyak 5 foto bukti per klaim",
        ));
    }
    let mut seen = HashSet::with_capacity(raw.len());
    let mut out = Vec::with_capacity(raw.len());
    for r in raw {
        let id = Uuid::parse_str(r)
            .map_err(|_| slots_field("invalid_format", "ID slot foto tidak valid"))?;
        if !seen.insert(id) {
            return Err(slots_field(
                "duplicate",
                "ID slot foto tidak boleh berulang",
            ));
        }
        out.push(id);
    }
    Ok(out)
}

/// Langkah 1: slot unggah foto bukti untuk akun pasien pemanggil (JPG/PNG ≤ 5 MiB). Kuota per akun per jam terlampaui =
/// `429`.
pub(super) async fn create_slot(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, ClaimError> {
    require_patient(ctx, principal).await?;
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        ctx.pool,
        ctx.clock,
        account_id,
        UploadPurpose::ClaimEvidencePhoto,
        SLOT_WINDOW,
    )
    .await
    .map_err(file_error)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), route);
        return Err(ClaimError::RateLimited);
    }
    files::create_upload_slot(
        ctx.pool,
        ctx.clock,
        ctx.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::ClaimEvidencePhoto,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(file_error)
}

/// Membuang foto tervalidasi yang tidak jadi dicatat. Kegagalan hanya dicatat di log: objek tetap diklaim slot dan
/// dibersihkan job pembersih (TD-17).
pub(super) async fn discard(ctx: &Ctx<'_>, photos: Vec<ValidatedUpload>) {
    for p in photos {
        if files::discard_validated(ctx.clock, ctx.files, p)
            .await
            .is_err()
        {
            tracing::warn!("claim_evidence_discard_failed");
        }
    }
}

/// Membuang foto yang dibagi ke transaksi ([`Arc`]) setelah transaksi selesai tanpa mencatatnya.
pub(super) async fn discard_shared(ctx: &Ctx<'_>, photos: Arc<Vec<ValidatedUpload>>) {
    match Arc::try_unwrap(photos) {
        Ok(v) => discard(ctx, v).await,
        // Tidak terjadi: penutup transaksi sudah selesai; objek dibersihkan job pembersih (TD-17).
        Err(_) => tracing::warn!("claim_evidence_discard_shared"),
    }
}

/// Langkah 3a (di luar transaksi, KEPUTUSAN-125): memvalidasi isi setiap foto milik `account_id`. Satu foto gagal = semua
/// foto yang sudah tervalidasi dibuang dan galatnya dikembalikan (bukti tidak dicatat sebagian).
pub(super) async fn validate(
    ctx: &Ctx<'_>,
    account_id: Uuid,
    slots: &[Uuid],
) -> Result<Vec<ValidatedUpload>, ClaimError> {
    let mut done = Vec::with_capacity(slots.len());
    for slot in slots {
        match files::validate_upload(
            ctx.pool,
            ctx.clock,
            ctx.files,
            account_id,
            *slot,
            UploadPurpose::ClaimEvidencePhoto,
        )
        .await
        {
            Ok(u) => done.push(u),
            Err(e) => {
                discard(ctx, done).await;
                return Err(file_error(e));
            }
        }
    }
    Ok(done)
}

/// Langkah 3b (di transaksi klaim): mencatat setiap foto sebagai `stored_file` berwadah klaim lalu sebagai bukti klaim
/// `claim_id`. Mengembalikan bukti urut masukan.
pub(super) async fn record_in_tx(
    conn: &mut PgConnection,
    account_id: Uuid,
    claim_id: Uuid,
    now: OffsetDateTime,
    photos: &[ValidatedUpload],
) -> Result<Vec<EvidenceRef>, ClaimError> {
    let clock = FixedClock::new(now);
    let container = FileContainer {
        container_type: files::ContainerType::Claim,
        container_id: claim_id,
    };
    let mut out = Vec::with_capacity(photos.len());
    for p in photos {
        let file_id = files::record_stored_file(&mut *conn, &clock, p, Some(container))
            .await
            .map_err(file_error)?;
        let id = new_id();
        repo::insert_evidence(&mut *conn, id, now, account_id, claim_id, file_id).await?;
        out.push(EvidenceRef {
            id,
            created_at: now,
        });
    }
    Ok(out)
}

/// Foto bukti klaim `claim_id` untuk tampilan pasien dan Back Office.
pub(super) async fn evidence_of(
    ctx: &Ctx<'_>,
    claim_id: Uuid,
) -> Result<Vec<EvidenceRef>, ClaimError> {
    Ok(repo::evidence_of(ctx.pool, claim_id)
        .await?
        .into_iter()
        .map(|r| EvidenceRef {
            id: r.id,
            created_at: r.created_at,
        })
        .collect())
}

fn audit_context(
    principal: &Principal,
    component: SourceComponent,
) -> Result<AuditContext, ClaimError> {
    // IP klien wajib (TD-22, gagal-tertutup): event akses (E-05 staf, E-05 gagal, E-08) tidak dapat ditulis tanpanya.
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        ClaimError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(component).ip(ip),
    ))
}

/// US-807 AC1: pasien melampirkan foto bukti ke klaimnya yang masih Diajukan. Klaim pasien lain = `404` (E-05 gagal);
/// klaim sudah diputuskan = `3204`; melebihi [`MAX_EVIDENCE_PER_CLAIM`] = `422`; semuanya tanpa efek (slot tetap dapat
/// dipakai selama belum kedaluwarsa bila penolakan terjadi sebelum validasi). Hasil = seluruh bukti klaim sesudahnya.
pub(super) async fn add_evidence(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    claim_id: Uuid,
    raw_slots: &[String],
) -> Result<Vec<EvidenceRef>, ClaimError> {
    let patient_id = require_patient(ctx, principal).await?;
    let context = audit_context(principal, SourceComponent::PatientApp)?;
    let Some(header) = repo::owned_claim(ctx.pool, claim_id, patient_id).await? else {
        deny_foreign_claim(ctx, principal, route, claim_id).await?;
        return Err(ClaimError::NotFound);
    };
    if header.status != ClaimStatus::Submitted.as_str() {
        return Err(ClaimError::AlreadyDecided);
    }
    if raw_slots.is_empty() {
        return Err(slots_field("required", "Pilih minimal satu foto bukti"));
    }
    // Pemeriksaan awal sisa kuota tanpa kunci (diperiksa ulang di bawah kunci) supaya slot tidak terpakai sia-sia.
    let existing = repo::evidence_of(ctx.pool, claim_id).await?.len();
    let slots = parse_slots(raw_slots, MAX_EVIDENCE_PER_CLAIM.saturating_sub(existing))?;
    let account_id = principal.account_id();
    let photos = Arc::new(validate(ctx, account_id, &slots).await?);
    let shared = Arc::clone(&photos);
    let now = ctx.clock.now();
    let order_id = header.patient_order_id;
    let actor = AuditActor::account(account_id, audit_code("patient")?, Vec::new());
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_claim_for_decision(&mut *conn, claim_id)
                .await?
                .ok_or(ClaimError::NotFound)?;
            if locked.patient_id != patient_id {
                return Err(ClaimError::NotFound);
            }
            if locked.status != ClaimStatus::Submitted.as_str() {
                return Err(ClaimError::AlreadyDecided);
            }
            let before = usize::try_from(repo::evidence_count(&mut *conn, claim_id).await?)
                .map_err(|_| ClaimError::Internal("evidence_count"))?;
            let after = before.saturating_add(shared.len());
            if after > MAX_EVIDENCE_PER_CLAIM {
                return Err(slots_field(
                    "too_many",
                    "Paling banyak 5 foto bukti per klaim",
                ));
            }
            let target = ordering::lock_claim_target_in_tx(&mut *conn, patient_id, order_id)
                .await
                .map_err(ordering_error)?
                .ok_or(ClaimError::Internal("claim_order_missing"))?;
            record_in_tx(&mut *conn, account_id, claim_id, now, &shared).await?;
            let count = |n: usize| {
                i64::try_from(n)
                    .map(Value::Int)
                    .map_err(|_| ClaimError::Internal("evidence_count"))
            };
            let mut event = AuditEvent::new(
                EventCode::E08,
                audit_code("refund_claim_evidence_added")?,
                actor,
                ObjectRef::with_uuid(&REFUND_CLAIM_OBJECT, claim_id).version(locked.version),
            )
            .tenant(target.partner_id)
            .change(FieldChange::new(
                "evidence_count",
                Some(count(before)?),
                Some(count(after)?),
            ))
            .outcome(Outcome::success())
            .context(&context);
            if let Some(cr) = target.care_recipient_id {
                event = event.subject(Subject::care_recipient(cr));
            }
            Ok(((), vec![event]))
        })
    })
    .await
    .map_err(audited_error);
    if let Err(e) = result {
        discard_shared(ctx, photos).await;
        return Err(e);
    }
    drop(photos);
    evidence_of(ctx, claim_id).await
}

/// URL unduh foto bukti di klaim milik pasien pemanggil. Klaim pasien lain = `404` (E-05 gagal); bukti yang bukan milik
/// klaim itu = `404`.
pub(super) async fn patient_evidence_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    claim_id: Uuid,
    evidence_id: Uuid,
) -> Result<DownloadTicket, ClaimError> {
    let patient_id = require_patient(ctx, principal).await?;
    let context = audit_context(principal, SourceComponent::PatientApp)?;
    if repo::owned_claim(ctx.pool, claim_id, patient_id)
        .await?
        .is_none()
    {
        deny_foreign_claim(ctx, principal, route, claim_id).await?;
        return Err(ClaimError::NotFound);
    }
    let file_id = repo::evidence_file(ctx.pool, claim_id, evidence_id)
        .await?
        .ok_or(ClaimError::NotFound)?;
    files::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.files,
        principal,
        &context,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::ClaimEvidencePhoto,
            route,
            access: FileAccess::Owner,
        },
    )
    .await
    .map_err(file_error)
}

/// URL unduh foto bukti untuk Layanan Pelanggan atau Super Admin di detail klaim (US-807 "Audit: E-05 (membuka
/// bukti)"): E-05 atas berkas dengan subjek penerima layanan pesanan, di-commit sebelum URL diterbitkan (gagal mencatat =
/// tanpa URL).
pub(super) async fn staff_evidence_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    claim_id: Uuid,
    evidence_id: Uuid,
) -> Result<DownloadTicket, ClaimError> {
    let context = audit_context(principal, SourceComponent::Backoffice)?;
    let order_id = repo::claim_order(ctx.pool, claim_id)
        .await?
        .ok_or(ClaimError::NotFound)?;
    let file_id = repo::evidence_file(ctx.pool, claim_id, evidence_id)
        .await?
        .ok_or(ClaimError::NotFound)?;
    let subject = ordering::order_care_recipient_for_denial(ctx.pool, order_id)
        .await
        .map_err(ordering_error)?
        .ok_or(ClaimError::Internal("audit_subject_missing"))?;
    files::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.files,
        principal,
        &context,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::ClaimEvidencePhoto,
            route,
            access: FileAccess::Staff {
                roles: STAFF_ROLES,
                subject: Subject::care_recipient(subject),
            },
        },
    )
    .await
    .map_err(file_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(r: Result<Vec<Uuid>, ClaimError>) -> String {
        match r {
            Err(ClaimError::Validation(f)) => f[0].code.clone(),
            other => panic!("{other:?}"),
        }
    }

    // trace: US-807 AC1 (bukti klaim, batas teknis per klaim), TD-2892
    #[test]
    fn evidence_slot_ids_are_bounded_unique_uuids() {
        assert_eq!(parse_slots(&[], 5).unwrap(), Vec::<Uuid>::new());
        let a = new_id();
        let b = new_id();
        assert_eq!(
            parse_slots(&[a.to_string(), b.to_string()], 5).unwrap(),
            vec![a, b]
        );
        let six: Vec<String> = (0..6).map(|_| new_id().to_string()).collect();
        assert_eq!(code(parse_slots(&six, MAX_EVIDENCE_PER_CLAIM)), "too_many");
        // Sisa kuota klaim yang sudah punya foto.
        assert_eq!(
            code(parse_slots(&[a.to_string(), b.to_string()], 1)),
            "too_many"
        );
        assert_eq!(code(parse_slots(&["x".into()], 5)), "invalid_format");
        assert_eq!(
            code(parse_slots(&[a.to_string(), a.to_string()], 5)),
            "duplicate"
        );
    }

    #[test]
    fn staff_roles_match_the_claim_review_policy() {
        assert_eq!(
            STAFF_ROLES,
            &[AdminSubRole::CustomerService, AdminSubRole::SuperAdmin]
        );
    }
}
