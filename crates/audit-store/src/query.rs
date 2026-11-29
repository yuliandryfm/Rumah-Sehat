//! Pencarian event untuk halaman Audit Log backoffice (US-1502, ADR-009 butir 8): daftar berfilter, urut
//! terbaru (`seq` menurun), berhalaman keyset. Hanya `SELECT` lewat role `*_audit_reader` (DD §0.6 B);
//! modul ini tidak punya jalur ubah atau hapus (US-1504 AC1). Semua nilai filter masuk sebagai parameter
//! terikat (tidak ada SQL yang dirakit dari masukan).
//!
//! Detail satu event memakai [`crate::find_event`].
//!
//! Catatan kinerja (TD-88): filter waktu memakai `occurred_at` (waktu yang tampil di layar), sedangkan kunci
//! partisi adalah `recorded_at`, jadi pemangkasan partisi belum dimanfaatkan; pada volume Fase 1 setiap
//! partisi dipindai lewat indeksnya.

use crate::chain::{ChainEvent, EventBody, EventSubject};
use crate::error::{StoreError, StoreErrorKind};
use foundation::Uuid;
use sqlx::PgConnection;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Posisi halaman: event sesudah (`seq`, `event_id`) ini dalam urutan menurun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescCursor {
    /// `seq` event terakhir halaman sebelumnya.
    pub seq: i64,
    /// `event_id` event terakhir halaman sebelumnya (pemecah seri).
    pub event_id: Uuid,
}

/// Filter pencarian (US-1502 AC1). Semua field opsional dan digabung dengan AND.
#[derive(Debug, Clone, Default)]
pub struct EventFilter {
    /// `occurred_at >= nilai`.
    pub occurred_from: Option<OffsetDateTime>,
    /// `occurred_at <= nilai`.
    pub occurred_to: Option<OffsetDateTime>,
    /// Akun aktor.
    pub actor_account_id: Option<Uuid>,
    /// Peran aktor (salah satu elemen `actor_roles`).
    pub actor_role: Option<String>,
    /// Kode event `e_01`..`e_18`.
    pub event_code: Option<String>,
    /// Jenis objek.
    pub object_type: Option<String>,
    /// ID objek (sama persis).
    pub object_id: Option<String>,
    /// Subjek data (kolom `subject_id` atau tabel anak `audit_event_subject`).
    pub subject_id: Option<Uuid>,
    /// `success` atau `failure`.
    pub outcome: Option<String>,
    /// Alamat IP sumber (sama persis).
    pub source_ip: Option<IpAddr>,
}

/// Satu baris daftar (ringkas; detail lewat [`crate::find_event`]).
#[derive(Debug, Clone, PartialEq)]
pub struct EventListItem {
    /// `seq` rantai.
    pub seq: i64,
    /// ID event.
    pub event_id: Uuid,
    /// Waktu aksi.
    pub occurred_at: OffsetDateTime,
    /// Kode event.
    pub event_code: String,
    /// Nama aksi.
    pub action_name: String,
    /// Jenis aktor.
    pub actor_type: String,
    /// Akun aktor.
    pub actor_account_id: Option<Uuid>,
    /// Jenis akun aktor.
    pub actor_account_type: Option<String>,
    /// Peran aktor.
    pub actor_roles: Option<Vec<String>>,
    /// Jenis objek.
    pub object_type: String,
    /// ID objek.
    pub object_id: Option<String>,
    /// Subjek data pertama.
    pub subject_id: Option<Uuid>,
    /// Jumlah subjek data.
    pub subject_count: i32,
    /// Komponen sumber.
    pub source_component: String,
    /// Alamat IP sumber (teks).
    pub source_ip: Option<String>,
    /// Hasil.
    pub outcome: String,
    /// Kode alasan hasil.
    pub outcome_reason_code: Option<String>,
    /// ID korelasi.
    pub correlation_id: Uuid,
}

