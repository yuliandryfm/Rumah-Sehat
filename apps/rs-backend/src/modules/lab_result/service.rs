//! Use case hasil lab sisi pasien (US-902; `/patient/v1/lab-results`). Modul kritis T1 (berkas klinis ADR-018, isolasi
//! data ADR-012).
//!
//! - Daftar: hasil semua pendaftaran lab milik pasien akun pemanggil, termasuk anggota keluarganya (US-902 "hasil lab
//!   saya dan anggota keluarga") dan anggota keluarga yang sudah dihapus (hanya baca, KEPUTUSAN-2801 menggantikan
//!   KEPUTUSAN-2185, TD-1721), beserta semua versinya (versi lama ditandai sudah dikoreksi, US-901 AC3). Hanya metadata (nomor pesanan, penerima layanan, waktu terima, versi), tanpa isi
//!   hasil, sehingga tanpa event audit (pola riwayat pesanan US-406). Paginasi keyset per hasil (TD-1101): cursor =
//!   posisi penuh `(created_at, id)` hasil terakhir, `limit` 1-100 (bawaan 20); kepemilikan penerima layanan diperiksa
//!   satu query untuk semua penerima.
//! - URL unduh PDF satu versi: kepemilikan lewat pesanan (pasien pemanggil) dan penerima layanan (`authz`); versi yang
//!   tidak ada dan milik pasien lain dijawab `404` yang sama, dan percobaan atas hasil yang ada dicatat E-05 hasil gagal
//!   (KU-03, US-902 AC2). Sebelum URL terbit, E-12 (unduh hasil lab) dan, bila penerima layanan anggota keluarga, E-05
//!   (pemilik akun membuka data klinis anggota keluarga, PRD §7.1) ditulis dan di-commit; gagal mencatat = tanpa URL
//!   (coding-standards §4.4 butir 2). URL berumur pendek bertanda tangan, header lampiran, `no-store` (ADR-018 butir 3).
//! - Nilai terstruktur satu versi (TD-1100, US-902 AC1 "hasil tampil di aplikasi"): kepemilikan sama dengan unduh;
//!   `payload_enc` dibuka dengan DEK wadah `lab_result`. Membuka hasil anggota keluarga dicatat E-05 dan di-commit
//!   sebelum nilai dikirim; membuka hasil sendiri tidak diaudit (E-05 hanya akses oleh pihak selain subjek, PRD §7.1).
//!   Wadah yang sudah dimusnahkan = `404` (isinya sudah tidak ada).
//! - Hasil peserta pesanan korporat (US-1915; `GET /patient/v1/corporate-lab-results`, detail dan unduh lewat rute versi
//!   yang sama): hanya untuk akun pasien yang tertaut ke peserta (ADR-028 butir 2) dan hanya setelah DIRILIS (kehadiran
//!   berlaku Hadir dengan konfirmasi identitas di lokasi, AC4, UP-87; identitas terverifikasi akun tertaut cocok dengan
//!   nama dan tanggal lahir snapshot peserta, temuan P-1), diperiksa setiap permintaan lewat
//!   `corporate::api`. Peserta yang kemudian dihapus atau dianonimkan dari pesanan tetap melihat hasilnya yang sudah
//!   dirilis (KEPUTUSAN-3963); hanya kaitan perusahaan dan akses HR yang dicabut. Hasil yang belum dirilis, milik peserta lain, atau dibuka akun lain dijawab
//!   `404` yang sama dengan "tidak ada" (AC2, KU-03); percobaan atas hasil yang ada dicatat E-05 hasil gagal. Audit sama
//!   dengan US-902: membuka hasil sendiri tidak diaudit, unduh PDF dicatat E-12 sebelum URL terbit. HR, akun perusahaan,
//!   dan admin Ruang Sehat tidak punya jalur baca (rute pasien saja; ADR-028 butir 3).

use super::domain::{LAB_RESULT_POLICY, LabPayloadV1, LabTest, PAYLOAD_SCHEMA_VERSION};
use super::error::LabResultError;
use super::repo::{self, CorporateVersionRow, RepoError, ResultPosition, StoredTarget, VersionRow};
use crate::modules::corporate::api::{
    self as corporate, ParticipantResultError, ReleasedParticipant,
};
use crate::modules::ordering::api::{self as ordering, LabLinkError};
use crate::modules::platform::api::{
    self as platform, DownloadRequest, FileAccess, FileError, FileStorage, UploadPurpose,
};
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectRef, Outcome, Source,
    SourceComponent, Subject, in_audited_tx,
};
use authz::{
    AccountType, OwnedCareRecipient, Principal, SensitiveTarget, Sensitivity,
    care_recipient_access, visible_sensitive_object,
};
use crypto::{
    Container, ContainerType, CryptoError, DataKeyring, EncryptionContext, load_data_key,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid};
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

