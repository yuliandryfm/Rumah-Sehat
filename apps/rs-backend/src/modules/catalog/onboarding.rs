//! Pendaftaran rekanan oleh Verifikator di Back Office (US-205 AC1; BR-006, BR-031; berkas dokumen ADR-018, T1).
//!
//! - **Mendaftarkan**: data rekanan (nama badan dan nama tampil, jenis, alamat dan zona waktu WIB/WITA/WIT, sumber
//!   sistem) beserta minimal satu dokumen izin usaha yang sudah diunggah lewat slot. Rekanan tersimpan berstatus
//!   Menunggu verifikasi dan integrasi Belum dimulai; klinik dapat sekaligus outlet (dua baris `partner_capability`,
//!   AB-65). Berkas divalidasi isinya DI LUAR transaksi (jenis dari isi, PDF berkonten aktif ditolak, ADR-018), lalu
//!   rekanan, kemampuan, berkas, dokumen, dan event E-10 ditulis di satu transaksi `in_audited_tx`; transaksi gagal
//!   membuang berkas tervalidasi.
//! - **Rekening penerima** (AC1) tidak diisi di sini: rekening settlement dimasukkan Keuangan dan diputuskan Verifikator
//!   lain (CR-057 Paket 1, US-1923, empat mata). Detail pendaftaran hanya menampilkan ringkasannya (4 digit terakhir).
//! - **Jenis dokumen**: daftar dokumen wajib per jenis rekanan `[TIDAK DIKETAHUI]` (L-02, L-03; AC4), sehingga hanya
//!   satu kode umum `business_license` ("dokumen izin usaha", kata AC1) yang diterima sampai daftar itu ditetapkan.
//! - **Hapus lunak** (ADR-003, kontrak TD-92): hanya pendaftaran yang masih Menunggu verifikasi atau Ditolak (TD-656)
//!   dan belum pernah Aktif (KEPUTUSAN-1832: rekanan yang dikembalikan ke verifikasi tidak dihapus lewat jalur ini);
//!   rekanan Aktif/Nonaktif dinonaktifkan lewat US-207. Kunci baris rekanan `FOR UPDATE` diambil di transaksi yang sama
//!   dengan `UPDATE`, sehingga bentrok dengan `FOR SHARE` pengisian layanan dan rekening (review DBA C-1). E-16.
//! - **URL unduh dokumen izin**: E-05 (tenant = rekanan, tanpa subjek) di-commit sebelum URL terbit (modul platform).
//! - **Pemeriksaan dokumen izin** (AC2): Verifikator menyetujui atau menolak (dengan alasan) setiap dokumen Menunggu
//!   selama rekanan Menunggu verifikasi. Dokumen yang tanggal berakhirnya sudah lewat (tanggal WIB) tidak dapat disetujui
//!   (gagal-tertutup sampai aturan kedaluwarsa L-02/L-03 ditetapkan, TD-657).
//! - **Keputusan verifikasi** (AC2): rekanan menjadi Aktif bila ada dokumen izin dan semuanya disetujui; ditolak dengan
//!   alasan (`status_reason`). Kunci baris rekanan `FOR UPDATE` diambil lebih dulu di kedua jalur (urutan kunci: rekanan
//!   lalu dokumen), sehingga dokumen tidak berubah di antara pemeriksaan syarat dan perubahan status. E-10.
//! - **Versi data** (TD-760): pemeriksaan dokumen dan keputusan verifikasi membawa `data_version` dari detail yang
//!   dibuka; data rekanan yang berubah sejak itu ditolak `409` `3504` tanpa efek, sehingga Verifikator tidak menyetujui
//!   data yang belum dilihatnya ([`super::onboarding_edit`]).
//! - Tiga syarat tampil (AC2) ditampilkan: dokumen disetujui, margin berlaku (KEPUTUSAN-1310), integrasi Aktif (US-1405,
//!   Fase 3). Penyaringan rekanan di pencarian pasien milik US-401.
//!
//! Event audit tanpa teks bebas: nama, alamat, dan nomor dokumen hanya nama field (ADR-009 butir 7).

use super::error::CatalogError;
use super::onboarding_repo::{
    self as repo, LicenseDocumentRow, NewLicenseDocument, NewPartner, OnboardingRow, PartnerRow,
};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileError, FileStorage,
    UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security::{self, AccessDenial};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;
use time::{Date, OffsetDateTime};
use utoipa::ToSchema;

/// Pola rute untuk security log (bukan URL berisi ID).
const LIST_ROUTE: &str = "/backoffice/v1/partner-onboarding";
pub(super) const DETAIL_ROUTE: &str = "/backoffice/v1/partner-onboarding/{partner_id}";
const DELETE_ROUTE: &str = "/backoffice/v1/partner-onboarding/{partner_id}/delete";
const SLOT_ROUTE: &str = "/backoffice/v1/partner-license-document-upload-slots";
const DOCUMENT_ROUTE: &str =
    "/backoffice/v1/partner-license-documents/{license_document_id}/document-download-url";
const REVIEW_ROUTE: &str = "/backoffice/v1/partner-license-documents/{license_document_id}/review";
const VERIFICATION_ROUTE: &str = "/backoffice/v1/partner-onboarding/{partner_id}/verification";

/// Satu-satunya sub-peran yang mendaftarkan rekanan (US-205 AC1, TD-90).
const ROLES: &[AdminSubRole] = &[AdminSubRole::Verifier];

/// Slot unggah dokumen izin per akun per jam (angka teknis, pola slot dokumen rekening CR-057).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
/// Dokumen izin per pendaftaran: minimal satu (AC1 "dokumen izin usaha"); maksimal angka teknis pembatas ukuran
/// permintaan dan jumlah pemeriksaan berkas, bukan aturan bisnis (daftar dokumen wajib menunggu L-02/L-03).
pub(super) const MAX_LICENSE_DOCUMENTS: usize = 5;

/// Zona waktu usaha yang diterima: nama IANA WIB, WITA, WIT (ADR-017 butir 2; test plan TC-US-205-2).
pub(super) const TIME_ZONES: [&str; 3] = ["Asia/Jakarta", "Asia/Makassar", "Asia/Jayapura"];

