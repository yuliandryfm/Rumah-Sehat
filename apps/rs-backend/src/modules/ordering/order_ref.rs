//! Rujukan pesanan pasien untuk modul lain (US-1103 AC1 "pesanan terkait (opsional)", TD-94): modul `content_support`
//! memeriksa bahwa pesanan yang dirujuk tiket keluhan milik pasien pengaju, dan menampilkan nomornya. Tidak menulis.

use super::error::OrderingError;
use super::order_ref_repo as repo;
use super::service::repo_err;
use foundation::Uuid;
use sqlx::PgPool;

/// Pesanan yang dirujuk modul lain: hanya identitas yang dibaca manusia (tanpa harga, jadwal, atau penerima layanan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatientOrderRef {
    /// `patient_order.id`.
    pub order_id: Uuid,
    /// Nomor pesanan (`RS-YYMMDD-XXXXXX`).
    pub order_number: String,
    /// Jenis pesanan (`consultation`, `clinic_registration`, `lab_registration`, `home_visit`, `product`).
    pub order_kind: String,
}

/// Pesanan `order_id` milik pasien `patient_id` (semua jenis dan status). Tidak ada atau milik pasien lain = `None`
/// yang tidak dapat dibedakan (KU-03). Pemanggil wajib menurunkan `patient_id` dari akun pemanggil atau dari baris
/// miliknya sendiri, bukan dari masukan klien.
pub async fn patient_order_ref(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<PatientOrderRef>, OrderingError> {
    let row = repo::owned_order_ref(pool, patient_id, order_id)
        .await
        .map_err(repo_err)?;
    Ok(row.map(|r| PatientOrderRef {
        order_id: r.id,
        order_number: r.order_number,
        order_kind: r.order_kind,
    }))
}