/// Pola rute unduh (security log, tanpa ID).
pub(super) const ROUTE_DOWNLOAD: &str = "/patient/v1/lab-result-versions/{version_id}/download-url";
/// Pola rute nilai satu versi (security log, tanpa ID).
pub(super) const ROUTE_DETAIL: &str = "/patient/v1/lab-result-versions/{version_id}";
/// Nama jenis objek hasil lab pada event akses gagal.
const OBJECT_TYPE: &str = "lab_result";

/// Dependensi use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) storage: &'a FileStorage,
    /// Keyring DEK wadah `lab_result`; `None` = belum dipasang (nilai terstruktur dijawab `503`).
    pub(super) keyring: Option<&'a dyn DataKeyring>,
}

/// Satu versi hasil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VersionView {
    pub(super) id: Uuid,
    pub(super) version: i32,
    pub(super) received_at: OffsetDateTime,
    /// Ada versi lebih tinggi (US-901 AC3 "ditandai sudah dikoreksi").
    pub(super) corrected: bool,
    pub(super) has_pdf: bool,
    /// Versi ini membawa nilai terstruktur (TD-1100).
    pub(super) has_values: bool,
}

/// Nilai satu versi hasil (TD-1100). Data kesehatan: `Debug` tanpa nilai.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct VersionDetailView {
    pub(super) lab_result_id: Uuid,
    pub(super) version: VersionView,
    /// Kosong bila versi ini hanya PDF.
    pub(super) tests: Vec<LabTest>,
}

impl std::fmt::Debug for VersionDetailView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VersionDetailView")
            .field("id", &self.version.id)
            .field("tests", &self.tests.len())
            .finish_non_exhaustive()
    }
}

/// Satu hasil lab untuk daftar pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResultView {
    pub(super) id: Uuid,
    /// Waktu hasil pertama kali diterima (urutan dan cursor daftar).
    pub(super) created_at: OffsetDateTime,
    pub(super) patient_order_id: Uuid,
    pub(super) order_number: String,
    pub(super) care_recipient_id: Uuid,
    /// Nama penerima layanan (termasuk anggota keluarga yang sudah dihapus, US-109 AC3).
    pub(super) care_recipient_name: Option<String>,
    /// Versi terbaru lebih dulu.
    pub(super) versions: Vec<VersionView>,
}

/// URL unduh.
pub(super) struct DownloadView {
    pub(super) url: String,
    pub(super) expires_at: OffsetDateTime,
    pub(super) mime_type: String,
    pub(super) size_bytes: i32,
}

