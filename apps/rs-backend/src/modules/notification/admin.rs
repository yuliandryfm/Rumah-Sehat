//! Email pemberitahuan ke admin Ruang Sehat (US-1003 bagian admin; US-208 AC8, UP-76 d-2, KEPUTUSAN-220).
//!
//! Kejadian:
//! - sub-peran sensitif (Super Admin, Auditor, Verifikator, Keuangan, Petugas PDP) diberikan ke sebuah akun admin
//!   (US-208 AC8), penerima Super Admin dan Auditor aktif;
//! - klaim refund melewati batas keputusan PB-05 dan dieskalasi ke Super Admin (US-807 AC5, AB-33; TD-2894): modul
//!   `payment` memanggil [`enqueue_admin`] di transaksi eskalasi dengan penerima = semua Super Admin aktif
//!   (`identity::api::active_super_admin_accounts`), subjek = ID klaim. Email tanpa rincian klaim; penerima diperiksa
//!   ulang saat kirim (masih Super Admin aktif). Status klaim tidak diperiksa ulang: email memberitahukan eskalasi yang
//!   sudah terjadi, antrean Back Office menampilkan status kini.
//!
//! Kejadian sub-peran sensitif: Modul `identity` memanggil [`enqueue_admin`] di transaksi beraudit yang sama
//! dengan pemberian sub-peran, dengan penerima = semua Super Admin dan Auditor aktif menurut sensus admin di bawah kunci
//! `rs_admin_role`. Satu job per penerima per baris pemberian (`rs_admin_role.id`), antrean `notification_admin_email`
//! terpisah dari email pasien dan HR (tautan ke Back Office, `NOTICE_BACKOFFICE_APP_LINK`).
//!
//! Payload hanya kode kejadian, ID akun penerima, dan ID baris pemberian; alamat dan rincian (pemberi, penerima
//! sub-peran, sub-peran, waktu) dibaca saat kirim dari `identity::api`. Penerima diperiksa ulang saat kirim: akun yang
//! tidak lagi aktif atau tidak lagi memegang Super Admin/Auditor = `recipient_unavailable` tanpa kiriman. Rincian yang
//! tidak ada = `grant_unavailable`; rincian tidak sah = `grant_invalid` (keduanya final).

use super::domain::{KEY_ACCOUNT, KEY_EVENT, KEY_SUBJECT};
use super::mail::{MailError, MailSender};
use super::recipient::{AdminRecipientDirectory, DirectoryError};
use super::service::MAX_ATTEMPTS;
use crate::modules::identity::api::{SensitiveGrantFacts, sensitive_grant_facts};
use authz::AdminSubRole;
use email_template::{
    Branding, GrantParty, Notification, Recipient, RenderedEmail, RoleGrantNotice, ScheduleTime,
    ScheduleZone, SensitiveSubRole, TemplateError, catalog, render,
};
use foundation::{Clock, Uuid};
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, DedupeKey, EnqueueOutcome, ErrorCode, JobError, JobOutcome,
    JobPayload, JobType, MaxAttempts, NewJob, WorkerConfig, WorkerId, run_batch, sweep_expired,
};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::time::Duration;
use time::UtcOffset;

/// Jenis job: email pemberitahuan ke admin Ruang Sehat (US-1003 bagian admin). Antrean terpisah karena tautannya ke
/// Back Office: pekerjanya hanya berjalan bila `NOTICE_BACKOFFICE_APP_LINK` dikonfigurasi (pola KEPUTUSAN-1292).
pub const JOB_ADMIN_EMAIL: &str = "notification_admin_email";

/// Kejadian yang memicu email ke admin Ruang Sehat (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminNotificationEvent {
    /// Sub-peran sensitif diberikan ke akun admin (US-208 AC8): subjek = baris pemberian `rs_admin_role`.
    SensitiveRoleGranted,
    /// Klaim refund dieskalasi ke Super Admin (US-807 AC5, TD-2894): subjek = ID klaim; penerima hanya Super Admin.
    RefundClaimEscalated,
}

impl AdminNotificationEvent {
    /// Semua kejadian.
    pub const ALL: [Self; 2] = [Self::SensitiveRoleGranted, Self::RefundClaimEscalated];

    /// Kode tetap di payload dan kunci deduplikasi.
    pub fn code(self) -> &'static str {
        match self {
            Self::SensitiveRoleGranted => "admin_sensitive_role_granted",
            Self::RefundClaimEscalated => "admin_refund_claim_escalated",
        }
    }

    /// Kejadian untuk `code`; `None` bila tidak dikenal (termasuk kode kejadian pasien dan korporat).
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }
}

