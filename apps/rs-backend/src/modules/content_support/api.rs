//! Antarmuka publik modul `content_support` untuk perakitan aplikasi (`app.rs`, `cli.rs`).
//!
//! US-1103/US-1104: dependensi use case tiket keluhan ([`ComplaintServices`]). Keyring DEK (OpenBao Transit)
//! dipakai membuat dan membuka DEK wadah `complaint_ticket` (ADR-013). Pool dan jam diambil dari `AppState`,
//! sehingga konstruktor `AppServices` yang dipakai banyak test tidak berubah; tanpa pemasangan
//! (`AppState::with_complaints`) endpoint tiket menjawab `503`, bukan berjalan tanpa enkripsi.

use crypto::DataKeyring;
use std::fmt;
use std::sync::Arc;

/// Dependensi use case tiket keluhan (dirakit sekali saat start; murah dibagi lewat `Arc`).
pub struct ComplaintServices {
    pub(super) keyring: Arc<dyn DataKeyring>,
}

impl ComplaintServices {
    /// `keyring` = DEK lewat OpenBao Transit (sama dengan keyring use case identitas).
    pub fn new(keyring: Arc<dyn DataKeyring>) -> Self {
        Self { keyring }
    }
}

impl fmt::Debug for ComplaintServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComplaintServices").finish_non_exhaustive()
    }
}
