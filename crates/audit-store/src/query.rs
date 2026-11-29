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

use crate::error::StoreError;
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
/// `after` (None = halaman pertama).
pub async fn list_events(
    conn: &mut PgConnection,
    filter: &EventFilter,
    after: Option<DescCursor>,
    limit: i64,
) -> Result<Vec<EventListItem>, StoreError> {
    let ip = filter.source_ip.map(|a| a.to_string());
    let rows = sqlx::query!(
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
              AND ($8::uuid IS NULL OR e.subject_id = $8 OR EXISTS (
                     SELECT 1 FROM audit.audit_event_subject s
                      WHERE s.event_id = e.event_id AND s.recorded_at = e.recorded_at
                        AND s.subject_id = $8))
              AND ($9::text IS NULL OR e.outcome = $9)
              AND ($10::text IS NULL OR e.source_ip = ($10::text)::inet)
              AND ($11::bigint IS NULL OR (e.seq, e.event_id) < ($11::bigint, $12::uuid))
            ORDER BY e.seq DESC, e.event_id DESC
            LIMIT $13"#,
        filter.occurred_from,
        filter.occurred_to,
        filter.actor_account_id,
        filter.actor_role,
        filter.event_code,
        filter.object_type,
        filter.object_id,
        filter.subject_id,
        filter.outcome,
        ip,
        after.map(|c| c.seq),
        after.map(|c| c.event_id),
        limit,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| StoreError::db("list_events", &e))?;
    Ok(rows
        .into_iter()
        .map(|r| EventListItem {
            seq: r.seq,
            event_id: r.event_id,
            occurred_at: r.occurred_at,
            event_code: r.event_code,
            action_name: r.action_name,
            actor_type: r.actor_type,
            actor_account_id: r.actor_account_id,
            actor_account_type: r.actor_account_type,
            actor_roles: r.actor_roles,
            object_type: r.object_type,
            object_id: r.object_id,
            subject_id: r.subject_id,
            subject_count: r.subject_count,
            source_component: r.source_component,
            source_ip: r.source_ip,
            outcome: r.outcome,
            outcome_reason_code: r.outcome_reason_code,
            correlation_id: r.correlation_id,
        })
        .collect())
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
