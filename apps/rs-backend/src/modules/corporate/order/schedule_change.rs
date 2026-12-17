//! Perubahan jadwal pesanan korporat Terjadwal oleh Layanan Pelanggan (PT-63 sebagian; US-1911 sisa TD-738, US-1917
//! AC2 TD-740(a)). Modul kritis T1 (penagihan ADR-015/ADR-036; gateway integrasi ADR-014; isolasi tenant ADR-028).
//!
//! Dasar: `[USER]` KEPUTUSAN-1791 jawaban A: setelah pesanan Terjadwal, penolakan klinik dan permintaan jadwal ulang
//! perusahaan ditangani Layanan Pelanggan (menghubungi HR dan klinik, lalu mengubah jadwal di Back Office); jadwal ulang
//! dicatat, HR dan peserta tertaut diberi tahu. Bila layanan tidak dapat dilaksanakan sama sekali, Keuangan menutup
//! pesanan secara manual (US-1925), tanpa refund otomatis.
//!
//! `POST /backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes`, SATU transaksi `audit::in_audited_tx`:
//! 1. waktu mulai baru wajib sesudah saat ini, sebab perubahan wajib salah satu kode [`RescheduleReason`], revisi yang
//!    dilihat pengubah (`expected_revision`, 0 = jadwal awal) wajib >= 0; selain itu `422` `1001` tanpa efek;
//! 2. pesanan tidak ada = `404` `3001`;
//! 3. proyeksi invoice berlaku dikunci, lalu proyeksi pesanan (`FOR UPDATE`), urutan yang sama dengan penjadwalan,
//!    pelunasan, pembatalan, dan penutupan manual;
//! 4. pesanan bukan Terjadwal = `409` `3005`; invoice berlaku tidak Lunas = `409` `3175` (AB-83, gagal-tertutup);
//! 5. konkurensi optimistis atas revisi: revisi berlaku = `expected_revision` → perubahan baru; revisi berlaku =
//!    `expected_revision` + 1 dan perubahan terakhir sama persis (waktu, sebab, pengubah) → **pemutaran ulang
//!    idempoten**: `200` dengan jadwal berlaku tanpa baris, pesan, email, atau audit baru; selain itu `409` `3005`
//!    (jadwal sudah diubah orang lain, muat ulang). Waktu baru sama dengan jadwal berlaku = `422` `1001`. Pesanan yang
//!    punya pengajuan penutupan manual menunggu = `409` `3157` (Keuangan sedang menutupnya);
//! 6. baris `corporate_order_schedule_change` (revisi berikutnya, jadwal sebelumnya, zona rekanan saat ini AB-40, kode
//!    sebab). Status pesanan TIDAK berubah (tetap Terjadwal); penjaga database memeriksa ulang status, invoice Lunas,
//!    urutan revisi, dan jadwal sebelumnya;
//! 7. pesan `order_rescheduled` ke outbox integrasi klinik pelaksana (isi = jadwal berlaku + data peserta minimal +
//!    revisi, E-17 oleh pekerja outbox). Klinik tanpa integrasi aktif = tanpa baris outbox + peringatan log; Layanan
//!    Pelanggan menghubungi klinik secara manual (KEPUTUSAN-1788 pola, penanda TD-740(f));
//! 8. email `corporate_order_rescheduled` ke setiap HR aktif perusahaan (tanpa jadwal, lokasi, dan sebab), dan
//!    notifikasi `corporate_service_rescheduled` (email + di dalam aplikasi) ke setiap akun peserta yang menautkan
//!    undangan pesanan ini (sama dengan penerima `GET /patient/v1/corporate-services`);
//! 9. event E-09 `corporate_order_rescheduled` bertenant perusahaan: revisi, waktu mulai lama dan baru, kode sebab;
//!    tanpa alamat, peserta, atau teks bebas.
//!
//! Sebab disimpan sebagai kode, bukan teks bebas: tabel kelas T tidak menyimpan PII teks terbuka (KEPUTUSAN-42). HR
//! hanya melihat "Jadwal diubah" beserta waktunya (sebab adalah catatan internal, pola US-1925 AC9).
//!
//! Lokasi pelaksanaan tidak diubah di sini: lokasi adalah bagian pesanan (on-site atau di rekanan), bukan jadwal.

