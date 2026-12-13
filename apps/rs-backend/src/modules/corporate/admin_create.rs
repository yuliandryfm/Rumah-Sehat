//! Use case perusahaan dibuatkan Verifikator (F1-T105, T1; US-1903 AC1-AC4; BR-136 `[USER] C21-P4` 4a;
//! ADR-030 butir 2, 5, 7; KEPUTUSAN-303, KEPUTUSAN-306; KEPUTUSAN-328/329).
//!
//! Akses: `POST /backoffice/v1/corporate-clients`, kebijakan `Policy::rs_admin(&[Verifier])` (`policy.rs`):
//! sub-peran lain termasuk Super Admin `403`, HR realm `korporat` `401`, keduanya tercatat di security log
//! oleh middleware (US-1902 AC5, pola F1-T104). Persetujuan orang kedua (G-27, M-49) TIDAK ada: phase plan G-27
//! menetapkan F1-T105 dibangun tanpa persetujuan orang kedua, ditambah bila user memutuskan.
//!
//! Urutan di satu transaksi `audit::in_audited_tx` (KEPUTUSAN-125: tanpa panggilan HTTP selama transaksi
//! terbuka; efek Keycloak hanya dijalankan worker IdP):
//! 1. [`register_hr_invitation`] lebih dulu: kunci advisory (realm, email) adalah kunci PERTAMA, lalu email
//!    diperiksa belum dipakai akun belum terhapus, akun HR `pending_provisioning` disisipkan, niat `create_user`
//!    dan job `idp_create_user` dicatat (ADR-030 butir 5). Email sudah dipakai = `409` `3111` (hanya
//!    Verifikator, staf berwenang, yang melihat pembeda ini; undangan HR oleh HR seragam, P30-2).
//! 2. NIB diperiksa belum dipakai perusahaan **Aktif** belum terhapus (`409` `3110`, pesan umum tanpa nama
//!    perusahaan lain, US-1903 AC4); constraint `uqp_corporate_client_nib_active` menjaga balapan
//!    (`ON CONFLICT DO NOTHING`, hasil nol baris = NIB ganda). Sejak CR-035 (keputusan user Q10 = B2: NIB unik
//!    hanya di antara perusahaan Aktif) pengajuan Menunggu verifikasi atau Ditolak dengan NIB yang sama tidak
//!    menghalangi; pengajuan itu kemudian tidak dapat disetujui (`3116`).
//! 3. Perusahaan disisipkan **langsung Aktif** (`origin = created_by_admin`, putaran 1) tanpa keputusan
//!    verifikasi: Verifikator sudah memeriksa dokumen di luar sistem (AC1). Keanggotaan HR pertama disisipkan
//!    di transaksi yang sama (akun terikat ke perusahaan sejak undangan, US-1904 AC2).
//! 4. Event: E-10 perusahaan dibuat (pelaku Verifikator, field `origin` = `created_by_admin` sebagai sumber
//!    "dibuat admin", AC3), E-10 akun HR diundang, E-11 keanggotaan diberikan; semua `tenant_id` = perusahaan.
//!    E-04 (kredensial) menyusul dari event Keycloak saat HR mengatur password lewat tautan aktivasi
//!    (`identity::domain::map_event`), bukan dari permintaan ini.
//!
//! Email aktivasi dikirim worker IdP setelah pengguna Keycloak dibuat (ADR-030 butir 3, 8): tautan berlaku 24
//! jam dan sekali pakai (KEPUTUSAN-306, token aksi Keycloak; AC2 diuji di `keycloak_check.py`
//! `cek_undangan_hr`). Backend tidak punya jalur "undang ulang": email yang sama ditolak selama akunnya belum
//! terhapus, sehingga tidak ada akun atau niat ganda.
//!
//! **Dokumen perusahaan** (US-1903 AC1 "Verifikator mengisi data perusahaan, dokumen, bukti kewenangan, dan email HR
//! pertama"; TD-633): ketiga jenis (NIB, NPWP, bukti kewenangan) WAJIB dilampirkan Verifikator di permintaan yang sama,
//! satu slot unggah per jenis. Alur tiga langkah ADR-018 seperti penetapan Super Admin HR (`legal_change/assign.rs`):
//! (1) [`create_slot`] menerbitkan slot milik akun Verifikator (tujuan `CorporateDocument`, kuota bersama slot dokumen
//! perusahaan per akun per jam), (2) peramban mengunggah langsung ke object storage, (3) permintaan pembuatan membawa
//! ketiga ID slot. Isi berkas diperiksa sebelum transaksi (pemeriksa PDF dapat lambat; slot akun lain, kedaluwarsa,
//! atau sudah dipakai = `422` per jenis tanpa membedakan sebabnya), lalu di transaksi pembuatan yang sama ketiga
//! `stored_file` dan baris `corporate_client_document` disisipkan bersama E-10 `corporate_document_uploaded` per
//! dokumen (pelaku Verifikator, tenant perusahaan; hanya jenis dokumen, tanpa nama berkas, ukuran, atau kunci objek).
//! Transaksi gagal (NIB/email ganda, audit) = berkas tervalidasi dibuang; Verifikator mengunggah ulang. Berkas yang
//! ditolak isinya (413/415) tercatat E-10 hasil gagal `corporate_client_create_rejected` beralasan tertutup.
//!
//! Format NIB (13 angka) dan NPWP badan (16 angka) sama dengan pendaftaran mandiri dan koreksi data (KEPUTUSAN-325,
//! `domain::nib_format`/`npwp_format`), menggantikan pemeriksaan panjang saja KEPUTUSAN-333.
//!
//! Gagal (email atau NIB ganda): tidak ada efek; E-10 hasil gagal di transaksi tersendiri dengan objek akun
//! Verifikator (perusahaan yang diminta belum ada) supaya tidak membuka perusahaan atau akun lain.

