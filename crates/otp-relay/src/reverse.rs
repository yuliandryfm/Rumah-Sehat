//! Verifikasi *reverse OTP* (ADR-037, CR-062; modul kritis T1): relay membangkitkan token yang disisipkan Keycloak
//! di pesan WhatsApp terisi; pengguna mengirim pesan itu dari nomornya sendiri; pesan **masuk** dicocokkan dengan
//! token dan nomor pengirim yang wajib sama persis dengan nomor terdaftar akun `[USER]` 2026-12-19.
//!
//! Token bukan rahasia terhadap browser pemilik sesi, tetapi tidak pernah dicatat. Keadaan ada di memori per host
//! (sama dengan batas laju dan idempotensi, TD-159): adaptor penyedia nyata menunggu penyimpanan bersama (ADR-037
//! butir 8). Sumber pesan masuk saat ini hanya adaptor `simulator` (khusus `local`/`staging`, ADR-037 butir 7).

use crate::limits::{Decision, RateLimiter};
use crate::mac::{MacFields, MacKey, SALT_LEN, frame};
use crate::sender::DemoEnv;
use crate::{CODE_TTL_SECONDS, Purpose, REALMS, RelayLimits};
use crypto::{CryptoError, HmacSha256Key, SHA256_LEN, constant_time_eq, fill_random, sha256};
use foundation::{Uuid, new_id};
use phone_id::LoginPhone;
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

/// Awalan token di pesan.
pub const TOKEN_PREFIX: &str = "RS-";
/// Panjang token sesudah awalan: 31^10 ≈ 2^49,5 (ADR-037 butir 3; token tidak diketik pengguna).
pub const TOKEN_LEN: usize = 10;
/// Alfabet 31 simbol tanpa 0/1/I/L/O (ADR-032 butir 5).
pub const ALPHABET: &[u8; 31] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
/// Awalan bidang kode pada bukti `verified` (pemisah domain dari MAC mode keluar, ADR-037 butir 4).
pub const PROOF_PREFIX: &[u8] = b"rv1:";
/// Tantangan aktif paling banyak per host; penuh = gagal sementara.
pub const MAX_ACTIVE: usize = 50_000;
/// Pemeriksaan status per tantangan; lebih = tantangan ditutup.
pub const MAX_STATUS_CHECKS: u32 = 120;
/// Teks pesan masuk paling panjang yang diproses (byte).
pub const MAX_MESSAGE_BYTES: usize = 1024;
/// Umur ID pesan penyedia yang diingat (detik): Meta mencoba ulang hingga 36 jam dan meminta deduplikasi
/// `[SRC-1976]`, jadi 37 jam (ADR-037 butir 5.2 dan 8; TD-774, KEPUTUSAN-1849).
pub const SEEN_MESSAGE_SECONDS: u64 = 37 * 3600;
/// ID pesan yang diingat paling banyak; penuh = pesan baru diabaikan (gagal-tertutup).
pub const MAX_SEEN: usize = 100_000;
/// Pesan masuk per nomor pengirim per jendela.
pub const PER_SENDER: usize = 20;
/// Jendela per pengirim.
pub const SENDER_WINDOW: Duration = Duration::from_secs(600);
/// Pesan masuk global per menit per host.
pub const GLOBAL_INBOUND_PER_MINUTE: usize = 600;
/// Bentrok token berturut-turut sebelum menyerah.
const MAX_TOKEN_TRIES: usize = 8;
/// Panjang rahasia pengikat sesi (byte).
pub const BINDING_LEN: usize = 32;

/// Sumber pesan masuk. Enum tertutup; adaptor penyedia nyata menyusul (ADR-037 butir 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundMode {
    /// Simulator demo; hanya dapat dibuat dengan [`DemoEnv`].
    Simulator(DemoEnv),
    /// WhatsApp Cloud API langsung dari Meta (KEPUTUSAN-1849); boleh di production (nomor pengirim dijamin Meta lewat
    /// webhook bertanda tangan, [`crate::meta`]).
    MetaCloudApi,
}

