//! Layanan mandiri tenaga kesehatan setelah login pertama (US-202 bagian B2, T1: berkas dokumen identitas dan klinis
//! ADR-018, otorisasi ADR-012; KEPUTUSAN-1742).
//!
//! **Status verifikasi** (US-202 AC2): tenaga kesehatan yang "Menunggu verifikasi" atau "Ditolak" hanya dapat melihat
//! status dan melengkapi dokumen. Ringkasan berisi status profil, jenis tenaga kesehatan, klinik penaung, dan status
//! setiap dokumen wajib: nomor hanya empat karakter terakhir (data pribadi DD A4.2; nomor lengkap tidak pernah dikirim
//! ulang, dicatat, atau diaudit), tanggal berakhir SIP, ada-tidaknya berkas, status pemeriksaan, dan alasan penolakan
//! Verifikator bila ada.
//!
//! **Dokumen wajib** (PB-14 "STR dan SIP untuk semua jenis, menunggu L-07"): daftar final `[TIDAK DIKETAHUI]` (L-07) dan
//! tabel `document_requirement` (DD A5.6) belum ada, sehingga daftar ada di satu tempat ([`REQUIRED_DOCUMENTS`]) dan
//! semua aturan (pilihan jenis unggahan, kelengkapan, urutan ringkasan) diturunkan darinya.
//!
//! **Unggah berkas** (tiga langkah ADR-018, pola dokumen perusahaan F1-T102): (1) slot unggah milik akun pemanggil
//! (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB, kuota per akun per jam), (2) unggah langsung ke object storage, (3) konfirmasi
//! dengan jenis dokumen. Slot milik akun lain, kedaluwarsa, atau sudah dipakai = `404` yang sama (KU-03). Isi berkas
//! diperiksa modul `platform` (jenis dari magic bytes, foto dikode ulang, PDF diperiksa konten aktif). Di transaksi
//! konfirmasi profil dikunci `FOR UPDATE` lalu status diperiksa ulang: tenaga kesehatan yang sudah terverifikasi atau
//! dokumen jenis itu yang sudah disetujui = `3161` tanpa efek. Berkas pertama dipasang pada baris izin pendaftaran yang
//! belum berberkas; unggahan berikutnya menjadi baris baru (DD A4.2) dan baris lama ditandai `superseded` (keputusan
//! dan alasan penolakannya tetap tersimpan).
//!
//! **Audit** (ADR-005/ADR-009): E-10 `health_worker_license_document_uploaded` (jenis dokumen, status pemeriksaan, dan
//! penanda penggantian; tanpa nomor, nama berkas, ukuran, atau kunci objek) bertenant klinik penaung di transaksi yang
//! sama; penggantian juga E-10 `health_worker_license_superseded` atas baris lama. Unggahan yang ditolak validasi isi
//! (413/415) tercatat E-10 hasil gagal di transaksi tersendiri.
//!
//! Pengajuan ulang setelah ditolak (status profil kembali "Menunggu verifikasi") dan keputusan Verifikator milik
//! US-203; modul ini tidak mengubah `health_worker.verification_status`.

use super::domain::LicenseType;
use super::self_service_error::SelfServiceError;
use super::self_service_repo::{self as repo, LicenseRow, NewLicenseWithFile, ProfileRow};
use crate::modules::platform::api::{
    self as files, FileError, FileStorage, UploadPurpose, UploadSlotRequest, UploadTicket,
    ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security;
use sqlx::{PgConnection, PgPool};
use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;
use time::Date;

/// Dokumen wajib tenaga kesehatan, urutan tampil (PB-14: STR dan SIP; daftar final `[TIDAK DIKETAHUI]` L-07).
pub(super) const REQUIRED_DOCUMENTS: [LicenseType; 2] = [LicenseType::Str, LicenseType::Sip];

/// Kuota slot unggah dokumen izin per akun per jam (angka teknis, pola dokumen perusahaan F1-T102 dan dokumen izin
/// rekanan US-205; angka bisnis `[TIDAK DIKETAHUI]`).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: usize = 3;
/// Panjang tampilan nomor STR/SIP yang disamarkan.
const NUMBER_TAIL: usize = 4;

pub(super) const UPLOADED_ACTION: &str = "health_worker_license_document_uploaded";
pub(super) const SUPERSEDED_ACTION: &str = "health_worker_license_superseded";
const ACCOUNT_TYPE: &str = "health_worker";

/// Kebijakan audit objek dokumen izin (daftar izin ADR-009 butir 7): jenis, status pemeriksaan, dan penanda
/// penggantian. Nomor STR/SIP, tanggal, berkas, dan alasan penolakan tidak terdaftar sehingga pustaka menolak event
/// yang mencoba mencatatnya.
static LICENSE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "health_worker_license",
    &[
        FieldRule::value("document_type_code"),
        FieldRule::value("review_status"),
        FieldRule::value("replaced"),
    ],
);
/// Kebijakan audit objek profil untuk event hasil gagal (tanpa perubahan field).
static PROFILE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical("health_worker", &[]);

