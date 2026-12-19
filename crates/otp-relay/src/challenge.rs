//! Pembuatan tantangan: validasi, idempotensi, batas laju, MAC, penyerahan ke pengirim (ADR-032 butir 3).

use crate::limits::{Decision, LimitSettings, RateLimiter};
use crate::mac::{MacFields, MacKey, SALT_LEN, frame};
use crate::reverse::{
    InboundMode, ReverseOutcome, ReverseRequest, ReverseVerifier, Status, StatusRequest,
};
use crate::sender::{OtpSender, SendOutcome, SenderMode};
use crate::{CODE_TTL_SECONDS, IDEMPOTENCY_SECONDS};
use crypto::{CryptoError, SHA256_LEN, fill_random, sha256};
use foundation::{Uuid, new_id};
use phone_id::LoginPhone;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// Realm yang dilayani (KEPUTUSAN-753; CR-048 B48-T2 menambah `pasien`, KEPUTUSAN-1340; B48-T4/EN-17 menambah `nakes`);
/// realm lain ditolak. Daftar
/// yang sama ada di provider Keycloak (`WaRealm.SERVED`). Realm ikut kunci batas per akun dan MAC; batas per nomor
/// sengaja lintas realm (melindungi pemilik nomor), anggaran per realm milik B48-T10.
pub const REALMS: &[&str] = &["korporat", "pasien", "nakes"];
/// Entri idempotensi paling banyak; penuh = gagal sementara.
pub const MAX_IDEMPOTENCY_ENTRIES: usize = 50_000;

/// Tujuan tantangan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Faktor kedua login.
    Login,
    /// Pendaftaran nomor.
    Enroll,
    /// Atur ulang password.
    Reset,
}

impl Purpose {
    /// Nilai kontrak.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Enroll => "enroll",
            Self::Reset => "reset",
        }
    }
}

/// Badan permintaan. Sengaja tanpa `Debug`: memuat nomor.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeRequest {
    /// Realm Keycloak.
    pub realm: String,
    /// ID pengguna Keycloak (UUID kanonik huruf kecil).
    pub account_ref: String,
    /// Nomor bentuk simpan.
    pub recipient: String,
    /// Tujuan.
    pub purpose: Purpose,
    /// Bahasa; hanya `id`.
    pub locale: String,
}

impl ChallengeRequest {
    fn valid(&self) -> bool {
        REALMS.contains(&self.realm.as_str())
            && self.locale == "id"
            && phone_id::is_login_stored_form(&self.recipient)
            && Uuid::parse_str(&self.account_ref)
                .is_ok_and(|u| u.hyphenated().to_string() == self.account_ref)
    }

    fn fingerprint(&self) -> [u8; SHA256_LEN] {
        sha256(&frame(&[
            self.realm.as_bytes(),
            self.account_ref.as_bytes(),
            self.recipient.as_bytes(),
            self.purpose.as_str().as_bytes(),
            self.locale.as_bytes(),
        ]))
    }
}

/// Tantangan untuk Keycloak. Sengaja tanpa `Debug`: MAC setara kode bagi pemegang `K_host`.
#[derive(Clone)]
pub struct Challenge {
    /// ID tantangan.
    pub challenge_id: String,
    /// Salt acak.
    pub salt: [u8; SALT_LEN],
    /// MAC.
    pub mac: [u8; SHA256_LEN],
    /// Penanda `K_host`.
    pub key_id: String,
    /// Sisa umur kode (detik).
    pub expires_in_s: u64,
    /// Jenis pengirim.
    pub sender_mode: SenderMode,
    /// Empat digit terakhir nomor.
    pub recipient_hint: String,
}

/// Hasil permintaan tantangan.
pub enum Outcome {
    /// Dibuat, atau diulang dari kunci idempotensi yang sama (`replayed`).
    Issued {
        /// Tantangan.
        challenge: Challenge,
        /// Ulangan.
        replayed: bool,
    },
    /// Isi tidak valid, nomor ditolak permanen, atau kunci idempotensi dipakai untuk isi lain.
    Rejected,
    /// Batas laju.
    Limited(u64),
    /// Gagal sementara.
    Unavailable,
}

