//! Tipe masukan bervalidasi. Debug tidak menampilkan isi (nama, rujukan, kontak).

use crate::escape::clean_text;
use crate::receipt::PaymentReceipt;
use crate::role_grant::RoleGrantNotice;
use crate::schedule::ServiceSchedule;
use std::fmt;

/// Galat validasi masukan templat (tanpa nilai masukan di pesan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateError {
    /// Nomor rujukan kosong, terlalu panjang, atau berisi karakter di luar `A-Z a-z 0-9 - _ / .`.
    InvalidReference,
    /// Tautan bukan https, memuat query, fragmen, userinfo, spasi, atau karakter berbahaya, atau terlalu panjang.
    InvalidLink,
    /// Kontak layanan pelanggan kosong atau terlalu panjang.
    InvalidContact,
    /// Bukti pembayaran tidak sah: nomor transaksi, waktu, nama, atau nominal di luar batas, atau total tidak sama
    /// dengan jumlah baris.
    InvalidReceipt,
    /// Jadwal layanan tidak sah: waktu di luar batas atau nama layanan kosong/terlalu panjang.
    InvalidSchedule,
    /// Rincian pemberian sub-peran tidak sah: nama atau email pihak kosong/terlalu panjang, email tanpa `@`, sub-peran
    /// bukan sub-peran sensitif, atau waktu di luar batas.
    InvalidRoleGrant,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidReference => "invalid_reference",
            Self::InvalidLink => "invalid_link",
            Self::InvalidContact => "invalid_contact",
            Self::InvalidReceipt => "invalid_receipt",
            Self::InvalidSchedule => "invalid_schedule",
            Self::InvalidRoleGrant => "invalid_role_grant",
        })
    }
}

impl std::error::Error for TemplateError {}

/// Nomor rujukan (mis. nomor pesanan) dengan label tetap dari katalog.
#[derive(Clone, PartialEq, Eq)]
pub struct Reference {
    pub(crate) label: &'static str,
    pub(crate) value: String,
}

impl Reference {
    /// Panjang maksimal nilai rujukan.
    pub const MAX_LEN: usize = 40;

    /// Rujukan berlabel `label` (konstanta katalog) dengan nilai bervalidasi.
    pub fn new(label: &'static str, value: &str) -> Result<Self, TemplateError> {
        let ok = !value.is_empty()
            && value.len() <= Self::MAX_LEN
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'));
        if ok {
            Ok(Self {
                label,
                value: value.to_owned(),
            })
        } else {
            Err(TemplateError::InvalidReference)
        }
    }
}

impl fmt::Debug for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reference(..)")
    }
}

/// Tautan tombol "Buka aplikasi Ruang Sehat". Hanya https tanpa query, fragmen, userinfo, `;`, dan `%` (menutup bentuk
/// token yang lazim). Ini BUKAN jaminan ketiadaan token: token masih dapat berada di segmen path. Tautan bertoken
/// memakai jenis terpisah (slice berikutnya, T1) dan allowlist host/path dari konfigurasi dicatat di TD-136.
#[derive(Clone, PartialEq, Eq)]
pub struct AppLink(String);

impl AppLink {
    /// Panjang maksimal tautan.
    pub const MAX_LEN: usize = 200;

    /// Memvalidasi tautan.
    pub fn new(url: &str) -> Result<Self, TemplateError> {
        let Some(rest) = url.strip_prefix("https://") else {
            return Err(TemplateError::InvalidLink);
        };
        let host = rest.split('/').next().unwrap_or("");
        let ok = url.len() <= Self::MAX_LEN
            && !host.is_empty()
            && !host.contains('@')
            && url.bytes().all(|b| {
                b.is_ascii_graphic()
                    && !matches!(
                        b,
                        b'"' | b'\'' | b'<' | b'>' | b'\\' | b'`' | b'?' | b'#' | b';' | b'%'
                    )
            });
        if ok {
            Ok(Self(url.to_owned()))
        } else {
            Err(TemplateError::InvalidLink)
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AppLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AppLink(..)")
    }
}

/// Teks kontak layanan pelanggan untuk kaki email. Nilainya `[TIDAK DIKETAHUI]` sampai ditetapkan user, jadi
/// berasal dari konfigurasi dan tidak punya nilai bawaan.
#[derive(Clone, PartialEq, Eq)]
pub struct SupportContact(String);

impl SupportContact {
    /// Panjang maksimal (karakter).
    pub const MAX_CHARS: usize = 120;

