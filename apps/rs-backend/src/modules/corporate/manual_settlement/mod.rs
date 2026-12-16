//! Catatan penyelesaian kasus khusus dan penutupan manual pesanan korporat oleh Keuangan (US-1925, CR-057 Paket 5B;
//! BR-141, AB-82, UP-80; ADR-004, ADR-013, ADR-015, ADR-018, ADR-036 butir 8; `[USER]` P6, Q5 = A, KEPUTUSAN-1619,
//! KEPUTUSAN-1638, KEPUTUSAN-1639). Modul kritis T1 (uang, enkripsi).
//!
//! Dua alur, keduanya empat mata (pengaju dan penyetuju berbeda, `3147`):
//! - **Catatan penyelesaian** (`note.rs`, AC1–AC4): Keuangan mencatat kasus yang diselesaikan di luar aplikasi (dana
//!   ganda, nominal berbeda, dana sesudah batal, split gagal, penyelesaian sesudah bayar) dengan nominal, pihak terkait,
//!   ringkasan (terenkripsi, wadah `manual_settlement_note`), dan bukti (berkas `bank_transfer_proof`, URL berumur
//!   pendek + E-05). Catatan immutable; koreksi = catatan pembalik yang merujuk catatan asal yang sudah disetujui.
//!   Status invoice dan pesanan tidak berubah dan aplikasi tidak memindahkan uang.
//! - **Penutupan manual pesanan** (`closure.rs`, AC5–AC9): Keuangan mengajukan penutupan pesanan "Lunas, menunggu
//!   jadwal" atau "Terjadwal" dengan alasan (terenkripsi, wadah `order_manual_closure`), Keuangan lain menyetujui atau
//!   menolak. Persetujuan dalam satu transaksi beraudit: pesanan → "Ditutup manual" (pelaku penyetuju), pesan ke klinik
//!   pelaksana lewat outbox penerusan pesanan, email ke HR aktif tanpa nominal; invoice tidak disentuh.
//!
//! Database menegakkan ulang empat mata (CHECK + FK komposit), status asal terkini, satu pengajuan menunggu, satu
//! pembalik hidup, dan penulisan "Ditutup manual" hanya dengan keputusan persetujuan yang cocok (trigger penjaga,
//! migrasi `20261217300000`). Isi ringkasan, alasan, dan bukti tidak pernah masuk log maupun audit trail.

mod closure;
mod dto;
mod http;
mod note;
mod repo;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice catatan penyelesaian dan penutupan manual (Keuangan).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
}
