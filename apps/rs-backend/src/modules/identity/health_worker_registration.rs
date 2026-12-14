//! Pendaftaran mandiri tenaga kesehatan (US-202 bagian B1: AC1, AC3, AC4; ADR-011 butir 6 "Tenaga kesehatan: pola
//! yang sama di realm `nakes`"; ADR-030 butir 2, 5, 7; KEPUTUSAN-1741, KEPUTUSAN-1742).
//!
//! Pola pendaftaran pasien (`registration.rs`): proses `api` TIDAK memanggil Keycloak (TD-30, ADR-030 butir 1);
//! pengguna realm `nakes` dibuat worker IdP dari niat `create_user` bertujuan `health_worker_self_registration`,
//! lalu tautan aktivasi (verifikasi email, atur password, daftarkan nomor WhatsApp) dikirim worker. Formulir tanpa
//! password (KEPUTUSAN-303). Berkas STR, SIP, dan surat penugasan diunggah setelah login pertama dari layar status
//! (KEPUTUSAN-1742, bagian B2), jadi pendaftaran hanya mencatat nomor STR/SIP dan tanggal berakhir SIP.
//!
//! Urutan [`register_health_worker`], semuanya sebelum transaksi dibuka dan TIDAK bergantung pada terdaftar-tidaknya
//! email (anti-enumerasi): (1) validasi isian per field (422; SIP yang sudah berakhir = 422 `sip_expires_on`/`expired`
//! "SIP sudah berakhir", AC3); (2) klinik penaung dapat dipilih (`catalog::api::selectable_clinic`): ID yang tidak ada
//! dan klinik yang tidak aktif dijawab 409 `3160` yang SAMA (AC4; bergantung data sehingga bukan 422, pola TD-84).
//!
//! Satu transaksi `audit::in_audited_tx`: (a) `register_pending_account` (kunci advisory (realm, email) PERTAMA, akun
//! `health_worker` realm `nakes` `pending_provisioning`, niat `create_user`, job); (b) nomor WhatsApp terenkripsi ke
//! penyangga `idp_phone_pending` (context = niat, CR-048 B48-T5); (c) `health_worker` berstatus `pending` ("Menunggu
//! verifikasi", AC1) dan baris izin STR/SIP tanpa berkas (`practitioner::api`); (d) E-04 `account_registered` dan
//! E-10 `health_worker_registered` (PRD US-202 "Audit: E-10"). Semua tersimpan bersama atau batal bersama.
//!
//! Email yang sudah dipakai akun realm `nakes`: transaksi dibatalkan (nol efek), E-04 hasil gagal tanpa email (aktor
//! `system`), dan jawaban sama dengan pendaftaran baru; waktu respons disamakan handler (900 ms). Bila akun itu masih
//! "email belum diverifikasi" dan punya niat `create_user` berhasil, tautan aktivasi dikirim ulang (kuota
//! `Verification` per alamat, diam). Email "Anda sudah punya akun" untuk tenaga kesehatan belum ada (teks belum
//! disetujui; usulan TD), jadi akun aktif tidak dikirimi email apa pun.

use super::domain::IdpRealm;
use super::email::normalize_email;
use super::error::RegistrationError;
use super::idp_domain::{IdpJobKind, IntentPurpose};
use super::idp_repo;
use super::idp_service::{
    IntentActor, IntentError, IntentRequest, PendingAccountRequest, record_intent,
    register_pending_account,
};
use super::phone_pending::PHONE_PENDING_TTL;
use super::quota::NoticeKind;
use super::registration::{PatientRegistrationDeps, record_rejected};
use crate::modules::catalog::api as catalog;
use crate::modules::practitioner::api::{
    self as practitioner, LicenseInput, NewHealthWorker, Profession,
};
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use envelope::FieldError;
use foundation::{CorrelationId, FixedClock, Sensitive, Uuid};
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;

const ACCOUNT_TYPE: &str = "health_worker";
const REGISTERED_ACTION: &str = "account_registered";
const HEALTH_WORKER_REGISTERED_ACTION: &str = "health_worker_registered";
const EMAIL_TAKEN_REASON: &str = "email_in_use";
const FAILED_REASON: &str = "registration_failed";