impl std::fmt::Debug for DownloadView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadView")
            .field("url", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

fn repo_error(e: RepoError) -> LabResultError {
    match e {
        RepoError::Unavailable => LabResultError::Unavailable,
        RepoError::Other => LabResultError::Internal("lab_result_repo"),
    }
}

fn link_error(e: LabLinkError) -> LabResultError {
    match e {
        LabLinkError::Unavailable => LabResultError::Unavailable,
        LabLinkError::Internal => LabResultError::Internal("lab_registration"),
    }
}

fn profile_error(_e: profile::ProfileError) -> LabResultError {
    LabResultError::Unavailable
}

fn corporate_error(e: ParticipantResultError) -> LabResultError {
    match e {
        ParticipantResultError::Unavailable => LabResultError::Unavailable,
        ParticipantResultError::Internal(_) => LabResultError::Internal("corporate_participant"),
    }
}

/// Pasien akun pemanggil; bukan akun pasien atau tanpa data pasien = `None`.
async fn patient_of(ctx: &Ctx<'_>, p: &Principal) -> Result<Option<Uuid>, LabResultError> {
    if p.account_type() != AccountType::Patient {
        return Ok(None);
    }
    profile::patient_id_of_account(ctx.pool, p.account_id())
        .await
        .map_err(profile_error)
}

/// Mengelompokkan baris versi (hasil terbaru lebih dulu, versi menurun) per hasil, urutan dipertahankan.
fn group(
    rows: Vec<VersionRow>,
    orders: &HashMap<Uuid, (String, Uuid)>,
    names: &HashMap<Uuid, String>,
) -> Result<Vec<ResultView>, LabResultError> {
    let mut out: Vec<ResultView> = Vec::new();
    for r in rows {
        let next = VersionView {
            id: r.version_id,
            version: r.version,
            received_at: r.received_at,
            corrected: false,
            has_pdf: r.has_pdf,
            has_values: r.has_values,
        };
        match out.last_mut() {
            Some(last) if last.id == r.lab_result_id => {
                // Baris berikutnya hasil yang sama berversi lebih rendah: sudah dikoreksi versi sebelumnya.
                last.versions.push(VersionView {
                    corrected: true,
                    ..next
                });
            }
            _ => {
                let (order_number, care_recipient_id) = orders
                    .get(&r.patient_order_id)
                    .cloned()
                    .ok_or(LabResultError::Internal("lab_result_order"))?;
                out.push(ResultView {
                    id: r.lab_result_id,
                    created_at: r.result_created_at,
                    patient_order_id: r.patient_order_id,
                    order_number,
                    care_recipient_id,
                    care_recipient_name: names.get(&care_recipient_id).cloned(),
                    versions: vec![next],
                });
            }
        }
    }
    Ok(out)
}

/// Jumlah hasil per halaman bila `limit` tidak dikirim (pola daftar pasien lain).
const DEFAULT_PAGE_SIZE: i64 = 20;
/// Batas `limit`.
const MAX_PAGE_SIZE: i64 = 100;

fn invalid(field: &str, code: &str, message: &str) -> LabResultError {
    LabResultError::Validation(vec![FieldError::new(field, code, message)])
}

/// `limit` 1-100, bawaan 20.
pub(super) fn page_size(limit: Option<i64>) -> Result<i64, LabResultError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(invalid(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )),
    }
}

/// Cursor daftar: `<mikrodetik unix>.<UUID>` = `(created_at, id)` hasil terakhir halaman (posisi penuh, bukan ID yang
/// dibaca ulang; pola KEPUTUSAN-569).
fn encode_cursor(at: OffsetDateTime, id: Uuid) -> String {
    format!("{}.{}", at.unix_timestamp_nanos() / 1000, id.hyphenated())
}

/// Kebalikan [`encode_cursor`]; bentuk lain = 422 `cursor`.
pub(super) fn parse_cursor(raw: &str) -> Result<ResultPosition, LabResultError> {
    let bad = || invalid("cursor", "invalid_format", "Cursor tidak valid");
    let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
    if micros.is_empty() || !micros.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let micros: i128 = micros.parse().map_err(|_| bad())?;
    let nanos = micros.checked_mul(1000).ok_or_else(bad)?;
    let at = OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| bad())?;
    let id = Uuid::parse_str(id).map_err(|_| bad())?;
    Ok((at, id))
}

/// Satu hasil lab peserta pesanan korporat untuk daftar pasien (US-1915).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CorporateResultView {
    pub(super) id: Uuid,
    /// Waktu hasil pertama kali diterima (urutan dan cursor daftar).
    pub(super) created_at: OffsetDateTime,
    pub(super) corporate_order_id: Uuid,
    /// Nomor pesanan korporat; `None` untuk pesanan tanpa nomor.
    pub(super) order_number: Option<String>,
    pub(super) company_name: String,
    pub(super) service_name: Option<String>,
    /// Versi terbaru lebih dulu.
    pub(super) versions: Vec<VersionView>,
}

/// Satu halaman daftar hasil peserta korporat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CorporateResultPage {
    pub(super) items: Vec<CorporateResultView>,
    pub(super) meta: Meta,
}

/// Mengelompokkan baris versi hasil peserta (hasil terbaru lebih dulu, versi menurun) per hasil.
fn group_corporate(
    rows: Vec<CorporateVersionRow>,
    released: &HashMap<(Uuid, Uuid), ReleasedParticipant>,
) -> Result<Vec<CorporateResultView>, LabResultError> {
    let mut out: Vec<CorporateResultView> = Vec::new();
    for r in rows {
        let next = VersionView {
            id: r.version_id,
            version: r.version,
            received_at: r.received_at,
            corrected: false,
            has_pdf: r.has_pdf,
            has_values: r.has_values,
        };
        match out.last_mut() {
            Some(last) if last.id == r.lab_result_id => {
                last.versions.push(VersionView {
                    corrected: true,
                    ..next
                });
            }
            _ => {
                let p = released
                    .get(&(r.corporate_order_id, r.corporate_participant_id))
                    .ok_or(LabResultError::Internal("lab_result_participant"))?;
                out.push(CorporateResultView {
                    id: r.lab_result_id,
                    created_at: r.result_created_at,
                    corporate_order_id: r.corporate_order_id,
                    order_number: p.order_number.clone(),
                    company_name: p.company_name.clone(),
                    service_name: p.service_name.clone(),
                    versions: vec![next],
                });
            }
        }
    }
    Ok(out)
}

