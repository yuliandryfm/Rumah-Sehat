//! Antarmuka publik modul `profile` untuk modul lain dan untuk perakitan aplikasi.
//!
//! - F1-T38: pemilik penerima layanan untuk relasi kepemilikan. Pola pemeriksaan relasi (ADR-012 butir 1
//!   dan 4, KU-03): service pemakai membaca pemilik dengan [`care_recipient_owner`], lalu memutuskan lewat
//!   `authz::care_recipient_access`; bukti `authz::OwnedCareRecipient` yang dihasilkan menjadi syarat
//!   fungsi data penerima layanan. Query yang sama dijalankan untuk ID yang tidak ada maupun milik orang
//!   lain, sehingga keduanya tidak dapat dibedakan dari waktu tanggap.
//! - F1-T60 (reference implementation US-106): pengajuan identitas ([`submit_identity_document`]),
//!   pembatalan ([`cancel_identity_submission`]), dan status ([`identity_status`]) dengan dependensinya
//!   dalam satu wadah [`IdentityServices`] yang dirakit aplikasi.
//! - US-107: gerbang layanan berverifikasi ([`service_eligibility`], [`service_eligibility_in_tx`]).

use super::{family, profile_service, repo, service, verification};
use authz::{CareRecipientOwner, Principal};
use crypto::{DataKeyring, NikBlindIndexKeyring};
use foundation::{Clock, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use std::fmt;
use std::sync::Arc;
use time::OffsetDateTime;
use valkey::Valkey;

/// Perbaikan data diri penerima layanan oleh Petugas PDP atas permintaan perbaikan (US-1603 AC5): dibaca dan ditulis
/// modul `privacy` di transaksinya.
pub use super::correction::{
    CorrectionActor, CorrectionInput, CorrectionOutcome, CorrectionSubject, correct_subject,
    correction_subject,
};
pub use super::error::ProfileError;
/// Status pemrosesan data pasien (US-1601 AC2, US-1603 AC6): dibaca gerbang modul lain, diubah modul `privacy` di
/// transaksinya.
pub use super::processing::{
    ProcessingStatus, ProcessingStatusChange, ProcessingStatusError, lift_processing_restriction,
    mark_primary_consent_regranted, mark_primary_consent_withdrawn, mark_processing_restricted,
    processing_status,
};
use crate::modules::platform::api::{DownloadTicket, FileStorage, UploadTicket};

/// Isian data diri pemilik akun saat pendaftaran (US-101 AC1 sesudah KEPUTUSAN-496): teks apa adanya dari klien.
#[derive(Debug, Clone, Copy)]
pub struct OwnerProfileInput<'a> {
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: &'a str,
    /// `male` atau `female`.
    pub sex: &'a str,
}

/// Data diri pemilik akun yang lolos aturan profil (US-105 AC1a, AC1b: nama, tanggal lahir, usia minimum).
#[derive(Clone)]
pub struct ValidOwnerProfile {
    full_name: String,
    birth_date: time::Date,
    sex: &'static str,
}

impl fmt::Debug for ValidOwnerProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidOwnerProfile").finish_non_exhaustive()
    }
}

impl ValidOwnerProfile {
    /// Nama lengkap tervalidasi (dipangkas); dipakai pemanggil untuk salinan nama akun.
    pub fn full_name(&self) -> &str {
        &self.full_name
    }
}

/// Memeriksa data diri pemilik akun dengan aturan yang sama dengan profil (US-105 AC1a, AC1b), tanggal acuan
/// hari ini menurut WIB. Satu galat per field (US-101 AC1a, KU-01). Tidak bergantung pada status email.
pub fn validate_owner_profile(
    input: &OwnerProfileInput<'_>,
    now: OffsetDateTime,
) -> Result<ValidOwnerProfile, Vec<envelope::FieldError>> {
    let wib = time::UtcOffset::from_hms(7, 0, 0)
        .map_err(|_| vec![envelope::FieldError::new("$", "internal", "Galat internal")])?;
    let today_wib = now.to_offset(wib).date();
    let mut errors = Vec::new();
    let name = super::profile_rules::normalize_name("full_name", input.full_name, "Nama lengkap");
    let birth = super::profile_rules::parse_birth_date(input.birth_date, today_wib);
    let sex = super::profile_rules::parse_sex(input.sex);
    let name = name.map_err(|e| errors.push(e)).ok();
    let birth = birth.map_err(|e| errors.push(e)).ok();
    let sex = sex.map_err(|e| errors.push(e)).ok();
    match (name, birth, sex) {
        (Some(full_name), Some(birth_date), Some(sex)) if errors.is_empty() => {
            Ok(ValidOwnerProfile {
                full_name,
                birth_date,
                sex,
            })
        }
        _ => Err(errors),
    }
}

/// Nama lengkap orang dengan aturan nama profil (US-105 AC1a): 1-100 karakter setelah dipangkas; huruf, spasi, titik,
/// koma, apostrof, dan tanda hubung. Dipakai pendaftaran tenaga kesehatan (US-202 AC1) supaya satu sumber aturan nama.
/// Galat memakai nama isian `field` tanpa nilai masukan.
pub fn validate_person_name(field: &str, input: &str) -> Result<String, envelope::FieldError> {
    super::profile_rules::normalize_name(field, input, "Nama lengkap")
}

/// Pasien beserta penerima layanan pemiliknya yang dibuat saat pendaftaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreatedPatient {
    /// `patient.id`.
    pub patient_id: Uuid,
    /// `care_recipient.id` pemilik akun (subjek data event E-13).
    pub care_recipient_id: Uuid,
}

