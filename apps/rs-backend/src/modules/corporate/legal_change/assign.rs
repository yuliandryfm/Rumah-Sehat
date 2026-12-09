//! Penetapan Super Admin HR baru oleh Verifikator dari Back Office (CR-054 P2 Bagian B; jawaban pemilik Q3,
//! KEPUTUSAN-1599: "Super Admin HR terakhir tidak bisa dihubungi: Verifikator memeriksa bukti kewenangan lalu menetapkan
//! Super Admin baru dari Back Office, beraudit, email ke semua HR"). Semua rute `Policy::rs_admin(&[Verifier])`.
//!
//! - **Cari perusahaan** ([`lookup`]): NIB tepat 13 angka, pencocokan persis (tanpa daftar semua perusahaan, tanpa
//!   pencarian sebagian), paling banyak 10 perusahaan hidup. Data badan usaha saja; tidak diaudit.
//! - **Daftar HR** ([`members`]): keanggotaan hidup beserta nama akun (atau email tersamar), email tersamar, peran, dan
//!   status akun. Data pribadi HR untuk petugas: E-05 `corporate_hr_members_opened` di-commit sebelum data dikembalikan.
//! - **Tetapkan** ([`assign`]): berkas bukti kewenangan wajib (slot unggah milik akun Verifikator, tujuan
//!   `CorporateDocument`; isi diperiksa sebelum transaksi) dan kode alasan dari daftar tertutup. Satu `in_audited_tx`:
//!   kunci baris perusahaan (`FOR UPDATE`, status wajib Aktif, `3005`), kunci tabel keanggotaan (pola KEPUTUSAN-290,
//!   berurutan dengan ubah peran oleh Super Admin HR), sasaran wajib keanggotaan hidup perusahaan itu (lainnya `404`),
//!   akun HR aktif (`422`), belum Super Admin (`422`), dan bukan orang yang sama dengan petugas (email ternormalisasi,
//!   `3117`; lapis DB `ck_corp_sa_assign_not_self`). Lalu `member_role` hr → super_admin, riwayat peran alasan
//!   `verifier_assigned`, baris `corporate_super_admin_assignment`, E-11 `corporate_member_role_changed`, dan email ke
//!   semua HR aktif (Q3, Q5). Super Admin lama tidak diturunkan otomatis: Super Admin baru yang memutuskan (Super Admin
//!   boleh lebih dari satu, KEPUTUSAN-1473).

use super::domain::AssignmentReason;
use super::repo;
use super::staff::{audit_context, same_person, staff_actor};
use super::{AuditWork, CLIENT_POLICY, DETAIL_POLICY, audit_code, code_value, record_failed};
use crate::modules::corporate::api::{
    RoleChangeReason, active_members, change_member_role, lock_members, record_role_event,
};
use crate::modules::corporate::domain::{
    DOCUMENT_SLOT_WINDOW, DOCUMENT_SLOTS_PER_WINDOW, nib_format,
};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::recovery_corporate::{account_display, mask_email};
use crate::modules::identity::api::recovery_accounts;
use crate::modules::notification::api::{CorporateNotificationEvent, enqueue_corporate};
use crate::modules::platform::api::{
    self as files, FileError, FileStorage, UploadPurpose, UploadSlotRequest, UploadTicket,
};
use audit::{
    AuditEvent, AuditedTxError, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef,
    Outcome, in_audited_tx,
};
use authz::{CorporateClientStatus, CorporateMemberRole, Principal};
use envelope::FieldError;
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security;
use sqlx::PgPool;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use time::OffsetDateTime;

pub(super) const SLOT_ROUTE: &str = "/backoffice/v1/corporate-super-admin-evidence-upload-slots";
pub(super) const MEMBERS_ROUTE: &str =
    "/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members";
pub(super) const ASSIGN_ROUTE: &str =
    "/backoffice/v1/corporate-clients/{corporate_client_id}/super-admin-assignments";