pub(super) static PARTNER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner",
    &[
        FieldRule::name_only("legal_name"),
        FieldRule::name_only("display_name"),
        FieldRule::value("partner_type"),
        FieldRule::value("serves_clinic"),
        FieldRule::value("serves_lab"),
        FieldRule::value("serves_outlet"),
        FieldRule::name_only("address_line"),
        FieldRule::name_only("province_name"),
        FieldRule::name_only("city_name"),
        FieldRule::name_only("postal_code"),
        FieldRule::name_only("time_zone"),
        FieldRule::value("system_source"),
        FieldRule::value("lifecycle_status"),
        FieldRule::name_only("status_reason"),
        FieldRule::value("integration_status"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

pub(super) static LICENSE_DOCUMENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_license_document",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("document_type_code"),
        FieldRule::name_only("document_number"),
        FieldRule::name_only("issued_on"),
        FieldRule::name_only("expires_on"),
        FieldRule::value("file_id"),
        FieldRule::value("review_status"),
        FieldRule::name_only("rejection_reason"),
    ],
);

// ---------------------------------------------------------------- aturan murni

/// Jenis rekanan (DD A5.1 `partner_type`; kode sama dengan CHECK `ck_partner_partner_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerType {
    /// Klinik.
    Clinic,
    /// Laboratorium.
    Lab,
    /// Toko kecantikan.
    BeautyStore,
    /// Toko alat kesehatan.
    MedicalDeviceStore,
    /// Apotek.
    Pharmacy,
}

impl PartnerType {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Clinic => "clinic",
            Self::Lab => "lab",
            Self::BeautyStore => "beauty_store",
            Self::MedicalDeviceStore => "medical_device_store",
            Self::Pharmacy => "pharmacy",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        [
            Self::Clinic,
            Self::Lab,
            Self::BeautyStore,
            Self::MedicalDeviceStore,
            Self::Pharmacy,
        ]
        .into_iter()
        .find(|t| t.as_str() == v)
    }

    /// Kemampuan rekanan (DD A5.2): klinik `clinic` (+ `outlet` bila juga menjual produk, AB-65), lab `lab`, dan toko
    /// kecantikan, toko alat kesehatan, serta apotek `outlet` (BR-031: outlet rekanan).
    pub(super) fn capabilities(self, also_outlet: bool) -> Vec<&'static str> {
        match self {
            Self::Clinic if also_outlet => vec!["clinic", "outlet"],
            Self::Clinic => vec!["clinic"],
            Self::Lab => vec!["lab"],
            Self::BeautyStore | Self::MedicalDeviceStore | Self::Pharmacy => vec!["outlet"],
        }
    }
}

/// Sumber sistem rekanan (DD A5.1 `system_source`, US-205 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SystemSource {
    /// Sistem milik rekanan (terhubung lewat Partner Integration API).
    OwnSystem,
    /// RME minimalis Ruang Sehat.
    RmeMinimal,
}

impl SystemSource {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::OwnSystem => "own_system",
            Self::RmeMinimal => "rme_minimal",
        }
    }
}

/// Jenis dokumen izin yang diterima. Daftar dokumen wajib per jenis rekanan `[TIDAK DIKETAHUI]` (L-02, L-03;
/// US-205 AC4); sampai ditetapkan hanya kode umum "dokumen izin usaha" (kata US-205 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum LicenseDocumentType {
    /// Dokumen izin usaha.
    BusinessLicense,
}

impl LicenseDocumentType {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::BusinessLicense => "business_license",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        (v == Self::BusinessLicense.as_str()).then_some(Self::BusinessLicense)
    }
}

fn field(name: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(name, code, message)
}

/// Teks wajib setelah dipangkas, 1..=`max` karakter (batas sama dengan CHECK `ck_partner_*_length`).
fn text(
    errors: &mut Vec<FieldError>,
    name: &str,
    label: &str,
    raw: &str,
    max: usize,
) -> Option<String> {
    let v = raw.trim();
    let n = v.chars().count();
    if n == 0 {
        errors.push(field(name, "required", &format!("{label} wajib diisi")));
        None
    } else if n > max || v.chars().any(char::is_control) {
        errors.push(field(
            name,
            "length",
            &format!("{label} harus 1 sampai {max} karakter tanpa karakter kontrol"),
        ));
        None
    } else {
        Some(v.to_string())
    }
}

fn date(errors: &mut Vec<FieldError>, name: &str, raw: Option<&str>) -> Option<Date> {
    let raw = raw.map(str::trim).filter(|v| !v.is_empty())?;
    match Date::parse(
        raw,
        time::macros::format_description!("[year]-[month]-[day]"),
    ) {
        Ok(d) => Some(d),
        Err(_) => {
            errors.push(field(
                name,
                "invalid_format",
                "Tanggal harus berformat YYYY-MM-DD",
            ));
            None
        }
    }
}

/// Isian satu dokumen izin dari permintaan (belum divalidasi).
pub(super) struct RawLicenseDocument<'a> {
    pub(super) document_type: LicenseDocumentType,
    pub(super) document_number: Option<&'a str>,
    pub(super) issued_on: Option<&'a str>,
    pub(super) expires_on: Option<&'a str>,
    pub(super) upload_slot_id: &'a str,
}

/// Isian pendaftaran dari permintaan (belum divalidasi).
pub(super) struct RawRegistration<'a> {
    pub(super) legal_name: &'a str,
    pub(super) display_name: &'a str,
    pub(super) partner_type: PartnerType,
    pub(super) also_outlet: bool,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) system_source: SystemSource,
    pub(super) documents: Vec<RawLicenseDocument<'a>>,
}

/// Satu dokumen izin yang sudah divalidasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LicenseDocumentInput {
    pub(super) document_type: LicenseDocumentType,
    pub(super) document_number: Option<String>,
    pub(super) issued_on: Option<Date>,
    pub(super) expires_on: Option<Date>,
    pub(super) upload_slot_id: Uuid,
}

/// Pendaftaran yang sudah divalidasi dan dinormalkan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Registration {
    pub(super) legal_name: String,
    pub(super) display_name: String,
    pub(super) partner_type: PartnerType,
    pub(super) capabilities: Vec<&'static str>,
    pub(super) address_line: String,
    pub(super) province_name: String,
    pub(super) city_name: String,
    pub(super) postal_code: Option<String>,
    pub(super) time_zone: &'static str,
    pub(super) system_source: SystemSource,
    pub(super) documents: Vec<LicenseDocumentInput>,
}

/// Isian data rekanan tanpa dokumen (belum divalidasi): dipakai pendaftaran (US-205 AC1) dan ubah data pendaftaran
/// (TD-656).
pub(super) struct RawPartnerFields<'a> {
    pub(super) legal_name: &'a str,
    pub(super) display_name: &'a str,
    pub(super) partner_type: PartnerType,
    pub(super) also_outlet: bool,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) system_source: SystemSource,
}