/// Membuat `patient` (status pemrosesan `normal`) dan penerima layanan pemilik akun dengan data diri nyata
/// untuk akun `account_id` di transaksi milik pemanggil (pendaftaran F1-T50, KEPUTUSAN-114, KEPUTUSAN-496).
pub async fn create_patient_with_owner(
    conn: &mut PgConnection,
    account_id: Uuid,
    profile: &ValidOwnerProfile,
    now: OffsetDateTime,
) -> Result<CreatedPatient, ProfileError> {
    let created = CreatedPatient {
        patient_id: new_id(),
        care_recipient_id: new_id(),
    };
    repo::insert_patient_with_owner(
        conn,
        &repo::NewPatientWithOwner {
            patient_id: created.patient_id,
            care_recipient_id: created.care_recipient_id,
            account_id,
            full_name: &profile.full_name,
            birth_date: profile.birth_date,
            sex: profile.sex,
            now,
        },
    )
    .await
    .map_err(|_| ProfileError::Database)?;
    Ok(created)
}

/// Pasien dan penerima layanan pemilik yang dihapus lunak karena penyediaan identitas gagal permanen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AbandonedPatient {
    /// `patient.id` yang dihapus lunak, bila ada.
    pub patient_id: Option<Uuid>,
    /// Semua `care_recipient.id` yang dihapus lunak (tiap ID diaudit pemanggil, ADR-005).
    pub care_recipient_ids: Vec<Uuid>,
}

/// Menghapus lunak pasien dan penerima layanan milik akun yang penyediaan identitasnya gagal permanen (ADR-030
/// butir 5), di transaksi milik pemanggil (worker IdP). Akun itu tidak pernah aktif; aktor = sistem (`deleted_by`
/// dan `updated_by` NULL). Mengembalikan ID yang dihapus supaya pemanggil mencatatnya di audit (ADR-005).
pub async fn abandon_patient_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
    reason: &str,
) -> Result<AbandonedPatient, ProfileError> {
    let a = repo::soft_delete_patient_of_account(conn, account_id, reason)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(AbandonedPatient {
        patient_id: a.patient_id,
        care_recipient_ids: a.care_recipient_ids,
    })
}

/// Salin nomor WhatsApp terverifikasi pasien milik `account_id` ke nomor HP profil (KEPUTUSAN-752 satu nomor, TD-460),
/// di transaksi hasil worker IdP. `Some(event)` = nomor berubah dan event E-10 wajib dicatat pemanggil di transaksi
/// yang sama; `None` = nomor sama atau pasien tidak ada (tanpa tulisan).
pub async fn sync_owner_phone_in_tx(
    conn: &mut PgConnection,
    account_id: Uuid,
    phone: &phone_id::LoginPhone,
    context: &audit::AuditContext,
) -> Result<Option<audit::AuditEvent>, ProfileError> {
    profile_service::sync_owner_phone_in_tx(conn, account_id, phone.expose(), context).await
}

