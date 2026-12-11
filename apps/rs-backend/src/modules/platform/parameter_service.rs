//! Use case parameter bisnis (US-812 AC1-AC3; DD A6.3, pola berlaku-mulai §0.8).
//!
//! - Membaca nilai berlaku, mendatang, dan riwayat terbaru setiap parameter (Back Office, hanya Super Admin).
//! - Menyimpan nilai baru berlaku segera atau tanggal mendatang (tidak lampau): satu transaksi beraudit E-14 dengan nilai
//!   berlaku sebelumnya (PRD §3.7 "Setiap perubahan dicatat di audit trail sebagai perubahan konfigurasi"). Baris
//!   berlaku tidak pernah diubah (trigger `fn_effective_row_lock`), sehingga pesanan yang menyalin nilai saat pembayaran
//!   tetap memakai nilainya (AB-17).
//! - Membatalkan nilai mendatang yang belum berlaku (hapus lunak dengan alasan, DD §0.8 butir 2), E-14.
//! - Nilai berlaku pada satu instan untuk modul pemakai ([`value_at`], US-812 AC2).
//!
//! Tanpa persetujuan orang kedua: PRD US-812 dan §3.7 menetapkan parameter "diatur Super Admin" tanpa empat mata.

use super::error::ParameterError;
use super::parameter::{ParameterKey, ParameterUnit};
use super::parameter_repo::{self as repo, ListedRow, NewParameter, ParameterRow};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use foundation::{Clock, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Pola rute untuk security log (bukan URL berisi ID).
pub(super) const PARAMETER_ROUTE: &str = "/backoffice/v1/business-parameters";

/// Batas alasan pembatalan (sama dengan CHECK `ck_business_parameter_reason_length`).
pub(super) const REASON_MAX_CHARS: usize = 500;

/// Kebijakan audit parameter bisnis (ADR-009 butir 7): semua field non-pribadi bernilai bertipe; alasan pembatalan
/// teks bebas, hanya namanya yang dicatat.
pub(super) static PARAMETER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "business_parameter",
    &[
        FieldRule::value("param_code"),
        FieldRule::value("scope_key"),
        FieldRule::value("value_number"),
        FieldRule::value("unit"),
        FieldRule::value("effective_from"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Satu nilai parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterValue {
    /// ID baris (disalin pesanan bersama nilainya, DD §0.8 butir 4).
    pub id: Uuid,
    /// Nilai positif dalam [`ParameterValue::unit`].
    pub value: i64,
    /// Satuan yang ditentukan.
    pub unit: ParameterUnit,
    /// Mulai berlaku.
    pub effective_from: OffsetDateTime,
}

/// Kedudukan baris menurut jam database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowState {
    Current,
    Scheduled,
    Superseded,
}

/// Baris tampilan Back Office.
pub(super) struct ListedParameter {
    pub(super) id: Uuid,
    pub(super) key: ParameterKey,
    pub(super) value: i64,
    pub(super) effective_from: OffsetDateTime,
    pub(super) state: RowState,
}

fn gate(principal: &Principal) -> Result<(), ParameterError> {
    if principal.has_sub_role(AdminSubRole::SuperAdmin) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            PARAMETER_ROUTE,
            AccessDenial::RoleNotAllowed,
        );
        Err(ParameterError::Forbidden)
    }
}

fn context(principal: &Principal) -> Result<AuditContext, ParameterError> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        ParameterError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

fn actor(principal: &Principal) -> Result<Actor, ParameterError> {
    let code = |v: &str| Code::new(v).map_err(|_| ParameterError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

fn code_value(v: &str) -> Result<Value, ParameterError> {
    Value::code(v).map_err(|_| ParameterError::Internal("audit_value"))
}

/// Lingkup kosong dicatat `null` (kode audit tidak boleh kosong).
fn scope_value(scope: &str) -> Result<Value, ParameterError> {
    if scope.is_empty() {
        Ok(Value::Null)
    } else {
        code_value(scope)
    }
}

fn audited<T>(r: Result<T, AuditedTxError<ParameterError>>) -> Result<T, ParameterError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => ParameterError::Internal("audit"),
        AuditedTxError::Database { .. } => ParameterError::Database,
    })
}

/// Kunci dari baris database; baris di luar definisi (CHECK) = galat data.
fn row_key(param_code: &str, scope_key: &str, unit: &str) -> Result<ParameterKey, ParameterError> {
    let key = ParameterKey::new(param_code, scope_key)
        .ok_or(ParameterError::Internal("business_parameter_row"))?;
    if ParameterUnit::parse(unit) != Some(key.unit()) {
        return Err(ParameterError::Internal("business_parameter_row"));
    }
    Ok(key)
}

fn value_of(r: ParameterRow) -> Result<ParameterValue, ParameterError> {
    let key = row_key(&r.param_code, &r.scope_key, &r.unit)?;
    Ok(ParameterValue {
        id: r.id,
        value: r.value_number,
        unit: key.unit(),
        effective_from: r.effective_from,
    })
}

fn listed(r: ListedRow) -> Result<ListedParameter, ParameterError> {
    let key = row_key(&r.param_code, &r.scope_key, &r.unit)?;
    let state = match r.state.as_str() {
        "current" => RowState::Current,
        "scheduled" => RowState::Scheduled,
        "superseded" => RowState::Superseded,
        _ => return Err(ParameterError::Internal("business_parameter_state")),
    };
    Ok(ListedParameter {
        id: r.id,
        key,
        value: r.value_number,
        effective_from: r.effective_from,
        state,
    })
}