use super::api::CorporateVerification;
use super::documents::{DOCUMENT_POLICY, UPLOADED_ACTION};
use super::domain::{
    DOCUMENT_SLOT_WINDOW, DOCUMENT_SLOTS_PER_WINDOW, DocumentKind, nib_format, npwp_format,
};
use super::error::CorporateError;
use super::repo::{self, NewAdminClient, NewDocument};
use crate::modules::identity::api::{
    HrInviteError, IntentActor, normalize_hr_email, register_hr_invitation,
};
use crate::modules::platform::api::{
    self as files, FileError, UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, FixedClock, Sensitive, Uuid, new_id};
use observability::security;
use sqlx::PgPool;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;

const CLIENT_CREATED_ACTION: &str = "corporate_client_created_by_admin";
const HR_INVITED_ACTION: &str = "corporate_admin_account_invited";
/// E-04 pembuatan akun HR (keputusan user Q28 = A, KEPUTUSAN-380): dicatat bersama E-10 di transaksi yang sama.
pub(super) const ACCOUNT_CREATED_ACTION: &str = "account_created";
const MEMBERSHIP_GRANTED_ACTION: &str = "corporate_membership_granted";
const CREATE_REJECTED_ACTION: &str = "corporate_client_create_rejected";
const NIB_TAKEN_REASON: &str = "nib_already_registered";
const EMAIL_TAKEN_REASON: &str = "hr_email_in_use";
/// Pola rute slot unggah dokumen perusahaan oleh Verifikator (security log batas kuota).
pub(super) const SLOT_ROUTE: &str = "/backoffice/v1/corporate-client-document-upload-slots";

/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
pub(super) const FAILED_AUDIT_ATTEMPTS: usize = 3;

/// Batas panjang sama dengan CHECK `ck_corporate_client_*` (pertahanan lapis kedua, coding-standards §5.1).
pub(super) const LEGAL_NAME_MAX: usize = 200;
pub(super) const ADDRESS_MAX: usize = 500;
pub(super) const PHONE_MAX: usize = 32;

/// Kebijakan audit perusahaan dibuat admin: hanya status, sumber (`origin`), dan putaran pengajuan. Nama,
/// NIB, NPWP, alamat, telepon, dan email HR tidak terdaftar sehingga pustaka menolaknya (NPWP Terbatas).
pub(super) static CLIENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_client",
    &[
        FieldRule::value("status"),
        FieldRule::value("origin"),
        FieldRule::value("submission_round"),
    ],
);

/// Kebijakan audit akun HR yang diundang dan keanggotaannya: status, jenis akun, ID keanggotaan, ID perusahaan.
/// Email dan nama tidak pernah dicatat.
pub(super) static HR_ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::value("status"),
        FieldRule::value("account_type"),
        FieldRule::value("corporate_member_id"),
        FieldRule::value("corporate_client_id"),
        FieldRule::value("member_role"),
    ],
);

/// Objek event penolakan: akun Verifikator pelaku (tanpa field).
static ACTOR_ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical("account", &[]);