/// Satu halaman event terbaru lebih dulu yang cocok dengan `filter`, paling banyak `limit` baris, sesudah
/// `after` (None = halaman pertama). Filter subjek data memakai query statis tersendiri berbentuk semi-join
/// (`(event_id, recorded_at) IN (... UNION ALL ...)`) supaya kedua indeks subjek dapat dipakai (review DBA C2);
/// tanpa filter subjek dipakai query umum tanpa predikat subjek.
pub async fn list_events(
    conn: &mut PgConnection,
    filter: &EventFilter,
    after: Option<DescCursor>,
    limit: i64,
) -> Result<Vec<EventListItem>, StoreError> {
    let ip = filter.source_ip.map(|a| a.to_string());
    let after_seq = after.map(|c| c.seq);
    let after_id = after.map(|c| c.event_id);
    let rows = match filter.subject_id {
        None => {
            sqlx::query_as!(
                EventListItem,
                r#"SELECT e.seq, e.event_id, e.occurred_at, e.event_code, e.action_name, e.actor_type,
                  e.actor_account_id, e.actor_account_type, e.actor_roles, e.object_type, e.object_id,
                  e.subject_id, e.subject_count, e.source_component, host(e.source_ip) AS source_ip,
                  e.outcome, e.outcome_reason_code, e.correlation_id
             FROM audit.audit_event e
            WHERE ($1::timestamptz IS NULL OR e.occurred_at >= $1)
              AND ($2::timestamptz IS NULL OR e.occurred_at <= $2)
              AND ($3::uuid IS NULL OR e.actor_account_id = $3)
              AND ($4::text IS NULL OR $4 = ANY(e.actor_roles))
              AND ($5::text IS NULL OR e.event_code = $5)
              AND ($6::text IS NULL OR e.object_type = $6)
              AND ($7::text IS NULL OR e.object_id = $7)
              AND ($8::text IS NULL OR e.outcome = $8)
              AND ($9::text IS NULL OR e.source_ip = ($9::text)::inet)
              AND ($10::bigint IS NULL OR (e.seq, e.event_id) < ($10::bigint, $11::uuid))
            ORDER BY e.seq DESC, e.event_id DESC
            LIMIT $12"#,
                filter.occurred_from,
                filter.occurred_to,
                filter.actor_account_id,
                filter.actor_role,
                filter.event_code,
                filter.object_type,
                filter.object_id,
                filter.outcome,
                ip,
                after_seq,
                after_id,
                limit,
            )
            .fetch_all(&mut *conn)
            .await
        }
        Some(subject) => {
            sqlx::query_as!(
                EventListItem,
                r#"SELECT e.seq, e.event_id, e.occurred_at, e.event_code, e.action_name, e.actor_type,
                  e.actor_account_id, e.actor_account_type, e.actor_roles, e.object_type, e.object_id,
                  e.subject_id, e.subject_count, e.source_component, host(e.source_ip) AS source_ip,
                  e.outcome, e.outcome_reason_code, e.correlation_id
             FROM audit.audit_event e
            WHERE (e.event_id, e.recorded_at) IN (
                     SELECT a.event_id, a.recorded_at FROM audit.audit_event a WHERE a.subject_id = $13
                     UNION ALL
                     SELECT s.event_id, s.recorded_at FROM audit.audit_event_subject s WHERE s.subject_id = $13)
              AND ($1::timestamptz IS NULL OR e.occurred_at >= $1)
              AND ($2::timestamptz IS NULL OR e.occurred_at <= $2)
              AND ($3::uuid IS NULL OR e.actor_account_id = $3)
              AND ($4::text IS NULL OR $4 = ANY(e.actor_roles))
              AND ($5::text IS NULL OR e.event_code = $5)
              AND ($6::text IS NULL OR e.object_type = $6)
              AND ($7::text IS NULL OR e.object_id = $7)
              AND ($8::text IS NULL OR e.outcome = $8)
              AND ($9::text IS NULL OR e.source_ip = ($9::text)::inet)
              AND ($10::bigint IS NULL OR (e.seq, e.event_id) < ($10::bigint, $11::uuid))
            ORDER BY e.seq DESC, e.event_id DESC
            LIMIT $12"#,
                filter.occurred_from,
                filter.occurred_to,
                filter.actor_account_id,
                filter.actor_role,
                filter.event_code,
                filter.object_type,
                filter.object_id,
                filter.outcome,
                ip,
                after_seq,
                after_id,
                limit,
                subject,
            )
            .fetch_all(&mut *conn)
            .await
        }
    };
    rows.map_err(|e| StoreError::db("list_events", &e))
}