/// Pemilik penerima layanan `care_recipient_id` (`patient.account_id`, `is_account_owner`). `None` bila
/// penerima layanan atau pasiennya tidak ada atau terhapus (ADR-003).
pub async fn care_recipient_owner(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<CareRecipientOwner>, ProfileError> {
    let row = repo::care_recipient_owner(pool, care_recipient_id)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(row.map(|r| CareRecipientOwner::new(care_recipient_id, r.account_id, r.is_account_owner)))
}

/// Pemilik penerima layanan `care_recipient_id` untuk membuka riwayat layanan (US-310 AC3, US-109 AC3): seperti
/// [`care_recipient_owner`], tetapi anggota keluarga yang sudah dihapus lunak tetap dikembalikan supaya pemilik akun
/// tetap dapat membuka riwayatnya (KEPUTUSAN-2801). `None` bila penerima layanan tidak ada atau pasiennya terhapus. Hanya untuk jalur
/// baca riwayat; pemesanan dan perubahan data tetap memakai [`care_recipient_owner`].
pub async fn care_recipient_owner_for_history(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<CareRecipientOwner>, ProfileError> {
    let row = repo::care_recipient_owner_for_history(pool, care_recipient_id)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(row.map(|r| CareRecipientOwner::new(care_recipient_id, r.account_id, r.is_account_owner)))
}

/// Nama penerima layanan untuk tampilan riwayat pesanan pasien `patient_id` (US-403 AC1, US-406 AC1), per ID. Hanya
/// penerima milik pasien itu yang ikut (ID milik pasien lain atau tidak ada tidak masuk hasil); penerima yang sudah
/// dihapus lunak tetap ikut karena riwayatnya tetap dapat dilihat (US-109 AC3, AC4). Pemanggil wajib sudah
/// memastikan `patient_id` adalah pasien akun pemanggil. Tidak menulis apa pun dan bukan aksi sensitif.
pub async fn care_recipient_names(
    pool: &PgPool,
    patient_id: Uuid,
    care_recipient_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, String>, ProfileError> {
    if care_recipient_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = repo::recipient_names_of_patient(pool, patient_id, care_recipient_ids)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(rows
        .into_iter()
        .map(|r| (r.care_recipient_id, r.full_name))
        .collect())
}

/// ID pasien milik akun `account_id`. `None` bila akun belum punya data pasien atau terhapus (ADR-003). Untuk
/// modul yang menyimpan data per pasien (tiket keluhan, US-1103) tanpa membaca tabel `patient` langsung.
pub async fn patient_id_of_account(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Option<Uuid>, ProfileError> {
    repo::patient_id_of_account(pool, account_id)
        .await
        .map_err(|_| ProfileError::Database)
}

/// Akun milik pasien `patient_id`, di transaksi pemanggil: penerima notifikasi atas data per pasien (balasan tiket
/// keluhan, US-1103 AC2 lewat US-1001) tanpa membaca tabel `patient` langsung. `None` bila tidak ada atau terhapus.
pub async fn account_id_of_patient(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<Option<Uuid>, ProfileError> {
    repo::account_id_of_patient(conn, patient_id)
        .await
        .map_err(|_| ProfileError::Database)
}

pub use super::export::CareRecipientRecord;

/// US-1604 AC1: penerima layanan aktif milik pasien `patient_id` (pemilik akun dan anggota keluarga) untuk salinan
/// data pribadi. Pemanggil wajib sudah memastikan permintaan salinan milik pasien ini.
pub async fn care_recipients_for_data_export(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Vec<CareRecipientRecord>, ProfileError> {
    super::export::care_recipients_of_patient(pool, patient_id).await
}

/// ID penerima layanan pemilik akun milik pasien `patient_id` (subjek data pada event audit atas data per pasien,
/// misalnya tiket keluhan, KEPUTUSAN-580). `None` bila tidak ada atau terhapus.
pub async fn owner_care_recipient_of_patient(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Option<Uuid>, ProfileError> {
    repo::owner_care_recipient_of_patient(pool, patient_id)
        .await
        .map_err(|_| ProfileError::Database)
}

/// Dependensi use case identitas (dirakit sekali saat start; murah dibagi lewat `Arc`).
pub struct IdentityServices {
    pub(super) pool: PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) files: Arc<FileStorage>,
    pub(super) keyring: Arc<dyn DataKeyring>,
    pub(super) blind_index: Arc<NikBlindIndexKeyring>,
    pub(super) valkey: Valkey,
}

impl IdentityServices {
    /// `pool` = role aplikasi; `keyring` = DEK lewat OpenBao Transit; `blind_index` = kunci blind index
    /// NIK semua versi aktif; `valkey` = penghitung batas NIK berlapis (US-106 AC4).
    pub fn new(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        files: Arc<FileStorage>,
        keyring: Arc<dyn DataKeyring>,
        blind_index: Arc<NikBlindIndexKeyring>,
        valkey: Valkey,
    ) -> Self {
        Self {
            pool,
            clock,
            files,
            keyring,
            blind_index,
            valkey,
        }
    }
}

impl IdentityServices {
    /// Kunci blind index NIK (semua versi aktif), dibagi dengan kelola akun admin untuk NIK staf Verifikator
    /// (US-201 AC8, KEPUTUSAN-294).
    pub fn blind_index(&self) -> Arc<NikBlindIndexKeyring> {
        Arc::clone(&self.blind_index)
    }
}

impl fmt::Debug for IdentityServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdentityServices").finish_non_exhaustive()
    }
}

/// Pengajuan yang diterima (status "Menunggu verifikasi").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionAccepted {
    /// Permintaan verifikasi baru.
    pub identity_verification_request_id: Uuid,
    /// Dokumen identitas baru.
    pub identity_document_id: Uuid,
    /// Kode status tampilan (`pending`).
    pub status: &'static str,
}

/// Status identitas yang tampil ke pemilik (AB-05).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityStatusView {
    /// `not_uploaded` | `pending` | `approved` | `rejected`.
    pub status: &'static str,
    /// Permintaan efektif (tidak ada bila "Belum diunggah").
    pub identity_verification_request_id: Option<Uuid>,
    /// Kode alasan penolakan (hanya bila `rejected`, US-201 AC3).
    pub rejection_reason: Option<String>,
    /// Keterangan penolakan dari Verifikator (hanya bila `rejected` dan diisi, US-201 AC3a).
    pub rejection_note: Option<String>,
    /// Empat digit terakhir NIK permintaan efektif.
    pub nik_last4: Option<String>,
    /// Waktu pengajuan efektif.
    pub submitted_at: Option<OffsetDateTime>,
    /// Pengajuan baru diizinkan (US-106 AC1, AC5).
    pub can_submit: bool,
    /// Pengajuan yang menunggu dapat dibatalkan (US-106 AC5).
    pub can_cancel: bool,
    /// Dokumen permintaan efektif memuat swafoto memegang KTP (KEPUTUSAN-4007). Akun yang terhubung ke perusahaan
    /// dengan identitas "Disetujui" tanpa swafoto tetap ditahan di gerbang rilis hasil korporat sampai mengajukan ulang
    /// dengan swafoto.
    pub selfie_included: bool,
}

/// US-106: pengajuan NIK + foto KTP (slot unggah dari modul `platform`) untuk penerima layanan milik
/// pemanggil. `selfie_upload_slot_id` = slot swafoto memegang KTP (KEPUTUSAN-4007), hanya untuk pemilik akun;
/// opsional di sini, wajib untuk lolos gerbang rilis hasil lab peserta korporat. `route` = pola rute untuk security
/// log.
pub async fn submit_identity_document(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
    nik: &str,
    upload_slot_id: Uuid,
    selfie_upload_slot_id: Option<Uuid>,
) -> Result<SubmissionAccepted, ProfileError> {
    service::submit(
        services,
        principal,
        route,
        care_recipient_id,
        nik,
        service::SubmissionFiles {
            document_slot: upload_slot_id,
            selfie_slot: selfie_upload_slot_id,
        },
    )
    .await
}

/// US-106 AC5: pembatalan pengajuan dokumen yang masih menunggu.
pub async fn cancel_identity_submission(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<IdentityStatusView, ProfileError> {
    service::cancel(services, principal, route, care_recipient_id).await
}

/// AB-05: status identitas penerima layanan milik pemanggil.
pub async fn identity_status(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<IdentityStatusView, ProfileError> {
    service::status(services, principal, route, care_recipient_id).await
}

// ----------------------------------------------------------------------------------------------------
// Anggota keluarga (US-108, US-109). Dipanggil handler aplikasi pasien modul ini.

/// Dokumen dan teks persetujuan yang diminta untuk satu tanggal lahir anggota keluarga (US-108 AC6, AB-03, AB-04).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyRequirementsView {
    /// `adult` | `child`.
    pub age_group: &'static str,
    /// `ktp` | `kk`.
    pub document_type: &'static str,
    /// Versi teks pernyataan dewasa atau persetujuan orang tua/wali yang berlaku.
    pub consent: crate::modules::privacy::api::ActiveConsentText,
}

/// Satu penerima layanan untuk pilihan "Tampilkan untuk" di riwayat layanan (TD-1641).
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryRecipientView {
    /// `care_recipient.id`; dipakai sebagai saringan `care_recipient_id` riwayat konsultasi dan hasil lab.
    pub care_recipient_id: Uuid,
    /// Pemilik akun sendiri.
    pub is_account_owner: bool,
    /// `child` | `spouse` | `parent` | `other`; `None` untuk pemilik akun.
    pub relationship: Option<String>,
    /// Nama lengkap.
    pub full_name: String,
    /// Anggota keluarga yang sudah dihapus (hanya untuk membuka riwayat, US-310 AC3).
    pub deleted: bool,
}

impl std::fmt::Debug for HistoryRecipientView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryRecipientView")
            .field("care_recipient_id", &self.care_recipient_id)
            .field("deleted", &self.deleted)
            .finish_non_exhaustive()
    }
}

/// Satu anggota keluarga aktif beserta status identitasnya (AB-05).
#[derive(Clone, PartialEq, Eq)]
pub struct FamilyMemberView {
    /// `care_recipient.id` (dipakai juga untuk pengajuan identitas dan gerbang layanan).
    pub care_recipient_id: Uuid,
    /// `child` | `spouse` | `parent` | `other` (daftar final KEPUTUSAN-2806).
    pub relationship: String,
    /// Nama lengkap.
    pub full_name: String,
    /// Tanggal lahir.
    pub birth_date: time::Date,
    /// `male` | `female`.
    pub sex: String,
    /// `adult` | `child` menurut tanggal lahir hari ini.
    pub age_group: &'static str,
    /// Dokumen untuk pengajuan berikutnya: `ktp` | `kk`.
    pub document_type: &'static str,
    /// Perlu KTP: kini dewasa tetapi dokumen terakhir yang diajukan Kartu Keluarga (KEPUTUSAN-2808). Tidak memblokir
    /// pemesanan.
    pub ktp_required: bool,
    /// `not_uploaded` | `pending` | `approved` | `rejected`.
    pub identity_status: &'static str,
    /// Empat digit terakhir NIK terakhir yang diajukan.
    pub nik_last4: Option<String>,
    /// Waktu ditambahkan.
    pub created_at: OffsetDateTime,
}

impl fmt::Debug for FamilyMemberView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FamilyMemberView")
            .field("care_recipient_id", &self.care_recipient_id)
            .field("identity_status", &self.identity_status)
            .finish_non_exhaustive()
    }
}