/// Isian pembuatan perusahaan oleh Verifikator. NPWP (Terbatas) dan email HR dibungkus [`Sensitive`]; `Debug`
/// manual tanpa keduanya.
pub struct NewCorporateClientInput {
    /// Nama badan usaha.
    pub legal_name: String,
    /// NIB (format resmi `[TIDAK DIKETAHUI]`: hanya panjang dan karakter dasar diperiksa).
    pub nib: String,
    /// NPWP (Terbatas).
    pub npwp: Sensitive<String>,
    /// Alamat kantor.
    pub office_address: String,
    /// Telepon kantor.
    pub office_phone: String,
    /// Email HR pertama (penerima undangan aktivasi).
    pub hr_email: Sensitive<String>,
    /// ID slot unggah per jenis dokumen (`nib`, `npwp`, `authority_proof`), mentah dari permintaan.
    pub documents: Vec<(String, String)>,
}

impl fmt::Debug for NewCorporateClientInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewCorporateClientInput")
            .finish_non_exhaustive()
    }
}

/// Hasil pembuatan perusahaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedCorporateClientView {
    /// Perusahaan baru (langsung Aktif).
    pub corporate_client_id: Uuid,
    /// Keanggotaan HR pertama.
    pub corporate_member_id: Uuid,
    /// Akun HR pertama (`pending_provisioning` sampai worker membuat pengguna Keycloak-nya).
    pub hr_account_id: Uuid,
}

/// Isian tervalidasi (dipangkas, batas panjang, tanpa karakter kontrol).
struct Validated {
    legal_name: String,
    nib: String,
    npwp: String,
    office_address: String,
    office_phone: String,
    hr_email: String,
    /// Satu slot per jenis, urut [`DocumentKind::ALL`].
    documents: Vec<(DocumentKind, Uuid)>,
}

pub(super) fn field(name: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(name, code, message)
}

/// Teks dipangkas 1..=`max` karakter tanpa karakter kontrol, tanpa kontrol arah bidi, dan tanpa karakter lebar-nol
/// ([`is_invisible_format`]); `single_token` melarang spasi di tengah. Dipakai pendaftaran, pembuatan oleh
/// Verifikator, dan koreksi data HR (review keamanan CR-036 T-01, KEPUTUSAN-418): nama/alamat yang memuat kontrol
/// bidi dapat tampil berbeda dari isinya di panel Verifikator. Normalisasi Unicode (NFC) belum diterapkan (TD-57).
pub(super) fn text(raw: &str, max: usize, single_token: bool) -> Option<String> {
    let t = raw.trim();
    let n = t.chars().count();
    let ok = (1..=max).contains(&n)
        && !t.chars().any(|c| c.is_control() || is_invisible_format(c))
        && !(single_token && t.chars().any(char::is_whitespace));
    ok.then(|| t.to_string())
}

/// Kontrol arah bidi (U+202A–U+202E, U+2066–U+2069) dan karakter lebar-nol (U+200B–U+200F, U+FEFF).
pub(super) fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}' | '\u{FEFF}'
    )
}

/// ID slot unggah ketiga jenis dokumen: setiap jenis wajib tepat satu, berupa UUID, dan slotnya berbeda (satu berkas
/// satu dokumen, `uq_corporate_client_document_stored_file_id`). Galat per jenis di field `documents.<jenis>`.
fn validate_documents(
    raw: &[(String, String)],
    errors: &mut Vec<FieldError>,
) -> Vec<(DocumentKind, Uuid)> {
    let mut out = Vec::with_capacity(DocumentKind::ALL.len());
    for kind in DocumentKind::ALL {
        let name = format!("documents.{}", kind.as_str());
        let slot = raw
            .iter()
            .find(|(k, _)| k == kind.as_str())
            .and_then(|(_, s)| Uuid::parse_str(s.trim()).ok());
        match slot {
            None => errors.push(field(&name, "required", document_required_message(kind))),
            Some(s) if out.iter().any(|(_, o)| *o == s) => errors.push(field(
                &name,
                "duplicate",
                "Setiap dokumen memakai berkas unggahannya sendiri",
            )),
            Some(s) => out.push((kind, s)),
        }
    }
    out
}

fn document_required_message(kind: DocumentKind) -> &'static str {
    match kind {
        DocumentKind::Nib => "Lampirkan dokumen NIB",
        DocumentKind::Npwp => "Lampirkan dokumen NPWP",
        DocumentKind::AuthorityProof => "Lampirkan bukti kewenangan",
    }
}