impl InboundMode {
    /// Nilai kontrak (`inbound_mode`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Simulator(_) => "simulator",
            Self::MetaCloudApi => "provider",
        }
    }
}

/// Permintaan tantangan reverse. Sengaja tanpa `Debug`: memuat nomor.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReverseRequest {
    /// Realm Keycloak.
    pub realm: String,
    /// ID pengguna Keycloak.
    pub account_ref: String,
    /// Nomor yang wajib menjadi pengirim (bentuk simpan).
    pub expected_sender: String,
    /// Tujuan.
    pub purpose: Purpose,
    /// SHA-256 rahasia pengikat sesi, heksadesimal huruf kecil.
    pub binding_sha256: String,
}

impl ReverseRequest {
    fn valid(&self) -> bool {
        REALMS.contains(&self.realm.as_str())
            && phone_id::is_login_stored_form(&self.expected_sender)
            && Uuid::parse_str(&self.account_ref)
                .is_ok_and(|u| u.hyphenated().to_string() == self.account_ref)
            && hex32(&self.binding_sha256).is_some()
    }
}

/// Pemeriksaan status. Sengaja tanpa `Debug`: memuat rahasia pengikat.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusRequest {
    /// ID tantangan.
    pub challenge_id: String,
    /// Rahasia pengikat, heksadesimal huruf kecil (64 karakter).
    pub binding: String,
}

/// Kiriman simulator. Sengaja tanpa `Debug`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulatedMessage {
    /// Nomor pengirim sebagaimana diketik penguji.
    pub sender: String,
    /// Isi pesan.
    pub text: String,
}

/// Tantangan untuk Keycloak. Sengaja tanpa `Debug`: memuat token.
pub struct ReverseChallenge {
    /// ID tantangan.
    pub challenge_id: String,
    /// Token lengkap (`RS-` + 10 simbol).
    pub token: String,
    /// Salt bukti.
    pub salt: [u8; SALT_LEN],
    /// Penanda kunci bukti.
    pub key_id: String,
    /// Sisa umur (detik).
    pub expires_in_s: u64,
    /// Empat digit terakhir nomor yang diharapkan.
    pub sender_hint: String,
    /// Sumber pesan masuk.
    pub inbound_mode: InboundMode,
}

/// Hasil pembuatan tantangan.
pub enum ReverseOutcome {
    /// Dibuat.
    Issued(ReverseChallenge),
    /// Isi tidak valid.
    Rejected,
    /// Batas laju.
    Limited(u64),
    /// Gagal sementara.
    Unavailable,
}

impl ReverseOutcome {
    /// Kelas untuk security log.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Issued(_) => "issued",
            Self::Rejected => "rejected",
            Self::Limited(_) => "rate_limited",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Alasan tantangan ditutup. Hanya untuk Keycloak (event) dan security log; tidak pernah ke layar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// Tidak ada, ID atau pengikat salah, atau sudah dipakai.
    Unknown,
    /// Kedaluwarsa.
    Expired,
    /// Pesan berisi token datang dari nomor lain.
    Mismatch,
    /// Diganti tantangan baru akun yang sama.
    Superseded,
    /// Terlalu banyak pemeriksaan status.
    Exhausted,
}

impl CloseReason {
    /// Nilai kontrak.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Expired => "expired",
            Self::Mismatch => "mismatch",
            Self::Superseded => "superseded",
            Self::Exhausted => "exhausted",
        }
    }
}

/// Jawaban pemeriksaan status.
#[derive(Clone, PartialEq, Eq)]
pub enum Status {
    /// Belum ada pesan yang cocok.
    Pending {
        /// Sisa umur (detik).
        expires_in_s: u64,
    },
    /// Terverifikasi; dikembalikan tepat sekali, lalu tantangan dihapus.
    Verified {
        /// `HMAC(K_host, frame(..., "rv1:" + token))`.
        proof: [u8; SHA256_LEN],
        /// Penanda kunci.
        key_id: String,
    },
    /// Ditutup.
    Closed(CloseReason),
}

