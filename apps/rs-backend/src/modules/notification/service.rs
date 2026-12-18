//! Penjadwalan notifikasi di transaksi pemanggil.

use super::domain::{
    CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, KEY_ACCOUNT, KEY_CORPORATE_CLIENT,
    KEY_EVENT, KEY_SUBJECT, NotificationEvent,
};
use super::repo::{self, NewInApp};
use crate::modules::corporate::api as corporate_api;
use crate::modules::identity::api as identity_api;
use foundation::{Clock, Uuid, new_id};
use platform_jobs::{
    DedupeKey, EnqueueOutcome, JobError, JobPayload, JobType, MaxAttempts, NewJob,
};
use sqlx::PgConnection;

/// Percobaan maksimal satu email (KEPUTUSAN-715, sama dengan email "sudah punya akun").
pub const MAX_ATTEMPTS: i16 = 6;

/// Menjadwalkan email `event` untuk akun `account_id` di transaksi pemanggil: tersimpan atau batal bersama perubahan
/// bisnisnya. Payload hanya kode kejadian dan ID akun; alamat dibaca saat kirim. Kejadian yang isinya dibaca saat kirim
/// (pembayaran berhasil: bukti bayar, US-804 AC1) juga membawa ID entitasnya, tidak pernah nilainya.
///
/// `subject_id` adalah entitas kejadian (misalnya pengajuan verifikasi), dipakai kunci deduplikasi per kejadian,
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
    let mut payload = JobPayload::new()
        .with_code(KEY_EVENT, event.code())?
        .with_id(KEY_ACCOUNT, account_id)?;
    if event.carries_subject() {
        payload = payload.with_id(KEY_SUBJECT, subject_id)?;
    }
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

/// Galat pemberitahuan pasien (tanpa isi). Pemanggil membatalkan transaksinya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyError {
    /// Job email tidak dapat ditulis.
    Queue,
    /// Notifikasi di dalam aplikasi tidak dapat ditulis.
    Store,
}

/// Memberi tahu pasien akun `account_id` atas `event` di transaksi pemanggil, lewat setiap kanal matriks EP-10
/// kejadian itu (US-1001 AC1): email dijadwalkan lewat [`enqueue`], notifikasi di dalam aplikasi disimpan langsung
/// di kotak notifikasi (tersedia saat transaksi pemanggil commit, NFR-PERF-05). Kanal ditulis terpisah: kegagalan
/// kirim email kemudian tidak menghapus notifikasi di dalam aplikasi (AC3).
///
/// `subject_id` = entitas kejadian (pengajuan verifikasi, tiket keluhan): kunci deduplikasi email dan tujuan ketuk
/// notifikasi (`target_type` dari kejadian). Isi hanya kode kejadian, tanpa data kesehatan atau teks bebas (AB-73).
/// Panggil hanya dari transisi yang benar-benar diterapkan; notifikasi di dalam aplikasi tidak dideduplikasi.
pub async fn notify_patient(
    tx: &mut PgConnection,
    event: NotificationEvent,
    account_id: Uuid,
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<(), NotifyError> {
    if event.sends_email() {
        enqueue(&mut *tx, event, account_id, subject_id, clock)
            .await
            .map_err(|_| NotifyError::Queue)?;
    }
    if event.shows_in_app() {
        repo::insert_in_app(
            &mut *tx,
            &NewInApp {
                id: new_id(),
                created_at: clock.now(),
                recipient_account_id: account_id,
                event_type: event.code(),
                template_code: event.code(),
                target_type: event.target_type(),
                target_id: subject_id,
            },
        )
        .await
        .map_err(|_| NotifyError::Store)?;
    }
    Ok(())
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
/// (masih HR aktif perusahaan itu, perusahaan Aktif). `subject_id` (mis. ID invoice) untuk kunci deduplikasi per
/// kejadian, entitas, dan akun; kejadian yang isinya dibaca saat kirim (jadwal pertama, KEPUTUSAN-1809) juga membawanya
/// di payload, tidak pernah nilainya. Perusahaan tanpa HR aktif = laporan kosong, bukan galat.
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
    let mut payload = JobPayload::new()
        .with_code(KEY_EVENT, event.code())?
        .with_id(KEY_ACCOUNT, account_id)?
        .with_id(KEY_CORPORATE_CLIENT, corporate_client_id)?;
    if event.carries_subject() {
        payload = payload.with_id(KEY_SUBJECT, subject_id)?;
    }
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
