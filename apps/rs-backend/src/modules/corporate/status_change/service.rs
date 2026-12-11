//! Use case penonaktifan dan pengaktifan kembali perusahaan oleh Verifikator (US-1916 AC2, TD-51).
//!
//! Satu `in_audited_tx` per perubahan: kunci baris perusahaan (`FOR UPDATE`), status asal wajib sesuai arah
//! (Aktif untuk penonaktifan, Nonaktif untuk pengaktifan kembali; selain itu `409` `3005`), lalu `corporate_client.status`
//! diubah, satu baris `corporate_client_status_change` disisipkan, dan E-10 dicatat di transaksi yang sama.
//!
//! Akibat penonaktifan (AC2, KU-10): keanggotaan HR dibaca langsung dari PostgreSQL di setiap permintaan
//! (`authz` langkah 8, `CorporateDirectory::membership`), sehingga sesudah commit permintaan HR berikutnya ditolak `401`
//! `2004`, termasuk HR yang belum aktivasi dan sesi yang sudah terbuka. Tidak ada cache keanggotaan yang perlu
//! dibatalkan. Nasib pesanan berjalan `[TIDAK DIKETAHUI]` (PT-63): pesanan, invoice, dan pembayaran tidak disentuh.
//!
//! Pengaktifan kembali (TD-51, `[USER]` Q22 = A): ditolak `409` `3116` bila NIB perusahaan sudah dipakai perusahaan Aktif
//! lain (pemeriksaan awal di bawah kunci, lalu 23505 `uqp_corporate_client_nib_active` untuk balapan dipetakan ke kode
//! yang sama, bukan 500). Verifikator menyelesaikannya manual.
//!
//! Alasan wajib berupa teks bebas petugas (daftar kode alasan penonaktifan `[TIDAK DIKETAHUI]`, TD-642). Audit hanya
//! mencatat nama field alasan, tidak isinya (ADR-005).

use super::repo;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::repo as corp_repo;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{CorporateClientStatus, Principal};
use envelope::FieldError;
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use std::convert::Infallible;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Batas panjang alasan (karakter, setelah dipangkas); sama dengan `ck_corporate_client_status_change_reason_length`.
pub(super) const REASON_MAX_CHARS: usize = 500;
/// Batas riwayat yang dikembalikan ke panel Back Office.
const HISTORY_LIMIT: i64 = 20;
/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: usize = 3;

pub(super) const DEACTIVATE_ROUTE: &str =
    "/backoffice/v1/corporate-clients/{corporate_client_id}/deactivate";
pub(super) const REACTIVATE_ROUTE: &str =
    "/backoffice/v1/corporate-clients/{corporate_client_id}/reactivate";

/// Kebijakan audit objek perusahaan untuk perubahan status: status sebelum/sesudah (kode) dan nama field alasan saja.
/// NIB, NPWP, nama, alamat, telepon, dan isi alasan tidak terdaftar, sehingga pustaka menolak event yang mencoba
/// mencatatnya.
static STATUS_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_client",
    &[FieldRule::value("status"), FieldRule::name_only("reason")],
);

/// Arah perubahan status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    /// Aktif → Nonaktif (US-1916 AC2).
    Deactivate,
    /// Nonaktif → Aktif (TD-51).
    Reactivate,
}

impl Direction {
    const fn from(self) -> CorporateClientStatus {
        match self {
            Self::Deactivate => CorporateClientStatus::Active,
            Self::Reactivate => CorporateClientStatus::Inactive,
        }
    }

    const fn to(self) -> CorporateClientStatus {
        match self {
            Self::Deactivate => CorporateClientStatus::Inactive,
            Self::Reactivate => CorporateClientStatus::Active,
        }
    }

    const fn action(self) -> &'static str {
        match self {
            Self::Deactivate => "corporate_client_deactivated",
            Self::Reactivate => "corporate_client_reactivated",
        }
    }

    const fn route_path(self) -> &'static str {
        match self {
            Self::Deactivate => DEACTIVATE_ROUTE,
            Self::Reactivate => REACTIVATE_ROUTE,
        }
    }
}

/// Alasan: 1–500 karakter setelah dipangkas, tanpa karakter kontrol selain baris baru (pola alasan penonaktifan akun
/// admin). Selain itu `422` field `reason`.
pub(super) fn validate_reason(raw: &str) -> Result<String, CorporateError> {
    let n = raw.trim();
    let len = n.chars().count();
    if (1..=REASON_MAX_CHARS).contains(&len) && !n.chars().any(|c| c.is_control() && c != '\n') {
        Ok(n.to_string())
    } else {
        Err(CorporateError::Validation(vec![FieldError::new(
            "reason",
            "invalid_length",
            "Tulis alasan 1 sampai 500 karakter",
        )]))
    }
}

