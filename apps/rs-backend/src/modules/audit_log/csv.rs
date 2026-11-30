//! Pembentuk CSV ekspor Audit Log (US-1503 AC1). Murni, tanpa I/O.
//!
//! Isi baris berasal dari [`AuditEventSummaryDto`], yang nilainya sudah melewati masking PRD §7.3 (`domain::scrub`).
//! Modul ini menambah dua lapis untuk berkas yang dibuka di spreadsheet:
//! - penetralan formula (OWASP CSV Injection, SRC-407): sel yang diawali `=`, `+`, `-`, `@`, tab, CR, atau LF
//!   (juga varian lebar penuh `＝ ＋ － ＠`, dicatat di SRC-407) diberi awalan `'` supaya dibaca sebagai teks;
//! - kutip RFC 4180: setiap sel dibungkus tanda kutip ganda dan tanda kutip di dalamnya digandakan, baris
//!   diakhiri CRLF.

use super::dto::AuditEventSummaryDto;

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

/// Karakter awal sel yang dapat dijalankan spreadsheet sebagai rumus.
fn is_formula_lead(c: char) -> bool {
    matches!(
        c,
        '=' | '+'
            | '-'
            | '@'
            | '\t'
            | '\r'
            | '\n'
            | '\u{FF1D}'
            | '\u{FF0B}'
            | '\u{FF0D}'
            | '\u{FF20}'
    )
}

/// Satu sel CSV: formula dinetralkan, dibungkus kutip, kutip digandakan.
pub(super) fn cell(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 3);
    out.push('"');
    if raw.chars().next().is_some_and(is_formula_lead) {
        out.push('\'');
    }
    for c in raw.chars() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn line(cells: &[String]) -> String {
    let mut s = cells.join(",");
    s.push_str("\r\n");
    s
}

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

    // trace: US-1503 AC1, SRC-407
    #[test]
    fn formula_leads_are_neutralised_including_full_width_and_control_characters() {
        for lead in [
            "=1+1",
            "+1",
            "-1",
            "@SUM(A1)",
            "\tx",
            "\rx",
            "\nx",
            "\u{FF1D}1",
            "\u{FF0B}1",
            "\u{FF0D}1",
            "\u{FF20}x",
        ] {
            let c = cell(lead);
            assert!(c.starts_with("\"'"), "{lead:?} -> {c}");
        }
        assert_eq!(cell("aman=1"), "\"aman=1\"");
        assert_eq!(cell(""), "\"\"");
    }

    #[test]
    fn quotes_are_doubled_and_separators_stay_inside_the_cell() {
        assert_eq!(cell("a\"b,c\r\nd"), "\"a\"\"b,c\r\nd\"");
        assert_eq!(cell("=\"x\""), "\"'=\"\"x\"\"\"");
    }

    #[test]
    fn header_has_one_name_per_rendered_column() {
        let csv = render(&[]);
        assert_eq!(csv.matches(',').count(), HEADER.len() - 1);
        assert!(csv.ends_with("\r\n"));
    }
}
