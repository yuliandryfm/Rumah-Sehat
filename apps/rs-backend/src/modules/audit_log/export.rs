//! Ekspor CSV Audit Log khusus Auditor (US-1503, PRD §3.1, event E-12).
//!
//! Urutan (gagal tertutup): filter divalidasi, baris dibaca (paling banyak `export_max_rows`, lebih = `422`),
//! event E-12 ditulis ke `audit_outbox` dan di-commit, BARU berkas dibentuk dan dikirim. Event gagal ditulis
//! = tidak ada berkas (`500`). Event memuat siapa (aktor), kapan (waktu server), filter, dan jumlah baris;
//! tidak pernah isi baris. Nilai filter dicatat lewat daftar izin [`EXPORT_POLICY`]; alamat IP dan ID objek
//! hanya dicatat sebagai "dipakai" (pustaka audit membatasi angka di teks, TD-103).

use super::api::{AuditLogReader, EXPORT_READ_DEADLINE, EXPORT_RECORD_DEADLINE};
use super::csv;
use super::dto::AuditEventSummaryDto;
use super::error::AuditLogError;
use super::{domain, service};
use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, FieldRule, ObjectId,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use audit_store::query::EventFilter;
use authz::Principal;
use foundation::Clock;
use sqlx::PgPool;
use std::convert::Infallible;
use time::OffsetDateTime;

/// Jenis objek event ekspor.
const EXPORT_OBJECT_TYPE: &str = "audit_log_export";
/// ID objek event ekspor (kode tertutup: jenis ekspor).
const EXPORT_OBJECT_ID: &str = "audit_events_csv";
/// Nama aksi E-12.
const EXPORT_ACTION: &str = "audit_log_exported";

/// Daftar izin before/after event ekspor (ADR-009 butir 7): filter bertipe dan jumlah baris. `object_id` dan
/// `source_ip` hanya nama (nilainya tidak lolos batas angka pustaka, TD-103).
static EXPORT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    EXPORT_OBJECT_TYPE,
    &[
        FieldRule::value("occurred_from"),
        FieldRule::value("occurred_to"),
        FieldRule::value("actor_account_id"),
        FieldRule::value("actor_role"),
        FieldRule::value("event_code"),
        FieldRule::value("object_type"),
        FieldRule::name_only("object_id"),
        FieldRule::value("subject_id"),
        FieldRule::value("outcome"),
        FieldRule::name_only("source_ip"),
        FieldRule::value("row_count"),
    ],
);

/// Berkas siap kirim.
pub(super) struct CsvFile {
    pub(super) filename: String,
    pub(super) body: String,
}

fn internal(what: &'static str) -> AuditLogError {
    AuditLogError::Internal(what)
}

fn actor(p: &Principal) -> Result<Actor, AuditLogError> {
    let code = |v: &str| Code::new(v).map_err(|_| internal("export_actor"));
    let roles = p
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        p.account_id(),
        code(p.account_type().as_str())?,
        roles,
    ))
}

/// Nilai kode filter; kode yang tidak lolos batas pustaka (mis. lebih dari 4 digit) hanya dicatat namanya.
fn code_change(field: &str, v: &str) -> FieldChange {
    match Value::code(v) {
        Ok(val) => FieldChange::new(field, None, Some(val)),
        Err(_) => FieldChange::changed(field),
    }
}