/// Ketergantungan use case.
pub(super) struct Deps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) files: &'a FileStorage,
}

/// Status satu dokumen wajib untuk tenaga kesehatan itu sendiri. `Debug` tanpa nomor.
#[derive(Clone, PartialEq, Eq)]
pub struct LicenseDocumentView {
    /// `str` | `sip`.
    pub document_type: &'static str,
    /// Empat karakter terakhir nomor dokumen (nomor lebih pendek dari lima karakter: `None`).
    pub number_last4: Option<String>,
    /// Tanggal berakhir (SIP).
    pub expires_on: Option<Date>,
    /// Berkas sudah diunggah dan lolos validasi isi.
    pub file_uploaded: bool,
    /// `pending` | `approved` | `rejected`.
    pub review_status: String,
    /// Alasan penolakan Verifikator (hanya bila `rejected`).
    pub rejection_reason: Option<String>,
}

impl fmt::Debug for LicenseDocumentView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LicenseDocumentView")
            .field("document_type", &self.document_type)
            .field("file_uploaded", &self.file_uploaded)
            .field("review_status", &self.review_status)
            .finish_non_exhaustive()
    }
}

/// Status pendaftaran dan verifikasi tenaga kesehatan pemanggil (US-202 AC2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationView {
    /// `pending` | `approved` | `rejected`.
    pub verification_status: String,
    /// `doctor` | `psychologist` | `physiotherapist` | `medical_staff`.
    pub profession: String,
    /// Klinik penaung.
    pub clinic_id: Uuid,
    /// Dokumen wajib, urut [`REQUIRED_DOCUMENTS`].
    pub documents: Vec<LicenseDocumentView>,
    /// Semua dokumen wajib sudah berberkas.
    pub documents_complete: bool,
}

fn db_error(_: sqlx::Error) -> SelfServiceError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    SelfServiceError::Database
}

fn audited_error(e: AuditedTxError<SelfServiceError>) -> SelfServiceError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => SelfServiceError::Internal("audit"),
        AuditedTxError::Database { .. } => SelfServiceError::Database,
    }
}

/// Jenis dokumen dari permintaan; hanya jenis di [`REQUIRED_DOCUMENTS`] (di luar daftar = `422` per field).
pub(super) fn parse_document_type(raw: &str) -> Result<LicenseType, SelfServiceError> {
    REQUIRED_DOCUMENTS
        .into_iter()
        .find(|t| t.code() == raw)
        .ok_or_else(|| {
            SelfServiceError::Validation(vec![FieldError::new(
                "document_type",
                "invalid_choice",
                "Pilih jenis dokumen: str atau sip",
            )])
        })
}

/// Empat karakter terakhir; nomor yang terlalu pendek tidak ditampilkan sama sekali.
fn tail(number: Option<&str>) -> Option<String> {
    let number = number?;
    let n = number.chars().count();
    (n > NUMBER_TAIL).then(|| number.chars().skip(n - NUMBER_TAIL).collect())
}

/// Ringkasan dari profil dan baris izin berjalan (terbaru dulu). Jenis wajib tanpa baris = belum ada nomor maupun berkas.
fn build_view(profile: ProfileRow, rows: &[LicenseRow]) -> VerificationView {
    let documents: Vec<LicenseDocumentView> = REQUIRED_DOCUMENTS
        .into_iter()
        .map(|t| {
            let row = rows.iter().find(|r| r.document_type_code == t.code());
            LicenseDocumentView {
                document_type: t.code(),
                number_last4: row.and_then(|r| tail(r.document_number.as_deref())),
                expires_on: row.and_then(|r| r.expires_on),
                file_uploaded: row.is_some_and(|r| r.file_id.is_some()),
                review_status: row
                    .map_or_else(|| "pending".to_string(), |r| r.review_status.clone()),
                rejection_reason: row
                    .filter(|r| r.review_status == "rejected")
                    .and_then(|r| r.rejection_reason.clone()),
            }
        })
        .collect();
    let documents_complete = documents.iter().all(|d| d.file_uploaded);
    VerificationView {
        verification_status: profile.verification_status,
        profession: profile.profession,
        clinic_id: profile.partner_id,
        documents,
        documents_complete,
    }
}

