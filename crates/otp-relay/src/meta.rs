//! Adaptor pesan masuk reverse OTP dari WhatsApp Cloud API langsung (Meta, tanpa BSP; KEPUTUSAN-1849 `[USER]`
//! 2026-12-19 14:26 UTC; ADR-037 butir 8 dan 8a; TD-774, TD-785). Modul kritis T1.
//!
//! Bagian ini murni (tanpa jaringan): verifikasi langganan `GET` (`hub.mode=subscribe`, `hub.verify_token`,
//! `hub.challenge`), tanda tangan `X-Hub-Signature-256` (`sha256=` + HMAC-SHA256 App Secret atas badan mentah,
//! dibandingkan waktu konstan **sebelum** JSON diurai), dan penguraian `entry[].changes[].value.messages[]` menjadi
//! [`InboundMessage`] untuk [`ReverseVerifier::inbound`] `[SRC-1976]` `[SRC-1981, usulan]`. Listener publik ada di
//! [`crate::webhook`] (TD-785).
//!
//! Payload diurai per butir: satu butir yang bentuknya tidak dikenal (misalnya pesan tanpa `id`) hanya menjadi kelas
//! [`MetaClass::Malformed`] untuk butir itu, tidak menggugurkan butir lain dalam batch yang sama (TD-785).
//!
//! Yang diabaikan (dijawab 200 oleh pemanggil, tidak diproses): objek selain `whatsapp_business_account`, perubahan
//! selain `messages`, `statuses`, pesan selain `type=text`, pesan tanpa `from` (pengguna bernama pengguna, hanya
//! BSUID; ADR-037 R-1), nomor bukan +62, dan pesan di luar jendela replay `timestamp`.
//! Isi pesan, nomor, App Secret, dan verify token tidak pernah dicatat.

use crate::CODE_TTL_SECONDS;
use crate::reverse::{InboundClass, InboundMessage, ReverseVerifier};
use crypto::{CryptoError, HmacSha256Key, SHA256_LEN, constant_time_eq};
use serde::Deserialize;

/// Nama header tanda tangan (huruf kecil, bentuk `http::HeaderName`) `[SRC-1976]`.
pub const SIGNATURE_HEADER: &str = "x-hub-signature-256";
/// Awalan nilai header `[SRC-1976]`.
pub const SIGNATURE_PREFIX: &str = "sha256=";
/// Badan webhook paling besar yang diperiksa (byte). Meta: "Webhook payloads can be up to 3 MB" `[SRC-1982, usulan]`;
/// satuan tidak dijelaskan, jadi dipilih 3 MiB yang lebih besar (ADR-037 butir 8a, TD-785). Sama dengan batas Caddy.
pub const MAX_WEBHOOK_BODY: usize = 3 * 1024 * 1024;
/// Verify token paling pendek yang diterima dari konfigurasi (karakter ASCII tampak; ADR-037 butir 8a).
pub const MIN_VERIFY_TOKEN_LEN: usize = 32;
/// App Secret paling panjang yang diterima dari konfigurasi (byte).
pub const MAX_APP_SECRET_LEN: usize = 256;
/// Pesan lebih tua dari ini (detik) diabaikan: lebih tua dari umur tantangan tidak pernah dapat memverifikasi.
pub const REPLAY_PAST_SECONDS: u64 = CODE_TTL_SECONDS;
/// Pesan bercap waktu lebih dari ini (detik) di masa depan diabaikan.
pub const REPLAY_FUTURE_SECONDS: u64 = 60;
/// `hub.challenge` paling panjang yang dipantulkan (digit saja).
pub const MAX_CHALLENGE_LEN: usize = 64;
/// Nilai `object` payload WhatsApp `[SRC-1981, usulan]`.
pub const OBJECT_WHATSAPP: &str = "whatsapp_business_account";

/// Rahasia webhook: App Secret (kunci HMAC) dan verify token. Sengaja tanpa `Debug` turunan.
pub struct MetaWebhook {
    app_secret: HmacSha256Key,
    verify_token: Vec<u8>,
}

impl std::fmt::Debug for MetaWebhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MetaWebhook(..)")
    }
}

/// Hasil `POST` webhook untuk pemanggil HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookOutcome {
    /// Tanda tangan tidak ada, salah bentuk, atau tidak cocok; atau badan terlalu besar: 401 tanpa memantulkan isi.
    Unauthorized,
    /// Tanda tangan sah: 200. Kelas per pesan (urut payload) hanya untuk security log; diabaikan = kelas tersendiri.
    Accepted(Vec<MetaClass>),
}

