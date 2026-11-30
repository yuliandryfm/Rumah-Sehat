//! Antarmuka publik modul `audit_log` untuk perakitan aplikasi (US-1502, ADR-009 butir 8).
//!
//! [`AuditLogReader`] membungkus pool login `rs_audit_reader_login` (hanya `SELECT` di database audit
//! Ruang Sehat) dan pembatas laju per akun. Pool ini dipasang ke `AppState` lewat `AppState::with_audit_log`;
//! tanpa itu endpoint Audit Log menjawab `503` (gagal tertutup, bukan data kosong).

use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use foundation::Uuid;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Anggaran bawaan per menit: 60 permintaan per akun dan 600 seluruh akun. Angka teknis keputusan implementasi
/// (KEPUTUSAN-556), bukan angka PRD; pencarian bebas di tabel besar tidak boleh dipakai satu akun untuk
/// menghabiskan koneksi pembaca (review keamanan L-1).
pub const AUDIT_LOG_BUDGET: RateBudget = RateBudget {
    per_source: 60,
    global: 600,
};

/// Paling banyak query berjalan bersamaan per akun (review keamanan L-1): satu akun tidak dapat memegang
/// seluruh 5 koneksi pool pembaca.
pub const MAX_CONCURRENT_PER_ACCOUNT: usize = 2;

/// Jumlah baris maksimum satu ekspor CSV (US-1503, KEPUTUSAN-600). Nilai sementara, menunggu konfirmasi user:
/// PRD tidak menetapkan batas. Hasil yang lebih banyak ditolak (`422`), tidak dipotong diam-diam, supaya berkas yang
/// diserahkan ke auditor eksternal tidak pernah tampak lengkap padahal terpotong.
pub const EXPORT_MAX_ROWS: usize = 10_000;

/// Baris per query saat ekspor membaca hasil bertahap.
pub const EXPORT_PAGE_ROWS: usize = 1000;

/// Batas waktu membaca seluruh halaman satu ekspor.
pub const EXPORT_READ_DEADLINE: Duration = Duration::from_secs(8);

/// Batas waktu menulis event E-12 (satu INSERT). Pembacaan + penulisan + pembentukan berkas (di memori,
/// milidetik) tetap di bawah batas waktu proxy BFF (15 dtk): 8 + 3 = 11 dtk.
pub const EXPORT_RECORD_DEADLINE: Duration = Duration::from_secs(3);

/// Paling banyak ekspor berjalan bersamaan di seluruh akun, terpisah dari jalur daftar (KEPUTUSAN-604): ekspor
/// membaca banyak halaman berturut-turut, jadi tanpa batas ini beberapa Auditor dapat menguras 5 koneksi pool
/// pembaca dan membuat halaman Audit Log menjawab 503.
pub const MAX_CONCURRENT_EXPORTS: usize = 2;

/// Batas waktu pernyataan per sesi pembaca. Role `rs_audit_reader_login` juga membawa `statement_timeout = 30s`
/// (`db/roles/audit.sql`); nilai aplikasi ini lebih ketat dan HARUS tetap lebih kecil atau sama dengan nilai role
/// (KEPUTUSAN-557).
pub const READER_STATEMENT_TIMEOUT: &str = "10s";

/// Membuat pool pembaca database audit (dipakai `cli.rs` dan test, satu definisi): maksimum 5 koneksi (skema fisik
/// §10.3), acquire 2 dtk; per sesi transaksi baca-saja, `statement_timeout` [`READER_STATEMENT_TIMEOUT`], dan
/// `plan_cache_mode = force_custom_plan` supaya predikat opsional `($n IS NULL OR ...)` tidak memakai rencana
/// generik yang mengabaikan indeks (review DBA C1). Koneksi dibuat malas.
pub fn reader_pool(url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .idle_timeout(Duration::from_secs(600))
        .max_lifetime(Duration::from_secs(1800))
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                // Nilai dari konstanta (satu sumber), diikat sebagai parameter: SQL tetap statis.
                sqlx::query("SELECT set_config('statement_timeout', $1, false)")
                    .bind(READER_STATEMENT_TIMEOUT)
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("SET default_transaction_read_only = on")
                    .execute(&mut *conn)
                    .await?;
                sqlx::query("SET plan_cache_mode = force_custom_plan")
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_lazy(url)
}

/// Pembaca database audit untuk halaman Audit Log.
#[derive(Clone)]
pub struct AuditLogReader {
    pool: PgPool,
    limit: Arc<RateLimiter<Uuid>>,
    inflight: Arc<Mutex<HashMap<Uuid, Arc<Semaphore>>>>,
    export_max_rows: usize,
    export_page_rows: usize,
    export_slots: Arc<Semaphore>,
}