async fn read_view(
    conn: &mut PgConnection,
    profile: ProfileRow,
) -> Result<VerificationView, SelfServiceError> {
    let rows = repo::current_licenses(conn, profile.id)
        .await
        .map_err(db_error)?;
    Ok(build_view(profile, &rows))
}

/// US-202 AC2: status pendaftaran dan verifikasi tenaga kesehatan pemanggil. Profil tidak ada = `404`.
pub(super) async fn overview(
    d: &Deps<'_>,
    principal: &Principal,
) -> Result<VerificationView, SelfServiceError> {
    let mut conn = d.pool.acquire().await.map_err(db_error)?;
    let profile = repo::profile_of_account(&mut conn, principal.account_id())
        .await
        .map_err(db_error)?
        .ok_or(SelfServiceError::NotFound)?;
    read_view(&mut conn, profile).await
}

/// Gerbang cepat tanpa kunci: profil ada dan belum terverifikasi. Diperiksa ulang di transaksi konfirmasi.
async fn gate(d: &Deps<'_>, principal: &Principal) -> Result<ProfileRow, SelfServiceError> {
    let mut conn = d.pool.acquire().await.map_err(db_error)?;
    let profile = repo::profile_of_account(&mut conn, principal.account_id())
        .await
        .map_err(db_error)?
        .ok_or(SelfServiceError::NotFound)?;
    if profile.verification_status == "approved" {
        return Err(SelfServiceError::LicenseLocked);
    }
    Ok(profile)
}

/// Langkah 1: slot unggah dokumen izin untuk akun pemanggil (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB; kuota per akun per
/// jam). Tenaga kesehatan yang sudah terverifikasi = `3161`.
pub(super) async fn create_slot(
    d: &Deps<'_>,
    principal: &Principal,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, SelfServiceError> {
    gate(d, principal).await?;
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        d.pool,
        d.clock,
        account_id,
        UploadPurpose::HealthWorkerLicenseDocument,
        SLOT_WINDOW,
    )
    .await
    .map_err(SelfServiceError::File)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), route);
        return Err(SelfServiceError::RateLimited);
    }
    files::create_upload_slot(
        d.pool,
        d.clock,
        d.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::HealthWorkerLicenseDocument,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(SelfServiceError::File)
}

fn context(principal: &Principal, route: &str) -> Result<AuditContext, SelfServiceError> {
    // IP klien wajib (TD-22, gagal-tertutup): tanpa IP event aksi pengguna tidak dapat ditulis (PRD §7.2).
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        SelfServiceError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PractitionerApp).ip(ip),
    ))
}

fn actor(principal: &Principal) -> Result<Actor, SelfServiceError> {
    let kind = Code::new(ACCOUNT_TYPE).map_err(|_| SelfServiceError::Internal("actor"))?;
    Ok(Actor::account(principal.account_id(), kind, Vec::new()))
}

fn code(v: &str) -> Result<Code, SelfServiceError> {
    Code::new(v).map_err(|_| SelfServiceError::Internal("audit_code"))
}

fn code_value(v: &str) -> Result<Value, SelfServiceError> {
    Value::code(v).map_err(|_| SelfServiceError::Internal("audit_value"))
}

/// Alasan tertutup untuk audit penolakan isi berkas (bukan galat infrastruktur).
fn rejection_reason(e: &FileError) -> Option<&'static str> {
    match e {
        FileError::TooLarge => Some("file_too_large"),
        FileError::UnsupportedType => Some("file_type_rejected"),
        _ => None,
    }
}

/// Menulis event hasil gagal di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah jawaban
/// (coding-standards §4.4 butir 3).
async fn record_failed(pool: &PgPool, clock: &dyn Clock, event: AuditEvent) {
    let mut event = Some(event);
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let Some(ev) = event.take() else { return };
        let retry = ev.clone();
        let result = in_audited_tx(pool, clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
        })
        .await;
        match result {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => event = Some(retry),
            Err(_) => tracing::error!("failed_outcome_audit_not_written"),
        }
    }
}

async fn discard(d: &Deps<'_>, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(d.clock, d.files, u).await.is_err() {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("health_worker_license_discard_failed");
            }
        }
        Err(_) => tracing::error!("health_worker_license_upload_still_shared"),
    }
}

