//! Antarmuka publik modul `content_support` untuk perakitan aplikasi (`app.rs`, `cli.rs`, `config.rs`).
//!
//! US-1103/US-1104: dependensi use case tiket keluhan ([`ComplaintServices`]). Keyring DEK (OpenBao Transit)
//! dipakai membuat dan membuka DEK wadah `complaint_ticket` (ADR-013). Pool dan jam diambil dari `AppState`,
//! sehingga konstruktor `AppServices` yang dipakai banyak test tidak berubah; tanpa pemasangan
//! (`AppState::with_complaints`) endpoint tiket menjawab `503`, bukan berjalan tanpa enkripsi.
//!
//! Batas penggunaan ([`ComplaintLimits`]) dihitung di Valkey dengan pola batas NIK (`incr_with_ttl`, jendela
//! tetap 24 jam, gagal-tertutup: Valkey tidak tersedia = `503`). Angka bawaan adalah NILAI SEMENTARA,
//! menunggu konfirmasi user (KEPUTUSAN-568); PRD tidak menetapkan angkanya.

use crypto::DataKeyring;
use std::fmt;
use std::sync::Arc;
use valkey::Valkey;

/// Batas penggunaan tiket keluhan. Semua nilai >= 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComplaintLimits {
    /// Tiket baru per pasien per 24 jam (jendela tetap, Valkey).
    pub tickets_per_day: i64,
    /// Balasan pasien per pasien per 24 jam (jendela tetap, Valkey).
    pub replies_per_day: i64,
    /// Tiket yang belum Selesai per pasien (dihitung dari database).
    pub open_tickets: i64,
    /// Pesan per tiket per sisi (pasien, dan staf termasuk catatan rekanan; dihitung terpisah, batas teknis
    /// sekaligus batas ukuran respons detail).
    pub messages_per_ticket: i64,
}

impl ComplaintLimits {
    /// Nilai sementara, menunggu konfirmasi user (KEPUTUSAN-568, TD-96).
    pub const DEFAULT: Self = Self {
        tickets_per_day: 5,
        replies_per_day: 30,
        open_tickets: 10,
        messages_per_ticket: 200,
    };
}

impl Default for ComplaintLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Dependensi use case tiket keluhan (dirakit sekali saat start; murah dibagi lewat `Arc`).
pub struct ComplaintServices {
    pub(super) keyring: Arc<dyn DataKeyring>,
    pub(super) valkey: Valkey,
    pub(super) limits: ComplaintLimits,
    pub(super) partner_forwarding: bool,
}

impl ComplaintServices {
    /// `keyring` = DEK lewat OpenBao Transit (sama dengan keyring use case identitas); `valkey` = penghitung batas;
    /// `partner_forwarding` = endpoint penerusan ke rekanan aktif (bawaan MATI; production wajib mati sampai
    /// tabel partner dan FK dari TD-94 ada, KEPUTUSAN-567).
    pub fn new(
        keyring: Arc<dyn DataKeyring>,
        valkey: Valkey,
        limits: ComplaintLimits,
        partner_forwarding: bool,
    ) -> Self {
        Self {
            keyring,
            valkey,
            limits,
            partner_forwarding,
        }
    }
}

impl fmt::Debug for ComplaintServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComplaintServices")
            .field("limits", &self.limits)
            .field("partner_forwarding", &self.partner_forwarding)
            .finish_non_exhaustive()
    }
}
