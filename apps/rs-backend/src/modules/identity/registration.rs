//! Pendaftaran pasien native dan kirim ulang tautan verifikasi (F1-T50, F1-T51; US-101 AC1, AC1a-AC1c, AC2b,
//! AC3, AC4; US-104 AC2, AC5; ADR-011 butir 6; ADR-030 butir 2, 5, 7; KEPUTUSAN-303, KEPUTUSAN-495,
//! KEPUTUSAN-496, UP-73 opsi B).
//!
//! Proses `api` TIDAK memanggil Keycloak dan tidak memegang `manage-users` (TD-30, ADR-030 butir 1): semua efek
//! Keycloak dijalankan worker IdP dari niat dan job. Formulir tidak memuat password (KEPUTUSAN-303 R1): password
//! dibuat pasien lewat tautan aktivasi (`VERIFY_EMAIL` + `UPDATE_PASSWORD` + `rs-wa-enroll`, 24 jam; nomor
//! WhatsApp dibuktikan dengan kode di tautan yang sama, CR-048 B48-T3). Formulir memuat email, nama, tanggal
//! lahir, dan jenis kelamin (KEPUTUSAN-496): penerima layanan pemilik akun dibuat saat pendaftaran sehingga bukti persetujuan dan E-13 punya subjek data, dan usia minimum
//! (US-105 AC1b) diperiksa sejak awal.
//!
//! Urutan [`register_patient`], semuanya sebelum transaksi dibuka tanpa efek: (1) validasi isian per field (422,
//! tidak bergantung pada terdaftar-tidaknya email); (2) teks persetujuan yang berlaku dan pilihan butir (409
//! `3104` bila versi berganti, 422 bila butir wajib tidak dipilih).
//!
//! Satu transaksi `audit::in_audited_tx`: (a) `register_pending_account` (kunci advisory (realm, email) PERTAMA,
//! email diperiksa belum dipakai akun belum terhapus, akun `pending_provisioning`, niat `create_user`, job
//! `idp_create_user`); (b) `patient` + penerima layanan pemilik; (c) bukti persetujuan per butir dan E-13;
//! (d) E-04 `account_registered`. Semua tersimpan bersama atau batal bersama (AC1b: tidak ada akun setengah jadi;
//! kegagalan Keycloak ditangani worker: akun dihapus lunak, user Keycloak dihapus berdasarkan ID lewat niat
//! `delete_orphan`, email dapat dipakai mendaftar ulang).
//!
//! Anti-enumerasi (AC3, UP-73): email yang sudah dipakai TIDAK menghasilkan respons berbeda. Transaksi dibatalkan
//! (nol efek: tanpa akun, niat, job, bukti persetujuan), email "Anda sudah punya akun" dijadwalkan ke akun yang
//! ada (kuota 1/60 detik dan 5/60 menit per alamat, diam), penolakan dicatat di audit (E-04 hasil gagal, aktor
//! `system`, tanpa email di payload), dan use case mengembalikan hasil yang sama dengan pendaftaran baru. Waktu
//! respons disamakan handler (900 ms).
//!
//! [`resend_verification`] (AC2b): jawaban sama untuk semua email. Niat `send_activation` hanya dicatat bila akun
//! pasien ada, berstatus `pending_activation` ("email belum diverifikasi"), punya niat `create_user` berhasil,
//! dan kuota alamat tujuan masih ada. Prasyarat keadaan Keycloak (belum berkredensial, atribut niat) diperiksa
//! worker (ADR-030 butir 3), bukan di sini.

