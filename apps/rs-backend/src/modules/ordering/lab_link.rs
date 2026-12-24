//! Tautan pendaftaran lab ke modul Hasil lab (US-901, US-902; PRD §3.6 "Untuk lab, hasil lab adalah objek tersendiri
//! yang terhubung ke pendaftaran (EP-09)"). Modul `lab_result` tidak membaca tabel pemesanan langsung (KEPUTUSAN-113):
//!
//! - [`partner_lab_registration`] / [`lock_partner_lab_registration`]: pendaftaran LAB bernomor `order_number` milik
//!   rekanan pengirim. Nomor milik rekanan lain, pesanan bukan pendaftaran lab, atau nomor yang tidak ada = `None` yang
//!   sama (ADR-014 butir 3, US-901 AC2). Varian berkunci mengunci proyeksi status `FOR SHARE`, sehingga status tidak
//!   berubah (misalnya dibatalkan) sampai transaksi penerima hasil selesai.
//! - [`lab_registrations_of_patient`]: pendaftaran lab milik pasien (pemilik akun dan anggota keluarganya) untuk daftar
//!   hasil pasien.
//!
//! Hasil hanya diterima untuk pendaftaran yang sudah dibayar dan belum batal: "Terkonfirmasi", "Check-in", atau
//! "Selesai" ([`PartnerLabRegistration::accepts_result`]; KEPUTUSAN-2800 keputusan owner 2026-12-24, menggantikan
//! batas "Check-in"/"Selesai" KEPUTUSAN-2181, TD-1720): rekanan lab dapat mengirim hasil walau check-in belum dicatat.
//! Pendaftaran yang belum dibayar, kedaluwarsa, dibatalkan, atau pasien tidak hadir tetap ditolak.

use super::domain::OrderStatus;
use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Pendaftaran lab milik rekanan pengirim, untuk penerimaan hasil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerLabRegistration {
    /// ID pesanan.
    pub order_id: Uuid,
    /// Nomor pesanan Ruang Sehat.
    pub order_number: String,
    /// Pasien pemilik pesanan (akunnya penerima notifikasi dan pemilik berkas).
    pub patient_id: Uuid,
    /// Penerima layanan (subjek data hasil).
    pub care_recipient_id: Uuid,
    /// Status pesanan terkini.
    pub status: &'static str,
    accepts_result: bool,
}

impl PartnerLabRegistration {
    /// `true` bila status pendaftaran menerima hasil lab ("Terkonfirmasi", "Check-in", atau "Selesai"; KEPUTUSAN-2800).
    pub fn accepts_result(&self) -> bool {
        self.accepts_result
    }
}

/// Pendaftaran lab milik pasien, untuk daftar hasil pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatientLabRegistration {
    /// ID pesanan.
    pub order_id: Uuid,
    /// Nomor pesanan Ruang Sehat.
    pub order_number: String,
    /// Penerima layanan.
    pub care_recipient_id: Uuid,
}

/// Galat baca tautan pendaftaran lab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabLinkError {
    /// Database tidak tersedia (sementara).
    Unavailable,
    /// Baris tidak sesuai harapan.
    Internal,
}

fn link_error(e: sqlx::Error) -> LabLinkError {
    match map_db(e) {
        RepoError::Unavailable => LabLinkError::Unavailable,
        _ => LabLinkError::Internal,
    }
}

struct Row {
    order_id: Uuid,
    order_number: String,
    patient_id: Uuid,
    care_recipient_id: Option<Uuid>,
    status: String,
}

/// Status pendaftaran lab yang menerima hasil (KEPUTUSAN-2800, TD-1720): sudah dibayar dan belum batal.
fn accepts_result(status: OrderStatus) -> bool {
    matches!(
        status,
        OrderStatus::Confirmed | OrderStatus::CheckedIn | OrderStatus::Completed
    )
}

fn view(row: Row) -> Result<PartnerLabRegistration, LabLinkError> {
    let status = OrderStatus::parse(&row.status).ok_or(LabLinkError::Internal)?;
    // ck_patient_order_care_recipient: pendaftaran selalu punya penerima layanan.
    let care_recipient_id = row.care_recipient_id.ok_or(LabLinkError::Internal)?;
    Ok(PartnerLabRegistration {
        order_id: row.order_id,
        order_number: row.order_number,
        patient_id: row.patient_id,
        care_recipient_id,
        status: status.as_str(),
        accepts_result: accepts_result(status),
    })
}

