//! Rujukan pesanan pasien untuk modul lain (US-1103 AC1 "pesanan terkait (opsional)", TD-94): modul `content_support`
//! memeriksa bahwa pesanan yang dirujuk tiket keluhan milik pasien pengaju, dan menampilkan nomornya. Tidak menulis.

use super::error::OrderingError;
use super::order_ref_repo as repo;
use super::service::{catalog_err, repo_err};
use crate::modules::catalog::api as catalog;
use crate::modules::profile::api as profile;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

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

/// Pesanan yang dananya masuk antrean Keuangan (TD-1205, RF-12/RF-13/RF-14): identitas yang dibaca manusia, nama
/// rekanan, dan status kini. Tanpa data pasien, penerima layanan, jadwal, atau harga.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinanceOrderRef {
    /// `patient_order.id`.
    pub order_id: Uuid,
    /// Nomor pesanan (`RS-YYMMDD-XXXXXX`).
    pub order_number: String,
    /// Jenis pesanan (`consultation`, `clinic_registration`, `lab_registration`, `home_visit`, `product`).
    pub order_kind: String,
    /// Kode status pesanan kini (PRD §3.6).
    pub status: String,
    /// Nama tampilan rekanan pelaksana (termasuk rekanan terhapus lunak atau tidak aktif).
    pub partner_name: String,
}

/// Rujukan pesanan `order_ids` untuk Back Office Keuangan; ID yang tidak ada tidak dikembalikan. Pemanggil wajib sudah
/// memeriksa sub-peran Keuangan (atau Layanan Pelanggan/Super Admin untuk antrean klaim refund, US-807). Tidak menulis.
pub async fn finance_order_refs(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<FinanceOrderRef>, OrderingError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = repo::finance_order_refs(pool, order_ids)
        .await
        .map_err(repo_err)?;
    let mut partner_ids: Vec<Uuid> = rows.iter().map(|r| r.partner_id).collect();
    partner_ids.sort_unstable();
    partner_ids.dedup();
    let partners = catalog::partner_cards(pool, &partner_ids)
        .await
        .map_err(catalog_err)?;
    rows.into_iter()
        .map(|r| {
            let partner = partners
                .iter()
                .find(|p| p.id == r.partner_id)
                .ok_or(OrderingError::Internal("partner_missing"))?;
            Ok(FinanceOrderRef {
                order_id: r.id,
                order_number: r.order_number,
                order_kind: r.order_kind,
                status: r.status,
                partner_name: partner.display_name.clone(),
            })
        })
        .collect()
}

/// Jenis pesanan (`consultation`, `clinic_registration`, `lab_registration`, `home_visit`, `product`) untuk pesanan
/// `order_ids` milik pasien akun `account_id`, sebagai pasangan `(order_id, order_kind)`. Untuk penanda layar detail di
/// kotak notifikasi pasien (TD-2282): modul `notification` mengirim ID tujuan notifikasi milik akun penerima. Pesanan
/// yang tidak ada, milik akun lain, atau akun tanpa data pasien tidak dikembalikan (KU-03). Tidak menulis.
pub async fn owned_order_kinds(
    pool: &PgPool,
    account_id: Uuid,
    order_ids: &[Uuid],
) -> Result<Vec<(Uuid, String)>, OrderingError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    let Some(patient_id) = profile::patient_id_of_account(pool, account_id)
        .await
        .map_err(|_| OrderingError::Database)?
    else {
        return Ok(Vec::new());
    };
    repo::owned_order_kinds(pool, patient_id, order_ids)
        .await
        .map_err(repo_err)
}

/// Akun pasien pemilik pesanan `order_id` di transaksi pemanggil, untuk penerima notifikasi (TD-1603: refund berhasil
/// atau gagal). `None` bila pesanan tidak ada atau pemiliknya tanpa akun (dihapus/dianonimkan). Tidak menulis.
pub async fn order_owner_account_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, OrderingError> {
    let Some(patient_id) = repo::order_patient(&mut *conn, order_id)
        .await
        .map_err(repo_err)?
    else {
        return Ok(None);
    };
    profile::account_id_of_patient(conn, patient_id)
        .await
        .map_err(|_| OrderingError::Database)
}

/// Mengunci proyeksi status pesanan `order_id` (`FOR UPDATE`, semua jenis pesanan) di transaksi pemanggil dan
/// mengembalikan rekanan pelaksananya; `None` bila pesanan tidak ada. Dipakai modul `payment` sebelum membuat refund
/// atas dana yang tidak menjadi pembayaran pesanan (RF-12/RF-13/RF-14, US-806): kunci yang sama dengan penerima
/// notifikasi pembayaran, sehingga pembuatan bersamaan berurutan. Tidak menulis.
pub async fn lock_order_partner_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, OrderingError> {
    repo::lock_order_partner(conn, order_id)
        .await
        .map_err(repo_err)
}

