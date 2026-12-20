//! Perbaikan data subjek oleh Petugas PDP atas permintaan perbaikan (US-1603 AC5; T1 EP-16). Sub-peran Petugas PDP
//! ditegakkan kebijakan endpoint (`policy::privacy_officer`) sebelum fungsi di sini dipanggil.
//!
//! - Hanya permintaan berjenis perbaikan (`rectification`) yang berstatus Diproses; selain itu `409` `3005` tanpa efek.
//!   Status dibaca ulang dengan kunci `FOR SHARE` di transaksi perbaikan, jadi perbaikan tidak pernah tertulis sesudah
//!   permintaan Selesai atau Ditolak.
//! - Data diri subjek ([`subject_profile`]): nama, tanggal lahir, jenis kelamin, dan status identitas penerima layanan
//!   subjek permintaan. Pembukaannya dicatat E-05 yang di-commit sebelum data dibaca (pola KEPUTUSAN-580).
//! - Perbaikan ([`correct`]): penggantian penuh ketiga field lewat `profile::api::correct_subject` di satu
//!   `in_audited_tx`: tulisan data diri, verifikasi ulang identitas bila nama atau tanggal lahir berubah saat
//!   "Disetujui" (US-105 AC3), E-10 milik modul `profile`, dan E-13 `data_subject_request_correction_applied` atas
//!   permintaan (nama field saja). Isian tanpa perubahan tidak menulis apa pun.
//!
//! NIK tidak diperbaiki di sini (TD-830): NIK melekat pada dokumen identitas yang diperiksa Verifikator.
//! Tidak pernah mencatat nama, tanggal lahir, nomor permintaan, atau ID subjek di application log.

use super::dsr_correction_repo as repo;
use super::dsr_domain::{DataSubjectRequestType, RequestStatus};
use super::dsr_service::{Ctx, audit_code};
use super::dsr_staff_repo;
use super::dsr_staff_service::{client_ip, staff_actor, staff_context};
use super::error::RequestError;
use crate::modules::profile::api::{
    self as profile, CorrectionActor, CorrectionInput, CorrectionOutcome, CorrectionSubject,
    ProfileError,
};
use audit::{
    AuditEvent, AuditedTxError, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef,
    Outcome, Subject, Value, in_audited_tx,
};
use authz::Principal;
use envelope::FieldError;
use foundation::Uuid;
use std::convert::Infallible;
use std::fmt;
use time::{OffsetDateTime, UtcOffset};

const OPENED_ACTION: &str = "data_subject_profile_opened";
const CORRECTED_ACTION: &str = "data_subject_request_correction_applied";

/// Objek E-05/E-13 perbaikan atas permintaan hak subjek: nama field data diri yang diperbaiki (tanpa nilai data
/// pribadi) dan penanda verifikasi ulang identitas.
static CORRECTION_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "data_subject_request",
    &[
        FieldRule::name_only("full_name"),
        FieldRule::name_only("birth_date"),
        FieldRule::name_only("sex"),
        FieldRule::value("identity_reverification_requested"),
    ],
);

/// Data diri subjek permintaan perbaikan.
#[derive(Debug, Clone)]
pub(super) struct SubjectProfileView {
    pub(super) request_id: Uuid,
    pub(super) subject: CorrectionSubject,
}

/// Hasil perbaikan.
#[derive(Debug, Clone)]
pub(super) struct CorrectionView {
    pub(super) request_id: Uuid,
    pub(super) subject: CorrectionSubject,
    pub(super) changed_fields: Vec<&'static str>,
    pub(super) reverification_requested: bool,
    pub(super) corrected_at: OffsetDateTime,
}

/// Isian perbaikan. `Debug` manual: data pribadi tidak pernah tercetak.
pub(super) struct CorrectInput {
    pub(super) full_name: String,
    pub(super) birth_date: String,
    pub(super) sex: &'static str,
}

impl fmt::Debug for CorrectInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorrectInput").finish_non_exhaustive()
    }
}