use super::domain::IdpRealm;
use super::email::{matches_email_pattern, normalize_email};
use super::error::RegistrationError;
use super::idp_domain::{IdpJobKind, IntentPurpose};
use super::idp_repo;
use super::idp_service::{
    IntentActor, IntentError, IntentRequest, PendingAccountRequest, record_intent,
    register_pending_account,
};
use super::notice::enqueue_exists_notice;
use super::phone_pending::{PHONE_PENDING_TTL, PhoneSealer};
use super::quota::{EmailQuota, NoticeKind};
use super::rate::{DistributedLimiter, RateLimitSettings};
use crate::modules::privacy::api::{
    ConsentSubject, ConsentType, DraftPolicy, PrivacyError, SelectionCheck, active_consent_text,
    check_selection, record_granted_consent,
};
use crate::modules::profile::api::{self as profile, OwnerProfileInput};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectPolicy, ObjectRef,
    Outcome, Source, SourceComponent, in_audited_tx,
};
use envelope::FieldError;
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, Uuid, new_id};
use sqlx::PgPool;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use valkey::Valkey;

/// Batas jumlah butir persetujuan yang dikirim (pertahanan; teks nyata memuat sedikit butir).
pub const CONSENT_ITEMS_MAX: usize = 20;

const ACCOUNT_TYPE: &str = "patient";
const REGISTERED_ACTION: &str = "account_registered";
const EMAIL_TAKEN_REASON: &str = "email_in_use";
const FAILED_AUDIT_ATTEMPTS: u8 = 3;

/// Objek E-04: akun (tanpa field before/after; nilai kredensial tidak pernah dicatat, PRD §7.1 E-04).
static ACCOUNT_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical("account", &[]);

/// Batas laju dan penyamaan waktu respons pendaftaran pasien dan kirim ulang verifikasi (US-101 AC2b, AC3;
/// KEPUTUSAN-201 butir 3), beserta kuota email per alamat tujuan. Dipasang di `AppState`; bawaan tanpa Valkey
/// (pembatas dalam proses, tanpa kuota email: gagal-tertutup) sampai perakitan `serve` memasang Valkey.
#[derive(Debug)]
pub struct PatientRegistrationGuard {
    /// Batas laju pendaftaran (per sumber, per /48, global; terdistribusi bila Valkey dipasang).
    pub register_limiter: DistributedLimiter,
    /// Batas laju kirim ulang verifikasi: lebih dari batas per sumber dijawab `1006` (AC2b).
    pub resend_limiter: DistributedLimiter,
    /// Batas laju pengajuan ubah email pasien per alamat IP (`1006`, US-105 AC4, KEPUTUSAN-192; F1-T57).
    pub email_change_limiter: DistributedLimiter,
    /// Batas laju penukaran token ubah email per alamat IP (`1006`, F1-T57).
    pub email_change_confirm_limiter: DistributedLimiter,
    /// Batas laju pendaftaran tenaga kesehatan (`POST /practitioner/v1/registrations`, US-202 B1): anggaran sama dengan
    /// pendaftaran pasien, kunci terpisah. Waktu respons minimum, kuota email, dan enkripsi nomor memakai field di sini.
    pub health_worker_register_limiter: DistributedLimiter,
    /// Batas laju pembukaan tautan atur ulang faktor kedua pasien per alamat IP (`1006`, US-207 AC5; tanpa login).
    pub factor_reset_confirm_limiter: DistributedLimiter,
    /// Waktu respons minimum (900 ms sejak permintaan diterima, AC3, KEPUTUSAN-201 butir 3).
    pub min_response: Duration,
    /// Kuota email per alamat tujuan (Valkey); `None` bila belum dipasang.
    pub quota: Option<EmailQuota>,
    /// Enkripsi nomor WhatsApp ke penyangga (CR-048 B48-T5, OpenBao Transit `idp-phone`); `None` = pendaftaran
    /// ditolak `503` (gagal-tertutup: nomor wajib dan tidak pernah disimpan terbuka).
    pub phone_sealer: Option<Arc<dyn PhoneSealer>>,
}

impl PatientRegistrationGuard {
    /// Anggaran bawaan [`RateLimitSettings::DEFAULT`], hanya dalam proses.
    pub fn standard() -> Self {
        Self::with_settings(RateLimitSettings::DEFAULT, None, None)
    }