const MEMBERS_OPENED_ACTION: &str = "corporate_hr_members_opened";
/// Aksi E-11 yang sama dengan perubahan peran oleh Super Admin HR (Bagian A), dibedakan alasan riwayat.
const ROLE_CHANGED_ACTION: &str = "corporate_member_role_changed";

/// Kebijakan audit objek akun HR untuk penetapan Super Admin: hanya kode peran, keanggotaan, perusahaan, dan kode alasan.
/// Email, nama, dan berkas tidak terdaftar.
static ASSIGN_ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::value("member_role"),
        FieldRule::value("corporate_member_id"),
        FieldRule::value("corporate_client_id"),
        FieldRule::value("assignment_reason"),
    ],
);

fn db(_: sqlx::Error) -> CorporateError {
    CorporateError::Database
}

fn client_ip(principal: &Principal, route: &str) -> Result<IpAddr, CorporateError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

/// Perusahaan hasil pencarian NIB.
#[derive(Debug)]
pub(super) struct CompanyRefView {
    pub(super) corporate_client_id: Uuid,
    pub(super) legal_name: String,
    pub(super) status: CorporateClientStatus,
}

/// Perusahaan hidup ber-NIB persis `nib` (13 angka; selain itu `422`).
pub(super) async fn lookup(
    pool: &PgPool,
    nib: &str,
) -> Result<Vec<CompanyRefView>, CorporateError> {
    let nib = nib_format(nib).ok_or_else(|| {
        CorporateError::Validation(vec![FieldError::new(
            "nib",
            "invalid_format",
            "NIB harus tepat 13 angka",
        )])
    })?;
    let mut conn = pool.acquire().await.map_err(db)?;
    repo::clients_by_nib(&mut conn, &nib)
        .await
        .map_err(db)?
        .into_iter()
        .map(|c| {
            Ok(CompanyRefView {
                corporate_client_id: c.id,
                status: CorporateClientStatus::parse(&c.status)
                    .ok_or(CorporateError::Internal("corporate_client_status"))?,
                legal_name: c.legal_name,
            })
        })
        .collect()
}

/// Satu HR perusahaan untuk Verifikator.
#[derive(Debug)]
pub(super) struct MemberView {
    pub(super) corporate_member_id: Uuid,
    pub(super) display_name: String,
    pub(super) email_masked: String,
    pub(super) role: CorporateMemberRole,
    pub(super) account_active: bool,
}

/// Perusahaan beserta HR-nya.
#[derive(Debug)]
pub(super) struct MembersView {
    pub(super) company: CompanyRefView,
    pub(super) members: Vec<MemberView>,
    pub(super) active_super_admins: i64,
}

