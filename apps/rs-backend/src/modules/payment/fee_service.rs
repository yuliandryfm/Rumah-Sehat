//! Use case tarif biaya layanan pembayaran per segmen: korporat (CR-057 Paket 1C, US-1927) dan pasien (TD-749(g), AB-12,
//! KEPUTUSAN-1802); T1 harga/pembayaran ADR-015 butir 8, ADR-036 butir 5 dan 12. Kedua segmen memakai aturan yang
//! sama; yang berbeda hanya validasi isian per segmen (`fee::fee_terms`).
//!
//! - Membaca tarif berlaku dan mendatang per metode untuk satu segmen (Back Office, hanya Keuangan).
//! - Menyimpan tarif baru berlaku-mulai (segera atau tanggal mendatang, tidak lampau): satu transaksi beraudit E-14 dengan
//!   nilai berlaku sebelumnya (US-1927 AC1). Baris berlaku tidak pernah diubah (trigger `fn_effective_row_lock`), sehingga
//!   percobaan pembayaran yang sudah mengunci tarif tetap memakai tarifnya (Paket 3).
//! - Tarif berlaku pada satu instan untuk perhitungan biaya invoice korporat (dipakai Paket 3 lewat `api`) dan
//!   ringkasan pembayaran pasien (US-801 AC1, US-802 slice 2).
//!
//! Tanpa empat mata: ADR-015 butir 8, ADR-036 butir 5, dan DD A6.4 menetapkan tarif "diatur Keuangan, E-14" tanpa
//! persetujuan orang kedua (sama dengan pengaturan pajak US-1926 AC1); segmen pasien mengikuti aturan yang sama.

use super::error::FeeSettingError;
use super::fee::{ChargedTo, FeeFormula, FeeSegment, FeeTerms, MethodFee};
use super::fee_repo::{self as repo, FeeRow, NewFee};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use foundation::{Clock, Idr, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Pola rute untuk security log (bukan URL berisi ID).
pub(super) const fn fee_route(segment: FeeSegment) -> &'static str {
    match segment {
        FeeSegment::Corporate => "/backoffice/v1/corporate-payment-method-fees",
        FeeSegment::Patient => "/backoffice/v1/patient-payment-method-fees",
    }
}

/// Kebijakan audit tarif metode (ADR-009 butir 7): semua field non-pribadi; kode metode dan nama tampilan teks pendek
/// (kode DOKU berhuruf besar tidak memenuhi format kode audit).
pub(super) static FEE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "payment_method_fee",
    &[
        FieldRule::value("segment"),
        FieldRule::text("method_code"),
        FieldRule::text("display_name"),
        FieldRule::value("fee_type"),
        FieldRule::value("fixed_idr"),
        FieldRule::value("percent_bp"),
        FieldRule::value("charged_to"),
        FieldRule::value("effective_from"),
    ],
);

fn gate(principal: &Principal, segment: FeeSegment) -> Result<(), FeeSettingError> {
    if principal.has_sub_role(AdminSubRole::Finance) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            fee_route(segment),
            AccessDenial::RoleNotAllowed,
        );
        Err(FeeSettingError::Forbidden)
    }
}

fn context(principal: &Principal) -> Result<AuditContext, FeeSettingError> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        FeeSettingError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

fn actor(principal: &Principal) -> Result<Actor, FeeSettingError> {
    let code = |v: &str| Code::new(v).map_err(|_| FeeSettingError::Internal("actor"));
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

fn code_value(v: &str) -> Result<Value, FeeSettingError> {
    Value::code(v).map_err(|_| FeeSettingError::Internal("audit_value"))
}

fn audited<T>(r: Result<T, AuditedTxError<FeeSettingError>>) -> Result<T, FeeSettingError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => FeeSettingError::Internal("audit"),
        AuditedTxError::Database { .. } => FeeSettingError::Database,
    })
}

/// Tarif dari baris database; baris di luar CHECK = galat data.
pub(super) fn method_fee(r: FeeRow) -> Result<MethodFee, FeeSettingError> {
    let formula = FeeFormula::from_parts(&r.fee_type, r.fixed_idr, r.percent_bp)
        .ok_or(FeeSettingError::Internal("payment_method_fee_row"))?;
    let charged_to = ChargedTo::parse(&r.charged_to)
        .ok_or(FeeSettingError::Internal("payment_method_fee_row"))?;
    Ok(MethodFee {
        id: r.id,
        method_code: r.method_code,
        display_name: r.display_name,
        formula,
        charged_to,
        effective_from: r.effective_from,
    })
}

/// Tarif satu segmen yang berlaku dan yang mendatang (Back Office, hanya Keuangan).
pub(super) async fn fees(
    pool: &PgPool,
    principal: &Principal,
    segment: FeeSegment,
) -> Result<Vec<MethodFee>, FeeSettingError> {
    gate(principal, segment)?;
    let mut conn = pool.acquire().await?;
    repo::current_and_future(&mut conn, segment.as_str())
        .await?
        .into_iter()
        .map(method_fee)
        .collect()
}

/// Tarif segmen korporat yang berlaku pada instan `at`, satu per metode (Paket 3: daftar metode dan biaya terkunci).
pub(super) async fn corporate_fees_at(
    conn: &mut PgConnection,
    at: OffsetDateTime,
) -> Result<Vec<MethodFee>, FeeSettingError> {
    repo::effective_at(conn, FeeSegment::Corporate.as_str(), at)
        .await?
        .into_iter()
        .map(method_fee)
        .collect()
}