/// Objek E-04: akun (tanpa field before/after; kredensial tidak pernah dicatat, PRD §7.1 E-04).
static ACCOUNT_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical("account", &[]);

/// Objek E-10: profil tenaga kesehatan. Hanya status, klinik penaung, dan profesi (kode); tanpa nama, nomor STR/SIP,
/// atau nomor WhatsApp (data pribadi, PRD §7.3).
static HEALTH_WORKER_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "health_worker",
    &[
        FieldRule::value("verification_status"),
        FieldRule::value("partner_id"),
        FieldRule::value("profession"),
    ],
);

/// Isian pendaftaran tenaga kesehatan. Data pribadi dibungkus [`Sensitive`]; `Debug` manual tanpa isian.
pub struct NewHealthWorkerRegistration {
    /// Email apa adanya dari klien.
    pub email: Sensitive<String>,
    /// Nama lengkap.
    pub full_name: Sensitive<String>,
    /// Jenis tenaga kesehatan (sudah diurai handler dari daftar tertutup).
    pub profession: Profession,
    /// ID klinik penaung (sudah diurai handler).
    pub partner_id: Uuid,
    /// Nomor WhatsApp untuk kode masuk (wajib, realm `nakes` berfaktor kedua WhatsApp, KEPUTUSAN-1741).
    pub whatsapp_phone: Sensitive<String>,
    /// Nomor STR.
    pub str_number: Sensitive<String>,
    /// Nomor SIP.
    pub sip_number: Sensitive<String>,
    /// Tanggal berakhir SIP `YYYY-MM-DD`.
    pub sip_expires_on: String,
}

impl fmt::Debug for NewHealthWorkerRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewHealthWorkerRegistration")
            .finish_non_exhaustive()
    }
}

