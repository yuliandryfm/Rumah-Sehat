//! Pendaftaran pasien native (F1-T50; US-101 AC1, AC1a, AC1b, AC1c, AC3, AC4; US-104 AC2, AC5; ADR-011 butir 6;
//! klarifikasi AC Fase 1 §2.7, T-02, T-03, T-04; UP-73 opsi B).
//!
//! Urutan satu permintaan:
//! 1. Validasi isian tanpa menyentuh Keycloak: format email, kebijakan password realm `pasien` (cermin
//!    `passwordPolicy` realm: panjang 8–128 unit UTF-16 dan tidak sama dengan email tanpa membedakan huruf;
//!    SRC-644), dan persetujuan terhadap versi teks berlaku (versi lain → 409 `4090104`; butir wajib tidak
//!    dipilih → 422, US-101 AC4). Semua pemeriksaan ini tidak bergantung pada terdaftar-tidaknya email, sehingga
//!    hasilnya tidak membuka keberadaan akun.
//! 2. Sebelum Keycloak dipanggil, job rekonsiliasi untuk ID permintaan pendaftaran (UUIDv7 acak) dijadwalkan
//!    [`RECONCILE_DELAY`] kemudian (`jobs_registration`). User Keycloak lalu dibuat lewat Admin REST (`registrar`)
//!    dengan atribut ID permintaan itu. Panggilan pihak ketiga ini terjadi tanpa transaksi database terbuka
//!    (KEPUTUSAN-125). Bila jawaban Keycloak hilang (habis waktu, 5xx, koneksi putus), user mungkin sudah dibuat
//!    tanpa ID-nya diketahui: user dicari lewat atribut ID permintaan dan, bila ada, dihapus berdasarkan ID-nya
//!    (jalur kompensasi yang sama dengan langkah 3). Bila pencarian gagal atau Keycloak masih memproses, job
//!    rekonsiliasi mengulang pencarian itu dan menghapus user hanya bila tidak ada akun aplikasi yang memetakannya;
//!    job yang sama menutup kasus proses `api` berhenti di antara Keycloak dan transaksi (pasien 503, KU-02).
//! 3. Email baru: akun aplikasi (`account` pasien berstatus `active`; "email belum diverifikasi" = Keycloak
//!    `emailVerified` false + required action `VERIFY_EMAIL`, DD A1.1 "sumber kebenaran email dan verifikasinya
//!    di Keycloak"), `patient`, bukti persetujuan, job kirim email verifikasi, E-04, dan E-13 ditulis dalam satu
//!    transaksi teraudit. Email verifikasi dikirim worker dari job (AC1, AC1c: dicoba ulang otomatis).
//!    Bila transaksi gagal: user Keycloak dihapus kembali berdasarkan ID-nya (bukan email; AC1b, KEPUTUSAN-201);
//!    bila penghapusan gagal, diulang dari job sampai berhasil dan dicatat di security log; E-04 hasil gagal
//!    dicoba dicatat; pasien menerima 503 (KU-02, coba lagi).
//! 4. Email terdaftar (Keycloak 409): tidak ada yang diubah dan tidak ada bukti persetujuan baru; bila akun
//!    aplikasinya ada, email "Anda sudah punya akun" dijadwalkan lewat job dengan batas 1/60 detik dan 5/60 menit
//!    per alamat tujuan (diam; KEPUTUSAN-192).
//! 5. Respons sukses identik untuk kedua kasus (202 `2020000`), ditahan sampai 900 ms sejak permintaan diterima
//!    (§2.7 butir 4). Selisih bila suatu jalur melewati 900 ms tetap terlihat dan diukur test.
//!
//! F1-T51: kirim ulang tautan verifikasi (US-101 AC2b) lewat [`Registration::resend_verification`]; tautan
//! berlaku 24 jam ([`VERIFY_LINK_LIFESPAN`], AC2), sekali verifikasi; tautan kedaluwarsa, sudah dipakai, atau
//! untuk email yang sudah terverifikasi ditangani halaman Keycloak tanpa mengubah status (SRC-642).