fn validate(input: &NewCorporateClientInput) -> Result<Validated, CorporateError> {
    let mut errors = Vec::new();
    let mut take = |name: &str, raw: &str, max: usize, token: bool, message: &str| {
        let v = text(raw, max, token);
        if v.is_none() {
            errors.push(field(name, "invalid", message));
        }
        v.unwrap_or_default()
    };
    let legal_name = take(
        "legal_name",
        &input.legal_name,
        LEGAL_NAME_MAX,
        false,
        "Nama badan usaha wajib, maksimal 200 karakter",
    );
    let office_address = take(
        "office_address",
        &input.office_address,
        ADDRESS_MAX,
        false,
        "Alamat kantor wajib, maksimal 500 karakter",
    );
    let office_phone = take(
        "office_phone",
        &input.office_phone,
        PHONE_MAX,
        false,
        "Telepon kantor wajib, maksimal 32 karakter",
    );
    let nib = nib_format(&input.nib).unwrap_or_else(|| {
        errors.push(field("nib", "invalid_format", "NIB harus tepat 13 angka"));
        String::new()
    });
    let npwp = npwp_format(input.npwp.expose()).unwrap_or_else(|| {
        errors.push(field(
            "npwp",
            "invalid_format",
            "NPWP harus tepat 16 angka (NPWP 15 angka lama: tambahkan angka 0 di depan)",
        ));
        String::new()
    });
    let hr_email = normalize_hr_email(input.hr_email.expose()).unwrap_or_else(|| {
        errors.push(field(
            "hr_email",
            "invalid",
            "Email HR harus berupa alamat email yang sah",
        ));
        String::new()
    });
    let documents = validate_documents(&input.documents, &mut errors);
    if errors.is_empty() {
        Ok(Validated {
            legal_name,
            nib,
            npwp,
            office_address,
            office_phone,
            hr_email,
            documents,
        })
    } else {
        Err(CorporateError::Validation(errors))
    }
}

pub(super) fn db_error(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    CorporateError::Database
}

fn client_ip(principal: &Principal, route: &str) -> Result<IpAddr, CorporateError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

fn audit_context(principal: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    )
}

pub(super) fn code(v: &str) -> Result<Code, CorporateError> {
    Code::new(v).map_err(|_| CorporateError::Internal("audit_code"))
}

pub(super) fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

fn actor(principal: &Principal) -> Result<Actor, CorporateError> {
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

fn event(
    ev: EventCode,
    action: &str,
    principal: &Principal,
    ctx: &AuditContext,
    object: ObjectRef,
    tenant: Option<Uuid>,
    outcome: Outcome,
) -> Result<AuditEvent, CorporateError> {
    let mut e = AuditEvent::new(ev, code(action)?, actor(principal)?, object)
        .outcome(outcome)
        .context(ctx);
    if let Some(t) = tenant {
        e = e.tenant(t);
    }
    Ok(e)
}

/// Langkah 1 lampiran dokumen (US-1903 AC1): slot unggah milik akun Verifikator pemanggil. Jenis dan ukuran yang
/// dinyatakan diperiksa modul `platform` (JPG/PNG paling besar 5 MiB atau PDF paling besar 10 MiB, NFR-SEC-08); kuota
/// per akun per jam bersama slot dokumen perusahaan lain (`DOCUMENT_SLOTS_PER_WINDOW`).
pub(super) async fn create_slot(
    s: &CorporateVerification<'_>,
    principal: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CorporateError> {
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        s.pool,
        s.clock,
        account_id,
        UploadPurpose::CorporateDocument,
        DOCUMENT_SLOT_WINDOW,
    )
    .await
    .map_err(CorporateError::File)?;
    if recent >= DOCUMENT_SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), SLOT_ROUTE);
        return Err(CorporateError::RateLimited);
    }
    files::create_upload_slot(
        s.pool,
        s.clock,
        s.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::CorporateDocument,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(CorporateError::File)
}

/// Alasan tertutup untuk audit penolakan berkas; hanya penolakan isi (bukan galat infrastruktur).
fn file_rejection_reason(e: &FileError) -> Option<&'static str> {
    match e {
        FileError::TooLarge => Some("file_too_large"),
        FileError::UnsupportedType => Some("file_type_rejected"),
        _ => None,
    }
}