/// Galat di dalam transaksi pendaftaran.
#[derive(Debug)]
enum Work {
    EmailTaken,
    Stage(&'static str),
}

fn code(s: &str) -> Result<Code, Work> {
    Code::new(s).map_err(|_| Work::Stage("audit_code"))
}

fn registered_events(
    account_id: Uuid,
    health_worker_id: Uuid,
    partner_id: Uuid,
    profession: Profession,
    ctx: &AuditContext,
) -> Result<Vec<AuditEvent>, Work> {
    let actor = || -> Result<Actor, Work> {
        Ok(Actor::account(account_id, code(ACCOUNT_TYPE)?, Vec::new()))
    };
    let value = |v: &str| Value::code(v).map_err(|_| Work::Stage("audit_value"));
    let account = AuditEvent::new(
        EventCode::E04,
        code(REGISTERED_ACTION)?,
        actor()?,
        ObjectRef::with_uuid(&ACCOUNT_OBJECT, account_id),
    )
    .outcome(Outcome::success())
    .context(ctx);
    let health_worker = AuditEvent::new(
        EventCode::E10,
        code(HEALTH_WORKER_REGISTERED_ACTION)?,
        actor()?,
        ObjectRef::with_uuid(&HEALTH_WORKER_OBJECT, health_worker_id),
    )
    .tenant(partner_id)
    .outcome(Outcome::success())
    .context(ctx)
    .change(FieldChange::new(
        "verification_status",
        None,
        Some(value("pending")?),
    ))
    .change(FieldChange::new(
        "partner_id",
        None,
        Some(Value::Uuid(partner_id)),
    ))
    .change(FieldChange::new(
        "profession",
        None,
        Some(value(profession.as_str())?),
    ));
    Ok(vec![account, health_worker])
}

fn client_ip(deps: &PatientRegistrationDeps<'_>) -> Result<IpAddr, RegistrationError> {
    deps.client_ip.ok_or_else(|| {
        tracing::error!("client_ip_missing");
        RegistrationError::Unavailable
    })
}

/// US-202 AC1, AC3, AC4: mendaftarkan tenaga kesehatan. `Ok(())` untuk pendaftaran baru MAUPUN email yang sudah
/// terdaftar (jawaban seragam). Lihat dokumentasi modul.
pub async fn register_health_worker(
    deps: &PatientRegistrationDeps<'_>,
    input: &NewHealthWorkerRegistration,
) -> Result<(), RegistrationError> {
    let ip = client_ip(deps)?;
    let mut errors = Vec::new();
    let email = normalize_email(input.email.expose());
    if email.is_none() {
        errors.push(FieldError::new(
            "email",
            "invalid_format",
            "Format email tidak valid",
        ));
    }
    let full_name = profile::validate_person_name("full_name", input.full_name.expose())
        .map_err(|e| errors.push(e))
        .ok();
    let phone = phone_id::normalize_login(input.whatsapp_phone.expose())
        .map_err(|e| {
            errors.push(FieldError::new(
                "whatsapp_phone",
                "invalid_format",
                e.to_string(),
            ));
        })
        .ok();
    let licenses = practitioner::validate_licenses(
        &LicenseInput {
            str_number: input.str_number.expose(),
            sip_number: input.sip_number.expose(),
            sip_expires_on: &input.sip_expires_on,
        },
        deps.clock.now(),
    )
    .map_err(|e| errors.extend(e))
    .ok();
    let (Some(email), Some(full_name), Some(phone), Some(licenses), true) =
        (email, full_name, phone, licenses, errors.is_empty())
    else {
        return Err(RegistrationError::Validation(errors));
    };
    // AC4: klinik tidak ada dan klinik tidak aktif dijawab sama, sebelum email diperiksa (tanpa oracle email).
    let selectable = {
        let mut conn = deps.pool.acquire().await.map_err(|_| {
            tracing::error!("registration_clinic_check_unavailable");
            RegistrationError::Unavailable
        })?;
        catalog::selectable_clinic(&mut conn, input.partner_id)
            .await
            .map_err(|_| {
                tracing::error!("registration_clinic_check_failed");
                RegistrationError::Unavailable
            })?
    };
    if !selectable {
        return Err(RegistrationError::ClinicUnavailable);
    }
    let Some(sealer) = deps.phone_sealer.map(Arc::clone) else {
        tracing::error!("registration_phone_sealer_missing");
        return Err(RegistrationError::Unavailable);
    };
    let ctx = AuditContext::new(
        deps.correlation_id,
        Source::component(SourceComponent::PractitionerApp).ip(ip),
    );
    let now = deps.clock.now();
    let correlation_id = deps.correlation_id;
    let partner_id = input.partner_id;
    let profession = input.profession;
    let tx_ctx = ctx.clone();
    let tx_email = email.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            let clock = FixedClock::new(now);
            let pending = register_pending_account(
                conn,
                &PendingAccountRequest {
                    account_type: ACCOUNT_TYPE,
                    realm: IdpRealm::Nakes,
                    email: &tx_email,
                    full_name: Some(&full_name),
                    purpose: IntentPurpose::HealthWorkerSelfRegistration,
                    actor: IntentActor {
                        actor_type: ACCOUNT_TYPE,
                        account_id: None,
                    },
                    correlation_id,
                },
                &clock,
            )
            .await
            .map_err(|e| match e {
                IntentError::EmailInUse => Work::EmailTaken,
                _ => Work::Stage("pending_account"),
            })?;
            let sealed = sealer
                .seal(&phone, pending.intent_id)
                .await
                .map_err(|_| Work::Stage("phone_seal"))?;
            idp_repo::insert_phone_pending(
                conn,
                pending.intent_id,
                &sealed,
                now + PHONE_PENDING_TTL,
            )
            .await
            .map_err(|_| Work::Stage("phone_pending"))?;
            let health_worker_id = practitioner::create_pending_health_worker(
                conn,
                &NewHealthWorker {
                    account_id: pending.account_id,
                    partner_id,
                    full_name: &full_name,
                    profession,
                    licenses: &licenses,
                    now,
                },
            )
            .await
            .map_err(|_| Work::Stage("health_worker"))?;
            let events = registered_events(
                pending.account_id,
                health_worker_id,
                partner_id,
                profession,
                &tx_ctx,
            )?;
            Ok(((), events))
        })
    })
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(AuditedTxError::Work(Work::EmailTaken)) => {
            follow_up_existing(deps, &email).await;
            record_rejected(deps, &ctx, EMAIL_TAKEN_REASON).await;
            Ok(())
        }
        Err(e) => {
            let stage = match &e {
                AuditedTxError::Work(Work::Stage(s)) => *s,
                AuditedTxError::Work(Work::EmailTaken) => "email_taken",
                AuditedTxError::Audit(_) => "audit",
                AuditedTxError::Database { .. } => "database",
            };
            tracing::error!(stage = stage, "health_worker_registration_failed");
            record_rejected(deps, &ctx, FAILED_REASON).await;
            Err(RegistrationError::Unavailable)
        }
    }
}

