//! Resolver akun dan penolakan sesi seketika (F1-T33, ADR-011 butir 8, KU-10, US-103 AC5, RT-18).
//!
//! Sumber kebenaran adalah PostgreSQL; Valkey hanya cache. Aturan per jalur:
//!
//! **Akun** (`authz::PrincipalResolver`): Valkey `GET` → kena: dipakai; tidak ada: baca PostgreSQL lalu
//! `SET NX` ber-TTL pendek; Valkey gagal atau habis waktu: baca PostgreSQL (RT-18 mitigasi 2). Penulis
//! status (penonaktifan, perubahan peran) memanggil [`AccountDirectory::refresh_account`] setelah commit,
//! yang **menimpa** entri (bukan menghapus), sehingga pembaca yang membaca data lama sebelum commit tidak
//! dapat menulis ulang nilai lama (`SET NX` pembaca kalah). Bila penyegaran gagal, entri lama paling lama
//! hidup selama TTL; pemanggil wajib mencoba ulang lewat job dan memicu peringatan (ADR-011 butir 8).
//!
//! **Sesi dicabut** (`authz::SessionGuard`): pencabutan dicatat di `session_revocation` (transaksi
//! pemanggil) lalu disalin ke Valkey setelah commit. Pemeriksaan membaca `MGET [penanda, sid]` dalam satu
//! putaran: penanda ada → hasil Valkey dipakai; penanda tidak ada (isi Valkey hilang, misalnya restart
//! tanpa persistensi) → PostgreSQL, dan salinan dibangun ulang di latar belakang; Valkey gagal →
//! PostgreSQL. Penyalinan satu pencabutan yang gagal: (1) sid disimpan di daftar tunggu proses ini, yang
//! diperiksa sebelum Valkey (proses ini langsung menolak); (2) penghitung kegagalan dinaikkan dan penanda
//! dihapus (memaksa jalur PostgreSQL di semua proses); (3) penyalinan dicoba ulang di latar belakang
//! sampai berhasil atau pencabutan berakhir; galat dilaporkan ke pemanggil (ADR-011 butir 8: dicoba
//! ulang dan memicu peringatan). Pembangunan ulang hanya memasang penanda bila penghitung tidak berubah
//! sejak snapshot PostgreSQL. Sisa risiko: bila Valkey kembali terjangkau sebelum langkah (2) maupun
//! percobaan ulang berhasil, proses API **lain** dapat meloloskan sesi itu sampai percobaan ulang
//! berikutnya (jeda maksimal [`PUBLISH_RETRY_MAX_DELAY`]); batas atasnya umur token akses.
//! PostgreSQL gagal di jalur cadangan = permintaan ditolak `503` (gagal-tertutup).

