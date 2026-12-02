//! Normalisasi nomor HP Indonesia. Fungsi murni tanpa I/O; galat tidak membawa nilai masukan (ADR-005).
//!
//! Bentuk simpan selalu `+62` diikuti 8-13 digit `[KEPUTUSAN-194]`. Dua pintu masuk:
//! - [`normalize_profile`]: aturan profil dan alamat pasien (US-105 AC1a), tidak berubah;
//! - [`normalize_login`]: nomor kode masuk WhatsApp (ADR-032 butir 6). Bentuk ketikan lebih luas (`.`, `(`, `)`,
//!   awalan `62`), tetapi `00...`, nol sesudah kode negara (KEPUTUSAN-756), dan ketikan panjang ditolak.
//!
//! Awalan nomor seluler dan batas panjang dari sumber resmi E.164 `[TIDAK DIKETAHUI]`; batas di sini hanya
//! KEPUTUSAN-194. Kepemilikan nomor tidak diperiksa di sini.

/// Kode negara di bentuk simpan.
pub const COUNTRY_PREFIX: &str = "+62";
/// Jumlah digit minimum setelah kode negara `[KEPUTUSAN-194]`.
pub const MIN_DIGITS: usize = 8;
/// Jumlah digit maksimum setelah kode negara `[KEPUTUSAN-194]`.
pub const MAX_DIGITS: usize = 13;
/// Panjang ketikan maksimum untuk nomor kode masuk, dalam karakter (ADR-032 butir 6).
pub const MAX_LOGIN_INPUT_CHARS: usize = 20;

/// Aturan profil menolak nomor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfilePhoneError {
    /// Awalan bukan `+62` atau `0`.
    Prefix,
    /// Sisa bukan 8-13 digit ASCII.
    Digits,
}

/// Aturan nomor kode masuk menolak nomor. `Display` = pesan untuk pengguna, tanpa nilai masukan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPhoneError {
    /// Bukan nomor Indonesia.
    Prefix,
    /// Sisa bukan 8-13 digit ASCII.
    Digits,
    /// Angka 0 tepat sesudah kode negara (KEPUTUSAN-756).
    TrunkZero,
    /// Ketikan melebihi [`MAX_LOGIN_INPUT_CHARS`].
    TooLong,
}

impl std::fmt::Display for LoginPhoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Prefix => "Hanya nomor Indonesia (+62) yang dapat dipakai",
            Self::Digits => "Nomor harus berisi 8 sampai 13 digit setelah kode negara",
            Self::TrunkZero => "Jangan tulis angka 0 setelah 62. Contoh: +62812... atau 0812...",
            Self::TooLong => "Nomor terlalu panjang",
        })
    }
}

impl std::error::Error for LoginPhoneError {}

/// Nomor kode masuk dalam bentuk simpan. `Debug` dan `Display` hanya menampilkan 4 digit terakhir (ADR-032 butir 5
/// baris "Log", ADR-005); nomor lengkap hanya lewat [`LoginPhone::expose`], yang dipanggil di tempat nomor memang
/// harus keluar (kirim pesan, simpan atribut, bahan MAC). Tidak ada `Serialize` agar nomor tidak ikut log terstruktur.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LoginPhone(String);

impl LoginPhone {
    /// Membungkus nilai yang sudah dalam bentuk simpan (misalnya atribut yang dibaca kembali); `None` bila bukan.
    pub fn from_stored(value: &str) -> Option<Self> {
        is_login_stored_form(value).then(|| Self(value.to_owned()))
    }

    /// Nomor lengkap `+62...`. Jangan diteruskan ke log, metrik, atau pesan galat.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Empat digit terakhir, untuk log dan tampilan tersamar.
    pub fn last4(&self) -> &str {
        self.0.get(self.0.len().saturating_sub(4)..).unwrap_or("")
    }
}

impl std::fmt::Display for LoginPhone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "***{}", self.last4())
    }
}

impl std::fmt::Debug for LoginPhone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LoginPhone(***{})", self.last4())
    }
}

fn strip(input: &str, separators: &[char]) -> String {
    input.chars().filter(|c| !separators.contains(c)).collect()
}

fn valid_rest(rest: &str) -> bool {
    rest.chars().all(|c| c.is_ascii_digit()) && (MIN_DIGITS..=MAX_DIGITS).contains(&rest.len())
}

/// Aturan profil (US-105 AC1a): spasi dan tanda hubung dibuang, awalan `+62` atau `0`.
pub fn normalize_profile(input: &str) -> Result<String, ProfilePhoneError> {
    let cleaned = strip(input, &[' ', '-']);
    let rest = cleaned
        .strip_prefix(COUNTRY_PREFIX)
        .or_else(|| cleaned.strip_prefix('0'))
        .ok_or(ProfilePhoneError::Prefix)?;
    if !valid_rest(rest) {
        return Err(ProfilePhoneError::Digits);
    }
    Ok(format!("{COUNTRY_PREFIX}{rest}"))
}

/// Nomor kode masuk (ADR-032 butir 6): spasi, `-`, `.`, `(`, `)` dibuang; awalan `+62`, `62`, atau `0`.
pub fn normalize_login(input: &str) -> Result<LoginPhone, LoginPhoneError> {
    if input.chars().count() > MAX_LOGIN_INPUT_CHARS {
        return Err(LoginPhoneError::TooLong);
    }
    let cleaned = strip(input, &[' ', '-', '.', '(', ')']);
    // `00<kode negara>` berawalan `0` tetapi bukan nomor nasional (ADR-032 butir 6).
    if cleaned.starts_with("00") {
        return Err(LoginPhoneError::Prefix);
    }
    let rest = cleaned
        .strip_prefix(COUNTRY_PREFIX)
        .or_else(|| cleaned.strip_prefix("62"))
        .or_else(|| cleaned.strip_prefix('0'))
        .ok_or(LoginPhoneError::Prefix)?;
    // KEPUTUSAN-756: satu nomor tidak boleh punya dua bentuk simpan (batas laju per nomor dapat dihindari).
    if rest.starts_with('0') {
        return Err(LoginPhoneError::TrunkZero);
    }
    if !valid_rest(rest) {
        return Err(LoginPhoneError::Digits);
    }
    Ok(LoginPhone(format!("{COUNTRY_PREFIX}{rest}")))
}

/// Benar bila `value` sudah dalam bentuk simpan nomor kode masuk.
pub fn is_login_stored_form(value: &str) -> bool {
    value
        .strip_prefix(COUNTRY_PREFIX)
        .is_some_and(|rest| valid_rest(rest) && !rest.starts_with('0'))
}