/// Hasil penjadwalan email admin: jumlah job baru dan jumlah penerima yang jobnya masih antre/berjalan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AdminEnqueueReport {
    /// Job baru (satu per penerima).
    pub enqueued: usize,
    /// Penerima yang sudah punya job kejadian dan entitas yang sama (KEPUTUSAN-714).
    pub duplicates: usize,
}

/// Menjadwalkan email `event` ke setiap akun `recipients` di transaksi pemanggil: tersimpan atau batal bersama
/// perubahan bisnisnya. Pemanggil menetapkan penerima (US-208 AC8: Super Admin dan Auditor aktif); pekerja memeriksanya
/// ulang saat kirim. `subject_id` = baris pemberian, dipakai di payload dan kunci deduplikasi per kejadian, entitas,
/// dan akun. Penerima ganda di `recipients` hanya menghasilkan satu job. Daftar kosong = laporan kosong, bukan galat.
pub async fn enqueue_admin(
    tx: &mut PgConnection,
    event: AdminNotificationEvent,
    recipients: &[Uuid],
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<AdminEnqueueReport, JobError> {
    let mut report = AdminEnqueueReport::default();
    for account_id in recipients {
        let payload = JobPayload::new()
            .with_code(KEY_EVENT, event.code())?
            .with_id(KEY_ACCOUNT, *account_id)?
            .with_id(KEY_SUBJECT, subject_id)?;
        let key = format!(
            "{JOB_ADMIN_EMAIL}:{}:{}:{}",
            event.code(),
            subject_id.hyphenated(),
            account_id.hyphenated()
        );
        let job = NewJob::new(
            JobType::new(JOB_ADMIN_EMAIL)?,
            payload,
            clock.now(),
            MaxAttempts::new(MAX_ATTEMPTS)?,
        )
        .dedupe_key(DedupeKey::parse(&key)?);
        match platform_jobs::enqueue(&mut *tx, &job).await? {
            EnqueueOutcome::Enqueued(_) => report.enqueued += 1,
            EnqueueOutcome::Duplicate => report.duplicates += 1,
        }
    }
    Ok(report)
}

/// Sub-peran sensitif di email; sub-peran lain = `None` (tidak pernah dijadwalkan, gagal-tertutup bila ada).
fn sensitive(role: AdminSubRole) -> Option<SensitiveSubRole> {
    match role {
        AdminSubRole::SuperAdmin => Some(SensitiveSubRole::SuperAdmin),
        AdminSubRole::Auditor => Some(SensitiveSubRole::Auditor),
        AdminSubRole::Verifier => Some(SensitiveSubRole::Verifier),
        AdminSubRole::Finance => Some(SensitiveSubRole::Finance),
        AdminSubRole::PrivacyOfficer => Some(SensitiveSubRole::PrivacyOfficer),
        AdminSubRole::CustomerService | AdminSubRole::Content => None,
    }
}

/// Blok rincian dari fakta yang dibaca saat kirim; waktu dalam WIB (zona kantor pusat dan Back Office, ADR-017).
pub(super) fn email_role_grant(f: &SensitiveGrantFacts) -> Result<RoleGrantNotice, TemplateError> {
    let role = sensitive(f.sub_role).ok_or(TemplateError::InvalidRoleGrant)?;
    let wib = UtcOffset::from_hms(7, 0, 0).map_err(|_| TemplateError::InvalidRoleGrant)?;
    let t = f.granted_at.to_offset(wib);
    let at = ScheduleTime::new(
        u16::try_from(t.year()).map_err(|_| TemplateError::InvalidRoleGrant)?,
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        ScheduleZone::Wib,
    )
    .map_err(|_| TemplateError::InvalidRoleGrant)?;
    let by = match &f.granted_by {
        None => None,
        Some(p) => Some(GrantParty::new(p.full_name.expose(), p.email.expose())?),
    };
    let to = GrantParty::new(f.granted_to.full_name.expose(), f.granted_to.email.expose())?;
    Ok(RoleGrantNotice::new(by, to, role, at))
}

/// Konfigurasi pekerja email admin: nilai sama dengan pekerja email pasien (KEPUTUSAN-715), hanya jenis
/// [`JOB_ADMIN_EMAIL`].
pub fn admin_worker_config() -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("notification_admin_worker")?,
        vec![JobType::new(JOB_ADMIN_EMAIL)?],
        1,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(30), time::Duration::minutes(30))?,
    )
}