impl Outcome {
    /// Kelas hasil untuk security log (daftar tertutup).
    pub fn class(&self) -> &'static str {
        match self {
            Self::Issued {
                replayed: false, ..
            } => "issued",
            Self::Issued { replayed: true, .. } => "replayed",
            Self::Rejected => "rejected",
            Self::Limited(_) => "rate_limited",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Angka batas laju (lihat [`LimitSettings`]).
pub type RelayLimits = LimitSettings;

struct Entry {
    fingerprint: [u8; SHA256_LEN],
    created: Instant,
    /// `None` selama permintaan pertama masih berjalan.
    challenge: Option<Challenge>,
}

/// Relay siap melayani.
pub struct Relay<S: OtpSender> {
    key: MacKey,
    sender: S,
    limiter: RateLimiter,
    entries: Mutex<HashMap<String, Entry>>,
    /// Verifikasi reverse (ADR-037); `None` = rute reverse 404. `Arc` supaya listener webhook publik (TD-785)
    /// memakai penyimpanan tantangan yang sama tanpa memegang [`Relay`].
    reverse: Option<Arc<ReverseVerifier>>,
}

/// Melepas entri idempotensi yang belum selesai, termasuk bila future dibatalkan.
struct Pending<'a> {
    entries: &'a Mutex<HashMap<String, Entry>>,
    key: &'a str,
    armed: bool,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut e) = self.entries.lock()
        {
            e.remove(self.key);
        }
    }
}

