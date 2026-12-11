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
//! - **Hapus lunak** (ADR-003, kontrak TD-92): hanya pendaftaran yang masih Menunggu verifikasi (salah daftar);
//!   rekanan Aktif/Nonaktif dinonaktifkan lewat US-207. Kunci baris rekanan `FOR UPDATE` diambil di transaksi yang sama
//!   dengan `UPDATE`, sehingga bentrok dengan `FOR SHARE` pengisian layanan dan rekening (review DBA C-1). E-16.
//! - **URL unduh dokumen izin**: E-05 (tenant = rekanan, tanpa subjek) di-commit sebelum URL terbit (modul platform).
//! - Tiga syarat tampil (AC2) hanya ditampilkan: dokumen disetujui, margin berlaku (KEPUTUSAN-1310), integrasi Aktif.
//!   Pemeriksaan dokumen dan aktivasi rekanan bukan bagian modul ini (AC2 sebagian menunggu US-1405).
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
const DETAIL_ROUTE: &str = "/backoffice/v1/partner-onboarding/{partner_id}";
const DELETE_ROUTE: &str = "/backoffice/v1/partner-onboarding/{partner_id}/delete";
const SLOT_ROUTE: &str = "/backoffice/v1/partner-license-document-upload-slots";
const DOCUMENT_ROUTE: &str =
    "/backoffice/v1/partner-license-documents/{license_document_id}/document-download-url";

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

static PARTNER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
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
        FieldRule::value("integration_status"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

static LICENSE_DOCUMENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_license_document",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("document_type_code"),
        FieldRule::name_only("document_number"),
        FieldRule::name_only("issued_on"),
        FieldRule::name_only("expires_on"),
        FieldRule::value("file_id"),
        FieldRule::value("review_status"),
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

/// Validasi pendaftaran (US-205 AC1; TC-US-205-2): field wajib, panjang, zona waktu WIB/WITA/WIT, "sekaligus outlet"
/// hanya untuk klinik, 1..=[`MAX_LICENSE_DOCUMENTS`] dokumen izin dengan slot berbeda, tanggal berakhir tidak sebelum
/// tanggal terbit. Semua galat dikumpulkan per field (`1001`).
pub(super) fn registration_input(raw: RawRegistration<'_>) -> Result<Registration, CatalogError> {
    let mut e = Vec::new();
    let legal_name = text(
        &mut e,
        "legal_name",
        "Nama badan usaha",
        raw.legal_name,
        200,
    );
    let display_name = text(&mut e, "display_name", "Nama tampil", raw.display_name, 200);
    let address_line = text(&mut e, "address_line", "Alamat", raw.address_line, 500);
    let province_name = text(&mut e, "province_name", "Provinsi", raw.province_name, 100);
    let city_name = text(&mut e, "city_name", "Kota/kabupaten", raw.city_name, 100);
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
        ) if e.is_empty() => Ok(Registration {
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
            documents,
        }),
        _ => Err(CatalogError::Validation(e)),
    }
}

/// Alasan hapus lunak: 1-500 karakter setelah dipangkas (CHECK `ck_partner_reason_length`).
pub(super) fn delete_reason(raw: &str) -> Result<String, CatalogError> {
    super::domain::delete_reason(raw).map_err(|e| CatalogError::Validation(vec![e]))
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
fn gate(principal: &Principal, route: &str) -> Result<(), CatalogError> {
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

fn context(principal: &Principal) -> Result<AuditContext, CatalogError> {
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(client_ip(principal)?),
    ))
}

fn actor(principal: &Principal) -> Result<Actor, CatalogError> {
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

fn code_value(v: &str) -> Result<Value, CatalogError> {
    Value::code(v).map_err(|_| CatalogError::Internal("audit_value"))
}

#[allow(clippy::too_many_arguments)] // satu titik pembuatan event; semua argumen wajib
fn event(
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

fn audited<T>(r: Result<T, AuditedTxError<CatalogError>>) -> Result<T, CatalogError> {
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
    Ok(OnboardingDetail {
        capabilities: repo::capabilities(&mut conn, partner_id).await?,
        documents: repo::license_documents(&mut conn, partner_id).await?,
        partner,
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

/// Hapus lunak pendaftaran yang masih Menunggu verifikasi (ADR-003, kontrak TD-92). Status lain `3005`; rekanan tidak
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
            let status = repo::lock_partner_for_delete(conn, partner_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            if status != "pending_verification" {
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