/// US-1915 AC1, AC4: satu halaman hasil lab peserta pesanan korporat yang DIRILIS ke akun pemanggil (lihat dokumentasi
/// modul). Hanya metadata tanpa nilai (tanpa event audit, pola US-902). Bukan akun pasien = halaman kosong (kebijakan
/// rute sudah menolak).
pub(super) async fn list_corporate(
    ctx: &Ctx<'_>,
    principal: &Principal,
    after: Option<ResultPosition>,
    limit: i64,
) -> Result<CorporateResultPage, LabResultError> {
    let empty = || CorporateResultPage {
        items: Vec::new(),
        meta: Meta {
            next_cursor: None,
            has_more: false,
        },
    };
    if principal.account_type() != AccountType::Patient {
        return Ok(empty());
    }
    let released = corporate::released_participants_of_account(ctx.pool, principal.account_id())
        .await
        .map_err(corporate_error)?;
    if released.is_empty() {
        return Ok(empty());
    }
    let orders: Vec<Uuid> = released.iter().map(|p| p.corporate_order_id).collect();
    let participants: Vec<Uuid> = released
        .iter()
        .map(|p| p.corporate_participant_id)
        .collect();
    // Peserta yang baris snapshotnya dianonimkan: hanya hasil berpenanda rilis (review DBA k33 BLOKIR-2).
    let marker_required: Vec<bool> = released.iter().map(|p| p.release_marker_required).collect();
    let by_key: HashMap<(Uuid, Uuid), ReleasedParticipant> = released
        .into_iter()
        .map(|p| ((p.corporate_order_id, p.corporate_participant_id), p))
        .collect();
    let fetch = limit
        .checked_add(1)
        .ok_or(LabResultError::Internal("limit"))?;
    let rows = repo::versions_page_of_participants(
        ctx.pool,
        (&orders, &participants, &marker_required),
        after,
        fetch,
    )
    .await
    .map_err(repo_error)?;
    let mut items = group_corporate(rows, &by_key)?;
    let keep = usize::try_from(limit).map_err(|_| LabResultError::Internal("limit"))?;
    let has_more = items.len() > keep;
    items.truncate(keep);
    let next_cursor = if has_more {
        items.last().map(|r| encode_cursor(r.created_at, r.id))
    } else {
        None
    };
    Ok(CorporateResultPage {
        items,
        meta: Meta {
            next_cursor,
            has_more,
        },
    })
}

/// Satu halaman daftar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResultPage {
    pub(super) items: Vec<ResultView>,
    pub(super) meta: Meta,
}

fn empty_page() -> ResultPage {
    ResultPage {
        items: Vec::new(),
        meta: Meta {
            next_cursor: None,
            has_more: false,
        },
    }
}

/// US-902 AC1: satu halaman hasil lab pasien akun pemanggil dan anggota keluarganya (hasil terbaru lebih dulu; satu
/// hasil selalu utuh bersama semua versinya). `after` dari [`parse_cursor`], `limit` dari [`page_size`].
pub(super) async fn list(
    ctx: &Ctx<'_>,
    principal: &Principal,
    after: Option<ResultPosition>,
    limit: i64,
) -> Result<ResultPage, LabResultError> {
    let Some(patient_id) = patient_of(ctx, principal).await? else {
        return Ok(empty_page());
    };
    let regs = ordering::lab_registrations_of_patient(ctx.pool, patient_id)
        .await
        .map_err(link_error)?;
    if regs.is_empty() {
        return Ok(empty_page());
    }
    // Penerima layanan milik pasien ini, termasuk anggota keluarga yang sudah dihapus (hanya baca, sama dengan syarat
    // unduh, KEPUTUSAN-2801, TD-1721). Satu query untuk semua penerima (TD-1101), sekaligus namanya.
    let mut recipients: Vec<Uuid> = regs.iter().map(|r| r.care_recipient_id).collect();
    recipients.sort_unstable();
    recipients.dedup();
    let names = profile::care_recipient_names(ctx.pool, patient_id, &recipients)
        .await
        .map_err(profile_error)?;
    let orders: HashMap<Uuid, (String, Uuid)> = regs
        .into_iter()
        .filter(|r| names.contains_key(&r.care_recipient_id))
        .map(|r| (r.order_id, (r.order_number, r.care_recipient_id)))
        .collect();
    if orders.is_empty() {
        return Ok(empty_page());
    }
    let ids: Vec<Uuid> = orders.keys().copied().collect();
    let fetch = limit
        .checked_add(1)
        .ok_or(LabResultError::Internal("limit"))?;
    let rows = repo::versions_page_of_orders(ctx.pool, &ids, after, fetch)
        .await
        .map_err(repo_error)?;
    let mut items = group(rows, &orders, &names)?;
    let keep = usize::try_from(limit).map_err(|_| LabResultError::Internal("limit"))?;
    let has_more = items.len() > keep;
    items.truncate(keep);
    let next_cursor = if has_more {
        items.last().map(|r| encode_cursor(r.created_at, r.id))
    } else {
        None
    };
    Ok(ResultPage {
        items,
        meta: Meta {
            next_cursor,
            has_more,
        },
    })
}

