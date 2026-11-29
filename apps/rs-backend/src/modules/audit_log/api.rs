//! Antarmuka publik modul `audit_log` untuk perakitan aplikasi (US-1502, ADR-009 butir 8).
//!
//! [`AuditLogReader`] membungkus pool login `rs_audit_reader_login` (hanya `SELECT` di database audit
//! Ruang Sehat) dan pembatas laju per akun. Pool ini dipasang ke `AppState` lewat `AppState::with_audit_log`;
//! tanpa itu endpoint Audit Log menjawab `503` (gagal tertutup, bukan data kosong).

use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use foundation::Uuid;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// Anggaran bawaan per menit: 60 permintaan per akun dan 600 seluruh akun. Angka teknis keputusan implementasi
/// (KEPUTUSAN-556), bukan angka PRD; pencarian bebas di tabel besar tidak boleh dipakai satu akun untuk
/// menghabiskan koneksi pembaca (review keamanan L-1).
pub const AUDIT_LOG_BUDGET: RateBudget = RateBudget {
    per_source: 60,
    global: 600,
};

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
                sqlx::query("SET statement_timeout = '10s'")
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
        }
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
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