impl Status {
    /// Kelas untuk security log.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Pending { .. } => "pending",
            Self::Verified { .. } => "verified",
            Self::Closed(r) => r.as_str(),
        }
    }
}

/// Pesan masuk ternormalisasi dari adaptor mana pun. Sengaja tanpa `Debug`.
pub struct InboundMessage {
    /// Nomor pengirim; `None` bila penyedia tidak memberikannya (misalnya pengguna bernama pengguna, ADR-037 R-1).
    pub sender: Option<LoginPhone>,
    /// Isi pesan.
    pub text: String,
    /// ID pesan dari penyedia (idempotensi).
    pub provider_message_id: String,
}

/// Kelas hasil pemrosesan pesan masuk (daftar tertutup, security log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundClass {
    /// Tantangan terverifikasi.
    Verified,
    /// Token cocok, nomor pengirim berbeda: tantangan ditutup.
    Mismatch,
    /// Token tidak cocok dengan tantangan aktif.
    NoChallenge,
    /// Tanpa nomor pengirim atau nomor bukan +62.
    NoSender,
    /// Tanpa tepat satu token.
    NoToken,
    /// ID pesan sudah pernah diproses.
    Duplicate,
    /// Batas per pengirim atau global.
    RateLimited,
    /// Teks terlalu panjang atau ID pesan tidak sah.
    Invalid,
    /// Pelacak penuh atau kunci rusak.
    Busy,
}

impl InboundClass {
    /// Nilai untuk security log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Mismatch => "mismatch",
            Self::NoChallenge => "no_challenge",
            Self::NoSender => "no_sender",
            Self::NoToken => "no_token",
            Self::Duplicate => "duplicate",
            Self::RateLimited => "rate_limited",
            Self::Invalid => "invalid",
            Self::Busy => "busy",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Verified,
    Closed(CloseReason),
}

struct Entry {
    token: String,
    binding_sha256: [u8; SHA256_LEN],
    realm: String,
    account_ref: String,
    purpose: Purpose,
    expected: String,
    salt: [u8; SALT_LEN],
    created: Instant,
    checks: u32,
    state: State,
}

impl Entry {
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.created) >= Duration::from_secs(CODE_TTL_SECONDS)
    }

    fn left(&self, now: Instant) -> u64 {
        CODE_TTL_SECONDS.saturating_sub(now.duration_since(self.created).as_secs())
    }
}

#[derive(Default)]
struct Store {
    by_id: HashMap<String, Entry>,
    by_token: HashMap<String, String>,
    by_account: HashMap<(String, String), String>,
    seen: HashMap<[u8; SHA256_LEN], Instant>,
    senders: HashMap<[u8; SHA256_LEN], VecDeque<Instant>>,
    global: VecDeque<Instant>,
}

impl Store {
    /// Membuang tantangan yang sudah lewat umur (keadaan apa pun) dan ID pesan yang lewat jendela.
    fn sweep(&mut self, now: Instant) {
        let stale: Vec<String> = self
            .by_id
            .iter()
            .filter(|(_, e)| e.expired(now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.remove(&id);
        }
        let seen_ttl = Duration::from_secs(SEEN_MESSAGE_SECONDS);
        self.seen.retain(|_, t| now.duration_since(*t) < seen_ttl);
        self.senders.retain(|_, log| {
            log.retain(|t| now.duration_since(*t) < SENDER_WINDOW);
            !log.is_empty()
        });
        self.global
            .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    }

    fn remove(&mut self, id: &str) -> Option<Entry> {
        let e = self.by_id.remove(id)?;
        self.by_token.remove(&e.token);
        let acc = (e.realm.clone(), e.account_ref.clone());
        if self.by_account.get(&acc).is_some_and(|x| x == id) {
            self.by_account.remove(&acc);
        }
        Some(e)
    }

    /// Menutup tantangan tetapi menyimpannya sampai dibaca Keycloak atau lewat umur, supaya alasan sampai ke event.
    fn close(&mut self, id: &str, reason: CloseReason) {
        if let Some(e) = self.by_id.get_mut(id) {
            if e.state == State::Pending || e.state == State::Verified {
                e.state = State::Closed(reason);
            }
            let token = e.token.clone();
            self.by_token.remove(&token);
        }
    }
}

/// Penyimpanan dan pemrosesan reverse OTP.
pub struct ReverseVerifier {
    mode: InboundMode,
    limiter: RateLimiter,
    hash_key: HmacSha256Key,
    store: Mutex<Store>,
}

impl std::fmt::Debug for ReverseVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ReverseVerifier({})", self.mode.as_str())
    }
}