/// Pendaftaran lab bernomor `order_number` milik rekanan `partner_id`, tanpa kunci (pemeriksaan awal sebelum berkas
/// divalidasi). `None` = tidak ada, milik rekanan lain, atau bukan pendaftaran lab.
pub async fn partner_lab_registration(
    pool: &PgPool,
    partner_id: Uuid,
    order_number: &str,
) -> Result<Option<PartnerLabRegistration>, LabLinkError> {
    let row = sqlx::query_as!(
        Row,
        r#"SELECT o.id AS order_id, o.order_number, o.patient_id, o.care_recipient_id, s.status
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
            WHERE o.order_number = $1 AND o.partner_id = $2 AND o.order_kind = 'lab_registration'"#,
        order_number,
        partner_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(link_error)?;
    row.map(view).transpose()
}

/// Seperti [`partner_lab_registration`] di transaksi pemanggil, dengan proyeksi status dikunci `FOR SHARE` sampai
/// transaksi selesai (status tidak dapat berubah di antara pemeriksaan dan pencatatan hasil).
pub async fn lock_partner_lab_registration(
    conn: &mut PgConnection,
    partner_id: Uuid,
    order_number: &str,
) -> Result<Option<PartnerLabRegistration>, LabLinkError> {
    let row = sqlx::query_as!(
        Row,
        r#"SELECT o.id AS order_id, o.order_number, o.patient_id, o.care_recipient_id, s.status
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
            WHERE o.order_number = $1 AND o.partner_id = $2 AND o.order_kind = 'lab_registration'
              FOR SHARE OF s"#,
        order_number,
        partner_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(link_error)?;
    row.map(view).transpose()
}

/// Pemilik satu pendaftaran lab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabRegistrationOwner {
    /// Pasien pemilik pesanan.
    pub patient_id: Uuid,
    /// Penerima layanan (subjek data).
    pub care_recipient_id: Uuid,
}

/// Pemilik pendaftaran lab `order_id`: pasien dan penerima layanannya. `None` bila tidak ada atau bukan pendaftaran lab.
/// Untuk pemeriksaan kepemilikan hasil oleh modul `lab_result` (KU-03).
pub async fn lab_registration_owner(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<LabRegistrationOwner>, LabLinkError> {
    let row = sqlx::query!(
        r#"SELECT o.patient_id, o.care_recipient_id
             FROM app.patient_order o
            WHERE o.id = $1 AND o.order_kind = 'lab_registration'"#,
        order_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(link_error)?;
    row.map(|r| {
        Ok(LabRegistrationOwner {
            patient_id: r.patient_id,
            care_recipient_id: r.care_recipient_id.ok_or(LabLinkError::Internal)?,
        })
    })
    .transpose()
}

/// Pendaftaran lab milik pasien `patient_id` (semua penerima layanannya), terbaru lebih dulu. Pemanggil wajib sudah
/// memastikan `patient_id` adalah pasien akun pemanggil.
pub async fn lab_registrations_of_patient(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Vec<PatientLabRegistration>, LabLinkError> {
    let rows = sqlx::query!(
        r#"SELECT o.id, o.order_number, o.care_recipient_id
             FROM app.patient_order o
            WHERE o.patient_id = $1 AND o.order_kind = 'lab_registration'
            ORDER BY o.created_at DESC, o.id DESC"#,
        patient_id,
    )
    .fetch_all(pool)
    .await
    .map_err(link_error)?;
    rows.into_iter()
        .map(|r| {
            Ok(PatientLabRegistration {
                order_id: r.id,
                order_number: r.order_number,
                care_recipient_id: r.care_recipient_id.ok_or(LabLinkError::Internal)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{OrderStatus, accepts_result};

    // trace: TD-1720, KEPUTUSAN-2800 (hasil lab diterima untuk pendaftaran terbayar walau belum check-in; belum
    // dibayar, kedaluwarsa, batal, dan tidak hadir tetap ditolak 3225), US-901 AC1
    #[test]
    fn only_paid_and_not_cancelled_registrations_accept_results() {
        for status in OrderStatus::ALL {
            let expected = matches!(
                status,
                OrderStatus::Confirmed | OrderStatus::CheckedIn | OrderStatus::Completed
            );
            assert_eq!(accepts_result(status), expected, "{}", status.as_str());
        }
    }
}