use super::error::RegistrationError;
use super::jobs_registration::{enqueue_delete_orphan, enqueue_reconcile, verification_job};
use super::quota::{EmailQuota, NoticeKind};
use super::registrar::{CreateOutcome, PasswordRule, RegistrarClient};
use super::repo;
use crate::modules::privacy::api::{self as privacy, ConsentItem, SelectionCheck};
use crate::modules::profile::api as profile;
use crate::rate_limit::{RateLimiter, Verdict};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectPolicy, ObjectRef,
    Outcome,
};
use envelope::FieldError;
use foundation::{Clock, Sensitive, Uuid, new_id};
use observability::security::{self, IdpCompensation};
use sqlx::PgPool;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// Batas waktu tetap respons pendaftaran sejak permintaan diterima (klarifikasi §2.7 butir 4).
pub const RESPONSE_FLOOR: Duration = Duration::from_millis(900);
/// Jeda job rekonsiliasi user Keycloak per permintaan pendaftaran `[ASUMSI]`: jauh di atas batas waktu Admin REST
/// (maksimal 30 detik) dan transaksi pendaftaran, sehingga saat job berjalan permintaan sudah selesai: user yang
/// ditemukan tanpa akun aplikasi pasti yatim, dan "tidak ditemukan" berarti memang tidak dibuat.
pub const RECONCILE_DELAY: Duration = Duration::from_secs(10 * 60);
/// Masa berlaku tautan verifikasi email (US-101 AC2, KEPUTUSAN-187).
pub const VERIFY_LINK_LIFESPAN: Duration = Duration::from_secs(24 * 60 * 60);
/// Batas panjang email (RFC 5321 jalur: 254) dan bagian lokal (64, sama dengan Keycloak, SRC-645).
pub const MAX_EMAIL_LEN: usize = 254;
const MAX_LOCAL_LEN: usize = 64;
/// Batas panjang password dalam unit UTF-16 (cermin `length(8) and maxLength(128)` realm `pasien`; Keycloak
/// menghitung `String.length()`, SRC-644).
pub const PASSWORD_MIN_UNITS: usize = 8;
pub const PASSWORD_MAX_UNITS: usize = 128;

/// Objek E-04: akun aplikasi (tanpa field before/after).
static ACCOUNT_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical("account", &[]);

/// Isian pendaftaran yang sudah diurai bentuknya oleh handler.
pub struct RegistrationInput {
    /// Email apa adanya dari klien.
    pub email: String,
    /// Password apa adanya (diperiksa persis, tanpa dipangkas; NFR-SEC-03 butir 3).
    pub password: Sensitive<String>,
    /// Versi teks persetujuan yang ditampilkan ke pendaftar.
    pub consent_text_version_id: Uuid,
    /// Butir yang dicentang.
    pub accepted_consent_item_ids: Vec<Uuid>,
}

/// Pengaturan pendaftaran.
#[derive(Debug, Clone)]
pub struct RegistrationSettings {
    /// Klien OIDC untuk tautan verifikasi (`client_id` send-verify-email).
    pub verify_client_id: String,
    /// Batas waktu tetap respons.
    pub response_floor: Duration,
}

/// Layanan pendaftaran (satu per proses `api`).
pub struct Registration {
    pool: PgPool,
    clock: Arc<dyn Clock>,
    client: Arc<RegistrarClient>,
    quota: EmailQuota,
    ip_limit: RateLimiter,
    resend_ip_limit: RateLimiter,
    settings: RegistrationSettings,
}

// ------------------------------------------------------------------------------------------- aturan murni

fn local_ok(local: &str, limits: bool) -> bool {
    !local.is_empty()
        && (!limits || local.len() <= MAX_LOCAL_LEN)
        && local.split('.').all(|atom| {
            !atom.is_empty()
                && atom
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
        })
}

fn domain_ok(domain: &str, limits: bool) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && (!limits || l.len() <= 63)
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

/// Normalisasi dan validasi email pendaftaran: huruf kecil (tanpa memangkas spasi), lalu tata bahasa
/// sempit `lokal@domain` (lokal: atom `[A-Za-z0-9_+-]` dipisah titik; domain: minimal dua label alfanumerik
/// dengan tanda hubung di tengah). Tata bahasa ini subset email yang diterima Keycloak 26.8.2 untuk username
/// dan email (EmailValidationUtil, UsernameProhibitedCharactersValidator; SRC-645), sehingga email yang lolos di
/// sini tidak ditolak Keycloak karena bentuknya. Sama dengan `pattern` skema OpenAPI isian `email`.
pub fn normalize_email(raw: &str) -> Option<String> {
    grammar(raw, true)
}