/// Data rekanan yang sudah divalidasi dan dinormalkan (tanpa dokumen).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PartnerFields {
    pub(super) legal_name: String,
    pub(super) display_name: String,
    pub(super) partner_type: PartnerType,
    pub(super) capabilities: Vec<&'static str>,
    pub(super) address_line: String,
    pub(super) province_name: String,
    pub(super) city_name: String,
    pub(super) postal_code: Option<String>,
    pub(super) time_zone: &'static str,
    pub(super) system_source: SystemSource,
}

/// Validasi data rekanan (US-205 AC1; TC-US-205-2): field wajib, panjang, zona waktu WIB/WITA/WIT, "sekaligus outlet"
/// hanya untuk klinik. Galat ditambahkan ke `e`; `None` bila ada field yang tidak sah.
pub(super) fn partner_fields(
    e: &mut Vec<FieldError>,
    raw: &RawPartnerFields<'_>,
) -> Option<PartnerFields> {
    let before = e.len();
    let legal_name = text(e, "legal_name", "Nama badan usaha", raw.legal_name, 200);
    let display_name = text(e, "display_name", "Nama tampil", raw.display_name, 200);
    let address_line = text(e, "address_line", "Alamat", raw.address_line, 500);
    let province_name = text(e, "province_name", "Provinsi", raw.province_name, 100);
    let city_name = text(e, "city_name", "Kota/kabupaten", raw.city_name, 100);
    let postal_code = match raw.postal_code.map(str::trim).filter(|v| !v.is_empty()) {
        None => None,
        Some(v) if v.len() <= 16 && v.chars().all(|c| c.is_ascii_digit()) => Some(v.to_string()),
        Some(_) => {
            e.push(field(
                "postal_code",
                "invalid_format",
                "Kode pos hanya angka, paling banyak 16 digit",
            ));
            None
        }
    };
    let time_zone = TIME_ZONES.into_iter().find(|z| *z == raw.time_zone.trim());
    if time_zone.is_none() {
        e.push(field(
            "time_zone",
            "invalid_value",
            "Zona waktu harus Asia/Jakarta (WIB), Asia/Makassar (WITA), atau Asia/Jayapura (WIT)",
        ));
    }
    if raw.also_outlet && raw.partner_type != PartnerType::Clinic {
        e.push(field(
            "also_outlet",
            "invalid_value",
            "Hanya klinik yang dapat sekaligus menjadi outlet",
        ));
    }
    match (
        legal_name,
        display_name,
        address_line,
        province_name,
        city_name,
        time_zone,
    ) {
        (
            Some(legal_name),
            Some(display_name),
            Some(address_line),
            Some(province_name),
            Some(city_name),
            Some(time_zone),
        ) if e.len() == before => Some(PartnerFields {
            legal_name,
            display_name,
            partner_type: raw.partner_type,
            capabilities: raw.partner_type.capabilities(raw.also_outlet),
            address_line,
            province_name,
            city_name,
            postal_code,
            time_zone,
            system_source: raw.system_source,
        }),
        _ => None,
    }
}

/// Validasi pendaftaran (US-205 AC1; TC-US-205-2): data rekanan ([`partner_fields`]), 1..=[`MAX_LICENSE_DOCUMENTS`]
/// dokumen izin dengan slot berbeda, tanggal berakhir tidak sebelum tanggal terbit. Semua galat dikumpulkan per field
/// (`1001`).
pub(super) fn registration_input(raw: RawRegistration<'_>) -> Result<Registration, CatalogError> {
    let mut e = Vec::new();
    let fields = partner_fields(
        &mut e,
        &RawPartnerFields {
            legal_name: raw.legal_name,
            display_name: raw.display_name,
            partner_type: raw.partner_type,
            also_outlet: raw.also_outlet,
            address_line: raw.address_line,
            province_name: raw.province_name,
            city_name: raw.city_name,
            postal_code: raw.postal_code,
            time_zone: raw.time_zone,
            system_source: raw.system_source,
        },
    );
    if raw.documents.is_empty() {
        e.push(field(
            "license_documents",
            "required",
            "Lampirkan minimal satu dokumen izin usaha",
        ));
    } else if raw.documents.len() > MAX_LICENSE_DOCUMENTS {
        e.push(field(
            "license_documents",
            "too_many",
            &format!("Paling banyak {MAX_LICENSE_DOCUMENTS} dokumen izin per pendaftaran"),
        ));
    }
    let mut documents = Vec::new();
    let mut slots = HashSet::new();
    for (i, d) in raw.documents.iter().enumerate().take(MAX_LICENSE_DOCUMENTS) {
        let at = |f: &str| format!("license_documents[{i}].{f}");
        let document_type = d.document_type;
        let document_number = match d.document_number.map(str::trim).filter(|v| !v.is_empty()) {
            None => None,
            Some(v) if v.chars().count() <= 100 && !v.chars().any(char::is_control) => {
                Some(v.to_string())
            }
            Some(_) => {
                e.push(field(
                    &at("document_number"),
                    "length",
                    "Nomor dokumen paling banyak 100 karakter",
                ));
                None
            }
        };
        let issued_on = date(&mut e, &at("issued_on"), d.issued_on);
        let expires_on = date(&mut e, &at("expires_on"), d.expires_on);
        if let (Some(a), Some(b)) = (issued_on, expires_on)
            && b < a
        {
            e.push(field(
                &at("expires_on"),
                "before_issued",
                "Tanggal berakhir tidak boleh sebelum tanggal terbit",
            ));
        }
        let slot = match Uuid::parse_str(d.upload_slot_id.trim()) {
            Ok(s) if slots.insert(s) => Some(s),
            Ok(_) => {
                e.push(field(
                    &at("upload_slot_id"),
                    "duplicate",
                    "Satu berkas hanya untuk satu dokumen",
                ));
                None
            }
            Err(_) => {
                e.push(field(
                    &at("upload_slot_id"),
                    "invalid_format",
                    "Slot unggah tidak valid",
                ));
                None
            }
        };
        if let Some(upload_slot_id) = slot {
            documents.push(LicenseDocumentInput {
                document_type,
                document_number,
                issued_on,
                expires_on,
                upload_slot_id,
            });
        }
    }
    match fields {
        Some(f) if e.is_empty() => Ok(Registration {
            legal_name: f.legal_name,
            display_name: f.display_name,
            partner_type: f.partner_type,
            capabilities: f.capabilities,
            address_line: f.address_line,
            province_name: f.province_name,
            city_name: f.city_name,
            postal_code: f.postal_code,
            time_zone: f.time_zone,
            system_source: f.system_source,
            documents,
        }),
        _ => Err(CatalogError::Validation(e)),
    }
}