/// Satu event menurut ID untuk halaman Audit Log (review DBA C6): `recorded_at` dibaca dari `audit_event_key`
/// lalu `audit_event` dan `audit_event_subject` dibaca dengan `event_id` DAN `recorded_at`, sehingga hanya satu
/// partisi yang disentuh. `None` bila kunci tidak ada, atau partisinya sudah di-detach/diarsipkan (TD-93).
pub async fn get_event(
    conn: &mut PgConnection,
    event_id: Uuid,
) -> Result<Option<ChainEvent>, StoreError> {
    let key = sqlx::query!(
        "SELECT seq, recorded_at FROM audit.audit_event_key WHERE event_id = $1",
        event_id
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| StoreError::db("get_event_key", &e))?;
    let Some(key) = key else {
        return Ok(None);
    };
    let r = sqlx::query!(
        r#"SELECT event_id, recorded_at, seq, occurred_at, event_code, action_name, actor_type,
                  actor_account_id, actor_account_type, actor_roles, actor_partner_id, object_type,
                  object_id, object_version, subject_id, subject_count, tenant_id, source_component,
                  host(source_ip) AS source_ip, user_agent, app_version, changed_fields, before_values,
                  after_values, disclosure_recipient, disclosure_data_categories, outcome,
                  outcome_reason_code, correlation_id, canonical_version
             FROM audit.audit_event
            WHERE event_id = $1 AND recorded_at = $2"#,
        event_id,
        key.recorded_at,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| StoreError::db("get_event", &e))?;
    let Some(r) = r else {
        return Ok(None);
    };
    let subjects = sqlx::query!(
        "SELECT subject_id, subject_kind FROM audit.audit_event_subject WHERE event_id = $1 AND recorded_at = $2",
        event_id,
        key.recorded_at,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| StoreError::db("get_event_subjects", &e))?;
    let source_ip = r
        .source_ip
        .as_deref()
        .map(|t| {
            t.parse::<IpAddr>()
                .map_err(|_| StoreError::new(StoreErrorKind::CorruptRow, "source_ip"))
        })
        .transpose()?;
    Ok(Some(ChainEvent {
        seq: r.seq,
        recorded_at: r.recorded_at,
        canonical_version: r.canonical_version,
        body: EventBody {
            event_id: r.event_id,
            occurred_at: r.occurred_at,
            event_code: r.event_code,
            action_name: r.action_name,
            actor_type: r.actor_type,
            actor_account_id: r.actor_account_id,
            actor_account_type: r.actor_account_type,
            actor_roles: r.actor_roles,
            actor_partner_id: r.actor_partner_id,
            object_type: r.object_type,
            object_id: r.object_id,
            object_version: r.object_version,
            subject_id: r.subject_id,
            subject_count: r.subject_count,
            tenant_id: r.tenant_id,
            source_component: r.source_component,
            source_ip,
            user_agent: r.user_agent,
            app_version: r.app_version,
            changed_fields: r.changed_fields,
            before_values: r.before_values,
            after_values: r.after_values,
            disclosure_recipient: r.disclosure_recipient,
            disclosure_data_categories: r.disclosure_data_categories,
            outcome: r.outcome,
            outcome_reason_code: r.outcome_reason_code,
            correlation_id: r.correlation_id,
            subjects: subjects
                .into_iter()
                .map(|s| EventSubject {
                    subject_id: s.subject_id,
                    subject_kind: s.subject_kind,
                })
                .collect(),
        },
    }))
}

/// Waktu tercatat (`recorded_at`) event terakhir di rantai: "waktu event terakhir yang tersinkron" yang
/// ditampilkan halaman Audit Log (ADR-009, Konsekuensi). `None` bila rantai masih kosong.
pub async fn last_recorded_at(
    conn: &mut PgConnection,
) -> Result<Option<OffsetDateTime>, StoreError> {
    sqlx::query_scalar!("SELECT recorded_at FROM audit.audit_event_key ORDER BY seq DESC LIMIT 1")
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| StoreError::db("last_recorded_at", &e))
}