use super::confirm::ORDER_POLICY;
use super::domain::CorporateOrderStatus;
use super::partner_message::{self, PaidMessage, PaidMessageError};
use super::repo as order_repo;
use super::schedule::{self, ScheduleView, actor, order_target, validate_starts_at};
use super::service::{self, db_error};
use crate::modules::catalog::api as catalog;
use crate::modules::corporate::billing::domain::InvoiceStatus;
use crate::modules::corporate::billing::order_cancel;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::modules::notification::api::{
    CorporateNotificationEvent, NotificationEvent, enqueue_corporate, notify_patient,
};
use audit::{
    AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Value, in_audited_tx,
};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Pola rute perubahan jadwal (security log; bukan URL berisi ID).
pub(super) const RESCHEDULE_ROUTE: &str =
    "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes";
const RESCHEDULED_ACTION: &str = "corporate_order_rescheduled";

/// Sebab perubahan jadwal (KEPUTUSAN-1791; kolom `reason_code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RescheduleReason {
    /// Klinik pelaksana menolak atau tidak dapat melaksanakan pada jadwal itu.
    ClinicDeclined,
    /// Perusahaan (HR) meminta jadwal ulang.
    CompanyRequest,
}

impl RescheduleReason {
    pub(super) const ALL: [Self; 2] = [Self::ClinicDeclined, Self::CompanyRequest];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::ClinicDeclined => "clinic_declined",
            Self::CompanyRequest => "company_request",
        }
    }

    pub(super) fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == code)
    }
}

/// Isian perubahan jadwal.
#[derive(Debug, Clone, Copy)]
pub(super) struct RescheduleInput {
    pub(super) starts_at: OffsetDateTime,
    pub(super) reason: RescheduleReason,
    /// Revisi jadwal yang dilihat pengubah saat mengisi (0 = jadwal awal).
    pub(super) expected_revision: i32,
}

/// Satu perubahan jadwal (linimasa).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScheduleChangeView {
    pub(super) revision: i32,
    pub(super) changed_at: OffsetDateTime,
    pub(super) starts_at: OffsetDateTime,
    pub(super) previous_starts_at: OffsetDateTime,
    pub(super) time_zone: String,
    pub(super) reason: RescheduleReason,
}

struct ChangeRow {
    revision: i32,
    created_at: OffsetDateTime,
    starts_at: OffsetDateTime,
    previous_starts_at: OffsetDateTime,
    time_zone: String,
    reason_code: String,
}

