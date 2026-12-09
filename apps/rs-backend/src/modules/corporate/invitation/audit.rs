//! Event audit undangan peserta (US-1908 AC9; PRD §7.1 E-10, E-13, E-18; ADR-009). Semua event bertenant perusahaan
//! dan bersubjek peserta perusahaan (ADR-028 butir 7). Jawaban peserta juga bersubjek penerima layanan pemilik akun.
//! Tanpa email, nama, token, tautan, atau ID akun pasien di nilai field: HR tidak pernah melihat data akun pasien
//! (AC8), dan audit tidak menyimpan token (ADR-005).

use super::domain::InvitationStatus;
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, FieldRule, ObjectPolicy,
    ObjectRef, Outcome, Subject, Value,
};
use foundation::Uuid;

/// Objek undangan: status asal-tujuan dan kode alasan.
pub(super) static INVITATION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_invitation",
    &[FieldRule::value("status"), FieldRule::value("reason_code")],
);

/// Objek jawaban peserta (penautan akun pasien ke peserta perusahaan): keputusan dan penanda tautan tanpa nilai.
pub(super) static RESPONSE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_invitation_response",
    &[
        FieldRule::value("decision"),
        FieldRule::name_only("corporate_participant_link"),
    ],
);

/// Nama aksi audit.
pub(super) const ACTION_QUEUED: &str = "corporate_invitation_queued";
pub(super) const ACTION_SENT: &str = "corporate_invitation_sent";
pub(super) const ACTION_SEND_FAILED: &str = "corporate_invitation_send_failed";
pub(super) const ACTION_CANCELLED: &str = "corporate_invitation_cancelled";
pub(super) const ACTION_RESENT: &str = "corporate_invitation_resent";
pub(super) const ACTION_ACCEPTED: &str = "corporate_invitation_accepted";
pub(super) const ACTION_DECLINED: &str = "corporate_invitation_declined";
pub(super) const ACTION_LINKED: &str = "corporate_participant_account_linked";
pub(super) const ACTION_REFUSED: &str = "corporate_invitation_answer_refused";

fn code(v: &str) -> Result<Code, CorporateError> {
    Code::new(v).map_err(|_| CorporateError::Internal("audit_code"))
}

fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

/// Isian satu event status undangan.
pub(super) struct StatusEvent<'a> {
    pub(super) code: EventCode,
    pub(super) action: &'static str,
    pub(super) actor: Actor,
    pub(super) context: &'a AuditContext,
    pub(super) client_id: Uuid,
    pub(super) invitation_id: Uuid,
    pub(super) participant_id: Uuid,
    pub(super) version: i32,
    pub(super) from: Option<InvitationStatus>,
    pub(super) to: InvitationStatus,
    pub(super) reason_code: Option<&'static str>,
    /// Penerima layanan pemilik akun peserta (jawaban peserta, E-13).
    pub(super) care_recipient_id: Option<Uuid>,
}

/// Event perubahan status undangan (E-18 pengiriman/kirim ulang/pembatalan, E-13 jawaban peserta).
pub(super) fn status_event(e: StatusEvent<'_>) -> Result<AuditEvent, CorporateError> {
    let mut ev = AuditEvent::new(
        e.code,
        code(e.action)?,
        e.actor,
        ObjectRef::with_uuid(&INVITATION_POLICY, e.invitation_id).version(e.version),
    )
    .tenant(e.client_id)
    .subject(Subject::corporate_participant(e.participant_id))
    .outcome(Outcome::success())
    .context(e.context)
    .change(FieldChange::new(
        "status",
        e.from.map(|s| code_value(s.as_str())).transpose()?,
        Some(code_value(e.to.as_str())?),
    ));
    if let Some(r) = e.reason_code {
        ev = ev.change(FieldChange::new("reason_code", None, Some(code_value(r)?)));
    }
    if let Some(cr) = e.care_recipient_id {
        ev = ev.subject(Subject::care_recipient(cr));
    }
    Ok(ev)
}

/// Event E-10 penautan akun pasien ke peserta perusahaan (AC3). Objek = jawaban peserta.
pub(super) fn linked_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    response_id: Uuid,
    participant_id: Uuid,
    care_recipient_id: Uuid,
) -> Result<AuditEvent, CorporateError> {
    Ok(AuditEvent::new(
        EventCode::E10,
        code(ACTION_LINKED)?,
        actor,
        ObjectRef::with_uuid(&RESPONSE_POLICY, response_id),
    )
    .tenant(client_id)
    .subject(Subject::corporate_participant(participant_id))
    .subject(Subject::care_recipient(care_recipient_id))
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "decision",
        None,
        Some(code_value(InvitationStatus::Accepted.as_str())?),
    ))
    .change(FieldChange::changed("corporate_participant_link")))
}

/// Event E-13 gagal: jawaban peserta ditolak karena email akun berbeda dari email undangan (AC4). Objek = undangan.
pub(super) fn refused_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    invitation_id: Uuid,
    participant_id: Uuid,
    care_recipient_id: Option<Uuid>,
    reason: &'static str,
) -> Result<AuditEvent, CorporateError> {
    let mut ev = AuditEvent::new(
        EventCode::E13,
        code(ACTION_REFUSED)?,
        actor,
        ObjectRef::with_uuid(&INVITATION_POLICY, invitation_id),
    )
    .tenant(client_id)
    .subject(Subject::corporate_participant(participant_id))
    .outcome(Outcome::failure(code(reason)?))
    .context(context);
    if let Some(cr) = care_recipient_id {
        ev = ev.subject(Subject::care_recipient(cr));
    }
    Ok(ev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policies_and_actions_are_valid() {
        assert!(INVITATION_POLICY.validate().is_ok());
        assert!(RESPONSE_POLICY.validate().is_ok());
        for a in [
            ACTION_QUEUED,
            ACTION_SENT,
            ACTION_SEND_FAILED,
            ACTION_CANCELLED,
            ACTION_RESENT,
            ACTION_ACCEPTED,
            ACTION_DECLINED,
            ACTION_LINKED,
            ACTION_REFUSED,
        ] {
            assert!(Code::new(a).is_ok(), "{a}");
        }
        // Tanpa email, token, atau tautan di daftar izin field.
        for p in [&INVITATION_POLICY, &RESPONSE_POLICY] {
            for f in p.fields() {
                assert!(!["email", "token", "link", "account_id"].contains(&f.name()));
            }
        }
    }
}
