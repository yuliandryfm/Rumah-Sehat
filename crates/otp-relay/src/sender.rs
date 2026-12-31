//! Port pengirim kode (ADR-032 butir 3 dan 4).

use crypto::{SecretBytes, secret_bytes};
use phone_id::LoginPhone;
use std::future::Future;

/// Panjang kode (karakter).
pub const CODE_LEN: usize = 6;

/// Kode contoh yang sudah tertulis di dokumen publik repo (ADR-032 butir 4, CR-041). Ditolak di staging: nilai
/// staging wajib berbeda dari contoh dan diputar berkala (syarat pra-production 5, review keamanan b83bd8c).
pub const PUBLISHED_EXAMPLE_CODES: &[&str] = &["A1B2C3"];

/// Jenis pengirim yang dilaporkan ke Keycloak (`sender_mode`). Enum tertutup, sama dengan `SenderMode` provider
/// Keycloak (`static`, `whatsapp`); `none` tidak pernah sampai ke Keycloak karena rutenya 404.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderMode {
    /// Kode tetap demo, tanpa pengiriman.
    Static,
    /// Jalur kode keluar mati (`OTP_SENDER=none`, ADR-037 butir 8a): rute `/otp/v1/challenges` 404. Satu-satunya
    /// pengirim yang boleh di production (TD-785), bersama `OTP_INBOUND=meta_cloud_api`.
    Disabled,
    /// Kode acak CSPRNG yang dikirim lewat WhatsApp (A32-T10; penyedia demo/staging: WABLAS, KEPUTUSAN-4010).
    Whatsapp,
}

impl SenderMode {
    /// Nilai kontrak.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Disabled => "none",
            Self::Whatsapp => "whatsapp",
        }
    }
}

/// Hasil penyerahan kode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// Diterima.
    Accepted,
    /// Gagal sementara (503).
    Temporary,
    /// Nomor ditolak permanen (422).
    Permanent,
}

/// Pengirim kode. Hanya menerima nomor dan kode, tanpa identitas atau tujuan (KEPUTUSAN-474).
pub trait OtpSender: Send + Sync + 'static {
    /// Jenis pengirim.
    fn mode(&self) -> SenderMode;
    /// Kode untuk tantangan baru; `None` = gagal sementara.
    fn new_code(&self) -> Option<SecretBytes>;
    /// Menyerahkan kode untuk `recipient`. Nomor lengkap hanya lewat `recipient.expose()`.
    fn send(
        &self,
        recipient: &LoginPhone,
        code: &SecretBytes,
    ) -> impl Future<Output = SendOutcome> + Send;
}

/// Lingkungan yang boleh memakai kode tetap `[USER]` P32-6 A. Sengaja tanpa nilai production: adaptor `static` di
/// production tidak dapat dinyatakan di kode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoEnv {
    /// Laptop developer dan test.
    Local,
    /// Staging.
    Staging,
}

/// Kode tetap tidak berformat `^[A-Z0-9]{6}$` (tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidStaticCode;

impl std::fmt::Display for InvalidStaticCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("kode tetap relay tidak valid")
    }
}

impl std::error::Error for InvalidStaticCode {}

/// `^[A-Z0-9]{6}$`.
pub fn is_code_format(code: &str) -> bool {
    code.len() == CODE_LEN
        && code
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Kode acak [`CODE_LEN`] simbol dari [`crate::reverse::ALPHABET`] (31 simbol, ADR-032 butir 5), *rejection
/// sampling* dari CSPRNG OS. `None` bila CSPRNG gagal (gagal sementara).
pub fn random_code() -> Option<SecretBytes> {
    random_symbols(CODE_LEN).ok().map(secret_bytes)
}

/// `n` simbol acak dari [`crate::reverse::ALPHABET`] (dipakai juga token reverse OTP).
pub(crate) fn random_symbols(n: usize) -> Result<Vec<u8>, crypto::CryptoError> {
    let alphabet = crate::reverse::ALPHABET;
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let mut buf = [0u8; 32];
        crypto::fill_random(&mut buf)?;
        for b in buf {
            // 248 = 31 x 8: sisa di atasnya dibuang agar sebaran rata.
            if b < 248
                && out.len() < n
                && let Some(c) = alphabet.get(usize::from(b % 31))
            {
                out.push(*c);
            }
        }
    }
    Ok(out)
}

/// Adaptor kode tetap demo.
pub struct StaticSender {
    env: DemoEnv,
    code: SecretBytes,
}

impl std::fmt::Debug for StaticSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StaticSender({:?})", self.env)
    }
}