fn code(v: &str) -> Result<Code, LabResultError> {
    Code::new(v).map_err(|_| LabResultError::Internal("audit_code"))
}

/// Penerima layanan hasil `lab_result_id` (pesanan `patient_order_id`) bila milik pasien `patient_id` akun pemanggil;
/// milik pasien lain = `404` dengan E-05 hasil gagal (KU-03), penerima layanan yang tidak lagi aktif = `404`.
async fn owned_recipient(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &'static str,
    patient_id: Uuid,
    lab_result_id: Uuid,
    patient_order_id: Uuid,
) -> Result<OwnedCareRecipient, LabResultError> {
    let owner = ordering::lab_registration_owner(ctx.pool, patient_order_id)
        .await
        .map_err(link_error)?;
    let owner = visible_sensitive_object(
        principal,
        route,
        owner,
        |o| o.patient_id == patient_id,
        |o| SensitiveTarget {
            object_type: OBJECT_TYPE,
            object_id: lab_result_id,
            subject_care_recipient_id: o.care_recipient_id,
        },
    )
    .map_err(|_| LabResultError::NotFound)?;
    // Relasi penerima layanan lewat modul profil (pertahanan berlapis) dan penanda anggota keluarga untuk E-05. Anggota
    // keluarga yang sudah dihapus tetap dapat diunduh pemilik akun (KEPUTUSAN-2801, TD-1721), tetap dengan E-12 + E-05.
    let recipient = profile::care_recipient_owner_for_history(ctx.pool, owner.care_recipient_id)
        .await
        .map_err(profile_error)?;
    care_recipient_access(
        principal,
        route,
        owner.care_recipient_id,
        recipient,
        Sensitivity::Sensitive,
    )
    .map_err(|_| LabResultError::NotFound)
}

/// Penerima layanan hasil peserta korporat `lab_result_id` bila hasil itu DIRILIS ke akun pemanggil (US-1915 AC1, AC2,
/// AC4). Tertaut ke akun lain atau belum dirilis = `404` dengan E-05 hasil gagal (subjek = penerima layanan akun
/// tertaut, KU-03); peserta tanpa akun tertaut = `404` tanpa event (tidak ada subjek data akun). Peserta yang baris
/// snapshotnya dianonimkan: dirilis hanya bila hasil ini sudah punya penanda rilis (review DBA k33 BLOKIR-2).
async fn corporate_recipient(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &'static str,
    lab_result_id: Uuid,
    (order_id, participant_id, client_id): (Uuid, Uuid, Uuid),
) -> Result<OwnedCareRecipient, LabResultError> {
    let access =
        corporate::participant_result_access(ctx.pool, client_id, order_id, participant_id)
            .await
            .map_err(corporate_error)?;
    let released = access.released
        && (!access.release_marker_required
            || repo::release_marked(ctx.pool, lab_result_id)
                .await
                .map_err(repo_error)?);
    let caller = principal.account_id();
    let owner = visible_sensitive_object(
        principal,
        route,
        access.owner,
        |o| released && o.account_id == caller,
        |o| SensitiveTarget {
            object_type: OBJECT_TYPE,
            object_id: lab_result_id,
            subject_care_recipient_id: o.care_recipient_id,
        },
    )
    .map_err(|_| LabResultError::NotFound)?;
    // Relasi penerima layanan lewat modul profil (pertahanan berlapis, sama dengan hasil pendaftaran lab).
    let recipient = profile::care_recipient_owner_for_history(ctx.pool, owner.care_recipient_id)
        .await
        .map_err(profile_error)?;
    care_recipient_access(
        principal,
        route,
        owner.care_recipient_id,
        recipient,
        Sensitivity::Sensitive,
    )
    .map_err(|_| LabResultError::NotFound)
}