/// `Idempotency-Key`: SHA-256 heksadesimal huruf kecil.
pub(crate) fn valid_idempotency_key(k: &str) -> bool {
    k.len() == SHA256_LEN * 2
        && k.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl<S: OtpSender> Relay<S> {
    /// Merakit relay.
    pub fn new(key: MacKey, sender: S, limits: RelayLimits) -> Result<Self, CryptoError> {
        Ok(Self {
            key,
            sender,
            limiter: RateLimiter::new(limits)?,
            entries: Mutex::new(HashMap::new()),
            reverse: None,
        })
    }

    /// Menyalakan rute reverse OTP dengan sumber pesan masuk `mode` (ADR-037).
    pub fn with_reverse(
        mut self,
        mode: InboundMode,
        limits: RelayLimits,
    ) -> Result<Self, CryptoError> {
        self.reverse = Some(Arc::new(ReverseVerifier::new(mode, limits)?));
        Ok(self)
    }

    /// Verifier reverse bila menyala.
    pub fn reverse(&self) -> Option<&ReverseVerifier> {
        self.reverse.as_deref()
    }

    /// Verifier reverse bersama untuk listener webhook publik (TD-785) bila menyala.
    pub fn reverse_shared(&self) -> Option<Arc<ReverseVerifier>> {
        self.reverse.clone()
    }

    /// Mode pengirim kode keluar.
    pub fn sender_mode(&self) -> SenderMode {
        self.sender.mode()
    }

    /// Tantangan reverse; `None` bila mode reverse mati.
    pub fn reverse_challenge(&self, req: &ReverseRequest) -> Option<ReverseOutcome> {
        self.reverse.as_ref().map(|v| v.challenge(&self.key, req))
    }

    /// Status tantangan reverse; `None` bila mode reverse mati.
    pub fn reverse_status(&self, req: &StatusRequest) -> Option<Status> {
        self.reverse.as_ref().map(|v| v.status(&self.key, req))
    }

    /// Membuat atau mengulang tantangan.
    pub async fn challenge(&self, idempotency_key: &str, req: &ChallengeRequest) -> Outcome {
        if !valid_idempotency_key(idempotency_key) || !req.valid() {
            return Outcome::Rejected;
        }
        // Nomor hanya keluar lewat `expose()` ke MAC dan pengirim; bentuk lain tersamar (temuan review b83bd8c).
        let Some(recipient) = LoginPhone::from_stored(&req.recipient) else {
            return Outcome::Rejected;
        };
        let now = Instant::now();
        if let Some(outcome) = self.reserve(idempotency_key, req, now) {
            return outcome;
        }
        let mut pending = Pending {
            entries: &self.entries,
            key: idempotency_key,
            armed: true,
        };
        let binds = req.purpose == Purpose::Enroll;
        match self
            .limiter
            .check(&req.realm, &req.account_ref, &req.recipient, binds)
        {
            Decision::Allow => {}
            Decision::Limited(s) => return Outcome::Limited(s),
            Decision::Busy => return Outcome::Unavailable,
        }
        let Some(code) = self.sender.new_code() else {
            return Outcome::Unavailable;
        };
        let mut salt = [0u8; SALT_LEN];
        if fill_random(&mut salt).is_err() {
            return Outcome::Unavailable;
        }
        let challenge_id = new_id().hyphenated().to_string();
        let mac = self.key.sign(
            &MacFields {
                salt: &salt,
                challenge_id: &challenge_id,
                realm: &req.realm,
                account_ref: &req.account_ref,
                purpose: req.purpose.as_str(),
                recipient: recipient.expose(),
            },
            code.expose(),
        );
        match self.sender.send(&recipient, &code).await {
            SendOutcome::Accepted => {}
            SendOutcome::Temporary => return Outcome::Unavailable,
            SendOutcome::Permanent => return Outcome::Rejected,
        }
        let challenge = Challenge {
            challenge_id,
            salt,
            mac,
            key_id: self.key.id().to_string(),
            expires_in_s: CODE_TTL_SECONDS,
            sender_mode: self.sender.mode(),
            recipient_hint: recipient.last4().to_string(),
        };
        let Ok(mut entries) = self.entries.lock() else {
            return Outcome::Unavailable;
        };
        if let Some(e) = entries.get_mut(idempotency_key) {
            e.challenge = Some(challenge.clone());
        }
        pending.armed = false;
        Outcome::Issued {
            challenge,
            replayed: false,
        }
    }

    /// Memesan kunci; `Some` bila permintaan sudah terjawab oleh entri yang ada.
    fn reserve(&self, key: &str, req: &ChallengeRequest, now: Instant) -> Option<Outcome> {
        let ttl = Duration::from_secs(IDEMPOTENCY_SECONDS);
        let Ok(mut entries) = self.entries.lock() else {
            return Some(Outcome::Unavailable);
        };
        entries.retain(|_, e| now.duration_since(e.created) < ttl);
        let fingerprint = req.fingerprint();
        if let Some(e) = entries.get(key) {
            if e.fingerprint != fingerprint {
                return Some(Outcome::Rejected);
            }
            let Some(c) = &e.challenge else {
                return Some(Outcome::Unavailable);
            };
            // Ulangan tidak memperpanjang umur kode (KEPUTUSAN-757): sisa dihitung dari pembuatan pertama, dan entri
            // tidak hidup lebih lama dari kode (IDEMPOTENCY_SECONDS = CODE_TTL_SECONDS), jadi sisa selalu > 0.
            let age = now.duration_since(e.created).as_secs();
            return Some(Outcome::Issued {
                challenge: Challenge {
                    expires_in_s: CODE_TTL_SECONDS.saturating_sub(age),
                    ..c.clone()
                },
                replayed: true,
            });
        }
        if entries.len() >= MAX_IDEMPOTENCY_ENTRIES {
            return Some(Outcome::Unavailable);
        }
        entries.insert(
            key.to_string(),
            Entry {
                fingerprint,
                created: now,
                challenge: None,
            },
        );
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto::{SecretBytes, secret_bytes};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Default)]
    struct Count(Arc<AtomicUsize>);

    impl OtpSender for Count {
        fn mode(&self) -> SenderMode {
            SenderMode::Static
        }
        fn new_code(&self) -> Option<SecretBytes> {
            Some(secret_bytes(b"ZZ9ZZ9".to_vec()))
        }
        async fn send(&self, _recipient: &LoginPhone, _code: &SecretBytes) -> SendOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            SendOutcome::Accepted
        }
    }

    fn req() -> ChallengeRequest {
        ChallengeRequest {
            realm: REALMS[0].into(),
            account_ref: "01890000-0000-7000-8000-000000000001".into(),
            recipient: "+6281234567890".into(),
            purpose: Purpose::Login,
            locale: "id".into(),
        }
    }

    // trace: review keamanan d3ae443 butir Info (TD-159): peta idempotensi penuh = 503 tanpa tumbuh, tanpa kirim
    #[tokio::test(start_paused = true)]
    async fn full_idempotency_map_is_unavailable_and_does_not_grow() {
        let sent = Count::default();
        let limits = RelayLimits {
            per_account: 100,
            per_number: 100,
            numbers_per_account: 3,
            global_per_minute: 100,
        };
        let key = MacKey::new("k1", "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=").unwrap();
        let relay = Relay::new(key, sent.clone(), limits).unwrap();
        {
            let now = Instant::now();
            let mut entries = relay.entries.lock().unwrap();
            for i in 0..MAX_IDEMPOTENCY_ENTRIES {
                entries.insert(
                    format!("{i:064x}"),
                    Entry {
                        fingerprint: [0; SHA256_LEN],
                        created: now,
                        challenge: None,
                    },
                );
            }
        }
        let fresh = format!("{:064x}", u64::MAX);
        for _ in 0..3 {
            let o = relay.challenge(&fresh, &req()).await;
            assert!(matches!(o, Outcome::Unavailable), "{}", o.class());
            assert_eq!(relay.entries.lock().unwrap().len(), MAX_IDEMPOTENCY_ENTRIES);
        }
        assert_eq!(sent.0.load(Ordering::SeqCst), 0);
        // Sesudah umur entri lewat, entri lama dibuang dan permintaan baru dilayani.
        tokio::time::advance(Duration::from_secs(IDEMPOTENCY_SECONDS)).await;
        let o = relay.challenge(&fresh, &req()).await;
        assert!(
            matches!(
                o,
                Outcome::Issued {
                    replayed: false,
                    ..
                }
            ),
            "{}",
            o.class()
        );
        assert_eq!(relay.entries.lock().unwrap().len(), 1);
        assert_eq!(sent.0.load(Ordering::SeqCst), 1);
    }
}
