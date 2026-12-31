//! Relay kode masuk WhatsApp untuk Keycloak (A32-T3, ADR-032 butir 3-5; modul kritis T1).
//!
//! Satu instans per host Keycloak di jaringan Docker khusus, HTTPS dengan token pembawa, tanpa database.
//! Relay menentukan kode, menyerahkannya ke [`OtpSender`], dan hanya mengembalikan MAC berkunci; teks kode tidak
//! pernah keluar dari proses selain ke pengirim. Kode, nomor, dan badan permintaan tidak pernah dicatat.
//!
//! Penjaga kode tetap lapis 1: [`StaticSender`] hanya dapat dibuat dengan [`DemoEnv`], yang tidak punya nilai
//! production. Adaptor kode keluar WhatsApp lewat WABLAS ([`wablas`], A32-T10) juga hanya dapat dibuat dengan
//! [`DemoEnv`] (demo dan staging, KEPUTUSAN-4010); production tetap `OTP_SENDER=none`.
//!
//! Reverse OTP (ADR-037): listener kedua [`webhook`] khusus webhook WhatsApp Cloud API (Meta) di belakang Caddy,
//! memakai penyimpanan tantangan yang sama; di production hanya bersama [`DisabledSender`] (`OTP_SENDER=none`, TD-785).
//!
//! Status batas laju dan idempotensi ada di memori per host: hilang saat restart dan efektif dua kali lipat di dua
//! host. Diterima untuk demo; sebelum production dicatat sebagai penerimaan risiko atau dipindah ke penyimpanan
//! bersama (KEPUTUSAN-758, TD-159). Deteksi brute force Keycloak yang persisten tetap batas atas tebakan.

mod challenge;
pub mod limits;
pub mod mac;
pub mod meta;
pub mod reverse;
mod sender;
mod server;
mod tls;
pub mod wablas;
pub mod webhook;

pub use challenge::{
    Challenge, ChallengeRequest, MAX_IDEMPOTENCY_ENTRIES, Outcome, Purpose, REALMS, Relay,
    RelayLimits,
};
pub use mac::{MacFields, MacKey, MacKeyError};
pub use sender::{
    ConfiguredSender, DemoEnv, DisabledSender, InvalidStaticCode, OtpSender, SendOutcome,
    SenderMode, StaticSender, is_code_format, random_code,
};
pub use server::{
    BearerKey, HEADER_READ_TIMEOUT, MAX_BODY_BYTES, ServerSettings, TLS_HANDSHAKE_TIMEOUT, serve,
};
pub use tls::{TlsSetupError, server_tls};
pub use tokio_rustls::TlsAcceptor;

/// Umur kode (detik) `[KEPUTUSAN-463]`.
pub const CODE_TTL_SECONDS: u64 = 300;
/// Umur entri idempotensi (detik). Dipersempit dari 10 menit (ADR-032 butir 3) menjadi umur kode
/// (KEPUTUSAN-757 syarat c): ulangan tidak pernah mengembalikan tantangan yang kodenya sudah kedaluwarsa, dan
/// sisa umur pada ulangan dihitung dari pembuatan pertama. Kontrak: Keycloak tidak boleh menyimpan ulangan sebagai
/// tantangan baru (penghitung percobaan tidak boleh kembali ke nol); Keycloak selalu memakai kunci baru per kirim.
pub const IDEMPOTENCY_SECONDS: u64 = CODE_TTL_SECONDS;
/// Plafon `OTP_RELAY_GLOBAL_PER_MINUTE`. Entri idempotensi yang menetap hanya tantangan yang terbit, paling banyak
/// anggaran global x umur entri (dalam menit); plafon ini menjaga jumlah itu di bawah [`MAX_IDEMPOTENCY_ENTRIES`]
/// dengan sisa untuk permintaan yang sedang berjalan, sehingga peta tidak pernah penuh pada konfigurasi yang sah
/// (review keamanan d3ae443, butir Info TD-159).
pub const MAX_GLOBAL_PER_MINUTE: usize = 5_000;
const _: () = assert!(
    MAX_GLOBAL_PER_MINUTE * (IDEMPOTENCY_SECONDS as usize).div_ceil(60) < MAX_IDEMPOTENCY_ENTRIES
);