/// Perubahan jadwal pesanan `order_id` milik `client_id`, revisi terlama dulu.
pub(super) async fn history(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<ScheduleChangeView>, CorporateError> {
    sqlx::query_as!(
        ChangeRow,
        "SELECT revision, created_at, starts_at, previous_starts_at, time_zone, reason_code \
         FROM app.corporate_order_schedule_change \
         WHERE corporate_order_id = $1 AND corporate_client_id = $2 \
         ORDER BY revision",
        order_id,
        client_id,
    )
    .fetch_all(pool)
    .await
    .map_err(db_error)?
    .into_iter()
    .map(|r| {
        Ok(ScheduleChangeView {
            revision: r.revision,
            changed_at: r.created_at,
            starts_at: r.starts_at,
            previous_starts_at: r.previous_starts_at,
            time_zone: r.time_zone,
            reason: RescheduleReason::parse(&r.reason_code)
                .ok_or_else(|| service::corrupt("schedule_change_reason"))?,
        })
    })
    .collect()
}

/// Jadwal berlaku di dalam transaksi: revisi, waktu mulai, dan perubahan terakhir (untuk pemutaran ulang).
struct CurrentRow {
    original_starts_at: OffsetDateTime,
    revision: Option<i32>,
    starts_at: Option<OffsetDateTime>,
    reason_code: Option<String>,
    created_by: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LastChange {
    starts_at: OffsetDateTime,
    reason: RescheduleReason,
    created_by: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Current {
    revision: i32,
    starts_at: OffsetDateTime,
    last: Option<LastChange>,
}

async fn load_current(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<Current>, CorporateError> {
    let Some(r) = sqlx::query_as!(
        CurrentRow,
        r#"SELECT s.starts_at AS original_starts_at, ch.revision AS "revision?", ch.starts_at AS "starts_at?",
                  ch.reason_code AS "reason_code?", ch.created_by AS "created_by?"
           FROM app.corporate_order_schedule s
           LEFT JOIN LATERAL (
             SELECT c.revision, c.starts_at, c.reason_code, c.created_by FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = s.corporate_order_id AND c.corporate_client_id = s.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE s.corporate_order_id = $1 AND s.corporate_client_id = $2"#,
        order_id,
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error)?
    else {
        return Ok(None);
    };
    let current = match (r.revision, r.starts_at, r.reason_code, r.created_by) {
        (None, None, None, None) => Current {
            revision: 0,
            starts_at: r.original_starts_at,
            last: None,
        },
        (Some(revision), Some(starts_at), Some(code), Some(created_by)) => Current {
            revision,
            starts_at,
            last: Some(LastChange {
                starts_at,
                reason: RescheduleReason::parse(&code)
                    .ok_or_else(|| service::corrupt("schedule_change_reason"))?,
                created_by,
            }),
        },
        _ => return Err(service::corrupt("schedule_change_columns")),
    };
    Ok(Some(current))
}

/// Pesanan punya pengajuan penutupan manual yang belum diputuskan (US-1925 AC5).
async fn closure_pending(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM app.corporate_order_manual_closure c
               WHERE c.corporate_order_id = $1 AND c.corporate_client_id = $2
                 AND NOT EXISTS (SELECT 1 FROM app.corporate_order_manual_closure_decision d
                                  WHERE d.corporate_order_manual_closure_id = c.id)
           ) AS "pending!""#,
        order_id,
        client_id,
    )
    .fetch_one(conn)
    .await
}

/// Akun peserta yang menautkan undangan pesanan `order_id` (penerima yang sama dengan `patient_services::list`).
async fn linked_accounts(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT r.account_id AS "account_id!"
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2
             AND r.decision = 'accepted' AND r.account_id IS NOT NULL
           ORDER BY 1"#,
        order_id,
        client_id,
    )
    .fetch_all(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
async fn insert(
    conn: &mut PgConnection,
    created_by: Uuid,
    client_id: Uuid,
    order_id: Uuid,
    revision: i32,
    starts_at: OffsetDateTime,
    previous_starts_at: OffsetDateTime,
    time_zone: &str,
    reason: RescheduleReason,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order_schedule_change \
             (id, created_by, corporate_order_id, corporate_client_id, revision, starts_at, previous_starts_at, \
              time_zone, reason_code) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        new_id(),
        created_by,
        order_id,
        client_id,
        revision,
        starts_at,
        previous_starts_at,
        time_zone,
        reason.as_str(),
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Keputusan murni atas status pesanan dan invoice berlaku yang sudah dikunci.
fn check_reschedulable(
    order: CorporateOrderStatus,
    invoice: Option<InvoiceStatus>,
) -> Result<(), CorporateError> {
    if order != CorporateOrderStatus::Scheduled {
        return Err(CorporateError::StatusConflict);
    }
    if invoice == Some(InvoiceStatus::Paid) {
        Ok(())
    } else {
        Err(CorporateError::OrderNotPaid)
    }
}

/// Langkah berikut menurut revisi berlaku.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Perubahan baru: revisi berikut dan jadwal sebelumnya.
    Apply {
        revision: i32,
        previous_starts_at: OffsetDateTime,
    },
    /// Permintaan yang sama sudah diterapkan (pemutaran ulang idempoten).
    Replay,
}

fn decide(
    current: &Current,
    input: &RescheduleInput,
    account_id: Uuid,
) -> Result<Step, CorporateError> {
    if current.revision == input.expected_revision {
        if input.starts_at == current.starts_at {
            return Err(CorporateError::Validation(vec![FieldError::new(
                "starts_at",
                "unchanged",
                "Waktu mulai baru sama dengan jadwal saat ini",
            )]));
        }
        let revision = current
            .revision
            .checked_add(1)
            .ok_or(CorporateError::Internal("schedule_revision_overflow"))?;
        return Ok(Step::Apply {
            revision,
            previous_starts_at: current.starts_at,
        });
    }
    let replay = input.expected_revision.checked_add(1) == Some(current.revision)
        && current.last
            == Some(LastChange {
                starts_at: input.starts_at,
                reason: input.reason,
                created_by: account_id,
            });
    if replay {
        Ok(Step::Replay)
    } else {
        Err(CorporateError::StatusConflict)
    }
}

fn validate_revision(expected: i32) -> Result<(), CorporateError> {
    if expected >= 0 {
        Ok(())
    } else {
        Err(CorporateError::Validation(vec![FieldError::new(
            "expected_revision",
            "out_of_range",
            "Revisi jadwal tidak valid",
        )]))
    }
}

/// Hasil kerja transaksi: diterapkan, atau pemutaran ulang (transaksi dibatalkan tanpa efek).
enum Fail {
    Api(CorporateError),
    Replay(Uuid),
}

impl From<CorporateError> for Fail {
    fn from(e: CorporateError) -> Self {
        Self::Api(e)
    }
}

#[allow(clippy::too_many_arguments)]
fn rescheduled_event(
    actor: audit::Actor,
    context: &AuditContext,
    client_id: Uuid,
    order_id: Uuid,
    version: i32,
    revision: i32,
    previous_starts_at: OffsetDateTime,
    input: &RescheduleInput,
) -> Result<AuditEvent, CorporateError> {
    let action =
        Code::new(RESCHEDULED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        EventCode::E09,
        action,
        actor,
        ObjectRef::with_uuid(&ORDER_POLICY, order_id).version(version),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "schedule_revision",
        Some(Value::Int(i64::from(revision) - 1)),
        Some(Value::Int(i64::from(revision))),
    ))
    .change(FieldChange::new(
        "starts_at",
        Some(Value::Timestamp(previous_starts_at)),
        Some(Value::Timestamp(input.starts_at)),
    ))
    .change(FieldChange::new(
        "reason_code",
        None,
        Some(schedule::code_value(input.reason.as_str())?),
    )))
}

/// Mengubah jadwal pesanan Terjadwal `order_id`. Lihat dokumentasi modul.
pub(super) async fn reschedule(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    order_id: Uuid,
    input: RescheduleInput,
) -> Result<ScheduleView, CorporateError> {
    // Pertahanan berlapis: middleware kebijakan rute sudah menolak sub-peran lain.
    if !policy::holds_any(principal, policy::ORDER_SCHEDULER_ROLES) {
        security::access_denied(
            Some(principal.account_id()),
            RESCHEDULE_ROUTE,
            AccessDenial::RoleNotAllowed,
        );
        return Err(CorporateError::Forbidden);
    }
    let now = clock.now();
    validate_starts_at(input.starts_at, now)?;
    validate_revision(input.expected_revision)?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = RESCHEDULE_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let tx_actor = actor(principal)?;
    let context = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::Backoffice).ip(ip),
    );
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let target = order_target(&mut *conn, order_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let client_id = target.corporate_client_id;
            let invoice = order_cancel::lock_current(&mut *conn, client_id, order_id).await?;
            let state = order_repo::lock_order_state(&mut *conn, client_id, order_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let status = CorporateOrderStatus::parse(&state.status)
                .ok_or_else(|| service::corrupt("status"))?;
            check_reschedulable(status, invoice.as_ref().map(|i| i.status))?;
            let current = load_current(&mut *conn, client_id, order_id)
                .await?
                .ok_or_else(|| service::corrupt("scheduled_without_schedule"))?;
            // Permintaan yang sudah diterapkan (klik ganda, kirim ulang setelah koneksi putus) dijawab dengan jadwal
            // berlaku tanpa efek baru.
            let (revision, previous_starts_at) = match decide(&current, &input, account_id)? {
                Step::Replay => return Err(Fail::Replay(client_id)),
                Step::Apply {
                    revision,
                    previous_starts_at,
                } => (revision, previous_starts_at),
            };
            if closure_pending(&mut *conn, client_id, order_id)
                .await
                .map_err(db_error)?
            {
                return Err(CorporateError::OrderClosurePending.into());
            }
            let time_zone = catalog::partner_time_zone(&mut *conn, target.partner_id)
                .await
                .map_err(|_| CorporateError::Database)?
                .ok_or_else(|| service::corrupt("partner_missing"))?;
            insert(
                &mut *conn,
                account_id,
                client_id,
                order_id,
                revision,
                input.starts_at,
                previous_starts_at,
                &time_zone,
                input.reason,
            )
            .await
            .map_err(db_error)?;
            match partner_message::enqueue_order_rescheduled(
                &mut *conn,
                client_id,
                order_id,
                input.starts_at,
                correlation_id,
                now,
            )
            .await
            {
                Ok(PaidMessage::Queued) => {}
                // Klinik tanpa integrasi aktif: perubahan tetap tersimpan (sudah disepakati dengan klinik di luar
                // sistem); penerusan ditindaklanjuti manual oleh Layanan Pelanggan (penanda TD-740(f)).
                Ok(PaidMessage::PartnerNotIntegrated) => {
                    tracing::warn!(
                        corporate_order_id = %order_id,
                        "corporate_order_reschedule_partner_not_integrated"
                    );
                }
                Err(PaidMessageError::Unavailable) => {
                    return Err(CorporateError::Database.into());
                }
                Err(PaidMessageError::Invalid) => {
                    return Err(CorporateError::Internal("partner_message_invalid").into());
                }
            }
            let tx_clock = FixedClock::new(now);
            enqueue_corporate(
                &mut *conn,
                CorporateNotificationEvent::OrderRescheduled,
                client_id,
                order_id,
                &tx_clock,
            )
            .await
            .map_err(|_| CorporateError::Database)?;
            for account in linked_accounts(&mut *conn, client_id, order_id)
                .await
                .map_err(db_error)?
            {
                notify_patient(
                    &mut *conn,
                    NotificationEvent::CorporateServiceRescheduled,
                    account,
                    order_id,
                    &tx_clock,
                )
                .await
                .map_err(|_| CorporateError::Database)?;
            }
            let events = vec![rescheduled_event(
                tx_actor,
                &context,
                client_id,
                order_id,
                state.version,
                revision,
                previous_starts_at,
                &input,
            )?];
            Ok((client_id, events))
        })
    })
    .await;
    let client_id = match result {
        Ok(client_id) => {
            tracing::info!(corporate_order_id = %order_id, "corporate_order_rescheduled");
            client_id
        }
        Err(AuditedTxError::Work(Fail::Replay(client_id))) => client_id,
        Err(AuditedTxError::Work(Fail::Api(e))) => return Err(e),
        Err(AuditedTxError::Audit(_)) => return Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => return Err(CorporateError::Database),
    };
    schedule::find(pool, client_id, order_id)
        .await?
        .ok_or(CorporateError::Internal("schedule_missing"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use envelope::ApiError;
    use time::macros::datetime;

    fn input(starts_at: OffsetDateTime, expected_revision: i32) -> RescheduleInput {
        RescheduleInput {
            starts_at,
            reason: RescheduleReason::ClinicDeclined,
            expected_revision,
        }
    }

    // trace: KEPUTUSAN-1791 (hanya pesanan Terjadwal yang jadwalnya diubah), AB-83 (invoice Lunas)
    #[test]
    fn only_a_scheduled_order_with_a_paid_invoice_can_be_rescheduled() {
        use CorporateOrderStatus as S;
        assert!(check_reschedulable(S::Scheduled, Some(InvoiceStatus::Paid)).is_ok());
        let rc = |o, i| {
            check_reschedulable(o, i)
                .err()
                .map(|e| e.response_code().as_str().to_owned())
        };
        for s in [
            S::AwaitingPayment,
            S::PaidAwaitingSchedule,
            S::Completed,
            S::Cancelled,
            S::ClosedManually,
        ] {
            assert_eq!(
                rc(s, Some(InvoiceStatus::Paid)).as_deref(),
                Some("3005"),
                "{s:?}"
            );
        }
        for inv in [
            None,
            Some(InvoiceStatus::Issued),
            Some(InvoiceStatus::Cancelled),
        ] {
            assert_eq!(rc(S::Scheduled, inv).as_deref(), Some("3175"));
        }
    }

    // trace: KEPUTUSAN-1791 (jadwal ulang dicatat berurutan), konkurensi optimistis dan pemutaran ulang idempoten
    #[test]
    fn revisions_follow_the_current_schedule_and_an_identical_replay_is_recognised() {
        let me = new_id();
        let first = datetime!(2027-01-20 02:00 UTC);
        let moved = datetime!(2027-01-27 02:00 UTC);
        let original = Current {
            revision: 0,
            starts_at: first,
            last: None,
        };
        assert_eq!(
            decide(&original, &input(moved, 0), me).unwrap(),
            Step::Apply {
                revision: 1,
                previous_starts_at: first
            }
        );
        // Waktu sama dengan jadwal berlaku: 1001 tanpa efek.
        let e = decide(&original, &input(first, 0), me).unwrap_err();
        assert_eq!(e.response_code().as_str(), "1001");
        // Revisi usang (orang lain mengubah lebih dulu) atau revisi dari masa depan: 3005.
        for expected in [1, 5] {
            let e = decide(&original, &input(moved, expected), me).unwrap_err();
            assert_eq!(e.response_code().as_str(), "3005", "{expected}");
        }
        let after = Current {
            revision: 1,
            starts_at: moved,
            last: Some(LastChange {
                starts_at: moved,
                reason: RescheduleReason::ClinicDeclined,
                created_by: me,
            }),
        };
        assert_eq!(decide(&after, &input(moved, 0), me).unwrap(), Step::Replay);
        // Bukan pemutaran ulang: pengubah lain, sebab lain, atau waktu lain dengan revisi usang = 3005.
        let other = decide(&after, &input(moved, 0), new_id()).unwrap_err();
        assert_eq!(other.response_code().as_str(), "3005");
        let mut different_reason = input(moved, 0);
        different_reason.reason = RescheduleReason::CompanyRequest;
        assert_eq!(
            decide(&after, &different_reason, me)
                .unwrap_err()
                .response_code()
                .as_str(),
            "3005"
        );
        assert_eq!(
            decide(&after, &input(first, 0), me)
                .unwrap_err()
                .response_code()
                .as_str(),
            "3005"
        );
        assert_eq!(
            decide(&after, &input(first, 1), me).unwrap(),
            Step::Apply {
                revision: 2,
                previous_starts_at: moved
            }
        );
    }

    // trace: KEPUTUSAN-1791; validasi isian (1001)
    #[test]
    fn reason_codes_round_trip_and_negative_revisions_are_rejected() {
        for r in RescheduleReason::ALL {
            assert_eq!(RescheduleReason::parse(r.as_str()), Some(r));
        }
        assert_eq!(RescheduleReason::parse("other"), None);
        assert_eq!(RescheduleReason::parse("Clinic_Declined"), None);
        assert!(validate_revision(0).is_ok());
        assert_eq!(
            validate_revision(-1).unwrap_err().response_code().as_str(),
            "1001"
        );
        assert!(Code::new(RESCHEDULED_ACTION).is_ok());
    }
}
