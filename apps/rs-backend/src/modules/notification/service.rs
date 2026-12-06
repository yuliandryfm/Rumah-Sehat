//! Penjadwalan notifikasi di transaksi pemanggil.

use super::domain::{
    CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, KEY_ACCOUNT, KEY_CORPORATE_CLIENT,
    KEY_EVENT, NotificationEvent,
};
use crate::modules::corporate::api as corporate_api;
use crate::modules::identity::api as identity_api;
use foundation::{Clock, Uuid};
use platform_jobs::{
    DedupeKey, EnqueueOutcome, JobError, JobPayload, JobType, MaxAttempts, NewJob,
};
use sqlx::PgConnection;

/// Percobaan maksimal satu email (KEPUTUSAN-715, sama dengan email "sudah punya akun").
pub const MAX_ATTEMPTS: i16 = 6;

/// Menjadwalkan email `event` untuk akun `account_id` di transaksi pemanggil: tersimpan atau batal bersama perubahan
/// bisnisnya. Payload hanya kode kejadian dan ID akun; alamat dibaca saat kirim.
///
/// `subject_id` adalah entitas kejadian (misalnya pengajuan verifikasi), hanya dipakai kunci deduplikasi per kejadian,
/// entitas, dan akun penerima: pemanggilan kedua menghasilkan [`EnqueueOutcome::Duplicate`] selama job pertama masih antre atau
/// berjalan (KEPUTUSAN-714). Setelah job itu selesai, penjaga kirim ganda adalah transisi status pemanggil; panggil
/// hanya dari transisi yang benar-benar diterapkan.
pub async fn enqueue(
    tx: &mut PgConnection,
    event: NotificationEvent,
    account_id: Uuid,
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<EnqueueOutcome, JobError> {
    let payload = JobPayload::new()
        .with_code(KEY_EVENT, event.code())?
        .with_id(KEY_ACCOUNT, account_id)?;
    let key = format!(
        "{JOB_EMAIL}:{}:{}:{}",
        event.code(),
        subject_id.hyphenated(),
        account_id.hyphenated()
    );
    let job = NewJob::new(
        JobType::new(JOB_EMAIL)?,
        payload,
        clock.now(),
        MaxAttempts::new(MAX_ATTEMPTS)?,
    )
    .dedupe_key(DedupeKey::parse(&key)?);
    platform_jobs::enqueue(tx, &job).await
}

/// Hasil penjadwalan email korporat: jumlah job baru dan jumlah penerima yang jobnya masih antre/berjalan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CorporateEnqueueReport {
    /// Job baru (satu per HR penerima).
    pub enqueued: usize,
    /// Penerima yang sudah punya job kejadian dan entitas yang sama (KEPUTUSAN-714).
    pub duplicates: usize,
}

/// Galat penjadwalan email korporat (tanpa isi). Pemanggil membatalkan transaksinya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorporateEnqueueError {
    /// Daftar HR penerima tidak dapat dibaca.
    Recipients,
    /// Job tidak dapat ditulis.
    Queue,
}

/// Menjadwalkan email `event` ke setiap HR aktif perusahaan `corporate_client_id` di transaksi pemanggil
/// (KEPUTUSAN-1291): tersimpan atau batal bersama perubahan bisnisnya, sehingga Paket 5a dapat memanggilnya di
/// transaksi konfirmasi yang menerbitkan invoice. Penerima = keanggotaan aktif perusahaan (`corporate::api`) yang
/// akunnya HR `active` (`identity::api`); HR `pending_activation`, nonaktif, terhapus, dan dianonimkan tidak dijadwalkan.
/// Satu job per penerima, sehingga kegagalan sementara satu alamat dicoba ulang tanpa mengirim ulang ke penerima lain.
///
/// Payload hanya kode kejadian, ID akun, dan ID perusahaan; alamat dibaca saat kirim dan penerima diperiksa ulang
/// (masih HR aktif perusahaan itu, perusahaan Aktif). `subject_id` (mis. ID invoice) hanya untuk kunci deduplikasi per
/// kejadian, entitas, dan akun. Perusahaan tanpa HR aktif = laporan kosong, bukan galat.
pub async fn enqueue_corporate(
    tx: &mut PgConnection,
    event: CorporateNotificationEvent,
    corporate_client_id: Uuid,
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<CorporateEnqueueReport, CorporateEnqueueError> {
    let members: Vec<Uuid> = corporate_api::active_members(&mut *tx, corporate_client_id)
        .await
        .map_err(|_| CorporateEnqueueError::Recipients)?
        .into_iter()
        .map(|m| m.account_id)
        .collect();
    let recipients = identity_api::active_corporate_hr_accounts(&mut *tx, &members)
        .await
        .map_err(|_| CorporateEnqueueError::Recipients)?;
    let mut report = CorporateEnqueueReport::default();
    for account_id in recipients {
        let job = corporate_job(event, corporate_client_id, account_id, subject_id, clock)
            .map_err(|_| CorporateEnqueueError::Queue)?;
        match platform_jobs::enqueue(&mut *tx, &job)
            .await
            .map_err(|_| CorporateEnqueueError::Queue)?
        {
            EnqueueOutcome::Enqueued(_) => report.enqueued += 1,
            EnqueueOutcome::Duplicate => report.duplicates += 1,
        }
    }
    Ok(report)
}

fn corporate_job(
    event: CorporateNotificationEvent,
    corporate_client_id: Uuid,
    account_id: Uuid,
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<NewJob, JobError> {
    let payload = JobPayload::new()
        .with_code(KEY_EVENT, event.code())?
        .with_id(KEY_ACCOUNT, account_id)?
        .with_id(KEY_CORPORATE_CLIENT, corporate_client_id)?;
    let key = format!(
        "{JOB_CORPORATE_EMAIL}:{}:{}:{}",
        event.code(),
        subject_id.hyphenated(),
        account_id.hyphenated()
    );
    Ok(NewJob::new(
        JobType::new(JOB_CORPORATE_EMAIL)?,
        payload,
        clock.now(),
        MaxAttempts::new(MAX_ATTEMPTS)?,
    )
    .dedupe_key(DedupeKey::parse(&key)?))
}