/// 64 heksadesimal huruf kecil menjadi 32 byte.
fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Token acak `RS-` + [`TOKEN_LEN`] simbol, *rejection sampling* dari CSPRNG OS.
fn random_token() -> Result<String, CryptoError> {
    let mut out = String::with_capacity(TOKEN_PREFIX.len() + TOKEN_LEN);
    out.push_str(TOKEN_PREFIX);
    let mut n = 0;
    while n < TOKEN_LEN {
        let mut buf = [0u8; 32];
        fill_random(&mut buf)?;
        for b in buf {
            // 248 = 31 x 8: sisa di atasnya dibuang agar sebaran rata.
            if b < 248
                && n < TOKEN_LEN
                && let Some(c) = ALPHABET.get(usize::from(b % 31))
            {
                out.push(char::from(*c));
                n += 1;
            }
        }
    }
    Ok(out)
}

/// Token di teks pesan: tepat satu `RS-` + [`TOKEN_LEN`] simbol alfabet (huruf besar-kecil bebas), dibatasi
/// karakter bukan alfanumerik ASCII di kedua sisi. Nol atau lebih dari satu token = `None`.
pub fn extract_token(text: &str) -> Option<String> {
    let up = text.to_ascii_uppercase();
    let bytes = up.as_bytes();
    let prefix = TOKEN_PREFIX.as_bytes();
    let total = prefix.len() + TOKEN_LEN;
    let mut found: Option<String> = None;
    let mut i = 0;
    while i + total <= bytes.len() {
        let before_ok = i == 0 || bytes.get(i - 1).is_none_or(|b| !b.is_ascii_alphanumeric());
        let candidate = bytes.get(i..i + total)?;
        let after_ok = bytes
            .get(i + total)
            .is_none_or(|b| !b.is_ascii_alphanumeric());
        if before_ok
            && after_ok
            && candidate.starts_with(prefix)
            && candidate
                .get(prefix.len()..)
                .is_some_and(|rest| rest.iter().all(|b| ALPHABET.contains(b)))
        {
            if found.is_some() {
                return None;
            }
            found = Some(String::from_utf8_lossy(candidate).into_owned());
            i += total;
        } else {
            i += 1;
        }
    }
    found
}

impl ReverseVerifier {
    /// Membuat verifier; batas pembuatan tantangan memakai angka yang sama dengan mode keluar (instans terpisah).
    pub fn new(mode: InboundMode, limits: RelayLimits) -> Result<Self, CryptoError> {
        let mut seed = [0u8; 32];
        fill_random(&mut seed)?;
        let hash_key = HmacSha256Key::new(&seed);
        seed.fill(0);
        Ok(Self {
            mode,
            limiter: RateLimiter::new(limits)?,
            hash_key: hash_key?,
            store: Mutex::new(Store::default()),
        })
    }

    /// Sumber pesan masuk.
    pub fn mode(&self) -> InboundMode {
        self.mode
    }

