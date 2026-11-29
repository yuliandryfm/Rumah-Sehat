//! Antarmuka publik modul `audit_log` untuk perakitan aplikasi (US-1502, ADR-009 butir 8).
//!
//! [`AuditLogReader`] membungkus pool login `rs_audit_reader_login` (hanya `SELECT` di database audit
//! Ruang Sehat). Pool ini dipasang ke `AppState` lewat `AppState::with_audit_log`; tanpa itu endpoint Audit
//! Log menjawab `503` (gagal tertutup, bukan data kosong).

use sqlx::PgPool;
use std::fmt;

/// Pembaca database audit untuk halaman Audit Log.
#[derive(Clone)]
pub struct AuditLogReader {
    pool: PgPool,
}

impl AuditLogReader {
    /// `pool` = login `rs_audit_reader_login` ke `ruang_sehat_audit` (anggota `rs_audit_reader`, hanya SELECT).
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
    }
}

// Debug tanpa pool (menyimpan URL berkredensial).
impl fmt::Debug for AuditLogReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuditLogReader").finish_non_exhaustive()
    }
}