/// Kelas per butir payload yang ditandatangani dengan sah (daftar tertutup, security log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaClass {
    /// Diteruskan ke pencocokan reverse OTP.
    Inbound(InboundClass),
    /// JSON tidak dapat diurai atau `object` bukan WhatsApp.
    Malformed,
    /// Pesan selain `type=text`.
    NotText,
    /// `timestamp` tidak ada, tidak sah, atau di luar jendela replay.
    Stale,
}

impl MetaClass {
    /// Nilai untuk security log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbound(c) => c.as_str(),
            Self::Malformed => "malformed",
            Self::NotText => "not_text",
            Self::Stale => "stale",
        }
    }
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    from: Option<String>,
    /// Tanpa `id` = butir [`MetaClass::Malformed`] (bukan galat seluruh payload, TD-785).
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    text: Option<Text>,
}

#[derive(Deserialize)]
struct Text {
    body: String,
}

impl MetaWebhook {
    /// App Secret dari Meta (panjang ditentukan Meta, jadi [`HmacSha256Key::for_external_secret`]) dan verify token
    /// pilihan kita (wajib tidak kosong).
    pub fn new(app_secret: &[u8], verify_token: &[u8]) -> Result<Self, CryptoError> {
        if verify_token.is_empty() {
            return Err(CryptoError::InvalidKey);
        }
        Ok(Self {
            app_secret: HmacSha256Key::for_external_secret(app_secret)?,
            verify_token: verify_token.to_vec(),
        })
    }

    /// Rahasia dari konfigurasi production (OpenBao): seperti [`Self::new`], ditambah App Secret paling panjang
    /// [`MAX_APP_SECRET_LEN`] byte dan verify token paling pendek [`MIN_VERIFY_TOKEN_LEN`] karakter ASCII tampak.
    pub fn from_config(app_secret: &[u8], verify_token: &[u8]) -> Result<Self, CryptoError> {
        if app_secret.len() > MAX_APP_SECRET_LEN
            || verify_token.len() < MIN_VERIFY_TOKEN_LEN
            || !verify_token.iter().all(u8::is_ascii_graphic)
        {
            return Err(CryptoError::InvalidKey);
        }
        Self::new(app_secret, verify_token)
    }

    /// Verifikasi langganan `GET` `[SRC-1976]`: `hub.mode` = `subscribe` dan `hub.verify_token` sama (waktu konstan)
    /// = `hub.challenge` dipantulkan (hanya digit, paling panjang [`MAX_CHALLENGE_LEN`]); selain itu `None` (403).
    pub fn subscribe(
        &self,
        mode: Option<&str>,
        token: Option<&str>,
        challenge: Option<&str>,
    ) -> Option<String> {
        let (Some(mode), Some(token), Some(challenge)) = (mode, token, challenge) else {
            return None;
        };
        let token_ok = constant_time_eq(token.as_bytes(), &self.verify_token);
        let challenge_ok = !challenge.is_empty()
            && challenge.len() <= MAX_CHALLENGE_LEN
            && challenge.bytes().all(|b| b.is_ascii_digit());
        (mode == "subscribe" && token_ok && challenge_ok).then(|| challenge.to_string())
    }

    /// Tanda tangan atas badan mentah, sebelum diurai. Header tidak ada, bukan `sha256=` + 64 heksadesimal, atau
    /// tidak cocok = `false`.
    pub fn signature_valid(&self, header: Option<&str>, raw: &[u8]) -> bool {
        if raw.len() > MAX_WEBHOOK_BODY {
            return false;
        }
        let Some(hex) = header.and_then(|h| h.strip_prefix(SIGNATURE_PREFIX)) else {
            return false;
        };
        let Some(tag) = hex_tag(hex) else {
            return false;
        };
        self.app_secret.verify(raw, &tag).is_ok()
    }

    /// Satu `POST` webhook: tanda tangan dulu, lalu urai dan teruskan setiap pesan teks ke `verifier`.
    /// `now_unix` = detik epoch saat diterima (jendela replay).
    pub fn handle(
        &self,
        verifier: &ReverseVerifier,
        header: Option<&str>,
        raw: &[u8],
        now_unix: u64,
    ) -> WebhookOutcome {
        if !self.signature_valid(header, raw) {
            return WebhookOutcome::Unauthorized;
        }
        WebhookOutcome::Accepted(
            parse(raw, now_unix)
                .into_iter()
                .map(|item| match item {
                    Parsed::Message(m) => MetaClass::Inbound(verifier.inbound(&m)),
                    Parsed::Skipped(c) => c,
                })
                .collect(),
        )
    }
}

