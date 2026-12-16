//! Pesanan terdampak penarikan butir persetujuan utama (US-1601 AC3; TD-709 bagian AC3). T1 persetujuan EP-16.
//!
//! - Sebelum pasien mengonfirmasi penarikan butir utama, aplikasi menampilkan pesanan terjadwal terbayar yang belum
//!   dimulai: pesanan itu akan dibatalkan dengan aturan pembatalan pasien (RF-01 atau RF-02; mana yang berlaku karena
//!   penarikan persetujuan menunggu L-08/L-14). Kini hanya pendaftaran klinik/lab berstatus "Terkonfirmasi" (modul
//!   `ordering`); konsultasi dan home visit menambah sumbernya saat modulnya ada. Pesanan produk (tetap diselesaikan
//!   sampai diterima) belum ada di rilis kode ini.
//! - Hanya baca, tanpa audit (membaca pesanan milik sendiri bukan aksi sensitif E-01..E-18). Subjek selalu pasien
//!   akun pemanggil (tanpa ID di path, KU-03); akun tanpa data pasien = `404`.
//! - Pembatalan pesanan saat penarikan dikonfirmasi belum dijalankan di sini: aturan refund RF-01/RF-02 dan modul
//!   pembayaran belum ada.

use super::error::RequestError;
use crate::modules::ordering::api::{self as ordering, OrderingError, ScheduledPaidOrder};
use crate::modules::profile::api as profile;
use authz::{AccountType, Principal};
use sqlx::PgPool;

/// Pesanan terjadwal terbayar milik pasien akun pemanggil yang terdampak bila butir utama ditarik (US-1601 AC3).
pub(super) async fn own_impact(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<ScheduledPaidOrder>, RequestError> {
    if principal.account_type() != AccountType::Patient {
        return Err(RequestError::NotFound);
    }
    let patient_id = profile::patient_id_of_account(pool, principal.account_id())
        .await
        .map_err(|e| match e {
            profile::ProfileError::Database => RequestError::Unavailable,
            _ => RequestError::Internal("profile_lookup"),
        })?
        .ok_or(RequestError::NotFound)?;
    ordering::scheduled_paid_orders(pool, patient_id)
        .await
        .map_err(|e| match e {
            OrderingError::Database | OrderingError::Unavailable => RequestError::Unavailable,
            OrderingError::Internal(what) => RequestError::Internal(what),
            _ => RequestError::Internal("scheduled_orders"),
        })
}