/// Pelanggaran aturan yang dicatat sebagai hasil gagal E-10.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Status asal tidak sesuai arah (sudah Nonaktif, belum diverifikasi, ditolak, atau sudah Aktif).
    WrongStatus,
    /// Pengaktifan kembali: NIB dipakai perusahaan Aktif lain (TD-51).
    NibInUse,
}

impl Rule {
    const fn reason(self) -> &'static str {
        match self {
            Self::WrongStatus => "status_not_allowed",
            Self::NibInUse => "nib_in_use_by_active_company",
        }
    }

    fn error(self) -> CorporateError {
        match self {
            Self::WrongStatus => CorporateError::StatusConflict,
            Self::NibInUse => CorporateError::NibInUseByActive,
        }
    }
}

enum Work {
    Rule(Rule),
    Corporate(CorporateError),
}

impl From<sqlx::Error> for Work {
    fn from(_: sqlx::Error) -> Self {
        // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
        Self::Corporate(CorporateError::Database)
    }
}

/// Hasil perubahan status.
#[derive(Debug)]
pub(super) struct ChangedView {
    pub(super) status_change_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) status: CorporateClientStatus,
    pub(super) changed_at: OffsetDateTime,
}

fn client_ip(principal: &Principal, route: &str) -> Result<IpAddr, CorporateError> {
    // TD-22 gagal-tertutup: tanpa IP event audit aksi pengguna tidak dapat ditulis, tolak sebelum ada efek.
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

fn audit_context(principal: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    )
}

fn staff_actor(principal: &Principal) -> Result<Actor, CorporateError> {
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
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

fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

/// Event E-10 atas perusahaan: objek `corporate_client`, tanpa subjek data pribadi (badan usaha), tenant = perusahaan
/// (ADR-028 butir 1).
fn status_event(
    principal: &Principal,
    ctx: &AuditContext,
    direction: Direction,
    client_id: Uuid,
    outcome: Outcome,
) -> Result<AuditEvent, CorporateError> {
    let action =
        Code::new(direction.action()).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        EventCode::E10,
        action,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&STATUS_POLICY, client_id),
    )
    .tenant(client_id)
    .outcome(outcome)
    .context(ctx))
}

/// Menulis event hasil gagal di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah jawaban.
async fn record_failed(pool: &PgPool, clock: &dyn Clock, event: AuditEvent) {
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let ev = event.clone();
        let result = in_audited_tx(pool, clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
        })
        .await;
        match result {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("failed_outcome_audit_not_written"),
        }
    }
}