/// Permintaan perbaikan yang sedang Diproses: jenis dan status dari baris yang dibaca.
fn require_open_rectification(request_type: &str, status: &str) -> Result<(), RequestError> {
    let kind =
        DataSubjectRequestType::parse(request_type).ok_or(RequestError::Internal("corrupt_row"))?;
    let status = RequestStatus::parse(status).ok_or(RequestError::Internal("corrupt_row"))?;
    if kind == DataSubjectRequestType::Rectification && status == RequestStatus::InProgress {
        Ok(())
    } else {
        Err(RequestError::StatusConflict)
    }
}

fn correction_error(e: ProfileError) -> RequestError {
    match e {
        ProfileError::Validation(v) => RequestError::Validation(v),
        ProfileError::FamilyAgeGroupChanged => RequestError::Validation(vec![FieldError::new(
            "birth_date",
            "age_group_changed",
            "Tanggal lahir baru memindahkan anggota keluarga antara anak dan dewasa, sehingga dokumen dan persetujuan \
             yang tersimpan tidak sesuai lagi. Minta pasien menghapus lalu menambahkan ulang anggota keluarga ini",
        )]),
        // Subjek atau pasiennya terhapus sesudah permintaan diajukan: tidak ada data yang dapat diperbaiki.
        ProfileError::NotFound | ProfileError::TransitionConflict => RequestError::StatusConflict,
        ProfileError::Database => RequestError::Unavailable,
        _ => RequestError::Internal("profile_correction"),
    }
}

fn today_wib(now: OffsetDateTime) -> Result<time::Date, RequestError> {
    let wib = UtcOffset::from_hms(7, 0, 0).map_err(|_| RequestError::Internal("offset"))?;
    Ok(now.to_offset(wib).date())
}

/// US-1603 AC5: data diri subjek permintaan perbaikan yang sedang Diproses, untuk diperiksa sebelum diperbaiki. E-05
/// pembukaan di-commit sebelum data dibaca.
pub(super) async fn subject_profile(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<SubjectProfileView, RequestError> {
    let Some(row) = dsr_staff_repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    require_open_rectification(&row.request_type, &row.status)?;
    let ip = client_ip(principal)?;
    let event = AuditEvent::new(
        EventCode::E05,
        audit_code(OPENED_ACTION)?,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&CORRECTION_OBJECT, request_id),
    )
    .subject(Subject::care_recipient(row.care_recipient_id))
    .outcome(Outcome::success())
    .context(&staff_context(principal, ip));
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => RequestError::Internal("audit"),
        AuditedTxError::Database { .. } => RequestError::Unavailable,
    })?;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| RequestError::Unavailable)?;
    let subject = profile::correction_subject(&mut conn, row.patient_id, row.care_recipient_id)
        .await
        .map_err(correction_error)?
        .ok_or(RequestError::StatusConflict)?;
    Ok(SubjectProfileView {
        request_id,
        subject,
    })
}

/// US-1603 AC5: Petugas PDP memperbaiki nama, tanggal lahir, dan jenis kelamin subjek permintaan perbaikan yang sedang
/// Diproses. Perubahan nama atau tanggal lahir saat identitas "Disetujui" mengembalikan status identitas ke "Menunggu
/// verifikasi" (US-105 AC3). Perubahan tercatat E-10 dan E-13.
/// Hasil kerja transaksi perbaikan selain sukses ber-event.
enum Step {
    /// Tidak ada field yang berubah.
    Unchanged(CorrectionOutcome),
    Failed(RequestError),
}