impl AuditLogReader {
    /// `pool` = login `rs_audit_reader_login` ke `ruang_sehat_audit` (anggota `rs_audit_reader`, hanya SELECT),
    /// anggaran bawaan [`AUDIT_LOG_BUDGET`].
    pub fn new(pool: PgPool) -> Self {
        Self::with_budget(pool, AUDIT_LOG_BUDGET)
    }

    /// Seperti [`AuditLogReader::new`] dengan anggaran laju sendiri (test).
    pub fn with_budget(pool: PgPool, budget: RateBudget) -> Self {
        Self {
            pool,
            limit: Arc::new(RateLimiter::new(budget)),
            inflight: Arc::new(Mutex::new(HashMap::new())),
            export_max_rows: EXPORT_MAX_ROWS,
            export_page_rows: EXPORT_PAGE_ROWS,
            export_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_EXPORTS)),
        }
    }

    /// Mengganti batas baris ekspor (bawaan [`EXPORT_MAX_ROWS`]); untuk test.
    #[must_use]
    pub fn with_export_max_rows(mut self, rows: usize) -> Self {
        self.export_max_rows = rows;
        self
    }

    /// Mengganti jumlah baris per query ekspor (bawaan [`EXPORT_PAGE_ROWS`]); untuk test lintas halaman.
    #[must_use]
    pub fn with_export_page_rows(mut self, rows: usize) -> Self {
        self.export_page_rows = rows.max(1);
        self
    }

    pub(super) fn export_max_rows(&self) -> usize {
        self.export_max_rows
    }

    pub(super) fn export_page_rows(&self) -> usize {
        self.export_page_rows
    }

    /// Izin ekspor global ([`MAX_CONCURRENT_EXPORTS`]); `None` bila penuh (jawaban `429`).
    pub(super) fn acquire_export(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.export_slots).try_acquire_owned().ok()
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Izin menjalankan satu query untuk `account`: paling banyak [`MAX_CONCURRENT_PER_ACCOUNT`] sekaligus;
    /// `None` bila sudah penuh (jawaban `429`). Izin dilepas saat dijatuhkan.
    pub(super) fn acquire(&self, account: Uuid) -> Option<OwnedSemaphorePermit> {
        let sem = {
            let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            // Entri tanpa query berjalan dibuang saat peta membesar, supaya memori tetap terbatas.
            if map.len() > 1024 {
                map.retain(|_, s| Arc::strong_count(s) > 1);
            }
            Arc::clone(
                map.entry(account)
                    .or_insert_with(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PER_ACCOUNT))),
            )
        };
        sem.try_acquire_owned().ok()
    }

    /// Pemeriksaan laju per akun; `Limited` menghasilkan `429`.
    pub(super) fn check(&self, account: Uuid) -> Verdict {
        self.limit.check(account)
    }
}

// Debug tanpa pool (menyimpan URL berkredensial).
impl fmt::Debug for AuditLogReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuditLogReader").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1503 (review keamanan L-1: ekspor global dibatasi, terpisah dari jalur daftar)
    #[tokio::test]
    async fn at_most_two_exports_run_at_once_across_accounts() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://uji:uji@127.0.0.1:9/uji")
            .expect("lazy pool");
        let r = AuditLogReader::new(pool);
        let (a, b) = (r.acquire_export(), r.acquire_export());
        assert!(a.is_some() && b.is_some());
        assert!(r.acquire_export().is_none(), "izin ketiga ditolak");
        drop(a);
        assert!(r.acquire_export().is_some(), "izin kembali setelah dilepas");
    }

    // trace: US-1502 (review keamanan L-1: paling banyak 2 query bersamaan per akun)
    #[tokio::test]
    async fn at_most_two_queries_run_per_account() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://uji:uji@127.0.0.1:9/uji")
            .expect("lazy pool");
        let r = AuditLogReader::new(pool);
        let (a, b) = (foundation::new_id(), foundation::new_id());
        let p1 = r.acquire(a);
        let p2 = r.acquire(a);
        assert!(p1.is_some() && p2.is_some());
        assert!(r.acquire(a).is_none(), "izin ketiga ditolak");
        assert!(r.acquire(b).is_some(), "akun lain tidak terdampak");
        drop(p1);
        assert!(r.acquire(a).is_some(), "izin kembali setelah dilepas");
    }
}