/// Nilai berlaku, mendatang, dan riwayat terbaru setiap parameter (Back Office, hanya Super Admin).
pub(super) async fn list(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<ListedParameter>, ParameterError> {
    gate(principal)?;
    let mut conn = pool.acquire().await?;
    repo::list(&mut conn)
        .await?
        .into_iter()
        .map(listed)
        .collect()
}

/// Nilai parameter yang berlaku pada instan `at` (US-812 AC2, AB-17): pemakai mengirim waktu pembayaran dibuat, bukan
/// waktu evaluasi. `None` bila belum ada nilai berlaku; pemakai wajib gagal tertutup.
pub(super) async fn value_at(
    conn: &mut PgConnection,
    key: ParameterKey,
    at: OffsetDateTime,
) -> Result<Option<ParameterValue>, ParameterError> {
    repo::effective_at(conn, key.code(), key.scope(), at)
        .await?
        .map(value_of)
        .transpose()
}

/// Waktu berlaku baris baru dan ID-nya.
pub(super) struct ParameterSaved {
    pub(super) id: Uuid,
    pub(super) effective_from: OffsetDateTime,
}

fn audit_event(
    action: &str,
    actor: Actor,
    id: Uuid,
    ctx: &AuditContext,
    changes: Vec<FieldChange>,
) -> Result<AuditEvent, ParameterError> {
    let action = Code::new(action).map_err(|_| ParameterError::Internal("audit_action"))?;
    let mut ev = AuditEvent::new(
        EventCode::E14,
        action,
        actor,
        ObjectRef::with_uuid(&PARAMETER_POLICY, id),
    )
    .outcome(Outcome::success())
    .context(ctx);
    for c in changes {
        ev = ev.change(c);
    }
    Ok(ev)
}

/// Menyimpan nilai baru satu parameter (US-812 AC1). E-14 dengan nilai berlaku sebelumnya untuk parameter dan
/// lingkup itu. Nilai sudah diperiksa [`super::parameter::validate_change`].
pub(super) async fn set(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    key: ParameterKey,
    value: i64,
    effective_from: Option<OffsetDateTime>,
) -> Result<ParameterSaved, ParameterError> {
    gate(principal)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let before = repo::current(conn, key.code(), key.scope())
                    .await?
                    .map(value_of)
                    .transpose()?;
                let id = new_id();
                let at = repo::insert(
                    conn,
                    NewParameter {
                        id,
                        actor: me,
                        param_code: key.code(),
                        scope_key: key.scope(),
                        value_number: value,
                        unit: key.unit().as_str(),
                        effective_from,
                    },
                )
                .await?;
                let changes = vec![
                    FieldChange::new("param_code", None, Some(code_value(key.code())?)),
                    FieldChange::new("scope_key", None, Some(scope_value(key.scope())?)),
                    FieldChange::new(
                        "value_number",
                        before.as_ref().map(|b| Value::Int(b.value)),
                        Some(Value::Int(value)),
                    ),
                    FieldChange::new("unit", None, Some(code_value(key.unit().as_str())?)),
                    FieldChange::new(
                        "effective_from",
                        before.as_ref().map(|b| Value::Timestamp(b.effective_from)),
                        Some(Value::Timestamp(at)),
                    ),
                ];
                let ev = audit_event(
                    "business_parameter_set",
                    tx_actor.clone(),
                    id,
                    &ctx,
                    changes,
                )?;
                Ok((
                    ParameterSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

/// Membatalkan nilai mendatang yang belum berlaku (DD §0.8 butir 2). Baris tidak ada atau sudah dibatalkan = 404; baris
/// sudah berlaku = 409 (nilai berlaku tidak dapat ditarik, AB-17). Alasan sudah diperiksa handler.
pub(super) async fn cancel(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    id: Uuid,
    reason: String,
) -> Result<(), ParameterError> {
    gate(principal)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let locked = repo::lock_for_cancel(conn, id)
                    .await?
                    .ok_or(ParameterError::NotFound)?;
                if !locked.pending {
                    return Err(ParameterError::Conflict);
                }
                let key = row_key(
                    &locked.row.param_code,
                    &locked.row.scope_key,
                    &locked.row.unit,
                )?;
                let (value, from) = (locked.row.value_number, locked.row.effective_from);
                let deleted_at = repo::soft_delete(conn, id, me, &reason)
                    .await?
                    .ok_or(ParameterError::NotFound)?;
                let changes = vec![
                    FieldChange::new("param_code", Some(code_value(key.code())?), None),
                    FieldChange::new("scope_key", Some(scope_value(key.scope())?), None),
                    FieldChange::new("value_number", Some(Value::Int(value)), None),
                    FieldChange::new("effective_from", Some(Value::Timestamp(from)), None),
                    FieldChange::new("deleted_at", None, Some(Value::Timestamp(deleted_at))),
                    FieldChange::changed("delete_reason"),
                ];
                let ev = audit_event(
                    "business_parameter_cancel",
                    tx_actor.clone(),
                    id,
                    &ctx,
                    changes,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    )
}
