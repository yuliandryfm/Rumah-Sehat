//! Pembersihan otomatis pendaftaran pasien yang tidak diaktivasi (F1-T50; US-101 AC1d; `[USER]` S1 2026-11-28
//! Telegram "A", KEPUTUSAN-524 s.d. KEPUTUSAN-526; ADR-003, ADR-005, ADR-013, ADR-030). Dijalankan proses `worker`.
//!
//! Akun pasien (`pending_provisioning` atau `pending_activation`, belum terhapus) yang `created_at`-nya lebih tua
//! dari masa berlaku (bawaan 7 hari) dibersihkan satu per satu, tiap akun dalam SATU transaksi teraudit:
//! 1. akun dikunci `FOR UPDATE SKIP LOCKED` (dua instans worker tidak memproses akun yang sama; akun yang baru saja
//!    diaktivasi login pertama tidak lagi memenuhi syarat);
//! 2. akun, `patient`, dan penerima layanan pemiliknya dihapus lunak (ADR-003; pelaku sistem: `deleted_by` dan
//!    `updated_by` NULL) dengan alasan `registration_not_activated`. Email akun bebas dipakai mendaftar lagi (indeks
//!    "akun belum terhapus per email");
//! 3. bila pengguna Keycloak sudah dibuat, niat `delete_orphan` tujuan `registration_expiry` dicatat dengan niat
//!    `create_user` yang berhasil sebagai asal; worker IdP menghapus pengguna itu berdasarkan atribut niat (ADR-030).
//!    Bila pengguna belum dibuat (`pending_provisioning`), job `create_user` yang masih antre ditolak worker karena
//!    akunnya sudah terhapus dan worker mencatat kompensasi sendiri (ADR-030 butir 5);
//! 4. tiga event E-16 (akun, pasien, penerima layanan) tanpa nilai data pribadi: hanya ID objek, nama field, dan kode
//!    alasan (ADR-005).
//!
//! Yang TIDAK dilakukan di sini, karena aturan ADR-013 butir 5: bukti persetujuan (`consent_record`, T, ADR-004) tidak
//! dihapus (hanya pekerja privasi setelah masa retensi PT-24 `[TIDAK DIKETAHUI]`), dan kolom PII (nama, tanggal lahir,
//! email) tidak ditimpa karena anonimisasi hanya boleh dijalankan role pekerja privasi (belum dibangun); baris yang
//! dihapus lunak menunggu pekerja itu (TD-75).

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
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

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
}

impl ExpirySettings {
    /// Bawaan: 7 hari, putaran tiap 10 menit, 100 akun per putaran.
    pub const DEFAULT: Self = Self {
        ttl: Duration::from_secs(7 * 24 * 3600),
        interval: Duration::from_secs(600),
        batch: 100,
    };