/// Alasan hapus lunak: 1-500 karakter setelah dipangkas (CHECK `ck_partner_reason_length`).
pub(super) fn delete_reason(raw: &str) -> Result<String, CatalogError> {
    super::domain::delete_reason(raw).map_err(|e| CatalogError::Validation(vec![e]))
}

/// Keputusan Verifikator atas dokumen izin atau pendaftaran rekanan (US-205 AC2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Decision {
    /// Setujui.
    Approve,
    /// Tolak (alasan wajib).
    Reject,
}

/// Alasan keputusan: wajib 1-500 karakter tanpa karakter kontrol saat menolak (CHECK
/// `ck_partner_license_document_rejection_reason_length`, `ck_partner_status_reason_length`); harus kosong saat
/// menyetujui. Galat per field `name` (`1001`).
pub(super) fn decision_reason(
    decision: Decision,
    name: &str,
    raw: Option<&str>,
) -> Result<Option<String>, CatalogError> {
    let v = raw.map(str::trim).filter(|v| !v.is_empty());
    let invalid =
        |code: &str, message: &str| CatalogError::Validation(vec![field(name, code, message)]);
    match (decision, v) {
        (Decision::Approve, None) => Ok(None),
        (Decision::Approve, Some(_)) => {
            Err(invalid("not_allowed", "Alasan hanya diisi saat menolak"))
        }
        (Decision::Reject, None) => Err(invalid("required", "Tulis alasan penolakan")),
        (Decision::Reject, Some(v))
            if v.chars().count() > 500 || v.chars().any(char::is_control) =>
        {
            Err(invalid(
                "length",
                "Alasan paling banyak 500 karakter tanpa karakter kontrol",
            ))
        }
        (Decision::Reject, Some(v)) => Ok(Some(v.to_string())),
    }
}

/// Keputusan pemeriksaan dokumen atau verifikasi yang sudah divalidasi: alasan ([`decision_reason`]) dan token versi
/// data rekanan yang dilihat Verifikator saat memutuskan (TD-760).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DecisionInput {
    pub(super) decision: Decision,
    pub(super) reason: Option<String>,
    pub(super) data_version: String,
}

/// Validasi keputusan (`1001` per field): galat alasan dan galat `data_version` dikumpulkan bersama.
pub(super) fn decision_input(
    decision: Decision,
    reason_field: &str,
    reason: Option<&str>,
    data_version: &str,
) -> Result<DecisionInput, CatalogError> {
    let mut e = Vec::new();
    let reason = match decision_reason(decision, reason_field, reason) {
        Ok(r) => Some(r),
        Err(CatalogError::Validation(v)) => {
            e.extend(v);
            None
        }
        Err(other) => return Err(other),
    };
    let version = super::onboarding_edit::version_token(&mut e, data_version);
    match (reason, version) {
        (Some(reason), Some(data_version)) if e.is_empty() => Ok(DecisionInput {
            decision,
            reason,
            data_version,
        }),
        _ => Err(CatalogError::Validation(e)),
    }
}

/// Tanggal kalender WIB (Asia/Jakarta, UTC+7 tanpa musim panas) untuk pemeriksaan tanggal berakhir dokumen.
fn wib_date(now: OffsetDateTime) -> Date {
    now.to_offset(time::macros::offset!(+7)).date()
}

/// Dokumen yang tanggal berakhirnya sebelum hari ini (WIB) sudah kedaluwarsa; tanpa tanggal berakhir tidak dinilai.
fn expired(expires_on: Option<Date>, now: OffsetDateTime) -> bool {
    expires_on.is_some_and(|d| d < wib_date(now))
}

/// Syarat verifikasi (US-205 AC2 "dokumen izin diperiksa dan disetujui"): ada dokumen terbuka (bukan `superseded`) dan
/// semuanya `approved`.
fn all_documents_approved(statuses: &[String]) -> bool {
    !statuses.is_empty() && statuses.iter().all(|s| s == "approved")
}

// ---------------------------------------------------------------- penjaga dan audit

/// Dependensi use case pendaftaran rekanan.
pub(super) struct OnboardingDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) files: &'a FileStorage,
}

/// Pertahanan berlapis (T1): middleware sudah menolak sub-peran selain Verifikator; pemeriksaan ini menjaga bila use
/// case kelak dipanggil dari rute lain. Gagal = `403` `2003` yang sama.
pub(super) fn gate(principal: &Principal, route: &str) -> Result<(), CatalogError> {
    if ROLES.iter().any(|r| principal.has_sub_role(*r)) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(CatalogError::Forbidden)
    }
}

fn client_ip(principal: &Principal) -> Result<IpAddr, CatalogError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        CatalogError::Internal("client_ip_missing")
    })
}

pub(super) fn context(principal: &Principal) -> Result<AuditContext, CatalogError> {
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(client_ip(principal)?),
    ))
}

pub(super) fn actor(principal: &Principal) -> Result<Actor, CatalogError> {
    let code = |v: &str| Code::new(v).map_err(|_| CatalogError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

pub(super) fn code_value(v: &str) -> Result<Value, CatalogError> {
    Value::code(v).map_err(|_| CatalogError::Internal("audit_value"))
}

#[allow(clippy::too_many_arguments)] // satu titik pembuatan event; semua argumen wajib
pub(super) fn event(
    code: EventCode,
    name: &str,
    actor: &Actor,
    policy: &'static ObjectPolicy,
    object_id: Uuid,
    partner_id: Uuid,
    changes: Vec<FieldChange>,
    ctx: &AuditContext,
) -> Result<AuditEvent, CatalogError> {
    let action = Code::new(name).map_err(|_| CatalogError::Internal("audit_action"))?;
    let mut e = AuditEvent::new(
        code,
        action,
        actor.clone(),
        ObjectRef::with_uuid(policy, object_id),
    )
    .outcome(Outcome::success())
    .context(ctx)
    .tenant(partner_id);
    for c in changes {
        e = e.change(c);
    }
    Ok(e)
}

pub(super) fn audited<T>(r: Result<T, AuditedTxError<CatalogError>>) -> Result<T, CatalogError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => CatalogError::Internal("audit"),
        AuditedTxError::Database { .. } => CatalogError::Database,
    })
}