type Uploads = Vec<(DocumentKind, Arc<ValidatedUpload>)>;

/// Membuang berkas tervalidasi yang tidak jadi dicatat (objek dihapus; gagal = dibersihkan job pembersih, TD-17).
async fn discard_all(s: &CorporateVerification<'_>, uploads: Uploads) {
    for (_, u) in uploads {
        match Arc::try_unwrap(u) {
            Ok(u) => {
                if files::discard_validated(s.clock, s.files, u).await.is_err() {
                    tracing::warn!("corporate_admin_document_discard_failed");
                }
            }
            Err(_) => tracing::error!("corporate_admin_document_upload_still_shared"),
        }
    }
}

/// Memeriksa isi ketiga berkas sebelum transaksi. Slot tidak ada, milik akun lain, kedaluwarsa, sudah dipakai, atau
/// bertujuan lain = `422` di field jenisnya (tanpa membedakan sebab, KU-03); penolakan isi (413/415) tercatat E-10
/// hasil gagal. Gagal di tengah = berkas yang sudah lolos dibuang.
async fn validate_uploads(
    s: &CorporateVerification<'_>,
    principal: &Principal,
    ctx: &AuditContext,
    documents: &[(DocumentKind, Uuid)],
) -> Result<Uploads, CorporateError> {
    let mut uploads: Uploads = Vec::with_capacity(documents.len());
    for (kind, slot) in documents {
        match files::validate_upload(
            s.pool,
            s.clock,
            s.files,
            principal.account_id(),
            *slot,
            UploadPurpose::CorporateDocument,
        )
        .await
        {
            Ok(u) => uploads.push((*kind, Arc::new(u))),
            Err(e) => {
                if let Some(reason) = file_rejection_reason(&e) {
                    record_rejected(s.pool, s.clock, principal, ctx, reason).await;
                }
                discard_all(s, uploads).await;
                return Err(match e {
                    FileError::NotFound => CorporateError::Validation(vec![field(
                        &format!("documents.{}", kind.as_str()),
                        "not_found",
                        "Berkas tidak ditemukan atau waktu unggah habis. Unggah lagi",
                    )]),
                    other => CorporateError::File(other),
                });
            }
        }
    }
    Ok(uploads)
}