/// Penerima layanan hasil menurut sasarannya (pendaftaran lab pasien atau peserta korporat).
async fn recipient_of(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &'static str,
    patient_id: Uuid,
    lab_result_id: Uuid,
    target: StoredTarget,
) -> Result<OwnedCareRecipient, LabResultError> {
    match target {
        StoredTarget::LabOrder(order_id) => {
            owned_recipient(ctx, principal, route, patient_id, lab_result_id, order_id).await
        }
        StoredTarget::Corporate {
            order_id,
            participant_id,
            client_id,
        } => {
            corporate_recipient(
                ctx,
                principal,
                route,
                lab_result_id,
                (order_id, participant_id, client_id),
            )
            .await
        }
    }
}

fn audit_context(
    principal: &Principal,
    route: &'static str,
) -> Result<AuditContext, LabResultError> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        LabResultError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    ))
}

async fn commit_events(ctx: &Ctx<'_>, events: Vec<AuditEvent>) -> Result<(), LabResultError> {
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, LabResultError>(((), events)) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Database { .. } => LabResultError::Unavailable,
        AuditedTxError::Audit(_) => LabResultError::Internal("lab_result_access_audit"),
    })
}

fn crypto_error(e: CryptoError) -> LabResultError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            LabResultError::Unavailable
        }
        // Wadah dimusnahkan (retensi atau permintaan hapus): isinya sudah tidak ada.
        CryptoError::KeyShredded => LabResultError::NotFound,
        _ => LabResultError::Internal("lab_result_crypto"),
    }
}

/// Membuka `payload_enc` versi `version_id` (DEK wadah `lab_result_id`); skema selain [`PAYLOAD_SCHEMA_VERSION`] =
/// galat internal (pembaca belum mengenal skemanya).
async fn open_tests(
    ctx: &Ctx<'_>,
    lab_result_id: Uuid,
    version_id: Uuid,
    data_key_id: Uuid,
    payload_enc: &[u8],
    schema: i16,
) -> Result<Vec<LabTest>, LabResultError> {
    if schema != PAYLOAD_SCHEMA_VERSION {
        return Err(LabResultError::Internal("lab_result_payload_schema"));
    }
    let keyring = ctx.keyring.ok_or(LabResultError::Unavailable)?;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let record = load_data_key(&mut conn, data_key_id)
        .await
        .map_err(crypto_error)?
        .ok_or(LabResultError::Internal("data_key_missing"))?;
    drop(conn);
    let key = keyring
        .open_data_key(
            &record,
            Container::new(ContainerType::LabResult, lab_result_id),
        )
        .await
        .map_err(crypto_error)?;
    let plain = key
        .open(
            EncryptionContext::LAB_RESULT_VERSION_PAYLOAD,
            version_id,
            payload_enc,
        )
        .map_err(crypto_error)?;
    let payload: LabPayloadV1 = serde_json::from_slice(plain.expose())
        .map_err(|_| LabResultError::Internal("lab_result_payload"))?;
    Ok(payload.tests)
}