pub(super) async fn correct(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
    input: CorrectInput,
) -> Result<CorrectionView, RequestError> {
    let now = ctx.clock.now();
    let Some(row) = dsr_staff_repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    require_open_rectification(&row.request_type, &row.status)?;
    let ip = client_ip(principal)?;
    let actor = staff_actor(principal)?;
    let audit_ctx = staff_context(principal, ip);
    let today = today_wib(now)?;
    let officer = principal.clone();
    let (patient_id, care_recipient_id) = (row.patient_id, row.care_recipient_id);
    // Isian sama dengan data tersimpan: tanpa perubahan dan tanpa event. Pustaka audit menolak transaksi tanpa event,
    // jadi hasil itu dibawa keluar sebagai `Step::Unchanged` (transaksi di-rollback; tidak ada yang ditulis).
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let applied: Result<_, RequestError> = async {
                let (request_type, status) = repo::hold_request(&mut *conn, request_id)
                    .await?
                    .ok_or(RequestError::NotFound)?;
                require_open_rectification(&request_type, &status)?;
                let mut outcome = profile::correct_subject(
                    &mut *conn,
                    patient_id,
                    care_recipient_id,
                    &CorrectionInput {
                        full_name: &input.full_name,
                        birth_date: &input.birth_date,
                        sex: input.sex,
                    },
                    CorrectionActor {
                        principal: &officer,
                        context: &audit_ctx,
                        today_wib: today,
                    },
                )
                .await
                .map_err(correction_error)?;
                let mut events = std::mem::take(&mut outcome.events);
                if !outcome.changed_fields.is_empty() {
                    let mut event = AuditEvent::new(
                        EventCode::E13,
                        audit_code(CORRECTED_ACTION)?,
                        actor,
                        ObjectRef::with_uuid(&CORRECTION_OBJECT, request_id),
                    )
                    .subject(Subject::care_recipient(care_recipient_id));
                    for name in &outcome.changed_fields {
                        event = event.change(FieldChange::changed(name));
                    }
                    event = event.change(FieldChange::new(
                        "identity_reverification_requested",
                        None,
                        Some(Value::Bool(outcome.reverification_requested)),
                    ));
                    events.insert(0, event.outcome(Outcome::success()).context(&audit_ctx));
                }
                Ok((outcome, events))
            }
            .await;
            match applied {
                Ok((outcome, events)) if events.is_empty() => Err(Step::Unchanged(outcome)),
                Ok(done) => Ok(done),
                Err(e) => Err(Step::Failed(e)),
            }
        })
    })
    .await;
    let outcome = match result {
        Ok(outcome) | Err(AuditedTxError::Work(Step::Unchanged(outcome))) => outcome,
        Err(AuditedTxError::Work(Step::Failed(e))) => return Err(e),
        Err(AuditedTxError::Audit(_)) => return Err(RequestError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => return Err(RequestError::Unavailable),
    };
    Ok(CorrectionView {
        request_id,
        subject: outcome.subject,
        changed_fields: outcome.changed_fields,
        reverification_requested: outcome.reverification_requested,
        corrected_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correction_audit_policy_is_valid() {
        assert!(CORRECTION_OBJECT.validate().is_ok());
    }

    // trace: US-1603 AC5 (negatif: hanya permintaan perbaikan yang sedang Diproses)
    #[test]
    fn only_in_progress_rectification_requests_accept_corrections() {
        assert!(require_open_rectification("rectification", "in_progress").is_ok());
        for (kind, status) in [
            ("rectification", "received"),
            ("rectification", "completed"),
            ("rectification", "rejected"),
            ("information", "in_progress"),
            ("restriction", "in_progress"),
            ("erasure", "in_progress"),
        ] {
            assert!(
                matches!(
                    require_open_rectification(kind, status),
                    Err(RequestError::StatusConflict)
                ),
                "{kind} {status}"
            );
        }
        assert!(matches!(
            require_open_rectification("unknown", "in_progress"),
            Err(RequestError::Internal(_))
        ));
    }

    #[test]
    fn age_group_change_becomes_a_birth_date_field_error() {
        let RequestError::Validation(v) = correction_error(ProfileError::FamilyAgeGroupChanged)
        else {
            panic!("bukan galat validasi");
        };
        assert_eq!(v[0].field, "birth_date");
        assert_eq!(v[0].code, "age_group_changed");
        assert!(matches!(
            correction_error(ProfileError::NotFound),
            RequestError::StatusConflict
        ));
        assert!(matches!(
            correction_error(ProfileError::Database),
            RequestError::Unavailable
        ));
    }
}