/// Mengubah status perusahaan `client_id` ke arah `direction` dengan alasan `reason` (sudah divalidasi). Lihat
/// dokumentasi modul.
pub(super) async fn change(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    client_id: Uuid,
    direction: Direction,
    reason: String,
) -> Result<ChangedView, CorporateError> {
    let ip = client_ip(principal, direction.route_path())?;
    let ctx = audit_context(principal, ip);
    let staff = principal.account_id();
    let now = clock.now();
    let tx_principal = principal.clone();
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let client = repo::lock_client(conn, client_id)
                .await?
                .ok_or(Work::Corporate(CorporateError::NotFound))?;
            let from = direction.from().as_str();
            let to = direction.to().as_str();
            if client.status != from {
                return Err(Work::Rule(Rule::WrongStatus));
            }
            if direction == Direction::Reactivate
                && corp_repo::other_active_client_with_nib(conn, &client.nib, client_id).await?
            {
                return Err(Work::Rule(Rule::NibInUse));
            }
            let changed = repo::set_status(conn, client_id, from, to, staff, now)
                .await
                .map_err(|e| {
                    if corp_repo::is_active_nib_conflict(&e) {
                        Work::Rule(Rule::NibInUse)
                    } else {
                        Work::from(e)
                    }
                })?;
            if changed != 1 {
                // Baris terkunci dan statusnya sudah diperiksa; selisih berarti data tidak konsisten.
                return Err(Work::Corporate(CorporateError::Internal(
                    "status_not_updated",
                )));
            }
            let status_change_id = new_id();
            repo::insert_status_change(
                conn,
                &repo::NewStatusChange {
                    id: status_change_id,
                    created_by: staff,
                    corporate_client_id: client_id,
                    from_status: from,
                    to_status: to,
                    reason: &reason,
                    now,
                },
            )
            .await?;
            let ev = status_event(
                &tx_principal,
                &tx_ctx,
                direction,
                client_id,
                Outcome::success(),
            )
            .and_then(|e| {
                Ok(e.change(FieldChange::new(
                    "status",
                    Some(code_value(from)?),
                    Some(code_value(to)?),
                ))
                .change(FieldChange::changed("reason")))
            })
            .map_err(Work::Corporate)?;
            Ok((
                ChangedView {
                    status_change_id,
                    corporate_client_id: client_id,
                    status: direction.to(),
                    changed_at: now,
                },
                vec![ev],
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(AuditedTxError::Work(Work::Rule(rule))) => {
            let failure = Code::new(rule.reason())
                .map_err(|_| CorporateError::Internal("audit_code"))
                .and_then(|r| {
                    status_event(principal, &ctx, direction, client_id, Outcome::failure(r))
                });
            match failure {
                Ok(ev) => record_failed(pool, clock, ev).await,
                Err(_) => tracing::error!("failed_outcome_audit_not_built"),
            }
            Err(rule.error())
        }
        Err(AuditedTxError::Work(Work::Corporate(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

/// Satu baris riwayat untuk panel Back Office.
#[derive(Debug)]
pub(super) struct HistoryItemView {
    pub(super) status_change_id: Uuid,
    pub(super) from_status: CorporateClientStatus,
    pub(super) to_status: CorporateClientStatus,
    pub(super) reason: String,
    pub(super) changed_at: OffsetDateTime,
}

/// Riwayat perubahan status perusahaan hidup `client_id` (paling banyak 20, terbaru dulu). Perusahaan tidak ada atau
/// terhapus = `404`. Hanya data badan usaha dan alasan tulisan petugas; tidak dicatat E-05.
pub(super) async fn history(
    pool: &PgPool,
    client_id: Uuid,
) -> Result<(CorporateClientStatus, Vec<HistoryItemView>), CorporateError> {
    let db = |_: sqlx::Error| CorporateError::Database;
    let status = repo::client_status(pool, client_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let status = CorporateClientStatus::parse(&status)
        .ok_or(CorporateError::Internal("corporate_client_status"))?;
    let parse = |s: &str| {
        CorporateClientStatus::parse(s).ok_or(CorporateError::Internal("corporate_client_status"))
    };
    let items = repo::history(pool, client_id, HISTORY_LIMIT)
        .await
        .map_err(db)?
        .into_iter()
        .map(|r| {
            Ok(HistoryItemView {
                status_change_id: r.id,
                from_status: parse(&r.from_status)?,
                to_status: parse(&r.to_status)?,
                reason: r.reason,
                changed_at: r.created_at,
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    Ok((status, items))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1916 AC2 (alasan wajib, batas 500)
    #[test]
    fn reason_is_trimmed_and_bounded() {
        assert_eq!(
            validate_reason("  Permintaan tertulis\nperusahaan  ").unwrap(),
            "Permintaan tertulis\nperusahaan"
        );
        assert!(validate_reason(&"a".repeat(500)).is_ok());
        for bad in ["", "   ", "\n", &"a".repeat(501), "ada\u{0007}bel"] {
            match validate_reason(bad) {
                Err(CorporateError::Validation(e)) => assert_eq!(e[0].field, "reason"),
                other => panic!("{bad:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn directions_are_inverse_and_named() {
        assert_eq!(Direction::Deactivate.from(), Direction::Reactivate.to());
        assert_eq!(Direction::Deactivate.to(), Direction::Reactivate.from());
        assert_eq!(Direction::Deactivate.to(), CorporateClientStatus::Inactive);
        for d in [Direction::Deactivate, Direction::Reactivate] {
            assert!(Code::new(d.action()).is_ok());
        }
        for r in [Rule::WrongStatus, Rule::NibInUse] {
            assert!(Code::new(r.reason()).is_ok());
        }
    }

    // trace: ADR-005 (isi alasan, NIB, NPWP tidak pernah masuk payload audit)
    #[test]
    fn status_policy_records_reason_name_only() {
        assert!(STATUS_POLICY.validate().is_ok());
        for f in STATUS_POLICY.fields() {
            assert!(!["nib", "npwp", "legal_name", "office_phone"].contains(&f.name()));
            if f.name() == "reason" {
                assert_eq!(f.kind(), audit::FieldKind::NameOnly);
            }
        }
    }

    #[test]
    fn rule_errors_map_to_registered_codes() {
        use envelope::ApiError;
        assert_eq!(Rule::WrongStatus.error().response_code().as_str(), "3005");
        assert_eq!(Rule::NibInUse.error().response_code().as_str(), "3116");
    }
}