    /// Membuat tantangan; tantangan aktif lain akun yang sama ditutup (`superseded`).
    pub fn challenge(&self, key: &MacKey, req: &ReverseRequest) -> ReverseOutcome {
        if !req.valid() {
            return ReverseOutcome::Rejected;
        }
        let (Some(expected), Some(binding)) = (
            LoginPhone::from_stored(&req.expected_sender),
            hex32(&req.binding_sha256),
        ) else {
            return ReverseOutcome::Rejected;
        };
        let binds = req.purpose == Purpose::Enroll;
        match self
            .limiter
            .check(&req.realm, &req.account_ref, expected.expose(), binds)
        {
            Decision::Allow => {}
            Decision::Limited(s) => return ReverseOutcome::Limited(s),
            Decision::Busy => return ReverseOutcome::Unavailable,
        }
        let now = Instant::now();
        let mut salt = [0u8; SALT_LEN];
        if fill_random(&mut salt).is_err() {
            return ReverseOutcome::Unavailable;
        }
        let Ok(mut st) = self.store.lock() else {
            return ReverseOutcome::Unavailable;
        };
        st.sweep(now);
        if st.by_id.len() >= MAX_ACTIVE {
            return ReverseOutcome::Unavailable;
        }
        let mut token = None;
        for _ in 0..MAX_TOKEN_TRIES {
            match random_token() {
                Ok(t) if !st.by_token.contains_key(&t) => {
                    token = Some(t);
                    break;
                }
                Ok(_) => {}
                Err(_) => return ReverseOutcome::Unavailable,
            }
        }
        let Some(token) = token else {
            return ReverseOutcome::Unavailable;
        };
        let acc = (req.realm.clone(), req.account_ref.clone());
        if let Some(old) = st.by_account.get(&acc).cloned() {
            st.close(&old, CloseReason::Superseded);
        }
        let challenge_id = new_id().hyphenated().to_string();
        st.by_token.insert(token.clone(), challenge_id.clone());
        st.by_account.insert(acc, challenge_id.clone());
        st.by_id.insert(
            challenge_id.clone(),
            Entry {
                token: token.clone(),
                binding_sha256: binding,
                realm: req.realm.clone(),
                account_ref: req.account_ref.clone(),
                purpose: req.purpose,
                expected: expected.expose().to_string(),
                salt,
                created: now,
                checks: 0,
                state: State::Pending,
            },
        );
        ReverseOutcome::Issued(ReverseChallenge {
            challenge_id,
            token,
            salt,
            key_id: key.id().to_string(),
            expires_in_s: CODE_TTL_SECONDS,
            sender_hint: expected.last4().to_string(),
            inbound_mode: self.mode,
        })
    }

    /// Pemeriksaan status oleh Keycloak. ID atau pengikat salah = `Closed(Unknown)` tanpa menyentuh tantangan.
    pub fn status(&self, key: &MacKey, req: &StatusRequest) -> Status {
        let Some(binding) = hex32(&req.binding) else {
            return Status::Closed(CloseReason::Unknown);
        };
        let now = Instant::now();
        let Ok(mut st) = self.store.lock() else {
            return Status::Closed(CloseReason::Unknown);
        };
        let Some(e) = st.by_id.get_mut(&req.challenge_id) else {
            return Status::Closed(CloseReason::Unknown);
        };
        if !constant_time_eq(&sha256(&binding), &e.binding_sha256) {
            return Status::Closed(CloseReason::Unknown);
        }
        e.checks = e.checks.saturating_add(1);
        let state = if e.expired(now) {
            State::Closed(CloseReason::Expired)
        } else if e.state == State::Pending && e.checks > MAX_STATUS_CHECKS {
            State::Closed(CloseReason::Exhausted)
        } else {
            e.state
        };
        let left = e.left(now);
        let proof = (state == State::Verified).then(|| {
            key.sign(
                &MacFields {
                    salt: &e.salt,
                    challenge_id: &req.challenge_id,
                    realm: &e.realm,
                    account_ref: &e.account_ref,
                    purpose: e.purpose.as_str(),
                    recipient: &e.expected,
                },
                &[PROOF_PREFIX, e.token.as_bytes()].concat(),
            )
        });
        match (state, proof) {
            (State::Pending, _) => Status::Pending { expires_in_s: left },
            (State::Verified, Some(proof)) => {
                st.remove(&req.challenge_id);
                Status::Verified {
                    proof,
                    key_id: key.id().to_string(),
                }
            }
            (State::Closed(reason), _) => {
                st.remove(&req.challenge_id);
                Status::Closed(reason)
            }
            (State::Verified, None) => {
                st.remove(&req.challenge_id);
                Status::Closed(CloseReason::Unknown)
            }
        }
    }