/// Daftar HR perusahaan `client_id` (E-05 dulu). Tidak ada = `404` tanpa event.
pub(super) async fn members(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    client_id: Uuid,
) -> Result<MembersView, CorporateError> {
    let ip = client_ip(principal, MEMBERS_ROUTE)?;
    let mut conn = pool.acquire().await.map_err(db)?;
    let c = repo::client_ref(&mut conn, client_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let rows = active_members(&mut conn, client_id).await.map_err(db)?;
    let ids: Vec<Uuid> = rows.iter().map(|m| m.account_id).collect();
    let accounts = recovery_accounts(&mut conn, &ids)
        .await
        .map_err(|_| CorporateError::Database)?;
    drop(conn);

    let event = AuditEvent::new(
        EventCode::E05,
        audit_code(MEMBERS_OPENED_ACTION)?,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&DETAIL_POLICY, client_id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(&audit_context(principal, ip));
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    })?;

    let mut members: Vec<MemberView> = rows
        .iter()
        .filter_map(|m| {
            let a = accounts.iter().find(|a| a.id == m.account_id)?;
            (a.account_type == "corporate_admin").then(|| MemberView {
                corporate_member_id: m.corporate_member_id,
                display_name: account_display(a),
                email_masked: mask_email(a.email.expose()),
                role: m.role,
                account_active: a.active,
            })
        })
        .collect();
    members.sort_by(|a, b| {
        (b.role == CorporateMemberRole::SuperAdmin)
            .cmp(&(a.role == CorporateMemberRole::SuperAdmin))
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    let active_super_admins = i64::try_from(
        members
            .iter()
            .filter(|m| m.role == CorporateMemberRole::SuperAdmin && m.account_active)
            .count(),
    )
    .map_err(|_| CorporateError::Internal("count"))?;
    Ok(MembersView {
        company: CompanyRefView {
            corporate_client_id: c.id,
            status: CorporateClientStatus::parse(&c.status)
                .ok_or(CorporateError::Internal("corporate_client_status"))?,
            legal_name: c.legal_name,
        },
        members,
        active_super_admins,
    })
}

/// Slot unggah berkas bukti kewenangan untuk akun Verifikator pemanggil.
pub(super) async fn create_slot(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    principal: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CorporateError> {
    let account_id = principal.account_id();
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

/// Isian penetapan.
#[derive(Debug)]
pub(super) struct AssignInput {
    pub(super) corporate_member_id: Uuid,
    pub(super) reason: AssignmentReason,
    pub(super) upload_slot_id: Uuid,
}

/// Validasi bentuk (422 per field).
pub(super) fn validate(
    member: &str,
    reason: &str,
    slot: &str,
) -> Result<AssignInput, CorporateError> {
    let mut errors = Vec::new();
    let m = Uuid::parse_str(member.trim()).ok();
    if m.is_none() {
        errors.push(FieldError::new(
            "corporate_member_id",
            "invalid_format",
            "Pilih HR yang akan ditetapkan",
        ));
    }
    let r = AssignmentReason::parse(reason);
    if r.is_none() {
        errors.push(FieldError::new(
            "reason_code",
            "invalid_choice",
            "Pilih alasan penetapan dari daftar",
        ));
    }
    let s = Uuid::parse_str(slot.trim()).ok();
    if s.is_none() {
        errors.push(FieldError::new(
            "upload_slot_id",
            "invalid_format",
            "Unggah berkas bukti kewenangan",
        ));
    }
    match (m, r, s) {
        (Some(corporate_member_id), Some(reason), Some(upload_slot_id)) => Ok(AssignInput {
            corporate_member_id,
            reason,
            upload_slot_id,
        }),
        _ => Err(CorporateError::Validation(errors)),
    }
}

/// Hasil penetapan.
#[derive(Debug)]
pub(super) struct AssignedView {
    pub(super) assignment_id: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) assigned_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    NotActive,
    AlreadySuperAdmin,
    AccountNotActive,
    Related,
}

impl Rule {
    fn reason(self) -> &'static str {
        match self {
            Self::NotActive => "company_not_active",
            Self::AlreadySuperAdmin => "already_super_admin",
            Self::AccountNotActive => "account_not_active",
            Self::Related => "separation_of_duties",
        }
    }

    fn error(self) -> CorporateError {
        match self {
            Self::NotActive => CorporateError::StatusConflict,
            Self::AlreadySuperAdmin => CorporateError::Validation(vec![FieldError::new(
                "corporate_member_id",
                "already_super_admin",
                "HR ini sudah Super Admin",
            )]),
            Self::AccountNotActive => CorporateError::Validation(vec![FieldError::new(
                "corporate_member_id",
                "account_not_active",
                "Akun HR ini belum aktif atau sudah nonaktif. Pilih HR dengan akun aktif",
            )]),
            Self::Related => CorporateError::SeparationOfDuties,
        }
    }
}

fn role_event(
    principal: &Principal,
    ctx: &audit::AuditContext,
    client: Uuid,
    object: ObjectRef,
    outcome: Outcome,
) -> Result<AuditEvent, CorporateError> {
    Ok(AuditEvent::new(
        EventCode::E11,
        audit_code(ROLE_CHANGED_ACTION)?,
        staff_actor(principal)?,
        object,
    )
    .tenant(client)
    .outcome(outcome)
    .context(ctx))
}

/// Menetapkan HR `input.corporate_member_id` perusahaan `client_id` sebagai Super Admin (lihat dokumentasi modul).
pub(super) async fn assign(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    principal: &Principal,
    client_id: Uuid,
    input: AssignInput,
) -> Result<AssignedView, CorporateError> {
    let ip = client_ip(principal, ASSIGN_ROUTE)?;
    let ctx = audit_context(principal, ip);
    let staff = principal.account_id();
    // Perusahaan tidak ada = 404 tanpa memeriksa berkas.
    {
        let mut conn = pool.acquire().await.map_err(db)?;
        repo::client_ref(&mut conn, client_id)
            .await
            .map_err(db)?
            .ok_or(CorporateError::NotFound)?;
    }
    let upload = Arc::new(
        files::validate_upload(
            pool,
            clock,
            storage,
            staff,
            input.upload_slot_id,
            UploadPurpose::CorporateDocument,
        )
        .await
        .map_err(|e| match e {
            FileError::NotFound => CorporateError::Validation(vec![FieldError::new(
                "upload_slot_id",
                "not_found",
                "Berkas bukti tidak ditemukan atau waktu unggah habis. Unggah lagi",
            )]),
            other => CorporateError::File(other),
        })?,
    );

    let now = clock.now();
    let member_id = input.corporate_member_id;
    let reason = input.reason;
    let tx_upload = Arc::clone(&upload);
    let tx_principal = principal.clone();
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let fixed = FixedClock::new(now);
            let client = repo::lock_client(conn, client_id)
                .await?
                .ok_or(AuditWork::Corporate(CorporateError::NotFound))?;
            if client.status != CorporateClientStatus::Active.as_str() {
                return Err(AuditWork::Rule((Rule::NotActive, None)));
            }
            lock_members(conn).await?;
            let members = active_members(conn, client_id).await?;
            let target = members
                .iter()
                .find(|m| m.corporate_member_id == member_id)
                .ok_or(AuditWork::Corporate(CorporateError::NotFound))?;
            let target_account = target.account_id;
            let accounts = recovery_accounts(conn, &[target_account])
                .await
                .map_err(|_| AuditWork::Corporate(CorporateError::Database))?;
            let eligible = accounts
                .first()
                .is_some_and(|a| a.active && a.account_type == "corporate_admin");
            if !eligible {
                return Err(AuditWork::Rule((
                    Rule::AccountNotActive,
                    Some(target_account),
                )));
            }
            if target.role == CorporateMemberRole::SuperAdmin {
                return Err(AuditWork::Rule((
                    Rule::AlreadySuperAdmin,
                    Some(target_account),
                )));
            }
            if target_account == staff
                || same_person(conn, staff, target_account)
                    .await
                    .map_err(AuditWork::Corporate)?
            {
                return Err(AuditWork::Rule((Rule::Related, Some(target_account))));
            }
            let changed = change_member_role(
                conn,
                member_id,
                client_id,
                CorporateMemberRole::Hr,
                CorporateMemberRole::SuperAdmin,
                staff,
                now,
            )
            .await?;
            if !changed {
                // Tidak mungkin di bawah kunci tabel (baris sudah diperiksa); batalkan seluruhnya.
                return Err(AuditWork::Corporate(CorporateError::Database));
            }
            record_role_event(
                conn,
                member_id,
                target_account,
                client_id,
                Some(CorporateMemberRole::Hr),
                CorporateMemberRole::SuperAdmin,
                RoleChangeReason::VerifierAssigned,
                staff,
                now,
            )
            .await?;
            let stored = files::record_stored_file(conn, &fixed, &tx_upload, None)
                .await
                .map_err(|e| AuditWork::Corporate(CorporateError::File(e)))?;
            let assignment_id = new_id();
            repo::insert_assignment(
                conn,
                &repo::NewAssignment {
                    id: assignment_id,
                    created_by: staff,
                    corporate_member_id: member_id,
                    account_id: target_account,
                    corporate_client_id: client_id,
                    reason_code: reason.as_str(),
                    evidence_stored_file_id: stored,
                    now,
                },
            )
            .await?;
            enqueue_corporate(
                &mut *conn,
                CorporateNotificationEvent::SuperAdminAssigned,
                client_id,
                assignment_id,
                &fixed,
            )
            .await
            .map_err(|_| {
                AuditWork::Corporate(CorporateError::Internal(
                    "super_admin_assignment_notification",
                ))
            })?;
            let ev = role_event(
                &tx_principal,
                &tx_ctx,
                client_id,
                ObjectRef::with_uuid(&ASSIGN_ACCOUNT_POLICY, target_account),
                Outcome::success(),
            )
            .map_err(AuditWork::Corporate)?
            .change(FieldChange::new(
                "member_role",
                Some(code_value(CorporateMemberRole::Hr.as_str()).map_err(AuditWork::Corporate)?),
                Some(
                    code_value(CorporateMemberRole::SuperAdmin.as_str())
                        .map_err(AuditWork::Corporate)?,
                ),
            ))
            .change(FieldChange::new(
                "corporate_member_id",
                None,
                Some(audit::Value::Uuid(member_id)),
            ))
            .change(FieldChange::new(
                "assignment_reason",
                None,
                Some(code_value(reason.as_str()).map_err(AuditWork::Corporate)?),
            ));
            Ok((
                AssignedView {
                    assignment_id,
                    corporate_member_id: member_id,
                    assigned_at: now,
                },
                vec![ev],
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(e) => {
            match Arc::try_unwrap(upload) {
                Ok(u) => {
                    if files::discard_validated(clock, storage, u).await.is_err() {
                        tracing::warn!("super_admin_evidence_discard_failed");
                    }
                }
                Err(_) => tracing::error!("super_admin_evidence_upload_still_shared"),
            }
            match e {
                AuditedTxError::Work(AuditWork::Rule((rule, target))) => {
                    let object = match target {
                        Some(a) => ObjectRef::with_uuid(&ASSIGN_ACCOUNT_POLICY, a),
                        None => ObjectRef::with_uuid(&CLIENT_POLICY, client_id),
                    };
                    match audit_code(rule.reason()).and_then(|r| {
                        role_event(principal, &ctx, client_id, object, Outcome::failure(r))
                    }) {
                        Ok(ev) => record_failed(pool, clock, ev).await,
                        Err(_) => tracing::error!("failed_outcome_audit_not_built"),
                    }
                    Err(rule.error())
                }
                AuditedTxError::Work(AuditWork::Corporate(e)) => Err(e),
                AuditedTxError::Audit(_) => Err(CorporateError::Internal("audit")),
                AuditedTxError::Database { .. } => Err(CorporateError::Database),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: CR-054 P2 Bagian B (Q3: alasan dan bukti wajib)
    #[test]
    fn assignment_input_requires_member_reason_and_evidence() {
        let ok = validate(
            "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
            "super_admin_unreachable",
            "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c",
        )
        .unwrap();
        assert_eq!(ok.reason, AssignmentReason::SuperAdminUnreachable);
        match validate("x", "lainnya", "") {
            Err(CorporateError::Validation(e)) => {
                let f: Vec<_> = e.iter().map(|x| x.field.as_str()).collect();
                assert_eq!(f, ["corporate_member_id", "reason_code", "upload_slot_id"]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn assignment_policy_has_no_personal_fields() {
        assert!(ASSIGN_ACCOUNT_POLICY.validate().is_ok());
        for f in ASSIGN_ACCOUNT_POLICY.fields() {
            assert!(!["email", "full_name", "npwp", "nib"].contains(&f.name()));
        }
    }

    #[test]
    fn rule_errors_map_to_registered_codes() {
        use envelope::ApiError;
        assert_eq!(Rule::NotActive.error().response_code().as_str(), "3005");
        assert_eq!(
            Rule::AlreadySuperAdmin.error().response_code().as_str(),
            "1001"
        );
        assert_eq!(
            Rule::AccountNotActive.error().response_code().as_str(),
            "1001"
        );
        assert_eq!(Rule::Related.error().response_code().as_str(), "3117");
    }
}