/// Isian tambah anggota keluarga (US-108 AC1, AC2): teks apa adanya dari klien.
#[derive(Clone, Copy)]
pub struct NewFamilyMemberInput<'a> {
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Kode hubungan.
    pub relationship: &'a str,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: &'a str,
    /// `male` | `female`.
    pub sex: &'a str,
    /// NIK 16 digit (rahasia).
    pub nik: &'a str,
    /// Slot unggah foto KTP (dewasa) atau Kartu Keluarga (anak) yang sudah terisi.
    pub upload_slot_id: Uuid,
    /// Versi teks persetujuan yang ditampilkan.
    pub consent_text_version_id: Uuid,
    /// Butir persetujuan yang dipilih.
    pub accepted_consent_item_ids: &'a [Uuid],
}

impl fmt::Debug for NewFamilyMemberInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewFamilyMemberInput")
            .finish_non_exhaustive()
    }
}

/// Isian ubah anggota keluarga (US-109 AC1, penggantian penuh).
#[derive(Clone, Copy)]
pub struct FamilyMemberInput<'a> {
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Kode hubungan.
    pub relationship: &'a str,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: &'a str,
    /// `male` | `female`.
    pub sex: &'a str,
}

impl fmt::Debug for FamilyMemberInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FamilyMemberInput").finish_non_exhaustive()
    }
}

/// US-108 AC6: dokumen dan teks persetujuan untuk tanggal lahir `birth_date` (ditentukan sistem).
pub async fn family_member_requirements(
    services: &IdentityServices,
    drafts: crate::modules::privacy::api::DraftPolicy,
    birth_date: &str,
) -> Result<FamilyRequirementsView, ProfileError> {
    family::requirements(services, drafts, birth_date).await
}

/// Anggota keluarga aktif akun pemanggil.
pub async fn list_family_members(
    services: &IdentityServices,
    principal: &Principal,
) -> Result<Vec<FamilyMemberView>, ProfileError> {
    family::list(services, principal).await
}