    /// Kiriman simulator: nomor diketik penguji dinormalkan seperti nomor kode masuk; ID pesan dibangkitkan.
    /// Hanya dipanggil server bila mode simulator (rute lain 404).
    pub fn simulate(&self, msg: &SimulatedMessage) -> InboundClass {
        let InboundMode::Simulator(_) = self.mode else {
            return InboundClass::Invalid;
        };
        self.inbound(&InboundMessage {
            sender: phone_id::normalize_login(&msg.sender).ok(),
            text: msg.text.clone(),
            provider_message_id: format!("sim-{}", new_id().hyphenated()),
        })
    }

    /// Memproses satu pesan masuk (ADR-037 butir 5). Tidak pernah membalas pengirim.
    pub fn inbound(&self, msg: &InboundMessage) -> InboundClass {
        if msg.text.len() > MAX_MESSAGE_BYTES
            || msg.provider_message_id.is_empty()
            || msg.provider_message_id.len() > 256
        {
            return InboundClass::Invalid;
        }
        let now = Instant::now();
        let msg_key = self
            .hash_key
            .sign(&frame(&[b"message", msg.provider_message_id.as_bytes()]));
        let Ok(mut st) = self.store.lock() else {
            return InboundClass::Busy;
        };
        st.sweep(now);
        if st.seen.contains_key(&msg_key) {
            return InboundClass::Duplicate;
        }
        if st.seen.len() >= MAX_SEEN {
            return InboundClass::Busy;
        }
        // ID pesan dicatat "sudah diproses" hanya sesudah lolos batas laju (TD-774): pesan yang ditolak batas laju
        // tidak diproses, jadi coba ulang penyedia untuk ID yang sama harus tetap dinilai, bukan dibuang sebagai
        // duplikat. Banjir coba ulang tetap dibatasi batas global dan per pengirim.
        if st.global.len() >= GLOBAL_INBOUND_PER_MINUTE {
            return InboundClass::RateLimited;
        }
        st.global.push_back(now);
        let Some(sender) = &msg.sender else {
            st.seen.insert(msg_key, now);
            return InboundClass::NoSender;
        };
        let sender_key = self
            .hash_key
            .sign(&frame(&[b"sender", sender.expose().as_bytes()]));
        if !st.senders.contains_key(&sender_key) && st.senders.len() >= MAX_SEEN {
            return InboundClass::Busy;
        }
        let log = st.senders.entry(sender_key).or_default();
        if log.len() >= PER_SENDER {
            return InboundClass::RateLimited;
        }
        log.push_back(now);
        st.seen.insert(msg_key, now);
        let Some(token) = extract_token(&msg.text) else {
            return InboundClass::NoToken;
        };
        let Some(id) = st.by_token.get(&token).cloned() else {
            return InboundClass::NoChallenge;
        };
        let Some(e) = st.by_id.get_mut(&id) else {
            return InboundClass::NoChallenge;
        };
        if e.state != State::Pending || e.expired(now) {
            return InboundClass::NoChallenge;
        }
        // Waktu konstan tidak diperlukan untuk keamanan (nomor pengirim bukan rahasia penyerang), tetapi dipakai agar
        // pola perbandingan seragam.
        if constant_time_eq(sender.expose().as_bytes(), e.expected.as_bytes()) {
            e.state = State::Verified;
            st.by_token.remove(&token);
            InboundClass::Verified
        } else {
            st.close(&id, CloseReason::Mismatch);
            InboundClass::Mismatch
        }
    }
}

/// Mode WhatsApp Cloud API (Meta) untuk adaptor [`crate::meta`] (KEPUTUSAN-1849).
pub fn meta_cloud_api() -> InboundMode {
    InboundMode::MetaCloudApi
}

/// Membuat mode simulator; hanya dari [`DemoEnv`] (penjaga lapis 1, ADR-037 butir 7).
pub fn simulator(env: DemoEnv) -> InboundMode {
    InboundMode::Simulator(env)
}
