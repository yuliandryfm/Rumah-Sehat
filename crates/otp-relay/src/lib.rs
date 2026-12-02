//! Relay kode masuk WhatsApp untuk Keycloak (A32-T3, ADR-032 butir 3-5; modul kritis T1).
//!
//! Satu instans per host Keycloak di jaringan Docker khusus, HTTPS dengan token pembawa, tanpa database.
//! Relay menentukan kode, menyerahkannya ke [`OtpSender`], dan hanya mengembalikan MAC berkunci; teks kode tidak
//! pernah keluar dari proses selain ke pengirim. Kode, nomor, dan badan permintaan tidak pernah dicatat.
//!
//! Penjaga kode tetap lapis 1: [`StaticSender`] hanya dapat dibuat dengan [`DemoEnv`], yang tidak punya nilai
//! production. Adaptor `whatsapp` (A32-T10) belum ada.
//!
//! Status batas laju dan idempotensi ada di memori per host: hilang saat restart dan efektif dua kali lipat di dua
//! host. Diterima untuk demo; sebelum production dicatat sebagai penerimaan risiko atau dipindah ke penyimpanan
//! bersama (KEPUTUSAN-758, TD-159). Deteksi brute force Keycloak yang persisten tetap batas atas tebakan.

mod challenge;
pub mod limits;
pub mod mac;
mod sender;
mod server;
mod tls;

pub use challenge::{Challenge, ChallengeRequest, Outcome, Purpose, Relay, RelayLimits};
pub use mac::{MacFields, MacKey, MacKeyError};
pub use sender::{
    DemoEnv, InvalidStaticCode, OtpSender, SendOutcome, SenderMode, StaticSender, is_code_format,
};
pub use server::{BearerKey, MAX_BODY_BYTES, ServerSettings, serve};
pub use tls::{TlsSetupError, server_tls};
pub use tokio_rustls::TlsAcceptor;

/// Umur kode (detik) `[KEPUTUSAN-463]`.
pub const CODE_TTL_SECONDS: u64 = 300;
/// Umur entri idempotensi (detik). Dipersempit dari 10 menit (ADR-032 butir 3) menjadi umur kode
/// (KEPUTUSAN-757 syarat c): ulangan tidak pernah mengembalikan tantangan yang kodenya sudah kedaluwarsa, dan
/// sisa umur pada ulangan dihitung dari pembuatan pertama. Kontrak: Keycloak tidak boleh menyimpan ulangan sebagai
/// tantangan baru (penghitung percobaan tidak boleh kembali ke nol); Keycloak selalu memakai kunci baru per kirim.
pub const IDEMPOTENCY_SECONDS: u64 = CODE_TTL_SECONDS;