    /// Memuat dari sumber (`PATIENT_REGISTRATION_EXPIRY_DAYS` 1..=90, `PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS`
    /// 10..=86400, `PATIENT_REGISTRATION_EXPIRY_BATCH` 1..=1000); di luar rentang menggagalkan start.
    pub fn load(env: &observability::EnvSource) -> Result<Self, observability::ConfigError> {
        let d = Self::DEFAULT;
        let days: u64 =
            env.optional_or("PATIENT_REGISTRATION_EXPIRY_DAYS", d.ttl.as_secs() / 86_400)?;
        let interval: u64 = env.optional_or(
            "PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS",
            d.interval.as_secs(),
        )?;
        let batch: u16 = env.optional_or("PATIENT_REGISTRATION_EXPIRY_BATCH", d.batch)?;
        if (1..=90).contains(&days)
            && (10..=86_400).contains(&interval)
            && (1..=1000).contains(&batch)
        {
            Ok(Self {
                ttl: Duration::from_secs(days * 86_400),
                interval: Duration::from_secs(interval),
                batch,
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
}

/// Ringkasan satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SweepReport {
    /// Akun yang dibersihkan.
    pub expired: u32,
    /// Akun yang gagal dibersihkan (dicoba lagi putaran berikutnya).
    pub failed: u32,
}

fn event(
    action: &str,
    policy: &'static ObjectPolicy,
    id: Uuid,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    let code = Code::new(action).map_err(|_| Work::Audit)?;
    let reason = Code::new(EXPIRED_REASON).map_err(|_| Work::Audit)?;
    Ok(AuditEvent::new(
        EventCode::E16,
        code,
        Actor::system(),
        ObjectRef::with_uuid(policy, id),
    )
    .outcome(Outcome::success())
    .context(ctx)
    .change(FieldChange::changed("deleted_at"))
    .change(FieldChange::new(
        "delete_reason",
        None,
        Some(audit::Value::Code(reason)),
    )))
}

/// Membersihkan satu akun yang masih memenuhi syarat. `Ok(false)` bila akun sudah diproses instans lain atau
/// sudah diaktivasi.
async fn expire_one(
    pool: &PgPool,
    clock: &dyn Clock,
    account_id: Uuid,
    cutoff: time::OffsetDateTime,
) -> Result<bool, AuditedTxError<Work>> {
    let now = clock.now();
    in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let locked = sqlx::query!(
                "SELECT id FROM app.account \
                  WHERE id = $1 AND account_type = 'patient' AND idp_realm = 'pasien' \
                    AND status IN ('pending_provisioning', 'pending_activation') \
                    AND deleted_at IS NULL AND created_at < $2 \
                  FOR UPDATE SKIP LOCKED",
                account_id,
                cutoff,
            )
            .fetch_optional(&mut *conn)
            .await
            .map_err(|_| Work::Db)?;
            if locked.is_none() {
                return Ok((false, Vec::new()));
            }
            let origin = idp_repo::latest_succeeded_create_intent(conn, account_id)
                .await
                .map_err(|_| Work::Db)?;
            // Hapus lunak akun (pelaku sistem) di transaksi ini.
            sqlx::query!(
                "UPDATE app.account SET deleted_at = $2, delete_reason = $3, updated_at = $2, updated_by = NULL \
                  WHERE id = $1",
                account_id,
                now,
                EXPIRED_REASON,
            )
            .execute(&mut *conn)
            .await
            .map_err(|_| Work::Db)?;
            let gone = profile::abandon_patient_of_account(conn, account_id, EXPIRED_REASON)
                .await
                .map_err(|_| Work::Db)?;
            if let Some(origin) = origin {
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
            }
            let ctx = AuditContext::new(
                CorrelationId::new(),
                Source::component(SourceComponent::Worker),
            );
            let mut events = vec![event(
                "registration_expired_account_deleted",
                &ACCOUNT_POLICY,
                account_id,
                &ctx,
            )?];
            if let Some(p) = gone.patient_id {
                events.push(event(
                    "registration_expired_patient_deleted",
                    &PATIENT_POLICY,
                    p,
                    &ctx,
                )?);
            }
            if let Some(c) = gone.care_recipient_id {
                events.push(event(
                    "registration_expired_recipient_deleted",
                    &RECIPIENT_POLICY,
                    c,
                    &ctx,
                )?);
            }
            Ok((true, events))
        })
    })
    .await
}

/// Satu putaran: membersihkan hingga `batch` akun yang lebih tua dari `ttl`.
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
            Ok(true) => report.expired += 1,
            Ok(false) => {}
            Err(_) => {
                // Tanpa ID akun atau data pribadi di log; dicoba lagi putaran berikutnya.
                tracing::warn!("registration_expiry_failed");
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

/// Perulangan penyapu sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_expiry_sweep(pool: PgPool, clock: Arc<dyn Clock>, settings: ExpirySettings) {
    loop {
        match sweep_once(&pool, clock.as_ref(), settings.ttl, settings.batch).await {
            Ok(r) if r.expired > 0 || r.failed > 0 => {
                tracing::info!(
                    expired = r.expired,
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
        ]))
        .unwrap();
        assert_eq!(s.ttl, Duration::from_secs(3 * 86_400));
        assert_eq!((s.interval, s.batch), (Duration::from_secs(30), 5));
        for bad in [
            [("PATIENT_REGISTRATION_EXPIRY_DAYS", "0")],
            [("PATIENT_REGISTRATION_EXPIRY_DAYS", "91")],
            [("PATIENT_REGISTRATION_EXPIRY_INTERVAL_SECS", "1")],
            [("PATIENT_REGISTRATION_EXPIRY_BATCH", "0")],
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