    /// Anggaran dari konfigurasi; `valkey` memasang batas terdistribusi dan kuota email.
    pub fn with_settings(
        settings: RateLimitSettings,
        valkey: Option<Valkey>,
        quota: Option<EmailQuota>,
    ) -> Self {
        Self {
            register_limiter: DistributedLimiter::new(
                "/patient/v1/registrations",
                settings,
                valkey.clone(),
            ),
            resend_limiter: DistributedLimiter::new(
                "/patient/v1/email-verifications",
                settings,
                valkey.clone(),
            ),
            email_change_limiter: DistributedLimiter::new(
                "/patient/v1/email-change-requests",
                settings,
                valkey.clone(),
            ),
            email_change_confirm_limiter: DistributedLimiter::new(
                "/patient/v1/email-change-confirmations",
                settings,
                valkey.clone(),
            ),
            health_worker_register_limiter: DistributedLimiter::new(
                "/practitioner/v1/registrations",
                settings,
                valkey.clone(),
            ),
            factor_reset_confirm_limiter: DistributedLimiter::new(
                "/patient/v1/factor-reset-confirmations",
                settings,
                valkey,
            ),
            min_response: Duration::from_millis(900),
            quota,
            phone_sealer: None,
        }
    }

    /// Memasang enkripsi nomor WhatsApp (perakitan `serve` dan test).
    pub fn with_phone_sealer(mut self, sealer: Arc<dyn PhoneSealer>) -> Self {
        self.phone_sealer = Some(sealer);
        self
    }
}

/// Dependensi dan konteks permintaan (dipinjam dari keadaan aplikasi per permintaan).
#[derive(Clone, Copy)]
pub struct PatientRegistrationDeps<'a> {
    /// Pool role aplikasi (`rs_app`).
    pub pool: &'a PgPool,
    /// Jam server (KEPUTUSAN-131).
    pub clock: &'a dyn Clock,
    /// Kebijakan teks persetujuan draf (production menolak, KEPUTUSAN-289).
    pub drafts: DraftPolicy,
    /// ID korelasi permintaan.
    pub correlation_id: CorrelationId,
    /// Alamat peer TCP peminta (wajib untuk audit "Sumber"; tanpa itu pendaftaran ditolak gagal-tertutup).
    pub client_ip: Option<IpAddr>,
    /// Kuota email per alamat tujuan; `None` = tidak ada email aplikasi/kirim ulang (gagal-tertutup).
    pub quota: Option<&'a EmailQuota>,
    /// Enkripsi nomor WhatsApp; `None` = pendaftaran `503` (kirim ulang tidak memakainya).
    pub phone_sealer: Option<&'a Arc<dyn PhoneSealer>>,
}

impl fmt::Debug for PatientRegistrationDeps<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientRegistrationDeps")
            .finish_non_exhaustive()
    }
}

/// Isian pendaftaran. Email, nama, dan tanggal lahir dibungkus [`Sensitive`]; `Debug` manual tanpa isian.
pub struct NewPatientRegistration {
    /// Email apa adanya dari klien.
    pub email: Sensitive<String>,
    /// Nama lengkap (US-105 AC1a).
    pub full_name: Sensitive<String>,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: Sensitive<String>,
    /// `male` atau `female`.
    pub sex: String,
    /// Nomor WhatsApp untuk kode masuk, wajib (KEPUTUSAN-662, KEPUTUSAN-751; `[USER]` 2026-12-06 12:58 UTC).
    pub whatsapp_phone: Sensitive<String>,
    /// Versi teks persetujuan yang ditampilkan ke pendaftar.
    pub consent_text_version_id: Uuid,
    /// Butir yang dicentang.
    pub consent_item_ids: Vec<Uuid>,
}

impl fmt::Debug for NewPatientRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewPatientRegistration")
            .finish_non_exhaustive()
    }
}

fn email_error() -> FieldError {
    FieldError::new("email", "invalid_format", "Format email tidak valid")
}

/// Isian nomor WhatsApp (ADR-032 butir 6): pesan galat dari `phone_id`, tanpa nilai masukan.
fn phone_error(e: phone_id::LoginPhoneError) -> FieldError {
    FieldError::new("whatsapp_phone", "invalid_format", e.to_string())
}

