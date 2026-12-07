//! Kuota email per alamat tujuan untuk pendaftaran dan kirim ulang verifikasi (F1-T50, F1-T51; US-101 AC2b, AC3;
//! klarifikasi §2.7 butir 3, KEPUTUSAN-192): paling banyak 1 email per 60 detik dan 5 email per 60 menit per
//! alamat. Kuota disimpan di Valkey (bersama untuk semua instans `api`) dengan kunci berbasis `account.id`
//! (alamat tujuan = email akun itu; Valkey hanya memuat ID, DD §0.10), diambil atomik lewat skrip Lua
//! (`Valkey::take_send_quota`). Valkey tidak tersedia = email tidak dikirim (gagal-tertutup, diam: respons ke
//! pendaftar tetap sama).

use foundation::Uuid;
use std::time::Duration;
use valkey::Valkey;

/// Jeda minimum antar-email ke satu alamat.
pub const COOLDOWN: Duration = Duration::from_secs(60);
/// Jendela batas per jam.
pub const WINDOW: Duration = Duration::from_secs(60 * 60);
/// Email per jendela per alamat.
pub const PER_WINDOW: u32 = 5;

/// Jenis email yang dihitung (kuota terpisah per jenis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// "Anda sudah punya akun" (US-101 AC3).
    AccountExists,
    /// Tautan verifikasi email (US-101 AC2b).
    Verification,
    /// Tautan ubah email ke alamat baru (US-105 AC4b, F1-T57): kunci = akun pemohon, karena alamat baru belum milik
    /// akun mana pun (KEPUTUSAN-192 dipakai per pemohon).
    EmailChangeLink,
}

impl NoticeKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::AccountExists => "account_exists",
            Self::Verification => "verification",
            Self::EmailChangeLink => "email_change_link",
        }
    }
}

/// Kuota email per alamat tujuan.
#[derive(Clone)]
pub struct EmailQuota {
    valkey: Valkey,
}

impl std::fmt::Debug for EmailQuota {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailQuota").finish_non_exhaustive()
    }
}

impl EmailQuota {
    /// Kuota di atas klien Valkey aplikasi.
    pub fn new(valkey: Valkey) -> Self {
        Self { valkey }
    }

    /// Mengambil satu kuota email `kind` untuk akun `account_id`. `true` = boleh dikirim (dan sudah dihitung).
    pub async fn take(&self, kind: NoticeKind, account_id: Uuid) -> bool {
        let cooldown = format!("rs:quota:{}:{}:cooldown", kind.as_str(), account_id);
        let window = format!("rs:quota:{}:{}:hour", kind.as_str(), account_id);
        match self
            .valkey
            .take_send_quota(&cooldown, COOLDOWN, &window, PER_WINDOW, WINDOW)
            .await
        {
            Ok(allowed) => {
                if !allowed {
                    tracing::info!(kind = kind.as_str(), "email_quota_exhausted");
                }
                allowed
            }
            Err(e) => {
                tracing::warn!(error_kind = e.code(), "email_quota_unavailable");
                false
            }
        }
    }
}
