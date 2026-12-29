//! Angka antrean dan keputusan modul Korporat untuk Beranda staf backoffice (CR-055, keputusan pemilik "B" Telegram
//! 2026-12-08). Dipanggil modul `identity` (perakit Beranda) lewat `corporate::api`. Hanya baca dan hanya hitungan:
//! tanpa nama, email, atau data perusahaan.
//!
//! Visibilitas per sub-peran diputuskan **di sini** dengan konstanta sub-peran yang sama dengan kebijakan rute antrean
//! atau rute keputusannya (`policy.rs`), sehingga angka antrean tidak pernah dikirim ke sub-peran yang tidak lolos
//! kebijakan rute antrean itu (`None` = tidak boleh dilihat; pemanggil tidak mengirim apa pun):
//!
//! | Angka | Sub-peran (sama dengan rute) |
//! | --- | --- |
//! | Antrean verifikasi perusahaan, keputusan verifikasi perusahaan | Verifikator (`policy::verifier`) |
//! | Antrean pemulihan akses HR (tahap Layanan Pelanggan, bagian `new` saja, dan tahap Verifikator) | Layanan Pelanggan, Verifikator (`policy::recovery_staff`) |
//! | Keputusan pemulihan akses HR (setujui, tolak, tutup penyalahgunaan) | Verifikator (`policy::verifier`) |
//! | Antrean dan keputusan persetujuan Keuangan | Keuangan, Super Admin (`policy::finance_payment_approvals`) |
//!
//! Keputusan selalu milik akun pemanggil (`Principal::account_id`), tidak pernah dari parameter permintaan.

use super::billing::staff_home as billing;
use super::error::CorporateError;
use super::policy::{FINANCE_APPROVER_ROLES, RECOVERY_STAFF_ROLES, VERIFIER_ROLES, holds_any};
use super::{recovery_staff_repo, repo};
use authz::Principal;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Jumlah persis item menunggu di satu antrean dan waktu masuk item terlama (kunci urutan daftar antreannya).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaffQueueStats {
    /// Jumlah item menunggu.
    pub waiting: i64,
    /// Waktu item terlama mulai menunggu; `None` bila antrean kosong.
    pub oldest_since: Option<OffsetDateTime>,
}

/// Antrean pemulihan akses HR per tahap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessRecoveryQueueStats {
    /// Baru atau sudah diambil: menunggu Layanan Pelanggan (ambil, verifikasi J1/J3).
    pub intake: StaffQueueStats,
    /// Hanya berstatus `new` (belum diambil Layanan Pelanggan; isi tab "Baru"), bagian dari `intake` (TD-596).
    pub fresh: StaffQueueStats,
    /// Terverifikasi: menunggu keputusan Verifikator.
    pub approval: StaffQueueStats,
}

/// Jumlah keputusan pada satu hari jendela: `day` = indeks hari sejak awal jendela (0 = hari pertama).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaffDecisionDayCount {
    /// Indeks hari sejak awal jendela.
    pub day: i32,
    /// Jumlah keputusan pada hari itu.
    pub count: i64,
}

fn db(_: sqlx::Error) -> CorporateError {
    CorporateError::Database
}

fn days(rows: impl IntoIterator<Item = (i32, i64)>) -> Vec<StaffDecisionDayCount> {
    rows.into_iter()
        .map(|(day, count)| StaffDecisionDayCount { day, count })
        .collect()
}

/// Antrean verifikasi perusahaan bawaan ("siap diverifikasi": dokumen lengkap); hanya Verifikator.
pub async fn corporate_verification_queue_stats(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Option<StaffQueueStats>, CorporateError> {
    if !holds_any(principal, VERIFIER_ROLES) {
        return Ok(None);
    }
    let r = repo::pending_ready_stats(pool).await.map_err(db)?;
    Ok(Some(StaffQueueStats {
        waiting: r.waiting,
        oldest_since: r.oldest,
    }))
}

/// Antrean pemulihan akses HR per tahap; Layanan Pelanggan atau Verifikator.
pub async fn access_recovery_queue_stats(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Option<AccessRecoveryQueueStats>, CorporateError> {
    if !holds_any(principal, RECOVERY_STAFF_ROLES) {
        return Ok(None);
    }
    let r = recovery_staff_repo::staff_queue_stats(pool)
        .await
        .map_err(db)?;
    Ok(Some(AccessRecoveryQueueStats {
        intake: StaffQueueStats {
            waiting: r.intake,
            oldest_since: r.intake_oldest,
        },
        fresh: StaffQueueStats {
            waiting: r.fresh,
            oldest_since: r.fresh_oldest,
        },
        approval: StaffQueueStats {
            waiting: r.approval,
            oldest_since: r.approval_oldest,
        },
    }))
}

/// Antrean persetujuan orang kedua Keuangan (mutasi, alokasi, pembalik); Keuangan atau Super Admin. Jumlah persis,
/// tidak dibatasi batas tampilan daftar `GET /backoffice/v1/finance-approvals`.
pub async fn finance_approval_queue_stats(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Option<StaffQueueStats>, CorporateError> {
    if !holds_any(principal, FINANCE_APPROVER_ROLES) {
        return Ok(None);
    }
    let (waiting, oldest_since) = billing::approval_queue_stats(pool).await?;
    Ok(Some(StaffQueueStats {
        waiting,
        oldest_since,
    }))
}

/// Keputusan verifikasi perusahaan oleh pemanggil pada `[from, to)`; hanya Verifikator.
pub async fn corporate_verification_decisions_per_day(
    pool: &PgPool,
    principal: &Principal,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Option<Vec<StaffDecisionDayCount>>, CorporateError> {
    if !holds_any(principal, VERIFIER_ROLES) {
        return Ok(None);
    }
    let rows = repo::verification_decisions_per_day(pool, principal.account_id(), from, to)
        .await
        .map_err(db)?;
    Ok(Some(days(rows.into_iter().map(|r| (r.day, r.n)))))
}

/// Keputusan pemulihan akses HR (setujui, tolak, tutup penyalahgunaan) oleh pemanggil pada `[from, to)`; hanya
/// Verifikator.
pub async fn access_recovery_decisions_per_day(
    pool: &PgPool,
    principal: &Principal,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Option<Vec<StaffDecisionDayCount>>, CorporateError> {
    if !holds_any(principal, VERIFIER_ROLES) {
        return Ok(None);
    }
    let rows =
        recovery_staff_repo::verifier_decisions_per_day(pool, principal.account_id(), from, to)
            .await
            .map_err(db)?;
    Ok(Some(days(rows.into_iter().map(|r| (r.day, r.n)))))
}

/// Keputusan orang kedua Keuangan (mutasi, alokasi, pembalik) oleh pemanggil pada `[from, to)`; Keuangan atau Super
/// Admin.
pub async fn finance_approval_decisions_per_day(
    pool: &PgPool,
    principal: &Principal,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Option<Vec<StaffDecisionDayCount>>, CorporateError> {
    if !holds_any(principal, FINANCE_APPROVER_ROLES) {
        return Ok(None);
    }
    let rows = billing::approver_decisions_per_day(pool, principal.account_id(), from, to).await?;
    Ok(Some(days(rows)))
}