// ---------------------------------------------------------------- baca

/// Daftar rekanan untuk Verifikator (terbaru dulu), dengan bahan tiga syarat tampil.
pub(super) async fn list(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<OnboardingRow>, CatalogError> {
    gate(principal, LIST_ROUTE)?;
    Ok(repo::list(pool).await?)
}

/// Halaman detail pendaftaran satu rekanan.
pub(super) struct OnboardingDetail {
    pub(super) partner: PartnerRow,
    pub(super) capabilities: Vec<String>,
    pub(super) documents: Vec<LicenseDocumentRow>,
    /// Token versi data rekanan untuk ubah data (TD-656, [`super::onboarding_edit::data_version`]).
    pub(super) data_version: String,
}

pub(super) async fn detail(
    pool: &PgPool,
    principal: &Principal,
    partner_id: Uuid,
) -> Result<OnboardingDetail, CatalogError> {
    gate(principal, DETAIL_ROUTE)?;
    let mut conn = pool.acquire().await?;
    let partner = repo::partner(&mut conn, partner_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let capabilities = repo::capabilities(&mut conn, partner_id).await?;
    let data_version = super::onboarding_edit::data_version(&super::onboarding_edit::Snapshot {
        legal_name: &partner.legal_name,
        display_name: &partner.display_name,
        partner_type: &partner.partner_type,
        address_line: &partner.address_line,
        province_name: &partner.province_name,
        city_name: &partner.city_name,
        postal_code: partner.postal_code.as_deref(),
        time_zone: &partner.time_zone,
        system_source: &partner.system_source,
        lifecycle_status: &partner.lifecycle_status,
        capabilities: &capabilities,
    });
    Ok(OnboardingDetail {
        capabilities,
        documents: repo::license_documents(&mut conn, partner_id).await?,
        partner,
        data_version,
    })
}

// ---------------------------------------------------------------- dokumen izin

/// Slot unggah dokumen izin (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB, NFR-SEC-08); isi diperiksa saat pendaftaran disimpan.
pub(super) async fn create_document_slot(
    d: &OnboardingDeps<'_>,
    principal: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CatalogError> {
    gate(principal, SLOT_ROUTE)?;
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        d.pool,
        d.clock.as_ref(),
        account_id,
        UploadPurpose::PartnerLicenseDocument,
        SLOT_WINDOW,
    )
    .await
    .map_err(CatalogError::File)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), SLOT_ROUTE);
        return Err(CatalogError::RateLimited);
    }
    files::create_upload_slot(
        d.pool,
        d.clock.as_ref(),
        d.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::PartnerLicenseDocument,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(CatalogError::File)
}

async fn discard(d: &OnboardingDeps<'_>, uploads: Vec<Arc<ValidatedUpload>>) {
    for upload in uploads {
        match Arc::try_unwrap(upload) {
            Ok(u) => {
                if files::discard_validated(d.clock.as_ref(), d.files, u)
                    .await
                    .is_err()
                {
                    // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                    tracing::warn!("partner_license_document_discard_failed");
                }
            }
            Err(_) => tracing::error!("partner_license_document_upload_still_shared"),
        }
    }
}

/// URL unduh dokumen izin untuk Verifikator: E-05 (tenant = rekanan) di-commit sebelum URL terbit; dokumen atau
/// rekanan terhapus `404`.
pub(super) async fn document_download_url(
    d: &OnboardingDeps<'_>,
    principal: &Principal,
    document_id: Uuid,
) -> Result<DownloadTicket, CatalogError> {
    gate(principal, DOCUMENT_ROUTE)?;
    let ctx = context(principal)?;
    let (partner_id, file_id) = repo::license_document_file(d.pool, document_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    files::issue_download_url(
        d.pool,
        d.clock.as_ref(),
        d.files,
        principal,
        &ctx,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::PartnerLicenseDocument,
            route: DOCUMENT_ROUTE,
            access: FileAccess::StaffPartnerLicense {
                roles: ROLES,
                partner_id,
            },
        },
    )
    .await
    .map_err(CatalogError::File)
}

// ---------------------------------------------------------------- tulis