/// Apakah `raw` cocok dengan pola skema [`EMAIL_PATTERN`] (tata bahasa tanpa batas panjang bagian lokal dan
/// label). Kirim ulang verifikasi memakai ini: email yang cocok pola tetapi melewati batas panjang tidak mungkin
/// milik akun, sehingga dijawab sama dengan email tak terdaftar (US-101 AC2b), bukan 422.
pub fn matches_email_pattern(raw: &str) -> bool {
    grammar(raw, false).is_some()
}

fn grammar(raw: &str, limits: bool) -> Option<String> {
    let e = raw.to_ascii_lowercase();
    if e.is_empty() || e.len() > MAX_EMAIL_LEN || !e.is_ascii() {
        return None;
    }
    let (local, domain) = e.split_once('@')?;
    (local_ok(local, limits) && domain_ok(domain, limits)).then_some(e)
}

/// Pola isian email di skema OpenAPI (padanan [`normalize_email`]; batas panjang bagian lokal 64 dan label 63
/// diperiksa di kode, tidak di pola).
pub const EMAIL_PATTERN: &str = r"^[A-Za-z0-9_+-]+(\.[A-Za-z0-9_+-]+)*@[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$";

/// Kesetaraan tanpa membedakan huruf ala `String.equalsIgnoreCase` Java per unit UTF-16 (dipakai kebijakan
/// `notEmail` Keycloak, SRC-644): sama panjang dan setiap pasangan sama, sama setelah huruf besar, atau sama
/// setelah huruf besar lalu kecil.
fn equals_ignore_case_java(a: &str, b: &str) -> bool {
    let x: Vec<u16> = a.encode_utf16().collect();
    let y: Vec<u16> = b.encode_utf16().collect();
    if x.len() != y.len() {
        return false;
    }
    let single = |u: u16, upper: bool| -> u32 {
        match char::from_u32(u32::from(u)) {
            Some(c) => {
                let mapped: Vec<char> = if upper {
                    c.to_uppercase().collect()
                } else {
                    c.to_lowercase().collect()
                };
                match mapped.as_slice() {
                    [m] => u32::from(*m),
                    _ => u32::from(u),
                }
            }
            None => u32::from(u),
        }
    };
    x.iter().zip(y.iter()).all(|(&p, &q)| {
        if p == q {
            return true;
        }
        let (up, uq) = (single(p, true), single(q, true));
        if up == uq {
            return true;
        }
        let low = |u: u32| match char::from_u32(u) {
            Some(c) => {
                let m: Vec<char> = c.to_lowercase().collect();
                match m.as_slice() {
                    [v] => u32::from(*v),
                    _ => u,
                }
            }
            None => u,
        };
        low(up) == low(uq)
    })
}

/// Pemeriksaan password terhadap kebijakan realm `pasien` (NFR-SEC-03 sejauh yang aktif di realm; daftar kata
/// sandi umum/bocor dan kata konteks menunggu TD-16). Pesan menyebut aturan yang dilanggar (US-101 AC1a).
pub fn password_errors(password: &str, email: Option<&str>) -> Vec<FieldError> {
    let units = password.encode_utf16().count();
    let mut out = Vec::new();
    if units < PASSWORD_MIN_UNITS {
        out.push(FieldError::new(
            "password",
            "too_short",
            "Password minimal 8 karakter",
        ));
    } else if units > PASSWORD_MAX_UNITS {
        out.push(FieldError::new(
            "password",
            "too_long",
            "Password maksimal 128 karakter",
        ));
    }
    if let Some(e) = email
        && equals_ignore_case_java(e, password)
    {
        out.push(FieldError::new(
            "password",
            "same_as_email",
            "Password tidak boleh sama dengan email",
        ));
    }
    out
}

fn rule_error(rule: PasswordRule) -> FieldError {
    match rule {
        PasswordRule::MinLength => {
            FieldError::new("password", "too_short", "Password minimal 8 karakter")
        }
        PasswordRule::MaxLength => {
            FieldError::new("password", "too_long", "Password maksimal 128 karakter")
        }
        PasswordRule::NotEmail => FieldError::new(
            "password",
            "same_as_email",
            "Password tidak boleh sama dengan email",
        ),
        PasswordRule::Blacklisted => FieldError::new(
            "password",
            "too_common",
            "Password terlalu umum atau pernah bocor; pilih password lain",
        ),
        PasswordRule::Other => {
            FieldError::new("password", "policy", "Password belum memenuhi kebijakan")
        }
    }
}