fn fail(code: &str) -> JobOutcome {
    JobOutcome::Fail(ErrorCode::or_invalid(code))
}

fn retry(code: &str) -> JobOutcome {
    JobOutcome::Retry(ErrorCode::or_invalid(code))
}

/// Pekerja email admin Ruang Sehat. `branding.app_link` = Back Office (`NOTICE_BACKOFFICE_APP_LINK`).
pub struct AdminNotificationJobs {
    pool: PgPool,
    directory: Arc<dyn AdminRecipientDirectory>,
    sender: Arc<dyn MailSender>,
    branding: Branding,
    clock: Arc<dyn Clock>,
    config: WorkerConfig,
}

impl AdminNotificationJobs {
    /// Pekerja dengan direktori penerima admin, pengirim, dan merek email Back Office dari konfigurasi.
    pub fn new(
        pool: PgPool,
        directory: Arc<dyn AdminRecipientDirectory>,
        sender: Arc<dyn MailSender>,
        branding: Branding,
        clock: Arc<dyn Clock>,
        config: WorkerConfig,
    ) -> Self {
        Self {
            pool,
            directory,
            sender,
            branding,
            clock,
            config,
        }
    }

    /// Menjalankan satu job. Payload wajib persis kode kejadian, ID akun penerima, dan ID subjek (baris pemberian atau
    /// klaim).
    pub async fn handle(&self, job: &ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let (Some(code), Some(account_id), Some(grant_id), 3) = (
            payload.code(KEY_EVENT),
            payload.id(KEY_ACCOUNT),
            payload.id(KEY_SUBJECT),
            payload.len(),
        ) else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let Some(event) = AdminNotificationEvent::parse(code) else {
            return fail("unknown_event");
        };
        match event {
            AdminNotificationEvent::SensitiveRoleGranted => {
                self.send_role_grant(account_id, grant_id).await
            }
            AdminNotificationEvent::RefundClaimEscalated => {
                self.send_claim_escalated(account_id).await
            }
        }
    }

    /// Email eskalasi klaim refund (US-807 AC5): hanya ke akun yang SAAT INI Super Admin aktif; tanpa rincian klaim.
    async fn send_claim_escalated(&self, account_id: Uuid) -> JobOutcome {
        let to = match self.directory.super_admin_email(account_id).await {
            Ok(Some(to)) => to,
            // Bukan lagi Super Admin aktif: tidak dikirim, tidak diulang.
            Ok(None) => return fail("recipient_unavailable"),
            Err(DirectoryError) => return retry("recipient_lookup"),
        };
        let mail = render(
            &catalog::admin_refund_claim_escalated(),
            &Recipient::anonymous(),
            &self.branding,
        );
        self.deliver(&to, &mail).await
    }

    async fn deliver(
        &self,
        to: &foundation::Sensitive<String>,
        mail: &RenderedEmail,
    ) -> JobOutcome {
        match self.sender.send(to, mail).await {
            Ok(()) => JobOutcome::Succeeded,
            Err(MailError::Temporary) => retry("mail_temporary"),
            Err(MailError::Permanent) => fail("mail_rejected"),
        }
    }

    /// Email pemberian sub-peran sensitif (US-208 AC8).
    async fn send_role_grant(&self, account_id: Uuid, grant_id: Uuid) -> JobOutcome {
        let to = match self.directory.email(account_id).await {
            Ok(Some(to)) => to,
            // Bukan lagi Super Admin/Auditor aktif (dinonaktifkan, dicabut, terhapus): tidak dikirim, tidak diulang.
            Ok(None) => return fail("recipient_unavailable"),
            Err(DirectoryError) => return retry("recipient_lookup"),
        };
        let facts = match sensitive_grant_facts(&self.pool, grant_id).await {
            Ok(Some(f)) => f,
            Ok(None) => return fail("grant_unavailable"),
            Err(_) => return retry("grant_lookup"),
        };
        let Ok(block) = email_role_grant(&facts) else {
            return fail("grant_invalid");
        };
        let template: Notification = catalog::admin_sensitive_role_granted().with_role_grant(block);
        let mail = render(&template, &Recipient::anonymous(), &self.branding);
        self.deliver(&to, &mail).await
    }

    /// Satu putaran: sapu sewa habis, lalu ambil dan jalankan job jatuh tempo.
    pub async fn round(&self) -> Result<BatchReport, JobError> {
        let clock = self.clock.as_ref();
        let swept = sweep_expired(&self.pool, self.config.job_types(), clock).await?;
        if swept.failed > 0 {
            tracing::error!(jobs = swept.failed, "notification_admin_jobs_lease_expired");
        }
        run_batch(&self.pool, &self.config, clock, |job| async move {
            self.handle(&job).await
        })
        .await
    }