/// Filter yang dipakai sebagai daftar perubahan: hanya filter yang terisi, ditambah jumlah baris.
fn filter_changes(f: &EventFilter, rows: usize) -> Result<Vec<FieldChange>, AuditLogError> {
    let mut out = Vec::new();
    let ts =
        |field: &str, t: OffsetDateTime| FieldChange::new(field, None, Some(Value::Timestamp(t)));
    if let Some(t) = f.occurred_from {
        out.push(ts("occurred_from", t));
    }
    if let Some(t) = f.occurred_to {
        out.push(ts("occurred_to", t));
    }
    if let Some(u) = f.actor_account_id {
        out.push(FieldChange::new(
            "actor_account_id",
            None,
            Some(Value::Uuid(u)),
        ));
    }
    if let Some(v) = &f.actor_role {
        out.push(code_change("actor_role", v));
    }
    if let Some(v) = &f.event_code {
        out.push(code_change("event_code", v));
    }
    if let Some(v) = &f.object_type {
        out.push(code_change("object_type", v));
    }
    if f.object_id.is_some() {
        out.push(FieldChange::changed("object_id"));
    }
    if let Some(u) = f.subject_id {
        out.push(FieldChange::new("subject_id", None, Some(Value::Uuid(u))));
    }
    if let Some(v) = &f.outcome {
        out.push(code_change("outcome", v));
    }
    if f.source_ip.is_some() {
        out.push(FieldChange::changed("source_ip"));
    }
    let n = i64::try_from(rows).map_err(|_| internal("export_row_count"))?;
    out.push(FieldChange::new("row_count", None, Some(Value::Int(n))));
    Ok(out)
}

fn export_event(
    principal: &Principal,
    context: &AuditContext,
    filter: &EventFilter,
    rows: usize,
) -> Result<AuditEvent, AuditLogError> {
    let action = Code::new(EXPORT_ACTION).map_err(|_| internal("export_action"))?;
    let id = Code::new(EXPORT_OBJECT_ID).map_err(|_| internal("export_object"))?;
    let mut event = AuditEvent::new(
        EventCode::E12,
        action,
        actor(principal)?,
        ObjectRef::new(&EXPORT_POLICY, Some(ObjectId::Code(id))),
    )
    .outcome(Outcome::success())
    .context(context);
    for c in filter_changes(filter, rows)? {
        event = event.change(c);
    }
    Ok(event)
}

async fn record(pool: &PgPool, clock: &dyn Clock, event: AuditEvent) -> Result<(), AuditLogError> {
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|_| {
        // Hanya jenis kegagalan yang dicatat pustaka (security log); isi event tidak pernah ke log di sini.
        tracing::error!("audit_log_export_event_not_written");
        internal("export_audit")
    })
}

fn filename(now: OffsetDateTime) -> String {
    format!(
        "audit-log-{:04}{:02}{:02}T{:02}{:02}{:02}Z.csv",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// Menjalankan satu ekspor untuk `principal` Auditor (kebijakan rute sudah menegakkan sub-peran).
pub(super) async fn run(
    reader: &AuditLogReader,
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    raw: &domain::RawFilter,
) -> Result<CsvFile, AuditLogError> {
    let filter = domain::parse_filter(raw).map_err(AuditLogError::Validation)?;
    // IP klien wajib (PRD §7.2, TD-22): tanpa IP event tidak dapat ditulis, jadi tidak ada berkas.
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("audit_log_export_client_ip_missing");
        internal("client_ip_missing")
    })?;
    let rows = tokio::time::timeout(EXPORT_READ_DEADLINE, service::export_rows(reader, &filter))
        .await
        .map_err(|_| {
            tracing::warn!("audit_log_export_deadline");
            AuditLogError::Unavailable
        })??;

    // Konversi dan render sebelum E-12: galat data rusak terjadi sebelum ada yang di-commit.
    let count = rows.len();
    let dtos = rows
        .into_iter()
        .map(AuditEventSummaryDto::from_item)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| internal("audit_log_dto"))?;
    let body = csv::render(&dtos);

    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    );
    // E-12 ditulis dan di-commit SEBELUM berkas dikirim; gagal atau lewat batas waktu = tidak ada berkas.
    let event = export_event(principal, &context, &filter, count)?;
    tokio::time::timeout(EXPORT_RECORD_DEADLINE, record(pool, clock, event))
        .await
        .map_err(|_| {
            tracing::error!("audit_log_export_event_deadline");
            internal("export_audit")
        })??;

    Ok(CsvFile {
        filename: filename(clock.now()),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1503 AC1 (daftar izin event E-12 sah menurut pustaka audit)
    #[test]
    fn export_policy_is_valid() {
        assert!(EXPORT_POLICY.validate().is_ok());
    }

    #[test]
    fn filename_is_utc_and_fixed_shape() {
        let t = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        assert_eq!(filename(t), "audit-log-20270115T080000Z.csv");
    }
}
