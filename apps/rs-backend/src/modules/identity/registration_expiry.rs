//! Pembersihan otomatis pendaftaran pasien yang tidak diaktivasi (F1-T50; US-101 AC1d; `[USER]` S1 2026-11-28
//! Telegram "A", KEPUTUSAN-524 s.d. KEPUTUSAN-526; ADR-003, ADR-005, ADR-013, ADR-030). Dijalankan proses `worker`.
//!
//! Akun pasien (`pending_provisioning` atau `pending_activation`, belum terhapus) yang `created_at`-nya lebih tua
//! dari masa berlaku (bawaan 7 hari) dibersihkan satu per satu, dua tahap (review F1-T50 putaran 2, ADR-030
//! revisi usulan). Tiap akun dikunci `FOR UPDATE SKIP LOCKED` (dua instans worker tidak memproses akun yang sama;
//! akun yang baru saja diaktivasi login pertama tidak lagi memenuhi syarat). Lalu:
//!
//! - Pengguna Keycloak SUDAH dibuat (niat `create_user` berhasil): penyapu HANYA mencatat niat `delete_orphan`
//!   tujuan `registration_expiry` (asal: niat `create_user` itu). Akun aplikasi TETAP hidup dan emailnya tetap
//!   terpakai sampai worker IdP selesai. Worker memeriksa keadaan Keycloak: pengguna yang sudah menyelesaikan login
//!   pertama atau aktivasi (kredensial OTP akun lama, atau nomor WhatsApp terverifikasi, CR-048 B48-T3) TIDAK
//!   dihapus, akunnya diaktivasi (balapan dengan pembaca event login); selain itu pengguna dihapus berdasarkan atribut niat, dan hanya sesudah
//!   itu akun, `patient`, dan penerima layanannya dihapus lunak di transaksi hasil yang sama
//!   ([`finalize_expired`]). Dengan begitu email tidak pernah bebas selagi pengguna Keycloak masih ada, sehingga
//!   pendaftaran ulang tidak bisa bertabrakan dengan penghapusan yang masih antre atau diulang.
//! - Pengguna belum dibuat (`pending_provisioning`): akun, `patient`, dan penerima layanan dihapus lunak langsung
//!   (ADR-003; pelaku sistem: `deleted_by` dan `updated_by` NULL) dengan alasan `registration_not_activated`; job
//!   `create_user` yang masih antre ditolak worker karena akunnya sudah terhapus dan worker mencatat kompensasi
//!   sendiri (ADR-030 butir 5).
//! - Event E-16 (akun, pasien, tiap penerima layanan) tanpa nilai data pribadi: hanya ID objek, nama field, dan
//!   kode alasan (ADR-005).
//!
//! Akun yang masih punya niat kedaluwarsa `pending`, yang pernah DITOLAK (permanen), yang niat gagalnya dicatat
//! kurang dari satu jam lalu, atau yang sudah mencapai tiga niat dilewati, supaya penyapu tidak menumpuk niat dan
//! peringatan keamanan. Akun tertahan itu tetap hidup dan emailnya tetap terpakai sampai direkonsiliasi (TD-87).
//!
//! Penyapu berhenti sementara (peringatan di log) bila pembaca event Keycloak realm `pasien` tidak sehat: belum
//! pernah menyelesaikan putaran atau putaran terakhir lebih tua dari `max_event_lag` ([`reader_lag_ok`]), supaya
//! login yang belum terbaca tidak dianggap "tidak pernah aktivasi".
//!
//! Yang TIDAK dilakukan di sini, karena aturan ADR-013 butir 5: bukti persetujuan (`consent_record`, T, ADR-004) tidak
//! dihapus (hanya pekerja privasi setelah masa retensi PT-24 `[TIDAK DIKETAHUI]`), dan kolom PII (nama, tanggal lahir,
//! email) tidak ditimpa karena anonimisasi hanya boleh dijalankan role pekerja privasi (belum dibangun); baris yang
//! dihapus lunak menunggu pekerja itu (TD-75, tenggat sebelum go-live).