/// Pesanan sasaran klaim refund pasien (US-807): identitas, status kini (PRD §3.6), penerima layanan, rekanan, dan
/// jadwal appointment. Jadwal hanya ada untuk pendaftaran klinik/lab; jenis lain `None` sampai modulnya menyediakan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimTarget {
    /// `patient_order.id`.
    pub order_id: Uuid,
    /// Nomor pesanan (`RS-YYMMDD-XXXXXX`).
    pub order_number: String,
    /// Jenis pesanan (`consultation`, `clinic_registration`, `lab_registration`, `home_visit`, `product`).
    pub order_kind: String,
    /// Kode status pesanan kini.
    pub status: String,
    /// Penerima layanan (subjek data); `None` hanya untuk produk.
    pub care_recipient_id: Option<Uuid>,
    /// Rekanan pelaksana.
    pub partner_id: Uuid,
    /// Jadwal mulai appointment.
    pub scheduled_start_at: Option<OffsetDateTime>,
    /// Jadwal berakhir appointment (dasar batas pengajuan PB-15).
    pub scheduled_end_at: Option<OffsetDateTime>,
}

fn claim_target(r: repo::ClaimTargetRow) -> ClaimTarget {
    ClaimTarget {
        order_id: r.id,
        order_number: r.order_number,
        order_kind: r.order_kind,
        status: r.status,
        care_recipient_id: r.care_recipient_id,
        partner_id: r.partner_id,
        scheduled_start_at: r.scheduled_start_at,
        scheduled_end_at: r.scheduled_end_at,
    }
}

/// Pesanan `order_id` milik pasien `patient_id` sebagai sasaran klaim (US-807 AC1: tombol klaim hanya tersedia dalam batas
/// pengajuan). Tidak ada atau milik pasien lain = `None` yang tidak dapat dibedakan (KU-03). Pemanggil wajib menurunkan
/// `patient_id` dari akun pemanggil. Tidak menulis, tanpa kunci.
pub async fn claim_target_of_patient(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<ClaimTarget>, OrderingError> {
    Ok(repo::owned_claim_target(pool, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .map(claim_target))
}

/// Seperti [`claim_target_of_patient`] di transaksi pemanggil, dengan proyeksi status pesanan dikunci `FOR SHARE` sampai
/// transaksi selesai (status yang diperiksa tetap berlaku saat klaim disimpan; transisi pesanan menunggu). Tidak menulis.
pub async fn lock_claim_target_in_tx(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<ClaimTarget>, OrderingError> {
    Ok(repo::lock_owned_claim_target(conn, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .map(claim_target))
}

/// Rujukan pesanan untuk daftar klaim pasien: nomor, jenis, dan penerima layanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedOrderLabel {
    /// `patient_order.id`.
    pub order_id: Uuid,
    /// Nomor pesanan (`RS-YYMMDD-XXXXXX`).
    pub order_number: String,
    /// Jenis pesanan.
    pub order_kind: String,
    /// Penerima layanan; `None` hanya untuk produk.
    pub care_recipient_id: Option<Uuid>,
}

/// Rujukan pesanan `order_ids` milik pasien `patient_id`; ID yang tidak ada atau milik pasien lain tidak dikembalikan
/// (KU-03). Tidak menulis.
pub async fn owned_order_labels(
    pool: &PgPool,
    patient_id: Uuid,
    order_ids: &[Uuid],
) -> Result<Vec<OwnedOrderLabel>, OrderingError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(repo::owned_order_labels(pool, patient_id, order_ids)
        .await
        .map_err(repo_err)?
        .into_iter()
        .map(|r| OwnedOrderLabel {
            order_id: r.id,
            order_number: r.order_number,
            order_kind: r.order_kind,
            care_recipient_id: r.care_recipient_id,
        })
        .collect())
}

/// Penerima layanan pesanan `order_id` tanpa batas kepemilikan, hanya untuk mencatat penolakan akses atas objek milik
/// pasien lain (E-05 hasil gagal, KU-03). `None` = pesanan tidak ada atau tanpa penerima layanan (produk). Hasilnya tidak
/// boleh dikirim ke pemanggil. Tidak menulis.
pub async fn order_care_recipient_for_denial(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<Uuid>, OrderingError> {
    Ok(repo::order_care_recipient(pool, order_id)
        .await
        .map_err(repo_err)?
        .flatten())
}