/// TD-1641: penerima layanan akun pemanggil untuk saringan riwayat (pemilik akun, anggota keluarga aktif, lalu yang
/// sudah dihapus dan punya riwayat konsultasi atau hasil lab).
pub async fn list_history_recipients(
    services: &IdentityServices,
    principal: &Principal,
) -> Result<Vec<HistoryRecipientView>, ProfileError> {
    family::history_recipients(services, principal).await
}

/// Satu anggota keluarga milik pemanggil (`404` untuk ID orang lain, pemilik akun, atau yang tidak ada).
pub async fn get_family_member(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<FamilyMemberView, ProfileError> {
    family::get(services, principal, route, care_recipient_id).await
}

/// US-108: tambah anggota keluarga berstatus "Menunggu verifikasi".
pub async fn add_family_member(
    services: &IdentityServices,
    drafts: crate::modules::privacy::api::DraftPolicy,
    principal: &Principal,
    route: &str,
    input: &NewFamilyMemberInput<'_>,
) -> Result<FamilyMemberView, ProfileError> {
    family::add(services, drafts, principal, route, input).await
}

/// US-109 AC1: ubah data diri anggota keluarga.
pub async fn update_family_member(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
    input: &FamilyMemberInput<'_>,
) -> Result<FamilyMemberView, ProfileError> {
    family::update(services, principal, route, care_recipient_id, input).await
}

/// US-109 AC3: hapus (soft delete) anggota keluarga; mengembalikan daftar sesudahnya.
pub async fn delete_family_member(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<Vec<FamilyMemberView>, ProfileError> {
    family::delete(services, principal, route, care_recipient_id).await
}

// ----------------------------------------------------------------------------------------------------
// Gerbang layanan berverifikasi (US-107, AB-01). Dipanggil endpoint aplikasi pasien dan, kelak, modul pemesanan
// konsultasi, home visit, serta pendaftaran klinik/lab sebelum pembayaran. Pembelian produk tidak memanggilnya
// (US-107 AC2).

/// Hasil gerbang layanan berverifikasi dan langkah berikutnya berupa kode (US-107 AC1, AC3).
pub use super::eligibility::{ServiceEligibility, ServiceNextStep};

/// US-107: apakah layanan berverifikasi boleh dipesan untuk penerima layanan `care_recipient_id` milik pemanggil.
/// Tidak ada atau milik akun lain = `NotFound` (KU-03). Untuk pemeriksaan sebelum pemesanan dimulai; transaksi
/// pemesanan memeriksa ulang dengan [`service_eligibility_in_tx`].
pub async fn service_eligibility(
    pool: &PgPool,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<ServiceEligibility, ProfileError> {
    super::eligibility::eligibility(pool, principal, route, care_recipient_id).await
}

/// US-107 AC1: pemeriksaan di transaksi pemesanan milik pemanggil, sebelum pembayaran dibuat. `recipient` = bukti
/// relasi dari `authz::care_recipient_access` atas [`care_recipient_owner`]. Baris penerima layanan dikunci
/// `FOR SHARE` sampai transaksi selesai, jadi penurunan status yang bersamaan tidak lolos. `can_book == false` wajib
/// menghentikan pemesanan tanpa efek.
pub async fn service_eligibility_in_tx(
    conn: &mut PgConnection,
    recipient: &authz::OwnedCareRecipient,
) -> Result<ServiceEligibility, ProfileError> {
    super::eligibility::eligibility_in_tx(conn, recipient).await
}

/// Nama lengkap dan tanggal lahir penerima layanan yang sudah DISETUJUI Verifikator (US-201 AC2).
#[derive(Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    /// Nama lengkap (nilai yang disetujui).
    pub full_name: String,
    /// Tanggal lahir (nilai yang disetujui).
    pub birth_date: time::Date,
    /// Pengajuan yang disetujui memuat swafoto memegang KTP yang dilihat Verifikator (KEPUTUSAN-4007). Gerbang rilis
    /// hasil lab peserta korporat mewajibkannya; layanan lain (US-107) tidak.
    pub selfie_verified: bool,
}

impl fmt::Debug for VerifiedIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedIdentity").finish_non_exhaustive()
    }
}

/// Data diri terverifikasi penerima layanan `care_recipient_ids` (status identitas "Disetujui", US-201) di
/// koneksi/transaksi pemanggil, untuk pencocokan identitas oleh modul lain (rilis hasil lab peserta korporat, temuan
/// keamanan P-1). Nilainya adalah nama dan tanggal lahir YANG DIAJUKAN pada permintaan efektif yang disetujui (salinan
/// beku per permintaan), bukan data profil saat ini, yang dapat berubah selagi Menunggu (review DBA k33 BLOKIR-1,
/// review keamanan B-2). Yang belum diunggah, menunggu, ditolak, terhapus, permintaan lama tanpa salinan, atau tidak ada
/// tidak masuk peta (gagal-tertutup). Hanya baca, bukan aksi sensitif; pemanggil tidak boleh mencatat nilainya ke log
/// atau audit.
pub async fn verified_identities(
    conn: &mut PgConnection,
    care_recipient_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, VerifiedIdentity>, ProfileError> {
    if care_recipient_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = repo::verified_identities(conn, care_recipient_ids)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.care_recipient_id,
                VerifiedIdentity {
                    full_name: r.full_name,
                    birth_date: r.birth_date,
                    selfie_verified: r.selfie_verified,
                },
            )
        })
        .collect())
}