use super::domain::IdpRealm;
use super::idp_domain::{IdpJobKind, IntentPurpose};
use super::idp_repo;
use super::idp_service::{IntentActor, IntentRequest, record_intent};
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, in_audited_tx,
};
use foundation::{Clock, CorrelationId, FixedClock, Uuid};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::time::Duration;

/// Niat kedaluwarsa paling banyak per akun. Penolakan permanen (`rejected`, mis. `intent_attribute_mismatch`)
/// menghentikan percobaan seketika; kegagalan sementara (`failed`) diulang paling cepat sejam kemudian sampai batas
/// ini. Akun yang tertahan tetap hidup (emailnya tetap terpakai) dan perlu rekonsiliasi (TD-87), bukan peringatan
/// keamanan berulang tiap jam.
const MAX_EXPIRY_ATTEMPTS: i64 = 3;

/// Alasan hapus lunak akun yang tidak diaktivasi (`delete_reason`).
pub const EXPIRED_REASON: &str = "registration_not_activated";

/// Pengaturan penyapu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpirySettings {
    /// Masa berlaku pendaftaran sampai aktivasi (bawaan 7 hari, `[USER]` S1).
    pub ttl: Duration,
    /// Jeda antar-putaran.
    pub interval: Duration,
    /// Akun maksimum per putaran.
    pub batch: u16,
    /// Batas keterlambatan pembaca event Keycloak realm `pasien`; lebih dari ini penyapu berhenti sementara.
    pub max_event_lag: Duration,
}

impl ExpirySettings {
    /// Bawaan: 7 hari, putaran tiap 10 menit, 100 akun per putaran.
    pub const DEFAULT: Self = Self {
        ttl: Duration::from_secs(7 * 24 * 3600),
        interval: Duration::from_secs(600),
        batch: 100,
        max_event_lag: Duration::from_secs(900),
    };

    /// Memuat dari sumber (`PATIENT_REGISTRATION_EXPIRY_DAYS` 1..=90, `PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS`
    /// 10..=86400, `PATIENT_REGISTRATION_EXPIRY_BATCH` 1..=1000, `PATIENT_REGISTRATION_EXPIRY_MAX_EVENT_LAG_SECS`
    /// 60..=86400); di luar rentang menggagalkan start.
    pub fn load(env: &observability::EnvSource) -> Result<Self, observability::ConfigError> {
        let d = Self::DEFAULT;
        let days: u64 =
            env.optional_or("PATIENT_REGISTRATION_EXPIRY_DAYS", d.ttl.as_secs() / 86_400)?;
        let interval: u64 = env.optional_or(
            "PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS",
            d.interval.as_secs(),
        )?;
        let batch: u16 = env.optional_or("PATIENT_REGISTRATION_EXPIRY_BATCH", d.batch)?;
        let lag: u64 = env.optional_or(
            "PATIENT_REGISTRATION_EXPIRY_MAX_EVENT_LAG_SECS",
            d.max_event_lag.as_secs(),
        )?;
        if (1..=90).contains(&days)
            && (10..=86_400).contains(&interval)
            && (1..=1000).contains(&batch)
            && (60..=86_400).contains(&lag)
        {
            Ok(Self {
                ttl: Duration::from_secs(days * 86_400),
                interval: Duration::from_secs(interval),
                batch,
                max_event_lag: Duration::from_secs(lag),
            })
        } else {
            Err(observability::ConfigError::invalid(
                "PATIENT_REGISTRATION_EXPIRY_*",
            ))
        }
    }
}

static ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::name_only("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);
static PATIENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "patient",
    &[
        FieldRule::name_only("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);
static RECIPIENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "care_recipient",
    &[
        FieldRule::name_only("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Galat transaksi pembersihan satu akun.
#[derive(Debug)]
enum Work {
    Db,
    Audit,
    /// Akun tidak (lagi) memenuhi syarat: transaksi dibatalkan tanpa efek.
    Skip,
}

/// Galat [`finalize_expired`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FinalizeError {
    /// Galat database.
    Db,
    /// Event audit tidak dapat dibentuk.
    Audit,
}

/// Ringkasan satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SweepReport {
    /// Akun yang langsung dihapus lunak (pengguna Keycloak belum dibuat).
    pub expired: u32,
    /// Akun yang penghapusannya diserahkan ke worker IdP lewat niat (pengguna Keycloak sudah ada).
    pub requested: u32,
    /// Akun yang gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: u32,
}

/// Hasil memproses satu akun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Done {
    Skipped,
    Requested,
    Deleted,
}

fn event(
    action: &str,
    policy: &'static ObjectPolicy,
    id: Uuid,
    ctx: &AuditContext,
    deleted: bool,
) -> Result<AuditEvent, Work> {
    let code = Code::new(action).map_err(|_| Work::Audit)?;
    let reason = Code::new(EXPIRED_REASON).map_err(|_| Work::Audit)?;
    let e = AuditEvent::new(
        EventCode::E16,
        code,
        Actor::system(),
        ObjectRef::with_uuid(policy, id),
    )
    .outcome(Outcome::success())
    .context(ctx);
    let e = if deleted {
        e.change(FieldChange::changed("deleted_at"))
    } else {
        e
    };
    Ok(e.change(FieldChange::new(
        "delete_reason",
        None,
        Some(audit::Value::Code(reason)),
    )))
}

/// Menyelesaikan kedaluwarsa satu akun di transaksi pemanggil: akun, `patient`, dan semua penerima layanannya
/// dihapus lunak (pelaku sistem) dan event E-16 dikembalikan (satu untuk akun, pasien, dan tiap penerima layanan).
/// Kosong bila akun sudah tidak menunggu (sudah terhapus atau sudah aktif); tidak ada yang diubah. Dipakai penyapu
/// (pengguna Keycloak belum ada) dan worker IdP (sesudah pengguna Keycloak terhapus).
pub(super) async fn finalize_expired(
    conn: &mut PgConnection,
    account_id: Uuid,
    now: time::OffsetDateTime,
) -> Result<Vec<AuditEvent>, FinalizeError> {
    let done = sqlx::query!(
        "UPDATE app.account SET deleted_at = $2, delete_reason = $3, updated_at = $2, updated_by = NULL \
          WHERE id = $1 AND account_type = 'patient' AND idp_realm = 'pasien' \
            AND status IN ('pending_provisioning', 'pending_activation') AND deleted_at IS NULL",
        account_id,
        now,
        EXPIRED_REASON,
    )
    .execute(&mut *conn)
    .await
    .map_err(|_| FinalizeError::Db)?;
    if done.rows_affected() != 1 {
        return Ok(Vec::new());
    }
    let gone = profile::abandon_patient_of_account(conn, account_id, EXPIRED_REASON)
        .await
        .map_err(|_| FinalizeError::Db)?;
    let ctx = AuditContext::new(
        CorrelationId::new(),
        Source::component(SourceComponent::Worker),
    );
    let w = |_: Work| FinalizeError::Audit;
    let mut events = vec![
        event(
            "registration_expired_account_deleted",
            &ACCOUNT_POLICY,
            account_id,
            &ctx,
            true,
        )
        .map_err(w)?,
    ];
    if let Some(p) = gone.patient_id {
        events.push(
            event(
                "registration_expired_patient_deleted",
                &PATIENT_POLICY,
                p,
                &ctx,
                true,
            )
            .map_err(w)?,
        );
    }
    for c in gone.care_recipient_ids {
        events.push(
            event(
                "registration_expired_recipient_deleted",
                &RECIPIENT_POLICY,
                c,
                &ctx,
                true,
            )
            .map_err(w)?,
        );
    }
    Ok(events)
}

/// Memproses satu akun yang masih memenuhi syarat (lihat dokumentasi modul).
async fn expire_one(
    pool: &PgPool,
    clock: &dyn Clock,
    account_id: Uuid,
    cutoff: time::OffsetDateTime,
) -> Result<Done, AuditedTxError<Work>> {
    let now = clock.now();
    let retry_after = now - time::Duration::hours(1);
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let locked = sqlx::query!(
                "SELECT id FROM app.account a \
                  WHERE a.id = $1 AND a.account_type = 'patient' AND a.idp_realm = 'pasien' \
                    AND a.status IN ('pending_provisioning', 'pending_activation') \
                    AND a.deleted_at IS NULL AND a.created_at < $2 \
                    AND NOT EXISTS ( \
                      SELECT 1 FROM app.idp_provisioning_intent i \
                        LEFT JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id \
                       WHERE i.account_id = a.id AND i.operation = 'delete_orphan' \
                         AND i.purpose = 'registration_expiry' \
                         AND (s.status IS NULL OR s.status IN ('pending', 'rejected') \
                              OR i.created_at > $3)) \
                    AND (SELECT count(*) FROM app.idp_provisioning_intent c \
                          WHERE c.account_id = a.id AND c.operation = 'delete_orphan' \
                            AND c.purpose = 'registration_expiry') < $4 \
                  FOR UPDATE OF a SKIP LOCKED",
                account_id,
                cutoff,
                retry_after,
                MAX_EXPIRY_ATTEMPTS,
            )
            .fetch_optional(&mut *conn)
            .await
            .map_err(|_| Work::Db)?;
            if locked.is_none() {
                return Err(Work::Skip);
            }
            let ctx = AuditContext::new(
                CorrelationId::new(),
                Source::component(SourceComponent::Worker),
            );
            let origin = idp_repo::latest_succeeded_create_intent(conn, account_id)
                .await
                .map_err(|_| Work::Db)?;
            if let Some(origin) = origin {
                // Pengguna Keycloak ada: hanya mencatat niat; akun tetap hidup sampai worker selesai.
                record_intent(
                    conn,
                    &IntentRequest {
                        account_id,
                        realm: IdpRealm::Pasien,
                        kind: IdpJobKind::DeleteOrphan,
                        purpose: IntentPurpose::RegistrationExpiry,
                        origin_intent_id: Some(origin),
                        actor: IntentActor::SYSTEM,
                        correlation_id: CorrelationId::new(),
                    },
                    &FixedClock::new(now),
                )
                .await
                .map_err(|_| Work::Db)?;
                let requested = event(
                    "registration_expiry_requested",
                    &ACCOUNT_POLICY,
                    account_id,
                    &ctx,
                    false,
                )?;
                return Ok((Done::Requested, vec![requested]));
            }
            let events = finalize_expired(conn, account_id, now)
                .await
                .map_err(|e| match e {
                    FinalizeError::Db => Work::Db,
                    FinalizeError::Audit => Work::Audit,
                })?;
            if events.is_empty() {
                return Err(Work::Skip);
            }
            Ok((Done::Deleted, events))
        })
    })
    .await;
    match result {
        Err(AuditedTxError::Work(Work::Skip)) => Ok(Done::Skipped),
        other => other,
    }
}