use super::cache::{
    REVOCATIONS_EPOCH, REVOCATIONS_LOADED, account_key, decode_account, encode_account,
    revoked_session_key,
};
use super::error::IdentityError;
use super::repo;
use authn::{AuthContext, Realm};
use authz::{
    AccountRecord, AccountStatus, AccountType, AdminApp, AdminSubRole, PrincipalResolver,
    ResolveError, ResolveFuture, RevocationFuture, SessionGuard,
};
use foundation::{Clock, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time::OffsetDateTime;
use valkey::Valkey;

/// Bawaan TTL entri akun di Valkey (detik). Usulan teknis F1-T33: ADR-011 butir 8 hanya menyebut "TTL
/// pendek"; 30 detik membatasi umur entri lama bila penyegaran oleh penulis status gagal.
pub const DEFAULT_ACCOUNT_CACHE_TTL_SECONDS: u64 = 30;

/// Jeda awal percobaan ulang penyalinan pencabutan ke Valkey.
pub const PUBLISH_RETRY_MIN_DELAY: Duration = Duration::from_millis(200);
/// Jeda maksimal percobaan ulang penyalinan pencabutan ke Valkey.
pub const PUBLISH_RETRY_MAX_DELAY: Duration = Duration::from_secs(2);

/// Pencabutan yang gagal disalin ke Valkey: sid → batas berlaku.
type Pending = Arc<Mutex<HashMap<String, OffsetDateTime>>>;

fn pending_lock(p: &Pending) -> std::sync::MutexGuard<'_, HashMap<String, OffsetDateTime>> {
    p.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Alasan pencabutan (`ck_session_revocation_reason_code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationReason {
    /// Pengguna keluar (US-103 AC5).
    Logout,
    /// Sesi diakhiri admin.
    AdminRevoke,
    /// Akun dinonaktifkan (KU-10).
    AccountDeactivated,
    /// Peran berubah (US-1302 AC4).
    RoleChanged,
    /// Faktor WhatsApp HR direset worker pemulihan akses; sesi Keycloak akun itu dicabut sebelum logout
    /// (A32-T14, KEPUTUSAN-1023).
    FactorReset,
    /// Email pasien diganti worker IdP sesudah tautan ubah email ditukar; sesi Keycloak lain akun itu dicabut sebelum
    /// `DELETE sessions/{id}` (US-105 AC4d, KEPUTUSAN-198 butir 3; ADR-030 amandemen 2026-12-07).
    EmailChanged,
    /// Sesi diakhiri pemilik akun dari layar sesi aktif (US-110 bagian pasien; ADR-030 amandemen 2026-12-13).
    UserRevoke,
}

impl RevocationReason {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Logout => "logout",
            Self::AdminRevoke => "admin_revoke",
            Self::AccountDeactivated => "account_deactivated",
            Self::RoleChanged => "role_changed",
            Self::FactorReset => "factor_reset",
            Self::EmailChanged => "email_changed",
            Self::UserRevoke => "user_revoke",
        }
    }
}

/// Pencabutan yang sudah tercatat di database dan menunggu disalin ke Valkey setelah commit.
#[derive(Debug, Clone)]
pub struct RecordedRevocation {
    idp_session_id: String,
    expires_at: OffsetDateTime,
}

/// Resolver akun dan penjaga sesi untuk middleware penegak `authz`.
pub struct AccountDirectory {
    pool: PgPool,
    valkey: Valkey,
    clock: Arc<dyn Clock>,
    account_ttl: Duration,
    rebuilding: Arc<AtomicBool>,
    pending: Pending,
}

fn parse_row(row: repo::AccountRow) -> Option<AccountRecord> {
    let account_type = AccountType::parse(&row.account_type)?;
    let status = AccountStatus::parse(&row.status)?;
    // Sub-peran tidak dikenal diabaikan (tidak memberi hak), sama dengan AdminSubRole::parse.
    let sub_roles = row
        .sub_roles
        .iter()
        .filter_map(|r| AdminSubRole::parse(r))
        .collect();
    // Aplikasi tidak dikenal juga diabaikan (CR-063, AdminApp::parse).
    let admin_apps = row
        .admin_apps
        .iter()
        .filter_map(|a| AdminApp::parse(a))
        .collect();
    Some(AccountRecord {
        account_id: row.id,
        account_type,
        status,
        sub_roles,
        admin_apps,
    })
}

fn remaining(until: OffsetDateTime, now: OffsetDateTime) -> Option<Duration> {
    let d = until - now;
    if d.is_positive() {
        Duration::try_from(d).ok()
    } else {
        None
    }
}

impl AccountDirectory {
    /// `account_ttl` = umur entri akun di Valkey.
    pub fn new(pool: PgPool, valkey: Valkey, clock: Arc<dyn Clock>, account_ttl: Duration) -> Self {
        Self {
            pool,
            valkey,
            clock,
            account_ttl,
            rebuilding: Arc::new(AtomicBool::new(false)),
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn account_from_db(
        &self,
        realm: Realm,
        subject: &str,
    ) -> Result<Option<AccountRecord>, IdentityError> {
        let row = repo::account_by_subject(&self.pool, realm.as_str(), subject)
            .await
            .map_err(|_| IdentityError::Database)?;
        Ok(match row {
            None => None,
            Some(row) => {
                let parsed = parse_row(row);
                if parsed.is_none() {
                    tracing::error!(realm = realm.as_str(), "account_row_unparseable");
                }
                parsed
            }
        })
    }

    async fn resolve_cached(
        &self,
        ctx: &AuthContext,
    ) -> Result<Option<AccountRecord>, ResolveError> {
        let key = account_key(ctx.realm(), ctx.subject());
        let mut overwrite = false;
        match self.valkey.get(&key).await {
            Ok(Some(bytes)) => {
                if let Some(rec) = decode_account(&bytes) {
                    return Ok(Some(rec));
                }
                tracing::warn!("account_cache_value_invalid");
                overwrite = true;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(
                    error_kind = e.code(),
                    "valkey_unavailable_account_db_fallback"
                );
            }
        }
        let rec = self
            .account_from_db(ctx.realm(), ctx.subject())
            .await
            .map_err(|_| ResolveError)?;
        if let Some(r) = &rec {
            let value = encode_account(r);
            // Nilai rusak ditimpa; selain itu SET NX supaya nilai lama tidak menimpa penyegaran penulis.
            let filled = if overwrite {
                self.valkey.set(&key, &value, self.account_ttl).await
            } else {
                self.valkey
                    .set_if_absent(&key, &value, self.account_ttl)
                    .await
                    .map(|_| ())
            };
            if let Err(e) = filled {
                tracing::warn!(error_kind = e.code(), "account_cache_fill_failed");
            }
        }
        Ok(rec)
    }

    /// Akun langsung dari PostgreSQL tanpa cache, untuk aksi berisiko (ekspor, refund, perubahan peran,
    /// akses dokumen identitas; ADR-011 butir 8, M-13).
    pub async fn resolve_fresh(
        &self,
        ctx: &AuthContext,
    ) -> Result<Option<AccountRecord>, IdentityError> {
        self.account_from_db(ctx.realm(), ctx.subject()).await
    }

    /// Menyegarkan entri akun di Valkey dari PostgreSQL setelah status atau peran berubah (dipanggil
    /// penulis status **setelah commit**). Akun tidak ada lagi = entri dihapus. Galat = pemanggil mencoba
    /// ulang lewat job dan memicu peringatan (ADR-011 butir 8).
    pub async fn refresh_account(&self, realm: Realm, subject: &str) -> Result<(), IdentityError> {
        let key = account_key(realm, subject);
        let result = match self.account_from_db(realm, subject).await? {
            Some(rec) => {
                self.valkey
                    .set(&key, &encode_account(&rec), self.account_ttl)
                    .await
            }
            None => self.valkey.delete(&key).await,
        };
        result.map_err(|e| {
            tracing::error!(error_kind = e.code(), "account_cache_refresh_failed");
            IdentityError::CacheUnavailable
        })
    }

    /// TD-196 (KEPUTUSAN-853): penyegaran entri akun setelah **aktivasi** pertama commit (pengambil event
    /// Keycloak). Berbeda dari [`Self::refresh_account`], nilai dari PostgreSQL hanya ditulis bila entri tidak
    /// ada atau masih salinan `pending_activation` dari akun yang sama; entri lain (misalnya `inactive` dari
    /// penonaktifan yang commit sesudah pembacaan ini) tidak pernah ditimpa, sehingga dua penulis "baca lalu
    /// `SET`" tidak dapat menghidupkan kembali status aktif. Akun tidak ada lagi = entri dihapus. `true` bila
    /// entri ditulis.
    pub async fn refresh_activated_account(
        &self,
        realm: Realm,
        subject: &str,
    ) -> Result<bool, IdentityError> {
        let key = account_key(realm, subject);
        let result = match self.account_from_db(realm, subject).await? {
            Some(rec) => {
                let pending = AccountRecord {
                    status: AccountStatus::PendingActivation,
                    ..rec.clone()
                };
                self.valkey
                    .set_if_absent_or_equal(
                        &key,
                        &encode_account(&rec),
                        self.account_ttl,
                        &encode_account(&pending),
                    )
                    .await
            }
            None => self.valkey.delete(&key).await.map(|()| true),
        };
        result.map_err(|e| {
            tracing::error!(error_kind = e.code(), "account_cache_refresh_failed");
            IdentityError::CacheUnavailable
        })
    }

    async fn revoked_in_db(&self, sid: &str) -> Result<bool, ResolveError> {
        repo::is_revoked(&self.pool, sid, self.clock.now())
            .await
            .map_err(|_| ResolveError)
    }

    async fn check_revoked(&self, ctx: &AuthContext) -> Result<bool, ResolveError> {
        let Some(sid) = ctx.session_id().filter(|s| !s.is_empty()) else {
            // Realm akun manusia wajib membawa `sid` (authn); tanpa itu sesi tidak dapat diperiksa.
            return Ok(true);
        };
        if self.pending_contains(sid) {
            return Ok(true);
        }
        let key = revoked_session_key(sid);
        match self.valkey.get_many(&[REVOCATIONS_LOADED, &key]).await {
            Ok(values) => match values.as_slice() {
                [Some(_), entry] => return Ok(entry.is_some()),
                _ => {
                    tracing::warn!("revocation_cache_not_loaded_db_fallback");
                    self.spawn_rebuild();
                }
            },
            Err(e) => {
                tracing::warn!(
                    error_kind = e.code(),
                    "valkey_unavailable_revocation_db_fallback"
                );
            }
        }
        self.revoked_in_db(sid).await
    }

    fn pending_contains(&self, sid: &str) -> bool {
        let now = self.clock.now();
        let mut pending = pending_lock(&self.pending);
        pending.retain(|_, until| *until > now);
        pending.contains_key(sid)
    }

    fn spawn_rebuild(&self) {
        if self
            .rebuilding
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let pool = self.pool.clone();
        let valkey = self.valkey.clone();
        let clock = Arc::clone(&self.clock);
        let flag = Arc::clone(&self.rebuilding);
        tokio::spawn(async move {
            if let Err(e) = rebuild(&pool, &valkey, clock.as_ref()).await {
                tracing::warn!(error_kind = e.code(), "revocation_cache_rebuild_failed");
            }
            flag.store(false, Ordering::Release);
        });
    }

    /// Menyalin semua pencabutan aktif dari PostgreSQL ke Valkey lalu memasang penanda (saat start atau
    /// setelah isi Valkey hilang). Mengembalikan jumlah pencabutan yang disalin.
    pub async fn rebuild_revocation_cache(&self) -> Result<usize, IdentityError> {
        rebuild(&self.pool, &self.valkey, self.clock.as_ref()).await
    }

    /// Mencatat pencabutan sesi `idp_session_id` milik `account_id` di transaksi pemanggil (KEPUTUSAN-114;
    /// pemanggil dapat menjalankannya di `audit::in_audited_tx` bersama event E-03/E-10). Setelah commit,
    /// pemanggil wajib memanggil [`AccountDirectory::publish_revocation`]. `expires_at` = saat token akses
    /// terakhir sesi itu pasti kedaluwarsa (DD A1.4); harus setelah sekarang.
    pub async fn record_revocation(
        &self,
        conn: &mut PgConnection,
        account_id: Uuid,
        idp_session_id: &str,
        reason: RevocationReason,
        expires_at: OffsetDateTime,
    ) -> Result<RecordedRevocation, IdentityError> {
        record_revocation_in_tx(
            conn,
            account_id,
            idp_session_id,
            reason,
            expires_at,
            self.clock.now(),
        )
        .await
    }

    /// Menyalin pencabutan yang sudah di-commit ke Valkey. Gagal → penanda salinan lengkap dihapus supaya
    /// semua pemeriksaan membaca PostgreSQL sampai salinan dibangun ulang; galat dikembalikan supaya
    /// pemanggil mencoba ulang lewat job dan memicu peringatan.
    pub async fn publish_revocation(&self, rec: &RecordedRevocation) -> Result<(), IdentityError> {
        let Some(ttl) = remaining(rec.expires_at, self.clock.now()) else {
            return Ok(());
        };
        let key = revoked_session_key(&rec.idp_session_id);
        match self.valkey.set(&key, b"1", ttl).await {
            Ok(()) => Ok(()),
            Err(e) => {
                tracing::error!(error_kind = e.code(), "revocation_cache_publish_failed");
                pending_lock(&self.pending).insert(rec.idp_session_id.clone(), rec.expires_at);
                if let Err(e2) = self.valkey.incr(REVOCATIONS_EPOCH).await {
                    tracing::error!(error_kind = e2.code(), "revocation_cache_epoch_bump_failed");
                }
                if let Err(e2) = self.valkey.delete(REVOCATIONS_LOADED).await {
                    tracing::error!(
                        error_kind = e2.code(),
                        "revocation_cache_marker_clear_failed"
                    );
                }
                self.spawn_publish_retry(rec.clone());
                Err(IdentityError::CacheUnavailable)
            }
        }
    }

    fn spawn_publish_retry(&self, rec: RecordedRevocation) {
        let valkey = self.valkey.clone();
        let clock = Arc::clone(&self.clock);
        let pending = Arc::clone(&self.pending);
        tokio::spawn(async move {
            let key = revoked_session_key(&rec.idp_session_id);
            let mut delay = PUBLISH_RETRY_MIN_DELAY;
            loop {
                tokio::time::sleep(delay).await;
                let Some(ttl) = remaining(rec.expires_at, clock.now()) else {
                    break;
                };
                if valkey.set(&key, b"1", ttl).await.is_ok() {
                    tracing::info!("revocation_cache_publish_retried");
                    break;
                }
                delay = (delay * 2).min(PUBLISH_RETRY_MAX_DELAY);
            }
            pending_lock(&pending).remove(&rec.idp_session_id);
        });
    }

    /// Menghapus baris pencabutan yang sudah lewat (DD A1.4; dijalankan job berkala).
    pub async fn purge_expired_revocations(&self) -> Result<u64, IdentityError> {
        repo::purge_expired(&self.pool, self.clock.now())
            .await
            .map_err(|_| IdentityError::Database)
    }
}

/// Inti [`AccountDirectory::record_revocation`] tanpa Valkey, untuk penulis di modul ini yang memegang
/// transaksi sendiri (pengambil event Keycloak, TD-27). `now` = jam server aplikasi.
pub(super) async fn record_revocation_in_tx(
    conn: &mut PgConnection,
    account_id: Uuid,
    idp_session_id: &str,
    reason: RevocationReason,
    expires_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<RecordedRevocation, IdentityError> {
    if idp_session_id.is_empty() || expires_at <= now {
        return Err(IdentityError::InvalidRevocation);
    }
    let effective = repo::insert_revocation(
        conn,
        new_id(),
        account_id,
        idp_session_id,
        reason.as_str(),
        expires_at,
    )
    .await
    .map_err(|_| IdentityError::Database)?;
    Ok(RecordedRevocation {
        idp_session_id: idp_session_id.to_string(),
        expires_at: effective,
    })
}

/// Umur pencabutan sesi yang diakhiri pemiliknya dari layar sesi aktif (US-110): sama dengan `ssoSessionMaxLifespan`
/// realm `pasien` (7.776.000 detik = 90 hari, `infra/keycloak/realms/pasien.json`), sehingga sesi itu tetap ditolak API
/// walaupun `DELETE sessions/{id}` di Keycloak tertunda atau gagal dan token penyegarnya masih dapat mencetak token
/// akses baru dengan `sid` yang sama (ADR-030 amandemen 2026-12-13).
pub const USER_REVOCATION_TTL: time::Duration = time::Duration::days(90);

/// Umur pencabutan per alasan: [`USER_REVOCATION_TTL`] untuk `user_revoke` (layar sesi aktif), selain itu
/// `LOGOUT_REVOCATION_TTL` (360 detik; sesi diakhiri di Keycloak sesudahnya).
pub(super) fn revocation_ttl(reason: RevocationReason) -> time::Duration {
    match reason {
        RevocationReason::UserRevoke => USER_REVOCATION_TTL,
        _ => super::jobs::LOGOUT_REVOCATION_TTL,
    }
}

/// Pencabutan setiap sesi Keycloak `sessions` milik `account_id` oleh worker IdP sebelum sesi itu diakhiri di Keycloak:
/// sesudah PUT reset faktor WhatsApp, SEBELUM logout (rancangan A32-T14 §2.5 langkah 5, KEPUTUSAN-1023, review keamanan
/// S-4; alasan `factor_reset`), atau sesudah PUT ubah email pasien, SEBELUM `DELETE sessions/{id}` (F1-T57; alasan
/// `email_changed`), atau sesi yang diakhiri pemiliknya (US-110; alasan `user_revoke`). Berlaku sampai
/// `now + revocation_ttl(reason)` (360 detik; 90 hari untuk `user_revoke`), satu transaksi singkat sendiri (tanpa HTTP di dalamnya, KEPUTUSAN-125).
/// Sesi yang sudah dicabut tetap memakai batas berlaku efektif dari `insert_revocation`. Pemanggil (worker IdP)
/// menyalin hasilnya ke Valkey dengan [`AccountDirectory::publish_revocation`] sesudah commit.
pub(super) async fn record_worker_revocations(
    pool: &PgPool,
    account_id: Uuid,
    sessions: &[String],
    reason: RevocationReason,
    clock: &dyn Clock,
) -> Result<Vec<RecordedRevocation>, IdentityError> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let now = clock.now();
    let expires_at = now + revocation_ttl(reason);
    let mut tx = pool.begin().await.map_err(|_| IdentityError::Database)?;
    let mut out = Vec::with_capacity(sessions.len());
    for sid in sessions {
        out.push(record_revocation_in_tx(&mut tx, account_id, sid, reason, expires_at, now).await?);
    }
    tx.commit().await.map_err(|_| IdentityError::Database)?;
    Ok(out)
}

async fn rebuild(
    pool: &PgPool,
    valkey: &Valkey,
    clock: &dyn Clock,
) -> Result<usize, IdentityError> {
    let epoch = valkey
        .get(REVOCATIONS_EPOCH)
        .await
        .map_err(|_| IdentityError::CacheUnavailable)?;
    let now = clock.now();
    let rows = repo::active_revocations(pool, now)
        .await
        .map_err(|_| IdentityError::Database)?;
    let items: Vec<(String, Vec<u8>, Duration)> = rows
        .iter()
        .filter_map(|r| {
            remaining(r.expires_at, now)
                .map(|ttl| (revoked_session_key(&r.idp_session_id), b"1".to_vec(), ttl))
        })
        .collect();
    let n = items.len();
    // Batch supaya satu pipeline tidak terlalu besar.
    for chunk in items.chunks(500) {
        valkey
            .set_many(chunk)
            .await
            .map_err(|_| IdentityError::CacheUnavailable)?;
    }
    let marked = valkey
        .set_persistent_if_unchanged(
            REVOCATIONS_LOADED,
            b"1",
            REVOCATIONS_EPOCH,
            epoch.as_deref(),
        )
        .await
        .map_err(|_| IdentityError::CacheUnavailable)?;
    if !marked {
        // Ada pencabutan yang gagal disalin selama pembangunan ulang: penanda tidak dipasang, pemeriksaan
        // tetap lewat PostgreSQL dan pembangunan ulang berikutnya mengambil snapshot baru.
        tracing::warn!("revocation_cache_rebuild_superseded");
        return Err(IdentityError::CacheUnavailable);
    }
    tracing::info!(count = n, "revocation_cache_rebuilt");
    Ok(n)
}

impl PrincipalResolver for AccountDirectory {
    fn resolve<'a>(&'a self, ctx: &'a AuthContext) -> ResolveFuture<'a> {
        Box::pin(self.resolve_cached(ctx))
    }
}

impl SessionGuard for AccountDirectory {
    fn is_revoked<'a>(&'a self, ctx: &'a AuthContext) -> RevocationFuture<'a> {
        Box::pin(self.check_revoked(ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::{RevocationReason, USER_REVOCATION_TTL, revocation_ttl};

    fn pasien_realm() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../infra/keycloak/realms/pasien.json"
        );
        let text = std::fs::read_to_string(path).expect("infra/keycloak/realms/pasien.json");
        serde_json::from_str(&text).expect("JSON realm pasien")
    }

    /// Review DBA US-110: pencabutan `user_revoke` wajib hidup selama sesi Keycloak realm pasien masih bisa diperbarui,
    /// agar sesi yang gagal di-`DELETE` worker tidak hidup lagi lewat refresh token. Token offline (tanpa batas umur
    /// bawaan) tidak boleh tersedia di realm pasien.
    #[test]
    fn user_revocation_outlives_every_pasien_session() {
        let realm = pasien_realm();
        let max = realm["ssoSessionMaxLifespan"]
            .as_i64()
            .expect("ssoSessionMaxLifespan");
        assert!(max > 0);
        assert!(
            max <= USER_REVOCATION_TTL.whole_seconds(),
            "ssoSessionMaxLifespan {max} > USER_REVOCATION_TTL"
        );
        assert_eq!(
            revocation_ttl(RevocationReason::UserRevoke),
            USER_REVOCATION_TTL
        );
        assert!(
            !realm.to_string().contains("offline_access"),
            "realm pasien tidak boleh memberi token offline"
        );
    }

    fn admin_realm() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../infra/keycloak/realms/admin.json"
        );
        let text = std::fs::read_to_string(path).expect("infra/keycloak/realms/admin.json");
        serde_json::from_str(&text).expect("JSON realm admin")
    }

    /// Pelanggaran syarat "pencabutan `user_revoke` hidup lebih lama dari sesi Keycloak mana pun di realm ini" (review
    /// DBA US-110, TD-1964). Kosong = lulus. Syarat:
    /// - `ssoSessionMaxLifespan` > 0 dan <= [`USER_REVOCATION_TTL`];
    /// - bila `rememberMe` aktif, `ssoSessionMaxLifespanRememberMe` diset eksplisit > 0 dan <= [`USER_REVOCATION_TTL`];
    /// - setiap klien yang dapat dipakai login (alur standar, implisit, atau direct grant yang diaktifkan eksplisit, dan
    ///   tidak `enabled: false`) tidak dapat meminta cakupan `offline_access` (token offline tidak dibatasi umur sesi);
    /// - klien bawaan yang menurut Keycloak dapat dipakai login tanpa diset (`account-console` alur standar, `admin-cli`
    ///   direct grant) dimatikan eksplisit.
    fn revocation_outlives_violations(realm: &serde_json::Value) -> Vec<String> {
        let ttl = USER_REVOCATION_TTL.whole_seconds();
        let mut v = Vec::new();
        let within = |key: &str| realm[key].as_i64().is_some_and(|max| max > 0 && max <= ttl);
        if !within("ssoSessionMaxLifespan") {
            v.push("ssoSessionMaxLifespan".to_string());
        }
        if realm["rememberMe"].as_bool() == Some(true) && !within("ssoSessionMaxLifespanRememberMe")
        {
            v.push("ssoSessionMaxLifespanRememberMe".to_string());
        }
        let clients = realm["clients"].as_array().cloned().unwrap_or_default();
        for c in &clients {
            let id = c["clientId"].as_str().unwrap_or("?");
            let enabled = c["enabled"].as_bool() != Some(false);
            let login = [
                "standardFlowEnabled",
                "implicitFlowEnabled",
                "directAccessGrantsEnabled",
            ]
            .iter()
            .any(|k| c[*k].as_bool() == Some(true));
            if !enabled || !login {
                continue;
            }
            for key in ["defaultClientScopes", "optionalClientScopes"] {
                let scopes = c[key].as_array().cloned().unwrap_or_default();
                if scopes.iter().any(|s| s == "offline_access") {
                    v.push(format!("{id} {key} offline_access"));
                }
            }
        }
        let builtin = |id: &str| clients.iter().find(|c| c["clientId"] == id);
        if builtin("account-console").is_some_and(|c| c["enabled"].as_bool() != Some(false)) {
            v.push("account-console enabled".to_string());
        }
        if builtin("admin-cli")
            .is_some_and(|c| c["directAccessGrantsEnabled"].as_bool() != Some(false))
        {
            v.push("admin-cli directAccessGrantsEnabled".to_string());
        }
        v
    }

    // trace: US-110 AC2-AC3, review DBA US-110, TD-1964: syarat yang sama untuk realm pasien.
    #[test]
    fn user_revocation_outlives_every_pasien_session_per_client() {
        assert_eq!(
            revocation_outlives_violations(&pasien_realm()),
            Vec::<String>::new()
        );
    }

    /// US-110 bagian Back Office (TD-1964): pencabutan `user_revoke` sesi admin juga wajib hidup selama sesi Keycloak
    /// realm admin masih bisa diperbarui. Realm admin memuat peran bawaan `offline_access`, tetapi tidak satu pun klien
    /// login realm admin (BFF Back Office `rs-backoffice-bff` dan BFF portal rekanan `rs-portal-bff`, yang sesinya ikut
    /// terdaftar di `GET users/{id}/sessions` akun admin) boleh dapat meminta cakupan `offline_access`, dan `rememberMe`
    /// tidak boleh memperpanjang sesi melewati umur pencabutan.
    #[test]
    fn user_revocation_outlives_every_backoffice_session() {
        let realm = admin_realm();
        assert_eq!(revocation_outlives_violations(&realm), Vec::<String>::new());
        // Klien login realm admin yang dicakup pemeriksaan di atas (bila nama klien berubah, perbarui test ini).
        let clients = realm["clients"].as_array().expect("clients");
        for id in ["rs-backoffice-bff", "rs-portal-bff"] {
            let c = clients
                .iter()
                .find(|c| c["clientId"] == id)
                .unwrap_or_else(|| panic!("klien {id}"));
            assert_eq!(c["standardFlowEnabled"], true, "{id}");
        }
        assert_eq!(
            revocation_ttl(RevocationReason::UserRevoke),
            USER_REVOCATION_TTL
        );
    }

    fn with(
        mut realm: serde_json::Value,
        edit: impl FnOnce(&mut serde_json::Value),
    ) -> serde_json::Value {
        edit(&mut realm);
        realm
    }

    fn client_mut<'a>(realm: &'a mut serde_json::Value, id: &str) -> &'a mut serde_json::Value {
        realm["clients"]
            .as_array_mut()
            .expect("clients")
            .iter_mut()
            .find(|c| c["clientId"] == id)
            .unwrap_or_else(|| panic!("klien {id}"))
    }

    // trace: TD-1964 (NEGATIF): setiap cara sesi realm admin dapat hidup lebih lama dari pencabutan `user_revoke`
    // tertangkap pemeriksaan (bukan hanya klien Back Office).
    #[test]
    fn revocation_outlives_check_rejects_longer_admin_sessions() {
        let ttl = USER_REVOCATION_TTL.whole_seconds();
        let base = admin_realm();
        let cases: Vec<(&str, serde_json::Value)> = vec![
            (
                "ssoSessionMaxLifespan",
                with(base.clone(), |r| {
                    r["ssoSessionMaxLifespan"] = (ttl + 1).into()
                }),
            ),
            (
                "ssoSessionMaxLifespan",
                with(base.clone(), |r| r["ssoSessionMaxLifespan"] = 0.into()),
            ),
            (
                "ssoSessionMaxLifespan",
                with(base.clone(), |r| {
                    r.as_object_mut()
                        .expect("realm")
                        .remove("ssoSessionMaxLifespan");
                }),
            ),
            (
                "ssoSessionMaxLifespanRememberMe",
                with(base.clone(), |r| r["rememberMe"] = true.into()),
            ),
            (
                "ssoSessionMaxLifespanRememberMe",
                with(base.clone(), |r| {
                    r["rememberMe"] = true.into();
                    r["ssoSessionMaxLifespanRememberMe"] = (ttl + 1).into();
                }),
            ),
            (
                "rs-portal-bff optionalClientScopes offline_access",
                with(base.clone(), |r| {
                    client_mut(r, "rs-portal-bff")["optionalClientScopes"] =
                        serde_json::json!(["offline_access"]);
                }),
            ),
            (
                "rs-backoffice-bff defaultClientScopes offline_access",
                with(base.clone(), |r| {
                    client_mut(r, "rs-backoffice-bff")["defaultClientScopes"] =
                        serde_json::json!(["basic", "offline_access"]);
                }),
            ),
            (
                "rs-backend-idp-worker optionalClientScopes offline_access",
                with(base.clone(), |r| {
                    let c = client_mut(r, "rs-backend-idp-worker");
                    c["directAccessGrantsEnabled"] = true.into();
                    c["optionalClientScopes"] = serde_json::json!(["offline_access"]);
                }),
            ),
            (
                "account-console enabled",
                with(base.clone(), |r| {
                    client_mut(r, "account-console")["enabled"] = true.into();
                }),
            ),
            (
                "admin-cli directAccessGrantsEnabled",
                with(base.clone(), |r| {
                    client_mut(r, "admin-cli")
                        .as_object_mut()
                        .expect("admin-cli")
                        .remove("directAccessGrantsEnabled");
                }),
            ),
        ];
        for (expected, realm) in cases {
            let v = revocation_outlives_violations(&realm);
            assert!(v.iter().any(|x| x == expected), "{expected}: {v:?}");
        }
        // Klien layanan (tanpa alur login) dan klien yang dimatikan tidak dinilai.
        let ok = with(base, |r| {
            let c = client_mut(r, "rs-backend-event-reader");
            c["optionalClientScopes"] = serde_json::json!(["offline_access"]);
            let p = client_mut(r, "rs-portal-bff");
            p["enabled"] = false.into();
            p["optionalClientScopes"] = serde_json::json!(["offline_access"]);
        });
        assert_eq!(revocation_outlives_violations(&ok), Vec::<String>::new());
    }

    #[test]
    fn user_revoke_is_distinct_from_admin_revoke() {
        assert_eq!(RevocationReason::UserRevoke.as_str(), "user_revoke");
        assert_eq!(RevocationReason::AdminRevoke.as_str(), "admin_revoke");
        assert!(revocation_ttl(RevocationReason::AdminRevoke) < USER_REVOCATION_TTL);
    }
}