/// Tarif segmen pasien yang berlaku pada instan `at`, satu per metode (US-801 AC1, AB-12; US-802 slice 2).
pub(super) async fn patient_fees_at(
    conn: &mut PgConnection,
    at: OffsetDateTime,
) -> Result<Vec<MethodFee>, FeeSettingError> {
    repo::effective_at(conn, FeeSegment::Patient.as_str(), at)
        .await?
        .into_iter()
        .map(method_fee)
        .collect()
}

/// Waktu berlaku baris baru dan ID-nya.
pub(super) struct FeeSaved {
    pub(super) id: Uuid,
    pub(super) effective_from: OffsetDateTime,
}

fn formula_changes(
    before: Option<&MethodFee>,
    after: FeeFormula,
) -> Result<Vec<FieldChange>, FeeSettingError> {
    let b = before.map(|m| m.formula.parts());
    let (t, fixed, bp) = after.parts();
    Ok(vec![
        FieldChange::new(
            "fee_type",
            b.map(|(t, _, _)| code_value(t)).transpose()?,
            Some(code_value(t)?),
        ),
        FieldChange::new(
            "fixed_idr",
            b.map(|(_, f, _)| f.map_or(Value::Null, |v| Value::Idr(Idr::new(v)))),
            Some(fixed.map_or(Value::Null, |v| Value::Idr(Idr::new(v)))),
        ),
        FieldChange::new(
            "percent_bp",
            b.map(|(_, _, p)| p.map_or(Value::Null, |v| Value::Int(i64::from(v)))),
            Some(bp.map_or(Value::Null, |v| Value::Int(i64::from(v)))),
        ),
    ])
}

/// Menyimpan tarif satu metode untuk satu segmen (US-1927 AC1; pasien TD-749(g)). `terms` sudah divalidasi untuk
/// `segment` oleh `fee::fee_terms`. E-14 dengan nilai berlaku sebelumnya untuk metode itu di segmen yang sama.
pub(super) async fn set_fee(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    segment: FeeSegment,
    terms: FeeTerms,
    effective_from: Option<OffsetDateTime>,
) -> Result<FeeSaved, FeeSettingError> {
    gate(principal, segment)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let segment = segment.as_str();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let before = repo::current_for_method(conn, segment, &terms.method_code)
                    .await?
                    .map(method_fee)
                    .transpose()?;
                let id = new_id();
                let (fee_type, fixed_idr, percent_bp) = terms.formula.parts();
                let at = repo::insert(
                    conn,
                    NewFee {
                        id,
                        actor: me,
                        segment,
                        method_code: &terms.method_code,
                        display_name: &terms.display_name,
                        fee_type,
                        fixed_idr,
                        percent_bp,
                        charged_to: terms.charged_to.as_str(),
                        effective_from,
                    },
                )
                .await?;
                let mut changes = vec![
                    FieldChange::new("segment", None, Some(code_value(segment)?)),
                    FieldChange::new("method_code", None, Some(Value::text(&terms.method_code))),
                    FieldChange::new(
                        "display_name",
                        before.as_ref().map(|b| Value::text(&b.display_name)),
                        Some(Value::text(&terms.display_name)),
                    ),
                ];
                changes.extend(formula_changes(before.as_ref(), terms.formula)?);
                changes.push(FieldChange::new(
                    "charged_to",
                    before
                        .as_ref()
                        .map(|b| code_value(b.charged_to.as_str()))
                        .transpose()?,
                    Some(code_value(terms.charged_to.as_str())?),
                ));
                changes.push(FieldChange::new(
                    "effective_from",
                    None,
                    Some(Value::Timestamp(at)),
                ));
                let action = Code::new("payment_method_fee_set")
                    .map_err(|_| FeeSettingError::Internal("audit_action"))?;
                let mut ev = AuditEvent::new(
                    EventCode::E14,
                    action,
                    tx_actor.clone(),
                    ObjectRef::with_uuid(&FEE_POLICY, id),
                )
                .outcome(Outcome::success())
                .context(&ctx);
                for c in changes {
                    ev = ev.change(c);
                }
                Ok((
                    FeeSaved {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_policy_is_valid() {
        assert!(FEE_POLICY.validate().is_ok());
    }

    #[test]
    fn security_log_route_follows_segment() {
        assert_eq!(
            fee_route(FeeSegment::Corporate),
            "/backoffice/v1/corporate-payment-method-fees"
        );
        assert_eq!(
            fee_route(FeeSegment::Patient),
            "/backoffice/v1/patient-payment-method-fees"
        );
    }

    #[test]
    fn rows_outside_checks_are_data_errors() {
        let row = |fee_type: &str, charged_to: &str| FeeRow {
            id: new_id(),
            method_code: "QRIS".into(),
            display_name: "QRIS".into(),
            fee_type: fee_type.into(),
            fixed_idr: None,
            percent_bp: Some(70),
            charged_to: charged_to.into(),
            effective_from: time::macros::datetime!(2026-12-10 00:00 UTC),
        };
        assert!(method_fee(row("percent", "partner_share")).is_ok());
        assert!(matches!(
            method_fee(row("fixed", "partner_share")),
            Err(FeeSettingError::Internal(_))
        ));
        assert!(matches!(
            method_fee(row("percent", "hr")),
            Err(FeeSettingError::Internal(_))
        ));
    }
}