    /// Perulangan sampai proses berhenti; galat putaran hanya dicatat.
    pub async fn run(&self, poll_interval: Duration) {
        loop {
            match self.round().await {
                Ok(r) if r.claimed > 0 => continue,
                Ok(_) => {}
                Err(_) => tracing::warn!("notification_admin_jobs_round_failed"),
            }
            tokio::time::sleep(poll_interval).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::domain::{
        CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, NotificationEvent,
    };
    use super::*;
    use crate::modules::identity::api::GrantPartyFacts;
    use email_template::{AppLink, SupportContact};
    use foundation::Sensitive;
    use time::macros::datetime;

    fn party(name: &str, email: &str) -> GrantPartyFacts {
        GrantPartyFacts {
            full_name: Sensitive::new(name.to_string()),
            email: Sensitive::new(email.to_string()),
        }
    }

    fn facts(role: AdminSubRole, by: Option<GrantPartyFacts>) -> SensitiveGrantFacts {
        SensitiveGrantFacts {
            sub_role: role,
            // 23.30 UTC = 06.30 WIB hari berikutnya.
            granted_at: datetime!(2026-12-21 23:30 UTC),
            granted_by: by,
            granted_to: party("Budi Keuangan", "budi@example.test"),
        }
    }

    fn text(n: RoleGrantNotice) -> String {
        let branding = Branding {
            app_link: AppLink::new("https://backoffice.example.test")
                .unwrap_or_else(|_| unreachable!()),
            support: SupportContact::new("bantuan@example.test").unwrap_or_else(|_| unreachable!()),
        };
        render(
            &catalog::admin_sensitive_role_granted().with_role_grant(n),
            &Recipient::anonymous(),
            &branding,
        )
        .text
    }

    // trace: US-208 AC8 (rincian: pemberi, penerima, sub-peran, waktu dalam WIB; bootstrap = sistem)
    #[test]
    fn grant_block_shows_parties_role_and_wib_time() {
        let t = text(
            email_role_grant(&facts(
                AdminSubRole::Finance,
                Some(party("Sari Superadmin", "sari@example.test")),
            ))
            .unwrap_or_else(|_| unreachable!()),
        );
        assert!(t.contains("Diberikan oleh: Sari Superadmin (sari@example.test)"));
        assert!(t.contains("Diberikan kepada: Budi Keuangan (budi@example.test)"));
        assert!(t.contains("Sub-peran: Keuangan"));
        assert!(t.contains("Waktu: 22 Desember 2026 06.30 WIB"));
        let t = text(
            email_role_grant(&facts(AdminSubRole::SuperAdmin, None))
                .unwrap_or_else(|_| unreachable!()),
        );
        assert!(t.contains("Diberikan oleh: Sistem (bootstrap)"));
    }

    // trace: US-208 AC8 negatif (sub-peran tidak sensitif atau pihak tidak sah = tanpa email, gagal-tertutup)
    #[test]
    fn non_sensitive_roles_and_invalid_parties_are_refused() {
        for role in [AdminSubRole::CustomerService, AdminSubRole::Content] {
            assert_eq!(
                email_role_grant(&facts(role, None)).err(),
                Some(TemplateError::InvalidRoleGrant)
            );
        }
        assert_eq!(
            email_role_grant(&facts(
                AdminSubRole::Auditor,
                Some(party("", "x@example.test"))
            ))
            .err(),
            Some(TemplateError::InvalidRoleGrant)
        );
    }

    #[test]
    fn admin_codes_roundtrip_and_never_overlap_other_queues() {
        for e in AdminNotificationEvent::ALL {
            assert_eq!(AdminNotificationEvent::parse(e.code()), Some(e));
            assert_eq!(NotificationEvent::parse(e.code()), None);
            assert_eq!(CorporateNotificationEvent::parse(e.code()), None);
        }
        for e in NotificationEvent::ALL {
            assert_eq!(AdminNotificationEvent::parse(e.code()), None);
        }
        for e in CorporateNotificationEvent::ALL {
            assert_eq!(AdminNotificationEvent::parse(e.code()), None);
        }
        assert_eq!(AdminNotificationEvent::parse(""), None);
        assert_ne!(JOB_ADMIN_EMAIL, JOB_EMAIL);
        assert_ne!(JOB_ADMIN_EMAIL, JOB_CORPORATE_EMAIL);
    }
}