fn consent_required() -> FieldError {
    FieldError::new(
        "accepted_consent_item_ids",
        "consent_required",
        "Persetujuan pemrosesan data wajib untuk membuat akun",
    )
}

fn privacy_error(e: &PrivacyError) -> RegistrationError {
    tracing::warn!("registration_consent_text_unavailable");
    let _ = e;
    RegistrationError::Unavailable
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

fn registered_event(account_id: Uuid, ctx: &AuditContext) -> Result<AuditEvent, Work> {
    Ok(AuditEvent::new(
        EventCode::E04,
        code(REGISTERED_ACTION)?,
        Actor::account(account_id, code("patient")?, Vec::new()),
        ObjectRef::with_uuid(&ACCOUNT_OBJECT, account_id),
    )
    .outcome(Outcome::success())
    .context(ctx))
}

fn client_ip(deps: &PatientRegistrationDeps<'_>) -> Result<IpAddr, RegistrationError> {
    deps.client_ip.ok_or_else(|| {
        tracing::error!("client_ip_missing");
        RegistrationError::Unavailable
    })
}

/// US-101 AC1, AC3, AC4: mendaftarkan pasien. `Ok(())` untuk pendaftaran baru MAUPUN email yang sudah terdaftar
/// (jawaban seragam). Lihat dokumentasi modul.
pub async fn register_patient(
    deps: &PatientRegistrationDeps<'_>,
    input: &NewPatientRegistration,
) -> Result<(), RegistrationError> {
    let ip = client_ip(deps)?;
    let mut errors = Vec::new();
    let email = normalize_email(input.email.expose());
    if email.is_none() {
        errors.push(email_error());
    }
    let phone = match phone_id::normalize_login(input.whatsapp_phone.expose()) {
        Ok(p) => Some(p),
        Err(e) => {
            errors.push(phone_error(e));
            None
        }
    };
    let owner = match profile::validate_owner_profile(
        &OwnerProfileInput {
            full_name: input.full_name.expose(),
            birth_date: input.birth_date.expose(),
            sex: &input.sex,
        },
        deps.clock.now(),
    ) {
        Ok(p) => Some(p),
        Err(e) => {
            errors.extend(e);
            None
        }
    };
    if input.consent_item_ids.len() > CONSENT_ITEMS_MAX {
        errors.push(FieldError::new(
            "accepted_consent_item_ids",
            "invalid",
            "Terlalu banyak butir persetujuan",
        ));
    }
    let text = active_consent_text(
        deps.pool,
        deps.clock,
        ConsentType::PatientDataProcessing,
        deps.drafts,
    )
    .await
    .map_err(|e| privacy_error(&e))?
    .ok_or_else(|| {
        tracing::error!("patient_consent_text_missing");
        RegistrationError::Unavailable
    })?;
    let items = match check_selection(
        text.version_id,
        &text.items,
        input.consent_text_version_id,
        &input.consent_item_ids,
    ) {
        SelectionCheck::Outdated => return Err(RegistrationError::ConsentOutdated),
        SelectionCheck::MissingRequired => {
            errors.push(consent_required());
            Vec::new()
        }
        SelectionCheck::Accepted(ids) => text
            .items
            .iter()
            .filter(|i| ids.contains(&i.id))
            .cloned()
            .collect(),
    };
    let (Some(email), Some(owner), Some(phone), true) = (email, owner, phone, errors.is_empty())
    else {
        return Err(RegistrationError::Validation(errors));
    };
    let Some(sealer) = deps.phone_sealer.map(Arc::clone) else {
        tracing::error!("registration_phone_sealer_missing");
        return Err(RegistrationError::Unavailable);
    };
    // S1 (review keamanan; DIPUTUSKAN `[USER]` 2026-11-28 "A", KEPUTUSAN-524 s.d. KEPUTUSAN-526): bukti persetujuan dan
    // profil pemilik dicatat saat pendaftaran tetapi berstatus "belum terkonfirmasi" (`patient.profile_confirmed_at`
    // NULL) sampai pasien mengonfirmasinya pada login pertama setelah aktivasi (`POST
    // /patient/v1/profile/confirmation`); pendaftaran yang tidak diaktivasi dalam 7 hari dibersihkan penyapu
    // (`registration_expiry.rs`). Bukti persetujuan di bawah tetap tidak diubah (ADR-004).
    let version_id = text.version_id;
    let ctx = AuditContext::new(
        deps.correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let now = deps.clock.now();
    let correlation_id = deps.correlation_id;
    let tx_ctx = ctx.clone();
    let tx_email = email.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            let clock = FixedClock::new(now);
            let pending = register_pending_account(
                conn,
                &PendingAccountRequest {
                    account_type: ACCOUNT_TYPE,
                    realm: IdpRealm::Pasien,
                    email: &tx_email,
                    full_name: Some(owner.full_name()),
                    purpose: IntentPurpose::PatientSelfRegistration,
                    actor: IntentActor {
                        actor_type: "patient",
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
            // CR-048 B48-T5 (ADR-032 butir 12 bagian 1): nomor terenkripsi, context = niat `create_user`, di
            // transaksi yang sama; OpenBao tidak tersedia = seluruh pendaftaran batal (tanpa akun setengah jadi).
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
            let created = profile::create_patient_with_owner(conn, pending.account_id, &owner, now)
                .await
                .map_err(|_| Work::Stage("patient"))?;
            let mut events = record_granted_consent(
                conn,
                ConsentSubject::Patient {
                    patient_id: created.patient_id,
                    account_id: pending.account_id,
                    owner_care_recipient_id: created.care_recipient_id,
                },
                version_id,
                &items,
                &tx_ctx,
                correlation_id.as_uuid(),
            )
            .await
            .map_err(|_| Work::Stage("consent"))?;
            events.push(registered_event(pending.account_id, &tx_ctx)?);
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
            tracing::error!(stage = stage, "registration_failed");
            record_rejected(deps, &ctx, "registration_failed").await;
            Err(RegistrationError::Unavailable)
        }
    }
}

/// E-04 hasil gagal di transaksi tersendiri (KU-06), dicoba ulang; kegagalan tidak mengubah jawaban
/// (coding-standards §4.4 butir 3). Aktor `system`, objek = ID percobaan baru, tanpa email. Dipakai juga pendaftaran
/// tenaga kesehatan (US-202 B1).
pub(super) async fn record_rejected(
    deps: &PatientRegistrationDeps<'_>,
    ctx: &AuditContext,
    reason: &'static str,
) {
    let built = Code::new(reason).and_then(|r| {
        Ok(AuditEvent::new(
            EventCode::E04,
            Code::new(REGISTERED_ACTION)?,
            Actor::system(),
            ObjectRef::with_uuid(&ACCOUNT_OBJECT, new_id()),
        )
        .outcome(Outcome::failure(r))
        .context(ctx))
    });
    let Ok(event) = built else {
        tracing::error!("failed_outcome_audit_not_built");
        return;
    };
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let ev = event.clone();
        let result = in_audited_tx(deps.pool, deps.clock, move |_conn| {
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

/// Email terdaftar saat pendaftaran (AC3), review keamanan S5. Menurut keadaan akun yang ada, selalu di bawah kuota
/// alamat tujuan dan diam (respons ke pendaftar tetap sama):
/// - `pending_activation` ("email belum diverifikasi", pengguna Keycloak ada): tautan aktivasi DIKIRIM ULANG
///   (niat `send_activation`, kuota `Verification` yang sama dengan kirim ulang AC2b), bukan email "sudah punya
///   akun", karena pemilik email itu justru membutuhkan tautan untuk menyelesaikan akunnya;
/// - `pending_provisioning`: tidak ada email (tautan aktivasi pertama sedang disiapkan worker);
/// - selain itu (aktif, nonaktif): email "Anda sudah punya akun" (job notice, kuota `AccountExists`).
async fn follow_up_existing(deps: &PatientRegistrationDeps<'_>, email: &str) {
    let target = match idp_repo::live_patient_account_by_email(deps.pool, email).await {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(_) => {
            tracing::warn!("registration_existing_lookup_failed");
            return;
        }
    };
    let Some(quota) = deps.quota else {
        return;
    };
    match (target.status.as_str(), target.origin_intent_id) {
        ("pending_activation", Some(origin)) => {
            if quota
                .take(NoticeKind::Verification, target.account_id)
                .await
                && let Err(e) = enqueue_activation(deps, target.account_id, origin).await
            {
                tracing::warn!(error = %e, "registration_existing_resend_failed");
            }
        }
        ("pending_provisioning" | "pending_activation", _) => {}
        _ => {
            if quota
                .take(NoticeKind::AccountExists, target.account_id)
                .await
                && enqueue_exists_notice(deps.pool, target.account_id, deps.clock.now())
                    .await
                    .is_err()
            {
                tracing::warn!("registration_exists_notice_enqueue_failed");
            }
        }
    }
}

/// Kirim ulang tautan verifikasi (F1-T51; US-101 AC2b). `Err(Validation)` hanya untuk bentuk email yang tidak
/// cocok pola skema; selain itu `Ok(())` untuk semua email, terdaftar atau tidak, terverifikasi atau belum, di
/// bawah kuota atau di atas kuota. Penahanan waktu respons dilakukan handler.
pub async fn resend_verification(
    deps: &PatientRegistrationDeps<'_>,
    raw_email: &str,
) -> Result<(), RegistrationError> {
    if !matches_email_pattern(raw_email) {
        return Err(RegistrationError::Validation(vec![email_error()]));
    }
    // Email yang cocok pola tetapi melewati batas panjang tidak mungkin milik akun: dijawab seperti tak terdaftar.
    let Some(email) = normalize_email(raw_email) else {
        return Ok(());
    };
    let target = match idp_repo::live_patient_account_by_email(deps.pool, &email).await {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(()),
        Err(_) => {
            // Diam: 503 di sini hanya muncul untuk email yang ada (membuka keberadaan akun).
            tracing::warn!("resend_account_lookup_failed");
            return Ok(());
        }
    };
    // Hanya akun "email belum diverifikasi" dengan niat pembuatan yang berhasil; yang lain diam.
    let (true, Some(origin)) = (
        target.status == "pending_activation",
        target.origin_intent_id,
    ) else {
        return Ok(());
    };
    let Some(quota) = deps.quota else {
        return Ok(());
    };
    if !quota
        .take(NoticeKind::Verification, target.account_id)
        .await
    {
        return Ok(());
    }
    if let Err(e) = enqueue_activation(deps, target.account_id, origin).await {
        tracing::warn!(error = %e, "resend_enqueue_failed");
    }
    Ok(())
}

/// Mencatat niat `send_activation` (job `idp_send_activation`) dalam satu transaksi.
async fn enqueue_activation(
    deps: &PatientRegistrationDeps<'_>,
    account_id: Uuid,
    origin: Uuid,
) -> Result<(), IntentError> {
    let mut tx = deps.pool.begin().await.map_err(|_| IntentError::Queue)?;
    record_intent(
        &mut tx,
        &IntentRequest {
            account_id,
            realm: IdpRealm::Pasien,
            kind: IdpJobKind::SendActivation,
            purpose: IntentPurpose::PatientSelfRegistration,
            origin_intent_id: Some(origin),
            actor: IntentActor {
                actor_type: "patient",
                account_id: Some(account_id),
            },
            correlation_id: deps.correlation_id,
        },
        deps.clock,
    )
    .await?;
    tx.commit().await.map_err(|_| IntentError::Queue)?;
    Ok(())
}

/// Kebijakan audit objek akun untuk aktivasi pasien (E-10): hanya status, tanpa email atau nama.
static PATIENT_ACTIVATION_POLICY: ObjectPolicy =
    ObjectPolicy::non_clinical("account", &[audit::FieldRule::value("status")]);

/// Aktivasi pertama pasien saat login berhasil pertama di realm `pasien` (US-101 AC2, AC5: email sudah
/// diverifikasi lewat tautan aktivasi, password dan nomor WhatsApp sudah terdaftar): `pending_activation` → `active`, dengan E-10
/// di transaksi teraudit event login itu (dipanggil pengambil event Keycloak, pola aktivasi admin F1-T65).
/// `Ok(None)` bila akun bukan pasien yang menunggu aktivasi. `actor`: pasien itu sendiri bila dipicu event login
/// (pengambil event, ada alamat IP), atau `system` bila dipicu worker IdP yang menemukan login pertama sudah selesai
/// (tanpa alamat IP; aktor akun tanpa IP ditolak pustaka audit, PRD §7.2).
pub(super) async fn activate_on_first_login(
    conn: &mut sqlx::PgConnection,
    account_id: Uuid,
    actor: Actor,
    ctx: &AuditContext,
    at: time::OffsetDateTime,
) -> Result<Option<AuditEvent>, super::admin_service::ActivationError> {
    use super::admin_service::ActivationError;
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'active', status_changed_at = $2, updated_at = $2 \
          WHERE id = $1 AND account_type = 'patient' AND idp_realm = 'pasien' \
            AND status = 'pending_activation' AND deleted_at IS NULL",
        account_id,
        at,
    )
    .execute(conn)
    .await
    .map_err(ActivationError::Db)?;
    if done.rows_affected() != 1 {
        return Ok(None);
    }
    let build = || -> Result<AuditEvent, audit::AuditError> {
        let status = |v: &str| audit::Value::code(v);
        Ok(AuditEvent::new(
            EventCode::E10,
            Code::new("patient_account_activated")?,
            actor,
            ObjectRef::with_uuid(&PATIENT_ACTIVATION_POLICY, account_id),
        )
        .outcome(Outcome::success())
        .context(ctx)
        .change(audit::FieldChange::new(
            "status",
            Some(status("pending_activation")?),
            Some(status("active")?),
        )))
    };
    build().map(Some).map_err(|_| ActivationError::Audit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_policy_and_codes_are_valid() {
        assert!(ACCOUNT_OBJECT.validate().is_ok());
        for a in [REGISTERED_ACTION, EMAIL_TAKEN_REASON, "registration_failed"] {
            assert!(Code::new(a).is_ok(), "{a}");
        }
    }

    // trace: ADR-032 butir 6, CR-048 B48-T5: pesan galat nomor tanpa nilai masukan
    #[test]
    fn phone_error_names_the_field_and_never_echoes_the_input() {
        for bad in [
            "",
            "12345",
            "+6581234567",
            "0062812345678",
            "620812345678",
            "0812-3456-7890-1234-5",
        ] {
            let e = phone_id::normalize_login(bad).expect_err(bad);
            let f = phone_error(e);
            let j = serde_json::to_string(&f).unwrap();
            assert!(j.contains("whatsapp_phone"), "{j}");
            if !bad.is_empty() {
                assert!(!j.contains(bad), "{j}");
            }
        }
    }

    #[test]
    fn debug_output_hides_personal_fields() {
        let r = NewPatientRegistration {
            email: Sensitive::new("pasien@example.com".to_string()),
            full_name: Sensitive::new("Nama Rahasia".to_string()),
            birth_date: Sensitive::new("1990-01-01".to_string()),
            sex: "male".to_string(),
            whatsapp_phone: Sensitive::new("081200009876".to_string()),
            consent_text_version_id: Uuid::nil(),
            consent_item_ids: vec![],
        };
        let d = format!("{r:?}");
        for secret in [
            "pasien@example.com",
            "Nama Rahasia",
            "1990-01-01",
            "081200009876",
            "9876",
        ] {
            assert!(!d.contains(secret));
        }
    }
}