/// US-106 AC3 (F1-T61): slot unggah foto KTP untuk akun pemanggil (modul `platform`, ADR-018).
pub async fn create_ktp_upload_slot(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, ProfileError> {
    service::create_ktp_upload_slot(services, principal, route, content_type, size_bytes).await
}

// ----------------------------------------------------------------------------------------------------
// Verifikator (F1-T62, reference implementation US-201). Dipanggil handler backoffice modul ini;
// kebijakan rute = sub-peran Verifikator.

/// Satu pengajuan di antrean Verifikator (US-201 AC1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItemView {
    /// Permintaan verifikasi.
    pub identity_verification_request_id: Uuid,
    /// Penerima layanan pemilik dokumen.
    pub care_recipient_id: Uuid,
    /// Pemilik akun (bukan anggota keluarga).
    pub is_account_owner: bool,
    /// Nama di profil.
    pub full_name: String,
    /// Tanggal lahir di profil.
    pub birth_date: time::Date,
    /// `male` | `female`.
    pub sex: String,
    /// `ktp` | `kk`.
    pub document_type: &'static str,
    /// `document_submitted` | `profile_changed`.
    pub trigger_type: &'static str,
    /// Empat digit terakhir NIK.
    pub nik_last4: String,
    /// Waktu pengajuan.
    pub submitted_at: OffsetDateTime,
}

/// Detail pengajuan untuk Verifikator dengan NIK lengkap (US-201 AC1, PRD §3.1).
#[derive(Clone, PartialEq, Eq)]
pub struct VerificationDetailView {
    /// Permintaan verifikasi.
    pub identity_verification_request_id: Uuid,
    /// Penerima layanan pemilik dokumen.
    pub care_recipient_id: Uuid,
    /// Pemilik akun (bukan anggota keluarga).
    pub is_account_owner: bool,
    /// Nama di profil.
    pub full_name: String,
    /// Tanggal lahir di profil.
    pub birth_date: time::Date,
    /// `male` | `female`.
    pub sex: String,
    /// `ktp` | `kk`.
    pub document_type: &'static str,
    /// `document_submitted` | `profile_changed`.
    pub trigger_type: &'static str,
    /// NIK lengkap (rahasia: tidak pernah dicatat di log).
    pub nik: String,
    /// Waktu pengajuan.
    pub submitted_at: OffsetDateTime,
    /// `pending` | `approved` | `rejected` | `cancelled`.
    pub status: &'static str,
    /// Kode alasan (hanya bila `rejected`).
    pub rejection_reason: Option<String>,
    /// Waktu keputusan (hanya bila `approved`/`rejected`).
    pub decided_at: Option<OffsetDateTime>,
    /// Setuju/tolak tersedia untuk pemanggil.
    pub can_decide: bool,
    /// Pengajuan dibuat akun pemanggil sendiri (verifikasi ulang dari perbaikan data oleh Petugas PDP, US-1603 AC5),
    /// sehingga pemanggil tidak dapat memutuskannya (KEPUTUSAN-1912). Hanya alasan ini yang dibuka; alasan pemisahan
    /// tugas lain (NIK staf) tetap tersembunyi di balik `can_decide` (TD-831).
    pub requested_by_you: bool,
    /// Hubungan anggota keluarga dengan pemilik akun (`child` | `spouse` | `parent` | `other`); `None` untuk
    /// pengajuan pemilik akun.
    pub relationship: Option<&'static str>,
    /// Pemilik akun, hanya untuk pengajuan anggota keluarga (US-201 AC4).
    pub account_owner: Option<AccountOwnerView>,
    /// Pengajuan memuat swafoto memegang KTP (KEPUTUSAN-4007); fotonya dibuka lewat
    /// [`verification_selfie_photo_url`].
    pub has_selfie: bool,
}

/// Data pemilik akun untuk pengajuan anggota keluarga (US-201 AC4): Verifikator mencocokkannya dengan baris orang
/// tua/wali di Kartu Keluarga. Sengaja tanpa NIK pemilik akun (minimisasi; nama, tanggal lahir, dan status
/// verifikasinya cukup untuk pencocokan, KEPUTUSAN-1960).
#[derive(Clone, PartialEq, Eq)]
pub struct AccountOwnerView {
    /// Nama di profil pemilik akun.
    pub full_name: String,
    /// Tanggal lahir di profil pemilik akun.
    pub birth_date: time::Date,
    /// Status permintaan verifikasi terakhir pemilik akun (`pending` | `approved` | `rejected` | `cancelled`);
    /// `None` = belum pernah mengajukan.
    pub identity_status: Option<&'static str>,
}

impl fmt::Debug for AccountOwnerView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountOwnerView")
            .field("full_name", &"[REDACTED]")
            .field("birth_date", &"[REDACTED]")
            .field("identity_status", &self.identity_status)
            .finish()
    }
}

impl fmt::Debug for VerificationDetailView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerificationDetailView")
            .field(
                "identity_verification_request_id",
                &self.identity_verification_request_id,
            )
            .field("nik", &"[REDACTED]")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Hasil keputusan Verifikator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionView {
    /// Permintaan verifikasi.
    pub identity_verification_request_id: Uuid,
    /// `approved` | `rejected`.
    pub status: &'static str,
    /// Kode alasan (hanya penolakan).
    pub rejection_reason: Option<String>,
}

/// Satu alasan penolakan aktif (data migrasi, US-201 AC3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectionReasonView {
    /// Kode alasan.
    pub code: &'static str,
    /// Label tampilan.
    pub label: String,
}

/// US-201 AC1: antrean "Menunggu verifikasi" terlama lebih dulu (`cursor` = ID permintaan terakhir halaman
/// sebelumnya, `limit` 1-100).
pub async fn verification_queue(
    services: &IdentityServices,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<QueueItemView>, envelope::Meta), ProfileError> {
    verification::queue(services, cursor, limit).await
}