/// US-1903 AC1-AC4: membuat perusahaan Aktif beserta ketiga dokumennya dan mengundang HR pertama. Lihat dokumentasi
/// modul.
pub(super) async fn create(
    s: &CorporateVerification<'_>,
    principal: &Principal,
    route: &str,
    input: &NewCorporateClientInput,
) -> Result<CreatedCorporateClientView, CorporateError> {
    let ip = client_ip(principal, route)?;
    let v = validate(input)?;
    let ctx = audit_context(principal, ip);
    let uploads = validate_uploads(s, principal, &ctx, &v.documents).await?;
    let tx_uploads: Uploads = uploads.iter().map(|(k, u)| (*k, Arc::clone(u))).collect();
    let now = s.clock.now();
    let tx_principal = principal.clone();
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(s.pool, s.clock, move |conn| {
        Box::pin(async move {
            let actor_id = tx_principal.account_id();
            // 1. Akun HR + niat (kunci advisory email pertama).
            let invitee = register_hr_invitation(
                conn,
                &v.hr_email,
                IntentActor {
                    actor_type: "rs_admin",
                    account_id: Some(actor_id),
                },
                tx_principal.correlation_id(),
                &FixedClock::new(now),
            )
            .await
            .map_err(|e| match e {
                HrInviteError::EmailInUse => CorporateError::HrEmailAlreadyRegistered,
                HrInviteError::InvalidEmail => CorporateError::Validation(vec![field(
                    "hr_email",
                    "invalid",
                    "Email HR harus berupa alamat email yang sah",
                )]),
                HrInviteError::Database | HrInviteError::Queue => CorporateError::Database,
            })?;
            // 2. NIB ganda di antara perusahaan Aktif (CR-035).
            if repo::active_client_with_nib(conn, &v.nib)
                .await
                .map_err(db_error)?
                .is_some()
            {
                return Err(CorporateError::NibAlreadyRegistered);
            }
            // 3. Perusahaan Aktif + keanggotaan HR pertama.
            let client_id = new_id();
            let inserted = repo::insert_admin_client(
                conn,
                &NewAdminClient {
                    id: client_id,
                    created_by: actor_id,
                    legal_name: &v.legal_name,
                    nib: &v.nib,
                    npwp: &v.npwp,
                    office_address: &v.office_address,
                    office_phone: &v.office_phone,
                    now,
                },
            )
            .await
            .map_err(db_error)?;
            if !inserted {
                return Err(CorporateError::NibAlreadyRegistered);
            }
            let member_id = new_id();
            // HR pertama yang diundang = Super Admin pertama (KEPUTUSAN-1586 Q1 butir 2), riwayat append-only.
            repo::insert_member(
                conn,
                member_id,
                client_id,
                invitee.account_id,
                actor_id,
                now,
                "super_admin",
            )
            .await
            .map_err(db_error)?;
            repo::insert_role_event(
                conn,
                &repo::NewRoleEvent {
                    id: new_id(),
                    created_by: Some(actor_id),
                    corporate_member_id: member_id,
                    account_id: invitee.account_id,
                    corporate_client_id: client_id,
                    previous_role: None,
                    new_role: "super_admin",
                    reason: "first_invitee",
                    now,
                },
            )
            .await
            .map_err(db_error)?;
            // 4. Event.
            let created = event(
                EventCode::E10,
                CLIENT_CREATED_ACTION,
                &tx_principal,
                &tx_ctx,
                ObjectRef::with_uuid(&CLIENT_POLICY, client_id),
                Some(client_id),
                Outcome::success(),
            )?
            .change(FieldChange::new(
                "status",
                None,
                Some(code_value("active")?),
            ))
            .change(FieldChange::new(
                "origin",
                None,
                Some(code_value("created_by_admin")?),
            ))
            .change(FieldChange::new(
                "submission_round",
                None,
                Some(Value::Int(1)),
            ));
            let invited = event(
                EventCode::E10,
                HR_INVITED_ACTION,
                &tx_principal,
                &tx_ctx,
                ObjectRef::with_uuid(&HR_ACCOUNT_POLICY, invitee.account_id),
                Some(client_id),
                Outcome::success(),
            )?
            .change(FieldChange::new(
                "account_type",
                None,
                Some(code_value("corporate_admin")?),
            ))
            .change(FieldChange::new(
                "status",
                None,
                Some(code_value("pending_provisioning")?),
            ));
            let account_created = event(
                EventCode::E04,
                ACCOUNT_CREATED_ACTION,
                &tx_principal,
                &tx_ctx,
                ObjectRef::with_uuid(&HR_ACCOUNT_POLICY, invitee.account_id),
                Some(client_id),
                Outcome::success(),
            )?
            .change(FieldChange::new(
                "account_type",
                None,
                Some(code_value("corporate_admin")?),
            ));
            let granted = event(
                EventCode::E11,
                MEMBERSHIP_GRANTED_ACTION,
                &tx_principal,
                &tx_ctx,
                ObjectRef::with_uuid(&HR_ACCOUNT_POLICY, invitee.account_id),
                Some(client_id),
                Outcome::success(),
            )?
            .change(FieldChange::new(
                "corporate_member_id",
                None,
                Some(Value::Uuid(member_id)),
            ))
            .change(FieldChange::new(
                "corporate_client_id",
                None,
                Some(Value::Uuid(client_id)),
            ))
            .change(FieldChange::new(
                "member_role",
                None,
                Some(code_value("super_admin")?),
            ));
            let mut events = vec![created, invited, account_created, granted];
            // 5. Dokumen perusahaan dari Verifikator (US-1903 AC1): berkas tervalidasi dicatat, satu dokumen aktif per
            // jenis; pemilik berkas = akun Verifikator pengunggah; tanpa wadah retensi (sama dengan unggahan HR).
            let clock = FixedClock::new(now);
            for (kind, upload) in &tx_uploads {
                let stored_file_id = files::record_stored_file(conn, &clock, upload, None)
                    .await
                    .map_err(CorporateError::File)?;
                let document_id = new_id();
                repo::insert_document(
                    conn,
                    &NewDocument {
                        id: document_id,
                        corporate_client_id: client_id,
                        document_kind: kind.as_str(),
                        stored_file_id,
                        by: actor_id,
                        now,
                    },
                )
                .await
                .map_err(db_error)?;
                events.push(
                    event(
                        EventCode::E10,
                        UPLOADED_ACTION,
                        &tx_principal,
                        &tx_ctx,
                        ObjectRef::with_uuid(&DOCUMENT_POLICY, document_id),
                        Some(client_id),
                        Outcome::success(),
                    )?
                    .change(FieldChange::new(
                        "document_kind",
                        None,
                        Some(code_value(kind.as_str())?),
                    ))
                    .change(FieldChange::new(
                        "replaced",
                        None,
                        Some(Value::Bool(false)),
                    )),
                );
            }
            Ok((
                CreatedCorporateClientView {
                    corporate_client_id: client_id,
                    corporate_member_id: member_id,
                    hr_account_id: invitee.account_id,
                },
                events,
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(e) => {
            // Transaksi dibatalkan: berkas tervalidasi tidak jadi dicatat (Verifikator mengunggah ulang).
            discard_all(s, uploads).await;
            let e = match e {
                AuditedTxError::Work(e) => e,
                AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
                AuditedTxError::Database { .. } => CorporateError::Database,
            };
            let reason = match e {
                CorporateError::NibAlreadyRegistered => Some(NIB_TAKEN_REASON),
                CorporateError::HrEmailAlreadyRegistered => Some(EMAIL_TAKEN_REASON),
                _ => None,
            };
            if let Some(reason) = reason {
                record_rejected(s.pool, s.clock, principal, &ctx, reason).await;
            }
            Err(e)
        }
    }
}

/// E-10 hasil gagal (NIB atau email ganda) di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah
/// jawaban (coding-standards §4.4 butir 3).
async fn record_rejected(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    ctx: &AuditContext,
    reason: &'static str,
) {
    let Ok(event) = code(reason).and_then(|r| {
        event(
            EventCode::E10,
            CREATE_REJECTED_ACTION,
            principal,
            ctx,
            ObjectRef::with_uuid(&ACTOR_ACCOUNT_POLICY, principal.account_id()),
            None,
            Outcome::failure(r),
        )
    }) else {
        tracing::error!("failed_outcome_audit_not_built");
        return;
    };
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let ev = event.clone();
        let result = in_audited_tx(pool, clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
        })
        .await;
        match result {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("failed_outcome_audit_not_written"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: review keamanan CR-036 T-01 (KEPUTUSAN-418): kontrol bidi dan lebar-nol ditolak di teks bersama
    #[test]
    fn shared_text_rejects_bidi_controls_and_zero_width_characters() {
        assert_eq!(
            text(" PT Sintetis ", 200, false).as_deref(),
            Some("PT Sintetis")
        );
        for c in [
            '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}',
            '\u{2068}', '\u{2069}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{200E}', '\u{200F}',
            '\u{FEFF}',
        ] {
            let v = format!("PT Sint{c}etis");
            assert_eq!(text(&v, 200, false), None, "U+{:04X}", u32::from(c));
            assert_eq!(
                text(&format!("{c}"), 200, false),
                None,
                "U+{:04X}",
                u32::from(c)
            );
        }
        // Huruf beraksen dan tanda baca biasa tetap diterima.
        assert!(text("PT Café Sejahtera, Tbk.", 200, false).is_some());
    }

    fn input() -> NewCorporateClientInput {
        NewCorporateClientInput {
            legal_name: "  PT Uji Sintetis  ".to_string(),
            nib: " 1234567890123 ".to_string(),
            npwp: Sensitive::new("0123456789012345".to_string()),
            office_address: "Jl. Uji No. 1".to_string(),
            office_phone: "021-0000000".to_string(),
            hr_email: Sensitive::new(" HR@Uji.Example ".to_string()),
            documents: vec![
                ("authority_proof".to_string(), SLOT_C.to_string()),
                ("nib".to_string(), format!(" {SLOT_A} ")),
                ("npwp".to_string(), SLOT_B.to_string()),
            ],
        }
    }

    const SLOT_A: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2a";
    const SLOT_B: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
    const SLOT_C: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";

    fn fields(i: &NewCorporateClientInput) -> Vec<(String, String)> {
        let Err(CorporateError::Validation(errors)) = validate(i) else {
            unreachable!("harus galat validasi");
        };
        errors
            .into_iter()
            .map(|e| (e.field.clone(), e.code.clone()))
            .collect()
    }

    // trace: US-1903 AC1 (Verifikator melampirkan dokumen dan bukti kewenangan; TD-633): ketiga jenis wajib, satu
    // slot per jenis, slot berbeda, urut jenis tetap
    #[test]
    fn three_distinct_document_slots_are_required() {
        let v = validate(&input()).ok().unwrap_or_else(|| unreachable!());
        let kinds: Vec<_> = v.documents.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(kinds, ["nib", "npwp", "authority_proof"]);
        assert_eq!(v.documents[0].1.to_string(), SLOT_A);

        let mut missing = input();
        missing.documents.retain(|(k, _)| k != "npwp");
        assert_eq!(
            fields(&missing),
            [("documents.npwp".to_string(), "required".to_string())]
        );
        let mut none = input();
        none.documents.clear();
        assert_eq!(fields(&none).len(), 3);
        let mut bad = input();
        bad.documents[0].1 = "bukan-uuid".to_string();
        assert_eq!(
            fields(&bad),
            [(
                "documents.authority_proof".to_string(),
                "required".to_string()
            )]
        );
        let mut same = input();
        same.documents[2].1 = SLOT_A.to_string();
        assert_eq!(
            fields(&same),
            [("documents.npwp".to_string(), "duplicate".to_string())]
        );
        let mut unknown = input();
        unknown
            .documents
            .push(("ktp".to_string(), SLOT_C.to_string()));
        assert!(validate(&unknown).is_ok(), "jenis lain diabaikan");
    }

    // trace: US-1903 AC1, KEPUTUSAN-325 (format NIB 13 angka dan NPWP badan 16 angka sama dengan pendaftaran mandiri)
    #[test]
    fn nib_and_npwp_follow_the_registration_format() {
        for (nib, npwp) in [
            ("123456789012", "0123456789012345"),
            ("12345678901234", "0123456789012345"),
            ("12345678901a3", "0123456789012345"),
            ("1234567890123", "012345678901234"),
            ("1234567890123", "01.234.567.8-901.234"),
        ] {
            let mut i = input();
            i.nib = nib.to_string();
            i.npwp = Sensitive::new(npwp.to_string());
            let f = fields(&i);
            assert_eq!(f.len(), 1, "{nib} {npwp}: {f:?}");
            assert_eq!(f[0].1, "invalid_format");
        }
    }

    // trace: US-1903 AC1 (isian dipangkas; email HR ternormalisasi)
    #[test]
    fn valid_input_is_trimmed_and_email_normalized() {
        let v = validate(&input()).ok().unwrap_or_else(|| unreachable!());
        assert_eq!(v.legal_name, "PT Uji Sintetis");
        assert_eq!(v.nib, "1234567890123");
        assert_eq!(v.hr_email, "hr@uji.example");
    }

    // trace: US-1903 AC1, coding-standards §5.1 (batas panjang dan karakter kontrol = galat isian)
    #[test]
    fn invalid_fields_are_reported_per_field() {
        let mut i = input();
        i.legal_name = "x".repeat(201);
        i.nib = "12 34".to_string();
        i.documents.clear();
        i.npwp = Sensitive::new(String::new());
        i.office_address = "alamat\u{7}".to_string();
        i.office_phone = "0".repeat(33);
        i.hr_email = Sensitive::new("bukan-email".to_string());
        let Err(CorporateError::Validation(errors)) = validate(&i) else {
            unreachable!("harus galat validasi");
        };
        let mut names: Vec<_> = errors.iter().map(|e| e.field.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "documents.authority_proof",
                "documents.nib",
                "documents.npwp",
                "hr_email",
                "legal_name",
                "nib",
                "npwp",
                "office_address",
                "office_phone"
            ]
        );
    }

    // trace: DD A20 (NPWP Terbatas tidak pernah masuk payload audit), ADR-009 butir 7
    #[test]
    fn audit_policies_admit_no_identifying_field_and_actions_are_codes() {
        for p in [&CLIENT_POLICY, &HR_ACCOUNT_POLICY, &ACTOR_ACCOUNT_POLICY] {
            assert!(p.validate().is_ok());
            for f in [
                "npwp",
                "nib",
                "legal_name",
                "office_address",
                "office_phone",
                "email",
                "hr_email",
            ] {
                assert!(p.fields().iter().all(|r| r.name() != f), "{f}");
            }
        }
        for a in [
            CLIENT_CREATED_ACTION,
            HR_INVITED_ACTION,
            MEMBERSHIP_GRANTED_ACTION,
            CREATE_REJECTED_ACTION,
            NIB_TAKEN_REASON,
            EMAIL_TAKEN_REASON,
            UPLOADED_ACTION,
            "file_too_large",
            "file_type_rejected",
        ] {
            assert!(Code::new(a).is_ok(), "{a}");
        }
    }
}