fn email_error() -> FieldError {
    FieldError::new("email", "invalid_format", "Format email tidak valid")
}

fn consent_required() -> FieldError {
    FieldError::new(
        "accepted_consent_item_ids",
        "consent_required",
        "Persetujuan pemrosesan data wajib untuk membuat akun",
    )
}

// ------------------------------------------------------------------------------------------- use case

/// Kegagalan di dalam transaksi pendaftaran (hanya untuk log).
#[derive(Debug, Clone, Copy)]
struct TxStage(&'static str);

impl Registration {
    /// Layanan pendaftaran. `ip_limit` dan `resend_ip_limit` = anggaran per alamat IP pendaftaran dan kirim
    /// ulang verifikasi (pembatas terpisah).
    pub fn new(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        client: Arc<RegistrarClient>,
        quota: EmailQuota,
        ip_limit: RateLimiter,
        resend_ip_limit: RateLimiter,
        settings: RegistrationSettings,
    ) -> Self {
        Self {
            pool,
            clock,
            client,
            quota,
            ip_limit,
            resend_ip_limit,
            settings,
        }
    }

    /// Batas laju per alamat IP (dipanggil handler sebelum badan permintaan diurai).
    pub fn check_ip(
        &self,
        ip: Option<IpAddr>,
        route: &'static str,
    ) -> Result<(), RegistrationError> {
        match self.ip_limit.check(ip) {
            Verdict::Allowed => Ok(()),
            Verdict::Limited { first } => {
                if first {
                    security::rate_limited(None, route);
                }
                Err(RegistrationError::RateLimited)
            }
        }
    }

    /// Batas laju kirim ulang verifikasi per alamat IP (US-101 AC2b: lebih dari 30 per 60 menit → 429).
    pub fn check_resend_ip(
        &self,
        ip: Option<IpAddr>,
        route: &'static str,
    ) -> Result<(), RegistrationError> {
        match self.resend_ip_limit.check(ip) {
            Verdict::Allowed => Ok(()),
            Verdict::Limited { first } => {
                if first {
                    security::rate_limited(None, route);
                }
                Err(RegistrationError::RateLimited)
            }
        }
    }

    /// Kirim ulang tautan verifikasi email (F1-T51; US-101 AC2b). Respons sama untuk email terdaftar atau
    /// tidak, terverifikasi atau belum, dan ditahan sampai batas waktu tetap yang sama dengan pendaftaran. Email
    /// hanya dijadwalkan bila akun pasien ada, email belum terverifikasi, dan kuota alamat tujuan (1/60 detik,
    /// 5/60 menit) masih ada; tautan yang terkirim lebih dulu tetap berlaku sampai kedaluwarsa (AC2b butir 3).
    pub async fn resend_verification(
        &self,
        raw_email: &str,
        started: Instant,
    ) -> Result<(), RegistrationError> {
        if !matches_email_pattern(raw_email) {
            return Err(RegistrationError::Validation(vec![email_error()]));
        }
        let result = match normalize_email(raw_email) {
            Some(email) => self.resend_inner(&email).await,
            None => Ok(()),
        };
        tokio::time::sleep_until(started + self.settings.response_floor).await;
        result
    }

    async fn resend_inner(&self, email: &str) -> Result<(), RegistrationError> {
        let user = self
            .client
            .find_user_by_email(email, self.clock.as_ref())
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "resend_keycloak_unavailable");
                RegistrationError::Unavailable
            })?;
        let Some(user) = user.filter(|u| !u.email_verified) else {
            return Ok(());
        };
        // Tanpa akun aplikasi (user Keycloak yatim menunggu kompensasi) tidak ada tautan: akun tanpa persetujuan
        // tidak pernah dapat diaktifkan (US-101 AC4).
        let account = match repo::patient_account_by_subject(&self.pool, &user.id.to_string()).await
        {
            Ok(Some(a)) => a,
            Ok(None) => return Ok(()),
            Err(_) => {
                // Diam: 503 di sini hanya muncul untuk email yang ada dan belum terverifikasi (membuka akun).
                tracing::warn!("resend_account_lookup_failed");
                return Ok(());
            }
        };
        if self.quota.take(NoticeKind::Verification, account).await
            && super::jobs_registration::enqueue_verification(
                &self.pool,
                user.id,
                account,
                self.clock.now(),
            )
            .await
            .is_err()
        {
            tracing::warn!("resend_enqueue_failed");
        }
        Ok(())
    }

    /// Menjalankan pendaftaran. `started` = saat permintaan diterima (dasar batas waktu tetap respons).
    pub async fn register(
        &self,
        input: RegistrationInput,
        ctx: AuditContext,
        correlation_id: Uuid,
        started: Instant,
    ) -> Result<(), RegistrationError> {
        let email = normalize_email(&input.email);
        let mut errors = Vec::new();
        if email.is_none() {
            errors.push(email_error());
        }
        errors.extend(password_errors(input.password.expose(), email.as_deref()));
        let text = privacy::active_consent_text(&self.pool, self.clock.as_ref())
            .await
            .map_err(|_| RegistrationError::Unavailable)?
            .ok_or(RegistrationError::Unavailable)?;
        let selected: Vec<ConsentItem> = match privacy::check_selection(
            text.version_id,
            &text.items,
            input.consent_text_version_id,
            &input.accepted_consent_item_ids,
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
        let email = match email {
            Some(e) if errors.is_empty() => e,
            _ => return Err(RegistrationError::Validation(errors)),
        };
        let result = self
            .create(
                &email,
                &input.password,
                text.version_id,
                selected,
                &ctx,
                correlation_id,
            )
            .await;
        tokio::time::sleep_until(started + self.settings.response_floor).await;
        result
    }

    async fn create(
        &self,
        email: &str,
        password: &Sensitive<String>,
        version_id: Uuid,
        items: Vec<ConsentItem>,
        ctx: &AuditContext,
        correlation_id: Uuid,
    ) -> Result<(), RegistrationError> {
        let registration_id = new_id();
        // Rekonsiliasi dijadwalkan lebih dulu: bila gagal, Keycloak tidak disentuh (tidak ada user tanpa jaring).
        if enqueue_reconcile(
            &self.pool,
            registration_id,
            self.clock.now() + RECONCILE_DELAY,
        )
        .await
        .is_err()
        {
            tracing::warn!("registration_reconcile_enqueue_failed");
            return Err(RegistrationError::Unavailable);
        }
        let outcome = match self
            .client
            .create_user(email, password, registration_id, self.clock.as_ref())
            .await
        {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!(error = %e, "registration_keycloak_unavailable");
                self.compensate_unknown(registration_id).await;
                return Err(RegistrationError::Unavailable);
            }
        };
        match outcome {
            CreateOutcome::Created(kc_id) => {
                self.record(kc_id, email, version_id, items, ctx, correlation_id)
                    .await
            }
            CreateOutcome::Exists => {
                self.notice_existing(email).await;
                Ok(())
            }
            CreateOutcome::PasswordRejected(rule) => {
                // Kebijakan realm berbeda dari cermin di backend (mis. daftar tolak diaktifkan, TD-16).
                tracing::warn!("registration_password_policy_drift");
                Err(RegistrationError::Validation(vec![rule_error(rule)]))
            }
            CreateOutcome::Rejected => {
                tracing::warn!("registration_profile_rejected");
                Err(RegistrationError::Validation(vec![email_error()]))
            }
        }
    }

    async fn record(
        &self,
        kc_id: Uuid,
        email: &str,
        version_id: Uuid,
        items: Vec<ConsentItem>,
        ctx: &AuditContext,
        correlation_id: Uuid,
    ) -> Result<(), RegistrationError> {
        let account_id = new_id();
        let now = self.clock.now();
        let email_owned = email.to_string();
        let ctx_tx = ctx.clone();
        let job = verification_job(kc_id, account_id, now).map_err(|_| {
            tracing::error!("registration_job_invalid");
            RegistrationError::Unavailable
        });
        let job = match job {
            Ok(j) => j,
            Err(e) => {
                self.compensate(kc_id, false).await;
                return Err(e);
            }
        };
        let result =
            audit::in_audited_tx::<(), TxStage, _>(&self.pool, self.clock.as_ref(), move |conn| {
                Box::pin(async move {
                    repo::insert_patient_account(
                        conn,
                        account_id,
                        &kc_id.to_string(),
                        &email_owned,
                        now,
                    )
                    .await
                    .map_err(|_| TxStage("account"))?;
                    let patient_id = profile::create_patient(conn, account_id, now)
                        .await
                        .map_err(|_| TxStage("patient"))?;
                    let mut events = privacy::record_registration_consent(
                        conn,
                        patient_id,
                        account_id,
                        version_id,
                        &items,
                        &ctx_tx,
                        correlation_id,
                    )
                    .await
                    .map_err(|_| TxStage("consent"))?;
                    platform_jobs::enqueue(&mut *conn, &job)
                        .await
                        .map_err(|_| TxStage("job"))?;
                    events.push(registered_event(account_id, Outcome::success(), &ctx_tx)?);
                    Ok(((), events))
                })
            })
            .await;
        match result {
            Ok(()) => Ok(()),
            Err(e) => {
                let maybe_committed = matches!(e, AuditedTxError::Database { .. });
                let stage = match &e {
                    AuditedTxError::Work(s) => s.0,
                    AuditedTxError::Audit(_) => "audit",
                    AuditedTxError::Database { .. } => "database",
                };
                tracing::error!(stage = stage, "registration_record_failed");
                if maybe_committed && self.account_exists(kc_id).await == Some(true) {
                    // COMMIT berhasil walau balasannya hilang: pendaftaran sah, tidak dikompensasi.
                    tracing::warn!("registration_commit_uncertain_but_present");
                    return Ok(());
                }
                self.compensate(kc_id, maybe_committed).await;
                self.record_failure(ctx).await;
                Err(RegistrationError::Unavailable)
            }
        }
    }

    async fn account_exists(&self, kc_id: Uuid) -> Option<bool> {
        repo::patient_account_by_subject(&self.pool, &kc_id.to_string())
            .await
            .ok()
            .map(|a| a.is_some())
    }

    /// Kompensasi: hapus user Keycloak `kc_id` yang dibuat permintaan ini (berdasarkan ID, AC1b). Bila status
    /// commit tidak pasti dan database tidak dapat dibaca, atau penghapusan gagal, penghapusan diserahkan ke job
    /// yang memeriksa ulang ketiadaan akun sebelum menghapus.
    async fn compensate(&self, kc_id: Uuid, maybe_committed: bool) {
        if !maybe_committed || self.account_exists(kc_id).await == Some(false) {
            match self.client.delete_user(kc_id, self.clock.as_ref()).await {
                Ok(()) => {
                    security::idp_user_compensation(IdpCompensation::Completed);
                    return;
                }
                Err(e) => tracing::warn!(error = %e, "registration_compensation_delete_failed"),
            }
        }
        security::idp_user_compensation(IdpCompensation::Pending);
        enqueue_delete_orphan(
            &self.pool,
            Arc::clone(&self.client),
            Arc::clone(&self.clock),
            kc_id,
        )
        .await;
    }

    /// Jawaban pembuatan user hilang: user yang mungkin sudah dibuat dicari lewat ID permintaan dan dihapus
    /// berdasarkan ID-nya (tidak ada akun untuk user itu, karena transaksi pendaftaran belum berjalan). Tidak
    /// ditemukan atau pencarian gagal: job rekonsiliasi permintaan ini yang menyelesaikan.
    async fn compensate_unknown(&self, registration_id: Uuid) {
        match self
            .client
            .find_user_by_registration_id(registration_id, self.clock.as_ref())
            .await
        {
            Ok(Some(kc_id)) => self.compensate(kc_id, false).await,
            Ok(None) => tracing::info!("registration_outcome_unknown_user_absent"),
            Err(e) => {
                tracing::warn!(error = %e, "registration_outcome_unknown_lookup_failed");
                security::idp_user_compensation(IdpCompensation::Pending);
            }
        }
    }

    /// E-04 hasil gagal dicoba dicatat di transaksi tersendiri (KU-06); kegagalannya hanya di log.
    async fn record_failure(&self, ctx: &AuditContext) {
        let ctx = ctx.clone();
        let r =
            audit::in_audited_tx::<(), TxStage, _>(&self.pool, self.clock.as_ref(), move |_conn| {
                Box::pin(async move {
                    let reason =
                        Code::new("registration_failed").map_err(|_| TxStage("audit_code"))?;
                    let event = AuditEvent::new(
                        EventCode::E04,
                        Code::new("account_registered").map_err(|_| TxStage("audit_code"))?,
                        Actor::system(),
                        ObjectRef::new(&ACCOUNT_OBJECT, None),
                    )
                    .outcome(Outcome::failure(reason))
                    .context(&ctx);
                    Ok(((), vec![event]))
                })
            })
            .await;
        if r.is_err() {
            tracing::warn!("registration_failure_event_not_recorded");
        }
    }

    /// Email terdaftar: bila akun aplikasinya ada dan kuota alamat tujuan masih ada, jadwalkan email
    /// "Anda sudah punya akun" (AC3). Semua kegagalan diam (respons tetap sama).
    async fn notice_existing(&self, email: &str) {
        let user = match self
            .client
            .find_user_by_email(email, self.clock.as_ref())
            .await
        {
            Ok(Some(u)) => u,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(error = %e, "registration_existing_lookup_failed");
                return;
            }
        };
        let account = match repo::patient_account_by_subject(&self.pool, &user.id.to_string()).await
        {
            Ok(Some(a)) => a,
            Ok(None) => return,
            Err(_) => {
                tracing::warn!("registration_existing_account_lookup_failed");
                return;
            }
        };
        if !self.quota.take(NoticeKind::AccountExists, account).await {
            return;
        }
        if super::jobs_registration::enqueue_exists_notice(&self.pool, account, self.clock.now())
            .await
            .is_err()
        {
            tracing::warn!("registration_exists_notice_enqueue_failed");
        }
    }
}