/// Angka antrean verifikasi identitas untuk Beranda staf (CR-055): jumlah persis pengajuan "Menunggu verifikasi"
/// (saringan sama dengan [`verification_queue`]) dan waktu pengajuan terlama. Tanpa data pribadi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerificationQueueStats {
    /// Jumlah pengajuan menunggu.
    pub waiting: i64,
    /// Waktu pengajuan terlama yang masih menunggu; `None` bila antrean kosong.
    pub oldest_since: Option<OffsetDateTime>,
}

/// Jumlah keputusan pada satu hari jendela: `day` = indeks hari sejak awal jendela (0 = hari pertama).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecisionDayCount {
    /// Indeks hari sejak awal jendela.
    pub day: i32,
    /// Jumlah keputusan pada hari itu.
    pub count: i64,
}

/// Angka antrean verifikasi identitas bila pemanggil lolos kebijakan rute antrean (Verifikator); `None` bila tidak
/// (angka tidak dikirim ke sub-peran yang tidak boleh melihat antrean itu).
pub async fn verification_queue_stats(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Option<VerificationQueueStats>, ProfileError> {
    if !super::policy::may_verify(principal) {
        return Ok(None);
    }
    let r = repo::pending_stats(pool).await?;
    Ok(Some(VerificationQueueStats {
        waiting: r.waiting,
        oldest_since: r.oldest,
    }))
}

/// Keputusan verifikasi identitas (setujui/tolak, US-201) oleh pemanggil sendiri pada `[from, to)`, dikelompokkan
/// per 24 jam sejak `from` (`from` = tengah malam WIB). `None` bila pemanggil bukan Verifikator. Akun selalu dari
/// `principal`, tidak pernah dari parameter, sehingga keputusan staf lain tidak dapat dihitung.
pub async fn verifier_decisions_per_day(
    pool: &PgPool,
    principal: &Principal,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Option<Vec<DecisionDayCount>>, ProfileError> {
    if !super::policy::may_verify(principal) {
        return Ok(None);
    }
    let rows = repo::verifier_decisions_per_day(pool, principal.account_id(), from, to).await?;
    Ok(Some(
        rows.into_iter()
            .map(|r| DecisionDayCount {
                day: r.day,
                count: r.n,
            })
            .collect(),
    ))
}

/// US-201 AC1: detail pengajuan dengan NIK lengkap; E-05 dicatat lebih dulu.
pub async fn verification_detail(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
) -> Result<VerificationDetailView, ProfileError> {
    verification::detail(services, principal, route, request_id).await
}

/// US-201 AC1, AC6: URL unduh foto dokumen (E-05 dulu, `FileAccess::Staff`).
pub async fn verification_document_photo_url(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
) -> Result<DownloadTicket, ProfileError> {
    verification::document_photo_url(services, principal, route, request_id).await
}

/// KEPUTUSAN-4007 (US-201 AC1, AC6): URL unduh swafoto memegang KTP, dengan aturan akses dan audit yang sama dengan
/// foto dokumen (E-05 dulu, `FileAccess::Staff`). Pengajuan tanpa swafoto = `404`.
pub async fn verification_selfie_photo_url(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
) -> Result<DownloadTicket, ProfileError> {
    verification::selfie_photo_url(services, principal, route, request_id).await
}

/// US-201 AC2, AC5, AC7: menyetujui pengajuan.
pub async fn approve_identity(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
) -> Result<DecisionView, ProfileError> {
    verification::approve(services, principal, route, request_id).await
}

/// US-201 AC3, AC3a, AC5: menolak pengajuan dengan kode alasan dan keterangan opsional.
pub async fn reject_identity(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
    reason_code: &str,
    note: Option<&str>,
) -> Result<DecisionView, ProfileError> {
    verification::reject(services, principal, route, request_id, reason_code, note).await
}

/// US-201 AC3: daftar alasan penolakan aktif.
pub async fn identity_rejection_reasons(
    services: &IdentityServices,
) -> Result<Vec<RejectionReasonView>, ProfileError> {
    verification::rejection_reasons(services).await
}

// ----------------------------------------------------------------------------------------------------
// Profil dan alamat pasien (F1-T56, US-105). Tipe berisi data pribadi (nama, tanggal lahir, nomor HP,
// alamat) memakai `Debug` manual tanpa nilai (KEPUTUSAN-122, ADR-005).

/// Profil pemilik akun (US-105 AC1) beserta status identitas yang tampil (AB-05).
#[derive(Clone, PartialEq, Eq)]
pub struct ProfileView {
    /// Penerima layanan pemilik akun.
    pub care_recipient_id: Uuid,
    /// Nama lengkap.
    pub full_name: String,
    /// Tanggal lahir.
    pub birth_date: time::Date,
    /// `male` | `female`.
    pub sex: String,
    /// Nomor HP berbentuk `+62...`; kosong bila belum diisi.
    pub phone: Option<String>,
    /// Email akun (hanya baca, US-105, wireframe a03; TD-690); diubah lewat alur ubah email (US-105 AC4).
    /// `None` bila akun tidak lagi aktif atau sudah dianonimkan.
    pub email: Option<String>,
    /// `not_uploaded` | `pending` | `approved` | `rejected`.
    pub identity_status: &'static str,
    /// Waktu pasien mengonfirmasi data pendaftarannya; `None` = belum terkonfirmasi (KEPUTUSAN-524). Data
    /// belum terkonfirmasi tidak boleh diperlakukan penerima sebagai data terverifikasi pemiliknya.
    pub confirmed_at: Option<OffsetDateTime>,
}

/// Isian konfirmasi data pendaftaran: nilai yang tampil atau nilai yang dikoreksi pasien (KEPUTUSAN-524).
#[derive(Debug, Clone, Copy)]
pub struct ProfileConfirmInput<'a> {
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: &'a str,
    /// `male` atau `female`.
    pub sex: &'a str,
}

/// US-101 AC1d (KEPUTUSAN-524): konfirmasi sekali data diri pendaftaran pada login pertama setelah aktivasi,
/// dengan atau tanpa koreksi. Sudah terkonfirmasi atau identitas sudah diajukan = `TransitionConflict`.
pub async fn confirm_profile(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    input: &ProfileConfirmInput<'_>,
) -> Result<ProfileView, ProfileError> {
    profile_service::confirm_profile(services, principal, route, input).await
}

impl fmt::Debug for ProfileView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileView")
            .field("care_recipient_id", &self.care_recipient_id)
            .field("identity_status", &self.identity_status)
            .finish_non_exhaustive()
    }
}