/// Rekanan yang baru didaftarkan.
pub(super) struct Registered {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

/// Mendaftarkan rekanan (US-205 AC1): status Menunggu verifikasi, integrasi Belum dimulai, kemampuan, dan dokumen izin
/// Menunggu pemeriksaan. E-10 untuk rekanan dan setiap dokumen.
pub(super) async fn register(
    d: &OnboardingDeps<'_>,
    principal: &Principal,
    input: Registration,
) -> Result<Registered, CatalogError> {
    gate(principal, LIST_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let now = d.clock.now();
    // Setiap berkas divalidasi di luar transaksi (ADR-018, KEPUTUSAN-125). Gagal = berkas yang sudah tervalidasi dibuang.
    let mut uploads: Vec<Arc<ValidatedUpload>> = Vec::with_capacity(input.documents.len());
    for doc in &input.documents {
        match files::validate_upload(
            d.pool,
            d.clock.as_ref(),
            d.files,
            account_id,
            doc.upload_slot_id,
            UploadPurpose::PartnerLicenseDocument,
        )
        .await
        {
            Ok(u) => uploads.push(Arc::new(u)),
            Err(e) => {
                discard(d, uploads).await;
                // Slot milik akun lain atau tidak ada: jawaban sama (KU-03).
                return Err(CatalogError::File(match e {
                    FileError::NotFound => FileError::NotFound,
                    other => other,
                }));
            }
        }
    }
    let id = new_id();
    let tx_uploads: Vec<Arc<ValidatedUpload>> = uploads.iter().map(Arc::clone).collect();
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            let created_at = repo::insert_partner(
                conn,
                &NewPartner {
                    id,
                    created_by: account_id,
                    legal_name: &input.legal_name,
                    display_name: &input.display_name,
                    partner_type: input.partner_type.as_str(),
                    address_line: &input.address_line,
                    province_name: &input.province_name,
                    city_name: &input.city_name,
                    postal_code: input.postal_code.as_deref(),
                    time_zone: input.time_zone,
                    system_source: input.system_source.as_str(),
                    now,
                },
            )
            .await?;
            for c in &input.capabilities {
                repo::insert_capability(conn, id, c, account_id).await?;
            }
            let serves = |c: &str| Some(Value::Bool(input.capabilities.contains(&c)));
            let mut events = vec![event(
                EventCode::E10,
                "partner_registered",
                &tx_actor,
                &PARTNER_POLICY,
                id,
                id,
                vec![
                    FieldChange::changed("legal_name"),
                    FieldChange::changed("display_name"),
                    FieldChange::new(
                        "partner_type",
                        None,
                        Some(code_value(input.partner_type.as_str())?),
                    ),
                    FieldChange::new("serves_clinic", None, serves("clinic")),
                    FieldChange::new("serves_lab", None, serves("lab")),
                    FieldChange::new("serves_outlet", None, serves("outlet")),
                    FieldChange::changed("address_line"),
                    FieldChange::changed("province_name"),
                    FieldChange::changed("city_name"),
                    FieldChange::changed("time_zone"),
                    FieldChange::new(
                        "system_source",
                        None,
                        Some(code_value(input.system_source.as_str())?),
                    ),
                    FieldChange::new(
                        "lifecycle_status",
                        None,
                        Some(code_value("pending_verification")?),
                    ),
                    FieldChange::new("integration_status", None, Some(code_value("not_started")?)),
                ],
                &ctx,
            )?];
            for (doc, upload) in input.documents.iter().zip(&tx_uploads) {
                let file_id = files::record_stored_file(conn, clock, upload, None)
                    .await
                    .map_err(CatalogError::File)?;
                let doc_id = new_id();
                repo::insert_license_document(
                    conn,
                    &NewLicenseDocument {
                        id: doc_id,
                        created_by: account_id,
                        partner_id: id,
                        document_type_code: doc.document_type.as_str(),
                        document_number: doc.document_number.as_deref(),
                        issued_on: doc.issued_on,
                        expires_on: doc.expires_on,
                        file_id,
                    },
                )
                .await?;
                let mut changes = vec![
                    FieldChange::new("partner_id", None, Some(Value::Uuid(id))),
                    FieldChange::new(
                        "document_type_code",
                        None,
                        Some(code_value(doc.document_type.as_str())?),
                    ),
                    FieldChange::new("file_id", None, Some(Value::Uuid(file_id))),
                    FieldChange::new("review_status", None, Some(code_value("pending")?)),
                ];
                for (name, present) in [
                    ("document_number", doc.document_number.is_some()),
                    ("issued_on", doc.issued_on.is_some()),
                    ("expires_on", doc.expires_on.is_some()),
                ] {
                    if present {
                        changes.push(FieldChange::changed(name));
                    }
                }
                events.push(event(
                    EventCode::E10,
                    "partner_license_document_added",
                    &tx_actor,
                    &LICENSE_DOCUMENT_POLICY,
                    doc_id,
                    id,
                    changes,
                    &ctx,
                )?);
            }
            Ok((Registered { id, created_at }, events))
        })
    })
    .await;
    match audited(result) {
        Ok(r) => {
            tracing::info!(partner_id = %r.id, "partner_registered");
            Ok(r)
        }
        Err(e) => {
            discard(d, uploads).await;
            Err(e)
        }
    }
}

/// Pendaftaran yang boleh dihapus lunak: Menunggu verifikasi atau Ditolak, dan belum pernah Aktif. Rekanan yang
/// dikembalikan ke verifikasi setelah Aktif (KEPUTUSAN-1832) tetap memiliki layanan, pesanan, dan riwayat, sehingga
/// tidak dihapus lewat jalur pendaftaran (`3005`), sekalipun kemudian Ditolak.
fn deletable(lifecycle_status: &str, reverified: bool) -> bool {
    !reverified && matches!(lifecycle_status, "pending_verification" | "rejected")
}