impl StaticSender {
    /// Membuat adaptor; kode wajib `^[A-Z0-9]{6}$`, dan di staging bukan kode contoh publik.
    pub fn new(env: DemoEnv, code: &str) -> Result<Self, InvalidStaticCode> {
        if !is_code_format(code)
            || (env == DemoEnv::Staging && PUBLISHED_EXAMPLE_CODES.contains(&code))
        {
            return Err(InvalidStaticCode);
        }
        Ok(Self {
            env,
            code: secret_bytes(code.as_bytes().to_vec()),
        })
    }
}

impl OtpSender for StaticSender {
    fn mode(&self) -> SenderMode {
        SenderMode::Static
    }

    fn new_code(&self) -> Option<SecretBytes> {
        Some(secret_bytes(self.code.expose().to_vec()))
    }

    async fn send(&self, _recipient: &LoginPhone, _code: &SecretBytes) -> SendOutcome {
        SendOutcome::Accepted
    }
}

/// Pengirim mati (`OTP_SENDER=none`): tidak pernah membangkitkan atau mengirim kode. Server menjawab 404 untuk rute
/// kode keluar sebelum pengirim dipanggil; [`OtpSender::new_code`] tetap `None` sebagai lapis kedua (gagal-tertutup).
#[derive(Debug, Clone, Copy, Default)]
pub struct DisabledSender;

impl OtpSender for DisabledSender {
    fn mode(&self) -> SenderMode {
        SenderMode::Disabled
    }

    fn new_code(&self) -> Option<SecretBytes> {
        None
    }

    async fn send(&self, _recipient: &LoginPhone, _code: &SecretBytes) -> SendOutcome {
        SendOutcome::Permanent
    }
}

/// Pengirim pilihan konfigurasi (`OTP_SENDER`), satu tipe untuk [`crate::Relay`].
#[derive(Debug)]
pub enum ConfiguredSender {
    /// `static` (hanya [`DemoEnv`]).
    Static(StaticSender),
    /// `none`.
    Disabled(DisabledSender),
    /// `wablas` (hanya [`DemoEnv`], KEPUTUSAN-4010).
    Wablas(crate::wablas::WablasSender),
}

impl OtpSender for ConfiguredSender {
    fn mode(&self) -> SenderMode {
        match self {
            Self::Static(s) => s.mode(),
            Self::Disabled(s) => s.mode(),
            Self::Wablas(s) => s.mode(),
        }
    }

    fn new_code(&self) -> Option<SecretBytes> {
        match self {
            Self::Static(s) => s.new_code(),
            Self::Disabled(s) => s.new_code(),
            Self::Wablas(s) => s.new_code(),
        }
    }

    async fn send(&self, recipient: &LoginPhone, code: &SecretBytes) -> SendOutcome {
        match self {
            Self::Static(s) => s.send(recipient, code).await,
            Self::Disabled(s) => s.send(recipient, code).await,
            Self::Wablas(s) => s.send(recipient, code).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: ADR-032 butir 4 (format kode tetap), nilai tidak bocor di galat atau Debug
    #[test]
    fn static_code_format_is_enforced_without_leaking() {
        for bad in [
            "", "ZZ9ZZ", "ZZ9ZZ99", "zz9zz9", "ZZ9 Z9", "ZZ9ZZ\n", "ZZ9ZZ-", "ZZ9ZÉ",
        ] {
            let e = StaticSender::new(DemoEnv::Local, bad).err();
            assert_eq!(e, Some(InvalidStaticCode), "{bad:?}");
        }
        let s = StaticSender::new(DemoEnv::Staging, "ZZ9ZZ9").unwrap();
        assert!(!format!("{s:?}").contains("ZZ9"));
        assert!(!InvalidStaticCode.to_string().contains("ZZ9"));
    }

    // trace: ADR-032 butir 5 (alfabet 31 simbol, 6 karakter), A32-T10
    #[test]
    fn random_code_uses_the_31_symbol_alphabet() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let c = random_code().unwrap();
            assert_eq!(c.expose().len(), CODE_LEN);
            assert!(
                c.expose()
                    .iter()
                    .all(|b| crate::reverse::ALPHABET.contains(b))
            );
            assert!(is_code_format(std::str::from_utf8(c.expose()).unwrap()));
            seen.insert(c.expose().to_vec());
        }
        assert!(seen.len() > 190, "kode acak berulang terlalu sering");
        assert_eq!(SenderMode::Whatsapp.as_str(), "whatsapp");
    }

    // trace: review keamanan b83bd8c, syarat pra-production 5 (kode contoh publik dilarang di staging)
    #[test]
    fn published_example_code_is_refused_in_staging() {
        for code in PUBLISHED_EXAMPLE_CODES {
            assert!(is_code_format(code));
            assert_eq!(
                StaticSender::new(DemoEnv::Staging, code).err(),
                Some(InvalidStaticCode)
            );
            assert!(StaticSender::new(DemoEnv::Local, code).is_ok());
        }
    }
}