/// Isian simpan profil (belum divalidasi).
#[derive(Clone, Copy)]
pub struct ProfileInput<'a> {
    /// Nama lengkap.
    pub full_name: &'a str,
    /// Tanggal lahir `YYYY-MM-DD`.
    pub birth_date: &'a str,
    /// `male` | `female`.
    pub sex: &'a str,
    /// Nomor HP (opsional; kosong = dikosongkan).
    pub phone: Option<&'a str>,
}

impl fmt::Debug for ProfileInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileInput").finish_non_exhaustive()
    }
}

/// Satu alamat aktif pasien.
#[derive(Clone, PartialEq, Eq)]
pub struct AddressView {
    /// ID alamat.
    pub id: Uuid,
    /// Label, misalnya "Rumah".
    pub label: Option<String>,
    /// Nama penerima.
    pub recipient_name: String,
    /// Nomor HP penerima (`+62...`).
    pub recipient_phone: String,
    /// Alamat lengkap.
    pub address_line: String,
    /// Provinsi.
    pub province_name: String,
    /// Kota.
    pub city_name: String,
    /// Kode pos.
    pub postal_code: Option<String>,
    /// Patokan alamat.
    pub notes: Option<String>,
    /// Nama zona waktu IANA (ADR-017 butir 2).
    pub time_zone: String,
    /// Alamat utama.
    pub is_default: bool,
}

impl fmt::Debug for AddressView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AddressView")
            .field("id", &self.id)
            .field("is_default", &self.is_default)
            .finish_non_exhaustive()
    }
}

/// Isian tambah atau ubah alamat (belum divalidasi).
#[derive(Clone, Copy)]
pub struct AddressInput<'a> {
    /// Label (opsional).
    pub label: Option<&'a str>,
    /// Nama penerima.
    pub recipient_name: &'a str,
    /// Nomor HP penerima.
    pub recipient_phone: &'a str,
    /// Alamat lengkap.
    pub address_line: &'a str,
    /// Provinsi.
    pub province_name: &'a str,
    /// Kota.
    pub city_name: &'a str,
    /// Kode pos (opsional).
    pub postal_code: Option<&'a str>,
    /// Patokan (opsional).
    pub notes: Option<&'a str>,
    /// Zona waktu IANA (opsional; bawaan `Asia/Jakarta`).
    pub time_zone: Option<&'a str>,
    /// Jadikan alamat utama.
    pub is_default: Option<bool>,
}

impl fmt::Debug for AddressInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AddressInput").finish_non_exhaustive()
    }
}

/// US-105 AC1: profil akun pemanggil. Akun tanpa profil = `NotFound`.
pub async fn get_profile(
    services: &IdentityServices,
    principal: &Principal,
) -> Result<ProfileView, ProfileError> {
    profile_service::get_profile(services, principal).await
}

/// US-105 AC1, AC1a, AC1b, AC3: simpan profil akun pemanggil. Perubahan nama atau tanggal lahir pada
/// identitas "Disetujui" mengembalikannya ke "Menunggu verifikasi".
pub async fn update_profile(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    input: &ProfileInput<'_>,
) -> Result<ProfileView, ProfileError> {
    profile_service::update_profile(services, principal, route, input).await
}

/// US-105 AC2: daftar alamat aktif akun pemanggil.
pub async fn list_addresses(
    services: &IdentityServices,
    principal: &Principal,
) -> Result<Vec<AddressView>, ProfileError> {
    profile_service::list_addresses(services, principal).await
}

/// US-105 AC2: tambah alamat; mengembalikan daftar alamat sesudahnya.
pub async fn create_address(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    input: &AddressInput<'_>,
) -> Result<Vec<AddressView>, ProfileError> {
    profile_service::create_address(services, principal, route, input).await
}

/// US-105 AC2: ubah alamat milik pemanggil; mengembalikan daftar alamat sesudahnya.
pub async fn update_address(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    address_id: Uuid,
    input: &AddressInput<'_>,
) -> Result<Vec<AddressView>, ProfileError> {
    profile_service::update_address(services, principal, route, address_id, input).await
}

/// US-105 AC2, KU-04: hapus (soft delete) alamat milik pemanggil; mengembalikan daftar sesudahnya.
pub async fn delete_address(
    services: &IdentityServices,
    principal: &Principal,
    route: &str,
    address_id: Uuid,
) -> Result<Vec<AddressView>, ProfileError> {
    profile_service::delete_address(services, principal, route, address_id).await
}