/// Langkah 3: memvalidasi berkas yang sudah diunggah lalu memasangnya sebagai berkas dokumen `document_type` milik
/// tenaga kesehatan pemanggil, bersama E-10 dalam satu transaksi. Mengembalikan ringkasan terbaru.
pub(super) async fn confirm(
    d: &Deps<'_>,
    principal: &Principal,
    route: &str,
    document_type: &str,
    upload_slot_id: Uuid,
) -> Result<VerificationView, SelfServiceError> {
    let kind = parse_document_type(document_type)?;
    let context = context(principal, route)?;
    let tx_actor = actor(principal)?;
    let profile = gate(d, principal).await?;
    let account_id = principal.account_id();

    let upload = match files::validate_upload(
        d.pool,
        d.clock,
        d.files,
        account_id,
        upload_slot_id,
        UploadPurpose::HealthWorkerLicenseDocument,
    )
    .await
    {
        Ok(u) => Arc::new(u),
        Err(e) => {
            if let Some(reason) = rejection_reason(&e) {
                let event = (|| -> Result<AuditEvent, SelfServiceError> {
                    Ok(AuditEvent::new(
                        EventCode::E10,
                        code(UPLOADED_ACTION)?,
                        tx_actor.clone(),
                        ObjectRef::with_uuid(&PROFILE_POLICY, profile.id),
                    )
                    .tenant(profile.partner_id)
                    .outcome(Outcome::failure(code(reason)?))
                    .context(&context))
                })();
                if let Ok(event) = event {
                    record_failed(d.pool, d.clock, event).await;
                }
            }
            return Err(SelfServiceError::File(e));
        }
    };

    let tx_upload = Arc::clone(&upload);
    let tx_context = context.clone();
    // Jam dibekukan di awal transaksi: future transaksi tidak meminjam `d.clock`.
    let now = d.clock.now();
    let result = in_audited_tx(d.pool, d.clock, move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            // Kunci profil: status diperiksa ulang; unggahan dan keputusan Verifikator atas profil ini berurutan.
            let locked = repo::lock_profile_of_account(conn, account_id)
                .await
                .map_err(db_error)?
                .ok_or(SelfServiceError::NotFound)?;
            if locked.verification_status == "approved" {
                return Err(SelfServiceError::LicenseLocked);
            }
            let rows = repo::current_licenses(&mut *conn, locked.id)
                .await
                .map_err(db_error)?;
            let current = rows.iter().find(|r| r.document_type_code == kind.code());
            if current.is_some_and(|r| r.review_status == "approved") {
                return Err(SelfServiceError::LicenseLocked);
            }
            // Wadah retensi berkas: DD §0.7 belum memuat wadah dokumen tenaga kesehatan, jadi tanpa wadah (NULL; pola
            // dokumen perusahaan F1-T102); pemilik berkas = akun tenaga kesehatan pengunggah.
            let file_id = files::record_stored_file(conn, clock, &tx_upload, None)
                .await
                .map_err(SelfServiceError::File)?;
            let mut events = Vec::with_capacity(2);
            let (license_id, replaced) = match current {
                Some(r) if r.file_id.is_none() => {
                    if !repo::attach_file(conn, r.id, file_id, account_id, now)
                        .await
                        .map_err(db_error)?
                    {
                        return Err(SelfServiceError::Internal("license_not_attached"));
                    }
                    (r.id, false)
                }
                _ => {
                    if let Some(old) = current {
                        if !repo::supersede(conn, old.id, account_id, now)
                            .await
                            .map_err(db_error)?
                        {
                            return Err(SelfServiceError::Internal("license_not_superseded"));
                        }
                        events.push(
                            AuditEvent::new(
                                EventCode::E10,
                                code(SUPERSEDED_ACTION)?,
                                tx_actor.clone(),
                                ObjectRef::with_uuid(&LICENSE_POLICY, old.id),
                            )
                            .tenant(locked.partner_id)
                            .outcome(Outcome::success())
                            .context(&tx_context)
                            .change(FieldChange::new(
                                "review_status",
                                Some(code_value(&old.review_status)?),
                                Some(code_value("superseded")?),
                            )),
                        );
                    }
                    let id = new_id();
                    repo::insert_license_with_file(
                        conn,
                        &NewLicenseWithFile {
                            id,
                            health_worker_id: locked.id,
                            document_type_code: kind.code(),
                            document_number: current.and_then(|r| r.document_number.as_deref()),
                            expires_on: current.and_then(|r| r.expires_on),
                            file_id,
                            by: account_id,
                            now,
                        },
                    )
                    .await
                    .map_err(db_error)?;
                    (id, current.is_some())
                }
            };
            events.push(
                AuditEvent::new(
                    EventCode::E10,
                    code(UPLOADED_ACTION)?,
                    tx_actor,
                    ObjectRef::with_uuid(&LICENSE_POLICY, license_id),
                )
                .tenant(locked.partner_id)
                .outcome(Outcome::success())
                .context(&tx_context)
                .change(FieldChange::new(
                    "document_type_code",
                    None,
                    Some(code_value(kind.code())?),
                ))
                .change(FieldChange::new(
                    "review_status",
                    None,
                    Some(code_value("pending")?),
                ))
                .change(FieldChange::new(
                    "replaced",
                    None,
                    Some(Value::Bool(replaced)),
                )),
            );
            // Ringkasan dibangun di dalam transaksi (profil masih terkunci), bukan dibaca ulang setelah commit.
            let view = read_view(&mut *conn, locked).await?;
            Ok((view, events))
        })
    })
    .await;
    match result {
        Ok(view) => {
            tracing::info!(
                document_type = kind.code(),
                "health_worker_license_document_uploaded"
            );
            Ok(view)
        }
        Err(e) => {
            // Transaksi gagal: berkas tervalidasi dibuang (slot sudah diklaim, tidak dapat dipakai ulang).
            discard(d, upload).await;
            Err(audited_error(e))
        }
    }
}