/// Email terdaftar di realm `nakes`: tautan aktivasi dikirim ulang hanya bila akun masih "email belum diverifikasi"
/// dengan niat `create_user` yang berhasil, di bawah kuota alamat (`Verification`). Selain itu diam. Respons ke
/// pendaftar tetap sama.
async fn follow_up_existing(deps: &PatientRegistrationDeps<'_>, email: &str) {
    let target = match idp_repo::live_health_worker_account_by_email(deps.pool, email).await {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(_) => {
            tracing::warn!("health_worker_registration_existing_lookup_failed");
            return;
        }
    };
    let (Some(quota), "pending_activation", Some(origin)) =
        (deps.quota, target.status.as_str(), target.origin_intent_id)
    else {
        return;
    };
    if !quota
        .take(NoticeKind::Verification, target.account_id)
        .await
    {
        return;
    }
    if let Err(e) = enqueue_activation(
        deps.pool,
        deps.clock,
        deps.correlation_id,
        target.account_id,
        origin,
    )
    .await
    {
        tracing::warn!(error = %e, "health_worker_registration_resend_failed");
    }
}

/// Mencatat niat `send_activation` bertujuan pendaftaran tenaga kesehatan dalam satu transaksi.
async fn enqueue_activation(
    pool: &sqlx::PgPool,
    clock: &dyn foundation::Clock,
    correlation_id: CorrelationId,
    account_id: Uuid,
    origin: Uuid,
) -> Result<(), IntentError> {
    let mut tx = pool.begin().await.map_err(|_| IntentError::Queue)?;
    record_intent(
        &mut tx,
        &IntentRequest {
            account_id,
            realm: IdpRealm::Nakes,
            kind: IdpJobKind::SendActivation,
            purpose: IntentPurpose::HealthWorkerSelfRegistration,
            origin_intent_id: Some(origin),
            actor: IntentActor {
                actor_type: ACCOUNT_TYPE,
                account_id: Some(account_id),
            },
            correlation_id,
        },
        clock,
    )
    .await?;
    tx.commit().await.map_err(|_| IntentError::Queue)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use envelope::ApiError;

    #[test]
    fn audit_policies_and_codes_are_valid() {
        assert!(ACCOUNT_OBJECT.validate().is_ok());
        assert!(HEALTH_WORKER_OBJECT.validate().is_ok());
        for a in [
            REGISTERED_ACTION,
            HEALTH_WORKER_REGISTERED_ACTION,
            EMAIL_TAKEN_REASON,
            FAILED_REASON,
            ACCOUNT_TYPE,
        ] {
            assert!(Code::new(a).is_ok(), "{a}");
        }
    }

    #[test]
    fn debug_output_hides_personal_fields() {
        let r = NewHealthWorkerRegistration {
            email: Sensitive::new("nakes@example.com".to_string()),
            full_name: Sensitive::new("Nama Rahasia".to_string()),
            profession: Profession::Doctor,
            partner_id: Uuid::nil(),
            whatsapp_phone: Sensitive::new("081200009876".to_string()),
            str_number: Sensitive::new("STR-RAHASIA".to_string()),
            sip_number: Sensitive::new("SIP-RAHASIA".to_string()),
            sip_expires_on: "2030-01-01".to_string(),
        };
        let d = format!("{r:?}");
        for secret in [
            "nakes@example.com",
            "Nama Rahasia",
            "081200009876",
            "STR-RAHASIA",
            "SIP-RAHASIA",
        ] {
            assert!(!d.contains(secret), "{d}");
        }
    }

    #[test]
    fn clinic_error_is_one_conflict_code() {
        let e = RegistrationError::ClinicUnavailable;
        assert_eq!(e.response_code().as_str(), "3160");
        assert!(e.field_errors().is_empty());
    }
}