/// TD-1100 (US-902 AC1, US-901 AC1): nilai terstruktur satu versi hasil milik pasien akun pemanggil atau anggota
/// keluarganya (lihat dokumentasi modul).
pub(super) async fn version_detail(
    ctx: &Ctx<'_>,
    principal: &Principal,
    version_id: Uuid,
) -> Result<VersionDetailView, LabResultError> {
    let Some(patient_id) = patient_of(ctx, principal).await? else {
        return Err(LabResultError::NotFound);
    };
    let row = repo::version_detail(ctx.pool, version_id)
        .await
        .map_err(repo_error)?
        .ok_or(LabResultError::NotFound)?;
    let recipient = recipient_of(
        ctx,
        principal,
        ROUTE_DETAIL,
        patient_id,
        row.lab_result_id,
        row.target,
    )
    .await?;
    let tests = match row.payload_enc.as_deref() {
        None => Vec::new(),
        Some(enc) => {
            open_tests(
                ctx,
                row.lab_result_id,
                version_id,
                row.data_key_id,
                enc,
                row.payload_schema_version,
            )
            .await?
        }
    };
    if !recipient.is_account_owner() {
        let audit_ctx = audit_context(principal, ROUTE_DETAIL)?;
        let event = AuditEvent::new(
            EventCode::E05,
            code("access")?,
            Actor::account(principal.account_id(), code("patient")?, Vec::new()),
            ObjectRef::with_uuid(&LAB_RESULT_POLICY, row.lab_result_id).version(row.version),
        )
        .subject(Subject::care_recipient(recipient.care_recipient_id()))
        .outcome(Outcome::success())
        .context(&audit_ctx);
        commit_events(ctx, vec![event]).await?;
    }
    Ok(VersionDetailView {
        lab_result_id: row.lab_result_id,
        version: VersionView {
            id: version_id,
            version: row.version,
            received_at: row.received_at,
            corrected: row.corrected,
            has_pdf: row.has_pdf,
            has_values: row.payload_enc.is_some(),
        },
        tests,
    })
}