/// Bentuk header tanda tangan tanpa membaca badan: `sha256=` + tepat 64 heksadesimal. Dipakai listener publik untuk
/// menolak (401) sebelum badan dibaca; kecocokan tetap hanya dari [`MetaWebhook::signature_valid`].
pub fn signature_header_well_formed(header: &str) -> bool {
    header
        .strip_prefix(SIGNATURE_PREFIX)
        .and_then(hex_tag)
        .is_some()
}

/// `sha256=` sesudah awalan: tepat 64 heksadesimal (huruf besar-kecil bebas).
fn hex_tag(s: &str) -> Option<[u8; SHA256_LEN]> {
    if s.len() != SHA256_LEN * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; SHA256_LEN];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Butir payload sesudah diurai.
pub enum Parsed {
    /// Pesan teks dalam jendela replay.
    Message(InboundMessage),
    /// Tidak diproses.
    Skipped(MetaClass),
}

/// Nomor `from` Cloud API (digit, kode negara tanpa `+` `[SRC-1981, usulan]`) ke bentuk simpan; hanya +62 (ADR-032
/// butir 6). Nilai lain (BSUID saja, negara lain, bentuk lokal) = tanpa nomor.
fn sender(from: Option<&str>) -> Option<phone_id::LoginPhone> {
    let f = from?;
    if f.len() > 20 || !f.starts_with("62") || !f.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    phone_id::normalize_login(&format!("+{f}")).ok()
}

/// Urai payload yang SUDAH lolos tanda tangan. JSON rusak atau `object` bukan WhatsApp = satu butir
/// [`MetaClass::Malformed`]. Selebihnya per butir: `entry`, `changes`, atau `messages` yang bukan larik, dan pesan
/// yang bentuknya tidak dikenal (misalnya tanpa `id`), masing-masing menjadi satu butir [`MetaClass::Malformed`]
/// tanpa menggugurkan butir lain (TD-785).
pub fn parse(raw: &[u8], now_unix: u64) -> Vec<Parsed> {
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return vec![Parsed::Skipped(MetaClass::Malformed)];
    };
    if root.get("object").and_then(serde_json::Value::as_str) != Some(OBJECT_WHATSAPP) {
        return vec![Parsed::Skipped(MetaClass::Malformed)];
    }
    let mut out = Vec::new();
    for entry in array(root.get("entry"), &mut out) {
        for change in array(entry.get("changes"), &mut out) {
            if change.get("field").and_then(serde_json::Value::as_str) != Some("messages") {
                continue;
            }
            // Perubahan tanpa `messages` (mis. `statuses` pesan keluar) tidak menghasilkan butir.
            let messages = change.get("value").and_then(|v| v.get("messages"));
            for m in array(messages, &mut out) {
                out.push(message(m, now_unix));
            }
        }
    }
    out
}

/// Isi larik; tidak ada (atau `null`) = kosong; ada tetapi bukan larik = satu butir [`MetaClass::Malformed`].
fn array<'a>(v: Option<&'a serde_json::Value>, out: &mut Vec<Parsed>) -> &'a [serde_json::Value] {
    match v {
        None | Some(serde_json::Value::Null) => &[],
        Some(serde_json::Value::Array(a)) => a,
        Some(_) => {
            out.push(Parsed::Skipped(MetaClass::Malformed));
            &[]
        }
    }
}

/// Satu butir `messages[]`.
fn message(v: &serde_json::Value, now_unix: u64) -> Parsed {
    let Ok(m) = Message::deserialize(v) else {
        return Parsed::Skipped(MetaClass::Malformed);
    };
    let Some(id) = m.id.filter(|i| !i.is_empty()) else {
        return Parsed::Skipped(MetaClass::Malformed);
    };
    let fresh = m
        .timestamp
        .as_deref()
        .and_then(|t| t.parse::<u64>().ok())
        .is_some_and(|t| {
            t.saturating_add(REPLAY_PAST_SECONDS) >= now_unix
                && t <= now_unix.saturating_add(REPLAY_FUTURE_SECONDS)
        });
    if !fresh {
        return Parsed::Skipped(MetaClass::Stale);
    }
    let (true, Some(text)) = (m.kind == "text", m.text) else {
        return Parsed::Skipped(MetaClass::NotText);
    };
    Parsed::Message(InboundMessage {
        sender: sender(m.from.as_deref()),
        text: text.body,
        provider_message_id: id,
    })
}
