//! Antarmuka publik modul `practitioner` (coding-standards §1.3). Fungsi yang mengubah data menerima transaksi milik
//! pemanggil (KEPUTUSAN-114): pendaftaran mandiri tenaga kesehatan (modul `identity`, US-202 B1) menulis akun, niat
//! IdP, profil, dan nomor izin dalam satu transaksi teraudit.

use super::domain::{self, LicenseType};
use super::repo;
use crate::modules::identity::api as identity;
use envelope::FieldError;
use foundation::{Uuid, new_id};
use sqlx::PgConnection;
use std::fmt;
use time::{Date, OffsetDateTime, UtcOffset};

pub use super::consultation_booking::{
    BookingSlot, CurrentRate, HealthWorkerLabel, ReadyHealthWorker, SlotLookupFailed,
    account_of_health_worker, book_slot_in_tx, booking_slot, current_rate, health_worker_labels,
    lock_booking_slot_in_tx, ready_health_worker, release_slot_in_tx,
};
pub use super::domain::Profession;

/// Galat modul tanpa rincian database (pesan database tidak diteruskan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PractitionerError {
    /// Galat database.
    Database,
    /// `account_id` bukan akun tenaga kesehatan (jenis `health_worker`, realm `nakes`, belum terhapus dan belum
    /// dianonimkan): profil tidak ditulis (TD-1530, KEPUTUSAN-2590).
    NotHealthWorkerAccount,
}

impl fmt::Display for PractitionerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database => f.write_str("database tenaga kesehatan"),
            Self::NotHealthWorkerAccount => f.write_str("akun bukan tenaga kesehatan"),
        }
    }
}

impl std::error::Error for PractitionerError {}

/// Masukan nomor izin dari formulir pendaftaran (belum divalidasi).
pub struct LicenseInput<'a> {
    /// Nomor STR.
    pub str_number: &'a str,
    /// Nomor SIP.
    pub sip_number: &'a str,
    /// Tanggal berakhir SIP `YYYY-MM-DD`.
    pub sip_expires_on: &'a str,
}

impl fmt::Debug for LicenseInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LicenseInput").finish_non_exhaustive()
    }
}

/// Nomor izin tervalidasi. `Debug` tanpa nomor (data pribadi, DD A4.2 "Anonimkan").
#[derive(Clone)]
pub struct ValidLicenses {
    str_number: String,
    sip_number: String,
    sip_expires_on: Date,
}

impl fmt::Debug for ValidLicenses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidLicenses").finish_non_exhaustive()
    }
}

/// Memeriksa nomor STR, nomor SIP, dan tanggal berakhir SIP (US-202 AC1, AC3) dengan acuan hari ini menurut WIB.
/// Satu galat per field (`str_number`, `sip_number`, `sip_expires_on`); SIP yang sudah berakhir = galat
/// `sip_expires_on`/`expired` "SIP sudah berakhir". Tidak bergantung pada data lain (email, klinik).
pub fn validate_licenses(
    input: &LicenseInput<'_>,
    now: OffsetDateTime,
) -> Result<ValidLicenses, Vec<FieldError>> {
    let wib = UtcOffset::from_hms(7, 0, 0)
        .map_err(|_| vec![FieldError::new("$", "internal", "Galat internal")])?;
    let today_wib = now.to_offset(wib).date();
    let mut errors = Vec::new();
    let str_number = domain::normalize_document_number("str_number", "STR", input.str_number)
        .map_err(|e| errors.push(e))
        .ok();
    let sip_number = domain::normalize_document_number("sip_number", "SIP", input.sip_number)
        .map_err(|e| errors.push(e))
        .ok();
    let sip_expires_on =
        domain::parse_sip_expiry("sip_expires_on", input.sip_expires_on, today_wib)
            .map_err(|e| errors.push(e))
            .ok();
    match (str_number, sip_number, sip_expires_on) {
        (Some(str_number), Some(sip_number), Some(sip_expires_on)) if errors.is_empty() => {
            Ok(ValidLicenses {
                str_number,
                sip_number,
                sip_expires_on,
            })
        }
        _ => Err(errors),
    }
}

/// Profil tenaga kesehatan baru (status verifikasi `pending`, US-202 AC1). `full_name` sudah divalidasi pemanggil.
pub struct NewHealthWorker<'a> {
    /// Akun realm `nakes` yang baru dibuat di transaksi yang sama.
    pub account_id: Uuid,
    /// Klinik penaung yang sudah diperiksa aktif oleh `catalog::api`.
    pub partner_id: Uuid,
    /// Nama lengkap tervalidasi.
    pub full_name: &'a str,
    /// Jenis tenaga kesehatan.
    pub profession: Profession,
    /// Nomor izin tervalidasi.
    pub licenses: &'a ValidLicenses,
    /// Jam server.
    pub now: OffsetDateTime,
}

