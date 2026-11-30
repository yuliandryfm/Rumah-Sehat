//! Pembentuk CSV ekspor Audit Log (US-1503 AC1): kolom dan baris khusus audit. Murni, tanpa I/O.
//!
//! Isi baris berasal dari [`AuditEventSummaryDto`], yang nilainya sudah melewati masking PRD §7.3 (`domain::scrub`).
//! Penetralan formula (SRC-407) dan kutip RFC 4180 ada di crate bersama `csv-safe` supaya ekspor lain memakai
//! aturan yang sama.

use super::dto::AuditEventSummaryDto;
use csv_safe::{cell, line};

/// Kolom berkas, urut. Sama dengan kolom daftar event (US-1502), tanpa nilai before/after.
pub(super) const HEADER: [&str; 17] = [
    "event_id",
    "occurred_at",
    "event_code",
    "action_name",
    "actor_type",
    "actor_account_id",
    "actor_account_type",
    "actor_roles",
    "object_type",
    "object_id",
    "subject_id",
    "subject_count",
    "source_component",
    "source_ip",
    "outcome",
    "outcome_reason_code",
    "correlation_id",
];

fn opt(v: Option<&str>) -> String {
    cell(v.unwrap_or(""))
}

/// Berkas CSV lengkap (baris judul lalu satu baris per event, urutan masukan).
pub(super) fn render(items: &[AuditEventSummaryDto]) -> String {
    let mut out = line(&HEADER.map(cell));
    for i in items {
        out.push_str(&line(&[
            cell(&i.event_id),
            cell(&i.occurred_at),
            cell(&i.event_code),
            cell(&i.action_name),
            cell(&i.actor_type),
            opt(i.actor_account_id.as_deref()),
            opt(i.actor_account_type.as_deref()),
            cell(&i.actor_roles.join(";")),
            cell(&i.object_type),
            opt(i.object_id.as_deref()),
            opt(i.subject_id.as_deref()),
            cell(&i.subject_count.to_string()),
            cell(&i.source_component),
            opt(i.source_ip.as_deref()),
            cell(&i.outcome),
            opt(i.outcome_reason_code.as_deref()),
            cell(&i.correlation_id),
        ]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_has_one_name_per_rendered_column() {
        let csv = render(&[]);
        assert_eq!(csv.matches(',').count(), HEADER.len() - 1);
        assert!(csv.ends_with("\r\n"));
    }
}