/// US-902 AC1: URL unduh PDF satu versi hasil milik pasien akun pemanggil (lihat dokumentasi modul).
pub(super) async fn download_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    version_id: Uuid,
) -> Result<DownloadView, LabResultError> {
    let Some(patient_id) = patient_of(ctx, principal).await? else {
        return Err(LabResultError::NotFound);
    };
    let row = repo::version_for_download(ctx.pool, version_id)
        .await
        .map_err(repo_error)?
        .ok_or(LabResultError::NotFound)?;
    let recipient = recipient_of(
        ctx,
        principal,
        ROUTE_DOWNLOAD,
        patient_id,
        row.lab_result_id,
        row.target,
    )
    .await?;
    let pdf_file_id = row.pdf_file_id.ok_or(LabResultError::NotFound)?;
    let audit_ctx = audit_context(principal, ROUTE_DOWNLOAD)?;
    let actor = Actor::account(principal.account_id(), code("patient")?, Vec::new());
    let object = ObjectRef::with_uuid(&LAB_RESULT_POLICY, row.lab_result_id).version(row.version);
    let subject = Subject::care_recipient(recipient.care_recipient_id());
    let mut events = vec![
        AuditEvent::new(
            EventCode::E12,
            code("lab_result_downloaded")?,
            actor.clone(),
            object.clone(),
        )
        .subject(subject)
        .outcome(Outcome::success())
        .context(&audit_ctx),
    ];
    if !recipient.is_account_owner() {
        events.push(
            AuditEvent::new(EventCode::E05, code("access")?, actor, object)
                .subject(subject)
                .outcome(Outcome::success())
                .context(&audit_ctx),
        );
    }
    commit_events(ctx, events).await?;
    let ticket = platform::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.storage,
        principal,
        &audit_ctx,
        DownloadRequest {
            stored_file_id: pdf_file_id,
            purpose: UploadPurpose::LabResultPdf,
            route: ROUTE_DOWNLOAD,
            access: FileAccess::Owner,
        },
    )
    .await
    .map_err(|e| match e {
        // Berkas hasil milik pemilik pesanan selalu ada (kecuali sudah dimusnahkan): selain itu kesalahan data.
        FileError::NotFound => LabResultError::NotFound,
        FileError::StorageUnavailable | FileError::Busy => LabResultError::Unavailable,
        _ => LabResultError::Internal("lab_result_download_url"),
    })?;
    Ok(DownloadView {
        url: ticket.url,
        expires_at: ticket.expires_at,
        mime_type: ticket.mime_type,
        size_bytes: ticket.size_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn row(result: u128, order: u128, version: i32) -> VersionRow {
        VersionRow {
            lab_result_id: Uuid::from_u128(result),
            patient_order_id: Uuid::from_u128(order),
            result_created_at: datetime!(2027-03-01 02:00 UTC),
            version_id: Uuid::from_u128(result * 100 + version as u128),
            version,
            received_at: datetime!(2027-03-01 02:00 UTC),
            has_pdf: true,
            has_values: false,
        }
    }

    // trace: US-901 AC3 (versi lama ditandai sudah dikoreksi), US-902 AC1
    #[test]
    fn versions_are_grouped_and_older_ones_marked_corrected() {
        let orders = HashMap::from([
            (
                Uuid::from_u128(10),
                ("RS-270301-AAAAAA".to_owned(), Uuid::from_u128(7)),
            ),
            (
                Uuid::from_u128(11),
                ("RS-270301-BBBBBB".to_owned(), Uuid::from_u128(8)),
            ),
        ]);
        let names = HashMap::from([(Uuid::from_u128(7), "Anak Sintetis".to_owned())]);
        let out = group(
            vec![row(2, 11, 1), row(1, 10, 3), row(1, 10, 2), row(1, 10, 1)],
            &orders,
            &names,
        )
        .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].versions.len(), 1);
        assert!(!out[0].versions[0].corrected);
        assert_eq!(out[0].care_recipient_name, None);
        assert_eq!(out[1].order_number, "RS-270301-AAAAAA");
        assert_eq!(out[1].care_recipient_name.as_deref(), Some("Anak Sintetis"));
        let flags: Vec<(i32, bool)> = out[1]
            .versions
            .iter()
            .map(|v| (v.version, v.corrected))
            .collect();
        assert_eq!(flags, vec![(3, false), (2, true), (1, true)]);
    }

    // trace: TD-1101 (cursor = posisi penuh hasil terakhir, bulat-balik tanpa kehilangan mikrodetik; bentuk lain 422)
    #[test]
    fn cursor_round_trips_and_rejects_other_shapes() {
        let at = datetime!(2027-03-01 02:00:00.123456 UTC);
        let id = Uuid::from_u128(42);
        assert_eq!(parse_cursor(&encode_cursor(at, id)).unwrap(), (at, id));
        for bad in [
            "",
            "123",
            ".00000000-0000-0000-0000-00000000002a",
            "-5.00000000-0000-0000-0000-00000000002a",
            "+5.00000000-0000-0000-0000-00000000002a",
            "12.bukan-uuid",
            "99999999999999999999999999.00000000-0000-0000-0000-00000000002a",
            "00000000-0000-0000-0000-00000000002a",
        ] {
            assert!(
                matches!(parse_cursor(bad), Err(LabResultError::Validation(_))),
                "{bad}"
            );
        }
    }

    // trace: TD-1101 (limit 1-100, bawaan 20)
    #[test]
    fn page_size_bounds() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(1)).unwrap(), 1);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        for bad in [0, -1, 101, i64::MAX] {
            assert!(matches!(
                page_size(Some(bad)),
                Err(LabResultError::Validation(_))
            ));
        }
    }

    #[test]
    fn unknown_order_is_an_internal_error() {
        assert!(group(vec![row(1, 99, 1)], &HashMap::new(), &HashMap::new()).is_err());
    }

    fn corporate_row(
        result: u128,
        order: u128,
        participant: u128,
        version: i32,
    ) -> CorporateVersionRow {
        CorporateVersionRow {
            lab_result_id: Uuid::from_u128(result),
            corporate_order_id: Uuid::from_u128(order),
            corporate_participant_id: Uuid::from_u128(participant),
            result_created_at: datetime!(2027-03-01 02:00 UTC),
            version_id: Uuid::from_u128(result * 100 + version as u128),
            version,
            received_at: datetime!(2027-03-01 02:00 UTC),
            has_pdf: false,
            has_values: true,
        }
    }

    // trace: US-1915 AC1 (perilaku US-902: versi lama ditandai sudah dikoreksi), negatif: baris peserta yang tidak
    // dirilis ke akun ini tidak pernah dikelompokkan diam-diam (galat internal).
    #[test]
    fn corporate_versions_are_grouped_with_the_order_labels_of_released_participants() {
        let released = HashMap::from([(
            (Uuid::from_u128(10), Uuid::from_u128(20)),
            ReleasedParticipant {
                corporate_order_id: Uuid::from_u128(10),
                corporate_participant_id: Uuid::from_u128(20),
                care_recipient_id: Uuid::from_u128(30),
                order_number: Some("PK-270301-AAAAAA".to_owned()),
                company_name: "PT Sintetis".to_owned(),
                service_name: Some("Paket MCU".to_owned()),
                release_marker_required: false,
            },
        )]);
        let out = group_corporate(
            vec![corporate_row(1, 10, 20, 2), corporate_row(1, 10, 20, 1)],
            &released,
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].order_number.as_deref(), Some("PK-270301-AAAAAA"));
        let flags: Vec<(i32, bool)> = out[0]
            .versions
            .iter()
            .map(|v| (v.version, v.corrected))
            .collect();
        assert_eq!(flags, vec![(2, false), (1, true)]);
        assert!(group_corporate(vec![corporate_row(2, 10, 21, 1)], &released).is_err());
    }
}