/// Klinik penaung profil hidup milik akun (tenant event aktivasi akun, modul `identity`).
pub(super) async fn clinic_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    repo::clinic_of_account(conn, account_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, status: &str, file: bool, number: Option<&str>) -> LicenseRow {
        LicenseRow {
            id: new_id(),
            document_type_code: kind.to_string(),
            document_number: number.map(str::to_string),
            expires_on: None,
            file_id: file.then(new_id),
            review_status: status.to_string(),
            rejection_reason: (status == "rejected").then(|| "foto_buram".to_string()),
        }
    }

    fn profile() -> ProfileRow {
        ProfileRow {
            id: new_id(),
            partner_id: new_id(),
            profession: "doctor".to_string(),
            verification_status: "pending".to_string(),
        }
    }

    // trace: US-202 AC2 (status dan kelengkapan dokumen), PB-14/L-07 (daftar dokumen wajib di satu tempat)
    #[test]
    fn view_follows_required_list_masks_numbers_and_reports_completeness() {
        let v = build_view(
            profile(),
            &[
                row("sip", "rejected", true, Some("SIP-123456789")),
                row("str", "pending", false, Some("ABC")),
                row("assignment_letter", "pending", true, None),
            ],
        );
        let kinds: Vec<_> = v.documents.iter().map(|d| d.document_type).collect();
        assert_eq!(kinds, ["str", "sip"]);
        let (Some(str_doc), Some(sip_doc)) = (v.documents.first(), v.documents.get(1)) else {
            panic!("dua dokumen wajib");
        };
        assert_eq!(str_doc.number_last4, None, "nomor pendek tidak ditampilkan");
        assert!(!str_doc.file_uploaded);
        assert_eq!(sip_doc.number_last4.as_deref(), Some("6789"));
        assert_eq!(sip_doc.rejection_reason.as_deref(), Some("foto_buram"));
        assert!(!v.documents_complete);
        assert!(!format!("{v:?}").contains("SIP-123"));

        let done = build_view(
            profile(),
            &[
                row("str", "approved", true, Some("STR-0001")),
                row("sip", "pending", true, Some("SIP-0002")),
            ],
        );
        assert!(done.documents_complete);
        assert!(done.documents.iter().all(|d| d.rejection_reason.is_none()));
    }

    #[test]
    fn only_required_document_types_are_accepted() {
        assert!(matches!(parse_document_type("str"), Ok(LicenseType::Str)));
        assert!(matches!(parse_document_type("sip"), Ok(LicenseType::Sip)));
        for bad in ["", "STR", "assignment_letter", "ktp"] {
            assert!(
                matches!(
                    parse_document_type(bad),
                    Err(SelfServiceError::Validation(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn audit_policies_and_codes_are_valid() {
        assert!(LICENSE_POLICY.validate().is_ok());
        assert!(PROFILE_POLICY.validate().is_ok());
        for c in [
            UPLOADED_ACTION,
            SUPERSEDED_ACTION,
            ACCOUNT_TYPE,
            "file_too_large",
            "file_type_rejected",
        ] {
            assert!(Code::new(c).is_ok(), "{c}");
        }
    }
}