    /// Teks kontak setelah karakter kontrol dibuang; tidak boleh kosong.
    pub fn new(text: &str) -> Result<Self, TemplateError> {
        let t = clean_text(text);
        if t.is_empty() || t.chars().count() > Self::MAX_CHARS {
            Err(TemplateError::InvalidContact)
        } else {
            Ok(Self(t))
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SupportContact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SupportContact(..)")
    }
}

/// Unsur merek dan kaki email dari konfigurasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branding {
    /// Tujuan tombol "Buka aplikasi Ruang Sehat".
    pub app_link: AppLink,
    /// Kontak layanan pelanggan di kaki email.
    pub support: SupportContact,
}

/// Penerima: hanya sapaan yang bervariasi per penerima.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Recipient {
    display_name: Option<String>,
}

impl Recipient {
    /// Panjang maksimal nama sapaan (karakter).
    pub const MAX_NAME_CHARS: usize = 60;

    /// Penerima tanpa nama ("Halo,").
    pub fn anonymous() -> Self {
        Self::default()
    }

    /// Penerima dengan nama sapaan; karakter kontrol dibuang, nama kosong atau lebih panjang dari
    /// [`Self::MAX_NAME_CHARS`] menjadi sapaan tanpa nama (gagal-tertutup, tidak memotong di tengah).
    pub fn named(name: &str) -> Self {
        let n = clean_text(name);
        if n.is_empty() || n.chars().count() > Self::MAX_NAME_CHARS {
            Self::default()
        } else {
            Self {
                display_name: Some(n),
            }
        }
    }

    pub(crate) fn name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }
}

impl fmt::Debug for Recipient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Recipient(..)")
    }
}

/// Label tombol email pasien (tujuan: `Branding::app_link` pekerja email pasien).
pub(crate) const PATIENT_BUTTON_LABEL: &str = "Buka aplikasi Ruang Sehat";

/// Satu notifikasi: judul, kalimat, dan label tombol adalah konstanta katalog, bukan teks bebas (AB-73).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub(crate) subject: &'static str,
    pub(crate) title: &'static str,
    pub(crate) sentence: &'static str,
    pub(crate) button: &'static str,
    pub(crate) reference: Option<Reference>,
    pub(crate) receipt: Option<PaymentReceipt>,
    pub(crate) schedule: Option<ServiceSchedule>,
    pub(crate) role_grant: Option<RoleGrantNotice>,
}

impl Notification {
    /// Notifikasi pasien dari konstanta katalog (tombol "Buka aplikasi Ruang Sehat"). Hanya dapat dibentuk di crate
    /// ini (konstruktor katalog).
    pub(crate) const fn from_catalog(
        subject: &'static str,
        title: &'static str,
        sentence: &'static str,
    ) -> Self {
        Self::with_button(subject, title, sentence, PATIENT_BUTTON_LABEL)
    }

    /// Notifikasi dari konstanta katalog dengan label tombol sendiri (email HR korporat ke member area web).
    pub(crate) const fn with_button(
        subject: &'static str,
        title: &'static str,
        sentence: &'static str,
        button: &'static str,
    ) -> Self {
        Self {
            subject,
            title,
            sentence,
            button,
            reference: None,
            receipt: None,
            schedule: None,
            role_grant: None,
        }
    }

    /// Menambahkan nomor rujukan (nomor pesanan).
    #[must_use]
    pub fn with_reference(mut self, reference: Reference) -> Self {
        self.reference = Some(reference);
        self
    }

    /// Menambahkan blok bukti pembayaran (US-804 AC1; hanya untuk [`crate::catalog::payment_succeeded`]).
    #[must_use]
    pub fn with_receipt(mut self, receipt: PaymentReceipt) -> Self {
        self.receipt = Some(receipt);
        self
    }

    /// Menambahkan blok jadwal layanan (US-1911 AC1, KEPUTUSAN-1809; hanya untuk
    /// [`crate::catalog::corporate_order_scheduled`] dan [`crate::catalog::corporate_service_scheduled`]).
    #[must_use]
    pub fn with_schedule(mut self, schedule: ServiceSchedule) -> Self {
        self.schedule = Some(schedule);
        self
    }

    /// Menambahkan blok rincian pemberian sub-peran sensitif (US-208 AC8; hanya untuk
    /// [`crate::catalog::admin_sensitive_role_granted`]).
    #[must_use]
    pub fn with_role_grant(mut self, grant: RoleGrantNotice) -> Self {
        self.role_grant = Some(grant);
        self
    }

    /// Subjek email (konstanta).
    pub fn subject(&self) -> &'static str {
        self.subject
    }

    /// Label tombol tautan (konstanta). Tujuan tautan = `Branding::app_link` milik pekerja yang merender, sehingga
    /// email pasien dan email HR korporat memakai `Branding` masing-masing.
    pub fn button_label(&self) -> &'static str {
        self.button
    }
}