/// Hapus lunak pendaftaran yang masih Menunggu verifikasi atau Ditolak (ADR-003, kontrak TD-92; Ditolak sejak TD-656),
/// kecuali rekanan yang pernah Aktif lalu dikembalikan ke verifikasi ([`deletable`]). Selain itu `3005`; rekanan tidak
/// ada atau sudah terhapus `404`. E-16.
pub(super) async fn delete(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    reason: String,
) -> Result<(), CatalogError> {
    gate(principal, DELETE_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_partner_for_delete(conn, partner_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            if !deletable(&locked.lifecycle_status, locked.reverified) {
                return Err(CatalogError::Conflict);
            }
            repo::soft_delete_partner(conn, partner_id, me, &reason, now).await?;
            let ev = event(
                EventCode::E16,
                "partner_deleted",
                &tx_actor,
                &PARTNER_POLICY,
                partner_id,
                partner_id,
                vec![
                    FieldChange::new("deleted_at", None, Some(Value::Timestamp(now))),
                    FieldChange::changed("delete_reason"),
                ],
                &ctx,
            )?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    audited(result)?;
    tracing::info!(partner_id = %partner_id, "partner_registration_deleted");
    Ok(())
}

/// Memeriksa satu dokumen izin (US-205 AC2): hanya dokumen Menunggu milik rekanan Menunggu verifikasi (`3005` bila
/// tidak); dokumen kedaluwarsa tidak dapat disetujui (`1001` `expires_on`). Data rekanan yang berubah sejak detail
/// dibuka (`data_version` berbeda) `3504` tanpa efek (TD-760), diperiksa sesudah status rekanan. Dokumen atau rekanan
/// tidak ada/terhapus `404`. E-10 tanpa teks alasan. Mengembalikan status dokumen yang baru.
pub(super) async fn review_document(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    document_id: Uuid,
    input: DecisionInput,
) -> Result<&'static str, CatalogError> {
    gate(principal, REVIEW_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = clock.now();
    let DecisionInput {
        decision,
        reason,
        data_version,
    } = input;
    let status = match decision {
        Decision::Approve => "approved",
        Decision::Reject => "rejected",
    };
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let partner_id = repo::license_document_partner(conn, document_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            let current = super::onboarding_edit::lock_current(conn, partner_id).await?;
            if current.row.lifecycle_status != "pending_verification" {
                return Err(CatalogError::Conflict);
            }
            if current.version != data_version {
                return Err(CatalogError::PartnerDataChanged);
            }
            let doc = repo::lock_license_document(conn, document_id, partner_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            if doc.review_status != "pending" {
                return Err(CatalogError::Conflict);
            }
            if decision == Decision::Approve && expired(doc.expires_on, now) {
                return Err(CatalogError::Validation(vec![field(
                    "expires_on",
                    "expired",
                    "Dokumen sudah melewati tanggal berakhir dan tidak dapat disetujui",
                )]));
            }
            let n = repo::review_license_document(
                conn,
                document_id,
                status,
                reason.as_deref(),
                me,
                now,
            )
            .await?;
            if n != 1 {
                return Err(CatalogError::Conflict);
            }
            let mut changes = vec![FieldChange::new(
                "review_status",
                Some(code_value("pending")?),
                Some(code_value(status)?),
            )];
            if reason.is_some() {
                changes.push(FieldChange::changed("rejection_reason"));
            }
            let ev = event(
                EventCode::E10,
                "partner_license_document_reviewed",
                &tx_actor,
                &LICENSE_DOCUMENT_POLICY,
                document_id,
                partner_id,
                changes,
                &ctx,
            )?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    audited(result)?;
    tracing::info!(license_document_id = %document_id, status, "partner_license_document_reviewed");
    Ok(status)
}

/// Keputusan verifikasi rekanan Menunggu verifikasi (US-205 AC2). Setuju: semua dokumen izin terbuka sudah disetujui
/// (`1001` `license_documents` bila belum), status Aktif. Tolak: alasan wajib, status Ditolak. Rekanan tidak lagi
/// Menunggu verifikasi `3005`; data rekanan berubah sejak detail dibuka (`data_version` berbeda) `3504` tanpa efek
/// (TD-760); tidak ada/terhapus `404`. E-10 tanpa teks alasan. Mengembalikan status rekanan baru.
pub(super) async fn decide_verification(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    input: DecisionInput,
) -> Result<&'static str, CatalogError> {
    gate(principal, VERIFICATION_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = clock.now();
    let DecisionInput {
        decision,
        reason,
        data_version,
    } = input;
    let (status, action) = match decision {
        Decision::Approve => ("active", "partner_verified"),
        Decision::Reject => ("rejected", "partner_verification_rejected"),
    };
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let current = super::onboarding_edit::lock_current(conn, partner_id).await?;
            if current.row.lifecycle_status != "pending_verification" {
                return Err(CatalogError::Conflict);
            }
            if current.version != data_version {
                return Err(CatalogError::PartnerDataChanged);
            }
            if decision == Decision::Approve {
                let statuses = repo::open_document_statuses(conn, partner_id).await?;
                if !all_documents_approved(&statuses) {
                    return Err(CatalogError::Validation(vec![field(
                        "license_documents",
                        "not_all_approved",
                        "Setujui semua dokumen izin sebelum memverifikasi rekanan",
                    )]));
                }
            }
            let n = repo::set_verification_outcome(
                conn,
                partner_id,
                status,
                reason.as_deref(),
                me,
                now,
            )
            .await?;
            if n != 1 {
                return Err(CatalogError::Conflict);
            }
            let mut changes = vec![FieldChange::new(
                "lifecycle_status",
                Some(code_value("pending_verification")?),
                Some(code_value(status)?),
            )];
            if reason.is_some() {
                changes.push(FieldChange::changed("status_reason"));
            }
            let ev = event(
                EventCode::E10,
                action,
                &tx_actor,
                &PARTNER_POLICY,
                partner_id,
                partner_id,
                changes,
                &ctx,
            )?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    audited(result)?;
    tracing::info!(partner_id = %partner_id, status, "partner_verification_decided");
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(slot: &str) -> RawLicenseDocument<'_> {
        RawLicenseDocument {
            document_type: LicenseDocumentType::BusinessLicense,
            document_number: Some(" 123/IZIN/2026 "),
            issued_on: Some("2026-01-02"),
            expires_on: Some("2031-01-02"),
            upload_slot_id: slot,
        }
    }

    const SLOT_A: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
    const SLOT_B: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

    fn raw(documents: Vec<RawLicenseDocument<'_>>) -> RawRegistration<'_> {
        RawRegistration {
            legal_name: " PT Klinik Sintetis ",
            display_name: "Klinik Sintetis",
            partner_type: PartnerType::Clinic,
            also_outlet: true,
            address_line: "Jl. Contoh No. 1",
            province_name: "DKI Jakarta",
            city_name: "Jakarta Selatan",
            postal_code: Some("12345"),
            time_zone: "Asia/Makassar",
            system_source: SystemSource::OwnSystem,
            documents,
        }
    }

    fn fields(r: Result<Registration, CatalogError>) -> Vec<(String, String)> {
        match r {
            Err(CatalogError::Validation(e)) => e.into_iter().map(|f| (f.field, f.code)).collect(),
            Err(other) => panic!("bukan galat validasi: {other}"),
            Ok(_) => panic!("lolos validasi"),
        }
    }

    // trace: US-205 AC1 (klinik dapat sekaligus outlet, zona waktu, dokumen izin), DD A5.2
    #[test]
    fn valid_registration_is_trimmed_and_clinic_outlet_gets_two_capabilities() {
        let r = registration_input(raw(vec![doc(SLOT_A)])).unwrap();
        assert_eq!(r.legal_name, "PT Klinik Sintetis");
        assert_eq!(r.capabilities, ["clinic", "outlet"]);
        assert_eq!(r.time_zone, "Asia/Makassar");
        assert_eq!(r.documents.len(), 1);
        assert_eq!(
            r.documents[0].document_number.as_deref(),
            Some("123/IZIN/2026")
        );
        assert_eq!(PartnerType::Lab.capabilities(false), ["lab"]);
        assert_eq!(PartnerType::Pharmacy.capabilities(false), ["outlet"]);
        assert_eq!(PartnerType::Clinic.capabilities(false), ["clinic"]);
        for t in [
            PartnerType::Clinic,
            PartnerType::Lab,
            PartnerType::BeautyStore,
            PartnerType::MedicalDeviceStore,
            PartnerType::Pharmacy,
        ] {
            assert_eq!(PartnerType::parse(t.as_str()), Some(t));
        }
    }

    // trace: US-205 AC1 negatif (TC-US-205-2): field wajib kosong, zona waktu di luar WIB/WITA/WIT, outlet bukan klinik,
    // tanpa dokumen, slot ganda, tanggal terbalik, jenis dokumen tidak dikenal
    #[test]
    fn invalid_registration_is_rejected_per_field() {
        let mut r = raw(vec![]);
        r.legal_name = "  ";
        r.city_name = "";
        r.time_zone = "Asia/Singapore";
        r.partner_type = PartnerType::Lab;
        r.postal_code = Some("12A45");
        let got = fields(registration_input(r));
        for (f, c) in [
            ("legal_name", "required"),
            ("city_name", "required"),
            ("time_zone", "invalid_value"),
            ("also_outlet", "invalid_value"),
            ("postal_code", "invalid_format"),
            ("license_documents", "required"),
        ] {
            assert!(
                got.contains(&(f.to_string(), c.to_string())),
                "{f} {c}: {got:?}"
            );
        }

        let mut bad = doc(SLOT_A);
        bad.issued_on = Some("2026-05-01");
        bad.expires_on = Some("2026-04-30");
        let got = fields(registration_input(raw(vec![
            bad,
            doc(SLOT_A),
            doc("bukan-uuid"),
        ])));
        for (f, c) in [
            ("license_documents[0].expires_on", "before_issued"),
            ("license_documents[1].upload_slot_id", "duplicate"),
            ("license_documents[2].upload_slot_id", "invalid_format"),
        ] {
            assert!(
                got.contains(&(f.to_string(), c.to_string())),
                "{f} {c}: {got:?}"
            );
        }

        let mut bad = doc(SLOT_B);
        bad.issued_on = Some("02-01-2026");
        let got = fields(registration_input(raw(vec![bad])));
        assert_eq!(
            got,
            [(
                "license_documents[0].issued_on".to_string(),
                "invalid_format".to_string()
            )]
        );

        let many: Vec<String> = (0..=MAX_LICENSE_DOCUMENTS)
            .map(|i| format!("0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a{i:02}"))
            .collect();
        let got = fields(registration_input(raw(many
            .iter()
            .map(|s| doc(s))
            .collect())));
        assert!(got.contains(&("license_documents".to_string(), "too_many".to_string())));

        let mut long = raw(vec![doc(SLOT_A)]);
        let name = "a".repeat(201);
        long.display_name = &name;
        assert_eq!(
            fields(registration_input(long)),
            [("display_name".to_string(), "length".to_string())]
        );
    }

    // trace: US-205 AC2 (alasan penolakan wajib, persetujuan tanpa alasan)
    #[test]
    fn decision_reason_rules() {
        assert_eq!(decision_reason(Decision::Approve, "r", None).unwrap(), None);
        assert_eq!(
            decision_reason(Decision::Approve, "r", Some("  ")).unwrap(),
            None
        );
        assert!(decision_reason(Decision::Approve, "r", Some("x")).is_err());
        assert!(decision_reason(Decision::Reject, "r", None).is_err());
        assert!(decision_reason(Decision::Reject, "r", Some(" ")).is_err());
        assert!(decision_reason(Decision::Reject, "r", Some(&"x".repeat(501))).is_err());
        assert!(decision_reason(Decision::Reject, "r", Some("a\u{0}b")).is_err());
        assert_eq!(
            decision_reason(Decision::Reject, "r", Some(" Dokumen buram ")).unwrap(),
            Some("Dokumen buram".to_string())
        );
    }

    // trace: TD-760 negatif (keputusan wajib membawa token versi; galat alasan dan versi dikumpulkan bersama)
    #[test]
    fn decision_input_requires_version_token() {
        const V: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let ok = decision_input(Decision::Reject, "reason", Some(" Buram "), V).unwrap();
        assert_eq!(ok.reason.as_deref(), Some("Buram"));
        assert_eq!(ok.data_version, V);
        assert_eq!(ok.decision, Decision::Reject);
        let Err(CatalogError::Validation(e)) =
            decision_input(Decision::Reject, "reason", None, "basi")
        else {
            panic!("harus galat validasi");
        };
        let got: Vec<(String, String)> = e.into_iter().map(|f| (f.field, f.code)).collect();
        assert_eq!(
            got,
            [
                ("reason".to_string(), "required".to_string()),
                ("data_version".to_string(), "invalid_format".to_string())
            ]
        );
        assert!(decision_input(Decision::Approve, "r", None, "").is_err());
        assert!(decision_input(Decision::Approve, "r", None, V).is_ok());
    }

    // trace: US-205 AC2 (semua dokumen disetujui; dokumen kedaluwarsa per tanggal WIB)
    #[test]
    fn verification_and_expiry_rules() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert!(all_documents_approved(&s(&["approved", "approved"])));
        assert!(!all_documents_approved(&s(&[])));
        assert!(!all_documents_approved(&s(&["approved", "pending"])));
        assert!(!all_documents_approved(&s(&["approved", "rejected"])));
        // 2026-12-13 17:30 UTC = 2026-12-14 00:30 WIB.
        let now = time::macros::datetime!(2026-12-13 17:30 UTC);
        assert!(expired(Some(time::macros::date!(2026 - 12 - 13)), now));
        assert!(!expired(Some(time::macros::date!(2026 - 12 - 14)), now));
        assert!(!expired(None, now));
    }

    // trace: TD-92, TD-656, TD-764 / KEPUTUSAN-1832 negatif (hapus hanya pendaftaran Menunggu atau Ditolak yang belum
    // pernah Aktif)
    #[test]
    fn only_never_active_pending_or_rejected_registrations_are_deletable() {
        assert!(deletable("pending_verification", false));
        assert!(deletable("rejected", false));
        for s in ["active", "inactive", "", "lain"] {
            assert!(!deletable(s, false), "{s}");
        }
        for s in ["pending_verification", "rejected", "active", "inactive"] {
            assert!(!deletable(s, true), "{s}");
        }
    }

    #[test]
    fn delete_reason_is_bounded() {
        assert!(delete_reason(" salah daftar ").is_ok());
        assert!(delete_reason("   ").is_err());
        assert!(delete_reason(&"x".repeat(501)).is_err());
    }

    #[test]
    fn audit_policies_and_codes_are_valid() {
        assert!(PARTNER_POLICY.validate().is_ok());
        assert!(LICENSE_DOCUMENT_POLICY.validate().is_ok());
        for c in [
            "partner_registered",
            "partner_license_document_added",
            "partner_deleted",
            "partner_license_document_reviewed",
            "partner_verified",
            "partner_verification_rejected",
            "approved",
            "rejected",
            "active",
            "pending_verification",
            "not_started",
            "business_license",
            "own_system",
            "rme_minimal",
            "medical_device_store",
        ] {
            assert!(Code::new(c).is_ok(), "{c}");
        }
        assert_eq!(
            LicenseDocumentType::parse("business_license"),
            Some(LicenseDocumentType::BusinessLicense)
        );
        assert_eq!(LicenseDocumentType::parse("nib"), None);
    }
}