impl fmt::Debug for NewHealthWorker<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewHealthWorker").finish_non_exhaustive()
    }
}

/// Membuat `health_worker` berstatus `pending` beserta baris izin STR dan SIP tanpa berkas (KEPUTUSAN-1742) di
/// transaksi pemanggil. Mengembalikan `health_worker.id`.
///
/// Penjaga TD-1530: `account_id` wajib akun tenaga kesehatan (`identity::api::is_health_worker_account`), selain itu
/// [`PractitionerError::NotHealthWorkerAccount`] tanpa menulis apa pun. Dengan penjaga ini setiap
/// `health_worker.account_id` menunjuk akun `health_worker`, sehingga jalur data rusak `order_corrupt` pada
/// konfirmasi pembayaran konsultasi (KEPUTUSAN-2590) tidak dapat terjadi lewat penulis ini.
pub async fn create_pending_health_worker(
    conn: &mut PgConnection,
    n: &NewHealthWorker<'_>,
) -> Result<Uuid, PractitionerError> {
    let is_account = identity::is_health_worker_account(&mut *conn, n.account_id)
        .await
        .map_err(|_| PractitionerError::Database)?;
    if !is_account {
        return Err(PractitionerError::NotHealthWorkerAccount);
    }
    let id = new_id();
    repo::insert_health_worker(
        conn,
        &repo::NewHealthWorkerRow {
            id,
            account_id: n.account_id,
            partner_id: n.partner_id,
            full_name: n.full_name,
            profession: n.profession.as_str(),
            now: n.now,
        },
    )
    .await
    .map_err(|_| PractitionerError::Database)?;
    for (kind, number, expires_on) in [
        (LicenseType::Str, n.licenses.str_number.as_str(), None),
        (
            LicenseType::Sip,
            n.licenses.sip_number.as_str(),
            Some(n.licenses.sip_expires_on),
        ),
    ] {
        repo::insert_license(
            conn,
            &repo::NewLicenseRow {
                id: new_id(),
                health_worker_id: id,
                document_type_code: kind.code(),
                document_number: number,
                expires_on,
                now: n.now,
            },
        )
        .await
        .map_err(|_| PractitionerError::Database)?;
    }
    Ok(id)
}

/// Kompensasi penyediaan akun yang gagal (worker IdP, ADR-030 butir 5): profil tenaga kesehatan akun itu dan baris
/// izinnya dihapus lunak di transaksi hasil worker, sehingga email dapat dipakai mendaftar ulang tanpa profil yatim.
/// Mengembalikan ID profil yang dihapus (untuk audit), atau `None` bila tidak ada.
pub async fn abandon_health_worker_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
    reason: &str,
) -> Result<Option<Uuid>, PractitionerError> {
    repo::soft_delete_of_account(conn, account_id, reason)
        .await
        .map_err(|_| PractitionerError::Database)
}

/// Klinik penaung profil tenaga kesehatan hidup milik `account_id` (tenant E-10 aktivasi akun, US-202 B2), di
/// transaksi pemanggil. `None` bila akun tidak punya profil hidup.
pub async fn clinic_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, PractitionerError> {
    super::self_service::clinic_of_account(conn, account_id)
        .await
        .map_err(|_| PractitionerError::Database)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: US-202 AC1, AC3
    #[test]
    fn licenses_report_one_error_per_field_and_judge_expiry_by_wib_date() {
        // 2026-12-14 18:00 UTC = 2026-12-15 01:00 WIB: SIP berakhir 2026-12-14 sudah lewat menurut WIB.
        let now = datetime!(2026-12-14 18:00 UTC);
        let e = validate_licenses(
            &LicenseInput {
                str_number: "",
                sip_number: " ",
                sip_expires_on: "2026-12-14",
            },
            now,
        )
        .unwrap_err();
        let fields: Vec<_> = e
            .iter()
            .map(|f| serde_json::to_value(f).unwrap()["field"].clone())
            .collect();
        assert_eq!(fields, ["str_number", "sip_number", "sip_expires_on"]);
        let ok = validate_licenses(
            &LicenseInput {
                str_number: "STR-1",
                sip_number: "SIP-1",
                sip_expires_on: "2026-12-15",
            },
            now,
        )
        .unwrap();
        assert!(!format!("{ok:?}").contains("STR-1"));
    }
}
