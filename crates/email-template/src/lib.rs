//! Mesin templat email transaksional (US-1001, UI-04 / D-F02, KEPUTUSAN-175); murni, tanpa I/O dan dependensi.
//!
//! Rancangan anti-kebocoran (AB-73, ADR-005, NFR-PRIV): judul dan kalimat kejadian adalah `&'static str` dari
//! katalog ([`catalog`]); satu-satunya teks dinamis adalah nama sapaan opsional, nomor rujukan bervalidasi
//! (karakter terbatas), tautan aplikasi bervalidasi (https tanpa query, fragmen, userinfo, `;`, dan `%`; ini bentuk statis,
//! bukan jaminan ketiadaan token di path, allowlist host dari konfigurasi: TD-136), kontak layanan pelanggan dari konfigurasi,
//! blok bukti pembayaran bertipe sempit (US-804 AC1, KEPUTUSAN-1806; lihat [`PaymentReceipt`]), dan blok jadwal
//! layanan korporat bertipe sempit (US-1911 AC1, KEPUTUSAN-1809; lihat [`ServiceSchedule`]), dan blok rincian pemberian
//! sub-peran sensitif untuk email admin Ruang Sehat (US-208 AC8, US-1003 bagian admin; lihat [`RoleGrantNotice`]). Semua teks dinamis
//! di-escape untuk HTML.
//! Tanpa gambar jarak jauh dan tanpa piksel pelacak (KEPUTUSAN-175). Antarmuka hanya Bahasa Indonesia
//! (NFR-LOC-01), jadi tidak ada pemilihan bahasa per penerima; yang bervariasi per penerima hanya sapaan.
//!
//! Teks (copy) di katalog berstatus DRAF: PRD hanya menetapkan kejadian dan batasan isi, bukan kalimatnya
//! `[TIDAK DIKETAHUI]` sampai disetujui user. Kontak layanan pelanggan juga `[TIDAK DIKETAHUI]`, sehingga
//! [`Branding`] mewajibkannya dari konfigurasi dan tidak ada nilai bawaan.

mod base64;
pub mod catalog;
mod escape;
mod mime;
mod receipt;
mod render;
mod role_grant;
mod schedule;
mod types;

pub use mime::mime_message;
pub use receipt::{PaymentReceipt, ReceiptAmounts, ReceiptTime};
pub use render::{RenderedEmail, render};
pub use role_grant::{GrantParty, RoleGrantNotice, SensitiveSubRole};
pub use schedule::{ScheduleTime, ScheduleZone, ServiceSchedule};
pub use types::{
    AppLink, Branding, Notification, Recipient, Reference, SupportContact, TemplateError,
};
