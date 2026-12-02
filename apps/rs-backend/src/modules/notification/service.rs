//! Penjadwalan notifikasi di transaksi pemanggil.

use super::domain::{JOB_EMAIL, KEY_ACCOUNT, KEY_EVENT, NotificationEvent};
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