/// Satu putaran: memproses hingga `batch` akun yang lebih tua dari `ttl`.
pub async fn sweep_once(
    pool: &PgPool,
    clock: &dyn Clock,
    ttl: Duration,
    batch: u16,
) -> Result<SweepReport, sqlx::Error> {
    let cutoff = clock.now() - time::Duration::try_from(ttl).unwrap_or(time::Duration::days(7));
    let ids = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM app.account
            WHERE account_type = 'patient' AND idp_realm = 'pasien'
              AND status IN ('pending_provisioning', 'pending_activation')
              AND deleted_at IS NULL AND created_at < $1
            ORDER BY created_at LIMIT $2"#,
        cutoff,
        i64::from(batch),
    )
    .fetch_all(pool)
    .await?;
    let mut report = SweepReport::default();
    for id in ids {
        match expire_one(pool, clock, id, cutoff).await {
            Ok(Done::Deleted) => report.expired += 1,
            Ok(Done::Requested) => report.requested += 1,
            Ok(Done::Skipped) => {}
            Err(_) => {
                // Tanpa ID akun atau data pribadi di log; dicoba lagi putaran berikutnya.
                tracing::warn!("registration_expiry_failed");
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

/// Pembaca event Keycloak realm `pasien` sehat: sudah pernah menyelesaikan putaran dan putaran terakhir tidak
/// lebih tua dari `max_lag`. `Ok(false)` bila belum pernah, atau terlalu lama (penyapu harus berhenti).
pub async fn reader_lag_ok(
    pool: &PgPool,
    clock: &dyn Clock,
    max_lag: Duration,
) -> Result<bool, sqlx::Error> {
    let last = sqlx::query_scalar!(
        "SELECT last_pulled_at FROM app.idp_event_cursor WHERE idp_realm = 'pasien'"
    )
    .fetch_optional(pool)
    .await?
    .flatten();
    let max = time::Duration::try_from(max_lag).unwrap_or(time::Duration::minutes(15));
    Ok(last.is_some_and(|t| clock.now() - t <= max))
}

/// Satu putaran hanya bila pembaca event sehat; bila tidak, penyapu berhenti sementara dengan peringatan dan
/// `Ok(None)` (tidak ada akun yang disentuh). Galat membaca keadaan pembaca diperlakukan sebagai tidak sehat.
pub async fn sweep_if_reader_healthy(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: &ExpirySettings,
) -> Result<Option<SweepReport>, sqlx::Error> {
    match reader_lag_ok(pool, clock, settings.max_event_lag).await {
        Ok(true) => sweep_once(pool, clock, settings.ttl, settings.batch)
            .await
            .map(Some),
        Ok(false) | Err(_) => {
            tracing::warn!(
                max_lag_secs = settings.max_event_lag.as_secs(),
                "registration_expiry_paused_event_reader_unhealthy"
            );
            Ok(None)
        }
    }
}

/// Perulangan penyapu sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_expiry_sweep(pool: PgPool, clock: Arc<dyn Clock>, settings: ExpirySettings) {
    loop {
        match sweep_if_reader_healthy(&pool, clock.as_ref(), &settings).await {
            Ok(Some(r)) if r.expired > 0 || r.requested > 0 || r.failed > 0 => {
                tracing::info!(
                    expired = r.expired,
                    requested = r.requested,
                    failed = r.failed,
                    "registration_expiry_round"
                );
            }
            Ok(_) => {}
            Err(_) => tracing::warn!("registration_expiry_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use observability::EnvSource;

    #[test]
    fn defaults_are_seven_days_and_overrides_are_range_checked() {
        assert_eq!(
            ExpirySettings::load(&EnvSource::from_pairs([])).unwrap(),
            ExpirySettings::DEFAULT
        );
        let s = ExpirySettings::load(&EnvSource::from_pairs([
            ("PATIENT_REGISTRATION_EXPIRY_DAYS", "3"),
            ("PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS", "30"),
            ("PATIENT_REGISTRATION_EXPIRY_BATCH", "5"),
            ("PATIENT_REGISTRATION_EXPIRY_MAX_EVENT_LAG_SECS", "120"),
        ]))
        .unwrap();
        assert_eq!(s.max_event_lag, Duration::from_secs(120));
        assert_eq!(s.ttl, Duration::from_secs(3 * 86_400));
        assert_eq!((s.interval, s.batch), (Duration::from_secs(30), 5));
        for bad in [
            [("PATIENT_REGISTRATION_EXPIRY_DAYS", "0")],
            [("PATIENT_REGISTRATION_EXPIRY_DAYS", "91")],
            [("PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS", "1")],
            [("PATIENT_REGISTRATION_EXPIRY_BATCH", "0")],
            [("PATIENT_REGISTRATION_EXPIRY_MAX_EVENT_LAG_SECS", "59")],
        ] {
            assert!(ExpirySettings::load(&EnvSource::from_pairs(bad)).is_err());
        }
    }

    #[test]
    fn audit_policies_are_valid_and_carry_no_personal_field() {
        for p in [&ACCOUNT_POLICY, &PATIENT_POLICY, &RECIPIENT_POLICY] {
            assert!(p.validate().is_ok());
            assert!(p.fields().iter().all(|f| f.name().starts_with("delete")));
        }
        assert!(Code::new(EXPIRED_REASON).is_ok());
    }
}