fn registered_event(
    account_id: Uuid,
    outcome: Outcome,
    ctx: &AuditContext,
) -> Result<AuditEvent, TxStage> {
    let code = |s: &str| Code::new(s).map_err(|_| TxStage("audit_code"));
    Ok(AuditEvent::new(
        EventCode::E04,
        code("account_registered")?,
        Actor::account(account_id, code("patient")?, Vec::new()),
        ObjectRef::with_uuid(&ACCOUNT_OBJECT, account_id),
    )
    .outcome(outcome)
    .context(ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-101 AC1
    #[test]
    fn email_is_lowercased_and_limited_to_keycloak_compatible_grammar() {
        assert_eq!(
            normalize_email("Pasien.Uji+1@Example.COM").as_deref(),
            Some("pasien.uji+1@example.com")
        );
        for bad in [
            "",
            " a@example.com",
            "a@example",
            "a..b@example.com",
            "a.@example.com",
            "a@-x.example.com",
            "a@x-.example.com",
            "a%b@example.com",
            "\"a\"@example.com",
            "a@[127.0.0.1]",
            "ä@example.com",
        ] {
            assert_eq!(normalize_email(bad), None, "{bad}");
        }
        let long_local = format!("{}@example.com", "a".repeat(65));
        assert_eq!(normalize_email(&long_local), None);
        let long_label = format!("a@{}.com", "b".repeat(64));
        assert_eq!(normalize_email(&long_label), None);
        // Cocok pola skema walau melewati batas panjang (kirim ulang menjawab seperti email tak terdaftar).
        assert!(matches_email_pattern(&long_label) && matches_email_pattern(&long_local));
        assert!(!matches_email_pattern("a..b@example.com"));
    }

    // trace: US-101 AC1a
    #[test]
    fn password_rules_mirror_realm_policy_in_utf16_units() {
        assert!(password_errors("12345678", Some("a@example.com")).is_empty());
        assert_eq!(password_errors("1234567", None)[0].code, "too_short");
        assert_eq!(password_errors(&"x".repeat(129), None)[0].code, "too_long");
        // 4 emoji = 8 unit UTF-16 (Keycloak String.length()); 65 emoji = 130 unit.
        assert!(password_errors("😀😀😀😀", None).is_empty());
        assert_eq!(password_errors(&"😀".repeat(65), None)[0].code, "too_long");
        // notEmail: equalsIgnoreCase.
        let e = password_errors("A@Example.com", Some("a@example.com"));
        assert_eq!(e[0].code, "same_as_email");
        // Tanda Kelvin (U+212A) setara 'k' menurut equalsIgnoreCase Java.
        assert!(equals_ignore_case_java("\u{212A}", "k"));
        assert!(!equals_ignore_case_java("ab", "abc"));
    }

    #[test]
    fn registration_audit_policy_is_valid() {
        assert!(ACCOUNT_OBJECT.validate().is_ok());
    }
}
