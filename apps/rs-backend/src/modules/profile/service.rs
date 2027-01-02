//! Use case pengajuan identitas pasien (F1-T60, reference implementation US-106; pola untuk F1-T66).
//!
//! Satu jalur per lapis: handler (F1-T61) → fungsi di sini → `repo` (tabel A2) / `api` modul lain
//! (`platform` untuk berkas) / crate bersama (`authz`, `audit`, `crypto`, `status-flow`). Setiap use case
//! yang mengubah data berjalan di **satu** `audit::in_audited_tx` bersama event-nya (ADR-009 butir 2);
//! panggilan ke pihak luar (object storage, OpenBao Transit, Valkey) dilakukan **sebelum** transaksi dibuka
//! (KEPUTUSAN-125).
//!
//! Pengajuan ([`submit`]), urutan dan alasannya:
//! 1. NIK 16 digit (US-106 AC2) dan IP klien wajib ada (field "Sumber" audit PRD §7.2; tanpa IP tidak ada
//!    event yang dapat ditulis, jadi permintaan ditolak lebih awal: pola gagal-tertutup TD-22).
//! 2. Relasi kepemilikan lewat `authz::care_recipient_access` (KU-03: milik orang lain = 404 identik,
//!    dicatat E-05 gagal karena dokumen identitas data sensitif).
//! 3. Penahanan batas NIK berlapis (US-106 AC4, KEPUTUSAN-192) dibaca dari Valkey; tertahan = pesan umum.
//! 4. Foto divalidasi (modul `platform`, ADR-018) **sebelum** registri diperiksa, karena registri hanya
//!    diperiksa saat pengajuan lengkap (US-106 AC4).
//! 5. UP-40: registri NIK pemilik akun dicocokkan dengan blind index **semua** versi kunci aktif (TD-10).
//!    Bentrok = pengajuan tidak disimpan, status tidak berubah, pesan umum, penghitung batas dinaikkan.
//! 6. DEK wadah `identity_document` dibuat lewat Transit, NIK dienkripsi dengan AAD baris dokumen
//!    (KEPUTUSAN-130).
//! 7. Transaksi teraudit: kunci baris penerima layanan, foto terkunci bila masih menunggu (US-106 AC5),
//!    `stored_file` + `data_key` + `identity_document` + permintaan + transisi `pending` (jalur tulis
//!    ADR-008) + penunjuk permintaan efektif, dan event E-10. Gagal = semuanya batal dan berkas tervalidasi
//!    dibuang.
//!
//! Pembatalan ([`cancel`], US-106 AC5): transisi `pending → cancelled` lewat `status-flow` (keputusan
//! Verifikator yang tersimpan lebih dulu menang; yang kalah dijawab `409` dan dicatat hasil gagal), lalu
//! penunjuk permintaan efektif kembali ke permintaan sebelumnya yang tidak dibatalkan (temuan S-04).

use super::api::{IdentityServices, IdentityStatusView, SubmissionAccepted};
use super::domain::{
    ACCOUNT_REJECTIONS_BEFORE_HOLD, DocumentType, GLOBAL_COUNTER_TTL,
    GLOBAL_REJECTION_ALERT_PER_HOUR, IP_REJECTIONS_LIMIT, IdentityStatus, KTP_UPLOAD_SLOT_WINDOW,
    KTP_UPLOAD_SLOTS_PER_WINDOW, NIK_HOLD, NIK_REJECTION_WINDOW, NIK_REJECTIONS_BEFORE_HOLD,
    TriggerType, VerificationActor, VerificationRules, VerificationStatus, owner_nik_conflict,
};
use super::error::ProfileError;
use super::family_repo;
use super::family_rules;
use super::processing::{
    ProcessingStatus, ProcessingStatusError, processing_status, share_locked_processing_status,
};
use super::repo::{self, EventDetails, IvrStatusStore, RecipientNik, RepoError};
use crate::modules::platform::api::{
    self as files, FileContainer, UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{AccountType, CareRecipientOwner, Principal, Sensitivity, care_recipient_access};
use crypto::{Container, ContainerType, CryptoError, EncryptionContext, Nik, insert_data_key};
use envelope::FieldError;
use foundation::{Clock, Sensitive, Uuid, new_id};
use observability::security;
use sqlx::{PgConnection, PgPool};
use status_flow::TransitionError;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;

/// Kebijakan audit objek permintaan verifikasi (daftar izin before/after, ADR-009 butir 7): status dan
/// alasan berupa kode, NIK hanya 4 digit terakhir (PRD §7.3), jenis dokumen.
pub(super) static IDENTITY_VERIFICATION_REQUEST_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "identity_verification_request",
    &[
        FieldRule::value("status"),
        FieldRule::value("reason_code"),
        FieldRule::last4("nik"),
        FieldRule::value("document_type"),
        FieldRule::value("selfie"),
    ],
);

/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: usize = 3;

fn repo_error(e: RepoError) -> ProfileError {
    match e {
        RepoError::DuplicateNikInAccount => ProfileError::DuplicateNikInAccount,
        RepoError::RegistryConflict => ProfileError::NikUnavailable,
        RepoError::Corrupt => ProfileError::Internal("corrupt_row"),
        RepoError::Database => ProfileError::Database,
    }
}

pub(super) fn crypto_error(e: CryptoError) -> ProfileError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            ProfileError::Database
        }
        _ => ProfileError::Internal("crypto"),
    }
}

pub(super) fn audited_error(e: AuditedTxError<ProfileError>) -> ProfileError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => ProfileError::Internal("audit"),
        AuditedTxError::Database { .. } => ProfileError::Database,
    }
}

pub(super) fn transition_error<E>(e: TransitionError<VerificationStatus, E>) -> ProfileError
where
    E: Into<ProfileError>,
{
    match e {
        TransitionError::NotAllowed { .. } | TransitionError::Contended => {
            ProfileError::TransitionConflict
        }
        TransitionError::ProjectionMismatch => ProfileError::ProjectionMismatch,
        TransitionError::VersionOverflow => ProfileError::Internal("version_overflow"),
        TransitionError::Store(e) => e.into(),
    }
}

impl From<RepoError> for ProfileError {
    fn from(e: RepoError) -> Self {
        repo_error(e)
    }
}

pub(super) fn source_component(t: AccountType) -> SourceComponent {
    match t {
        AccountType::Patient => SourceComponent::PatientApp,
        AccountType::HealthWorker => SourceComponent::PractitionerApp,
        AccountType::RsAdmin => SourceComponent::Backoffice,
        AccountType::PartnerAdmin => SourceComponent::PartnerPortal,
        AccountType::CorporateAdmin => SourceComponent::CorporatePortal,
    }
}

/// Tanggal hari ini menurut WIB (acuan usia, pola US-105 AC1a).
pub(super) fn today_wib(clock: &dyn Clock) -> Result<time::Date, ProfileError> {
    let wib = time::UtcOffset::from_hms(7, 0, 0).map_err(|_| ProfileError::Internal("offset"))?;
    Ok(clock.now().to_offset(wib).date())
}

/// IP klien wajib (TD-22, gagal-tertutup): tanpa IP, event audit aksi pengguna tidak dapat ditulis
/// (PRD §7.2), sehingga permintaan ditolak sebelum ada efek apa pun.
pub(super) fn client_ip(principal: &Principal, route: &str) -> Result<IpAddr, ProfileError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        ProfileError::Internal("client_ip_missing")
    })
}

/// Konteks audit dari pemanggil terotorisasi (field "Sumber" dan ID korelasi PRD §7.2).
pub(super) fn audit_context(principal: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        principal.correlation_id(),
        Source::component(source_component(principal.account_type())).ip(ip),
    )
}

pub(super) fn actor(principal: &Principal) -> Result<Actor, ProfileError> {
    let code = |v: &str| Code::new(v).map_err(|_| ProfileError::Internal("actor"));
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

/// Event atas permintaan verifikasi. `subject` = penerima layanan pemilik dokumen (PRD §7.2).
pub(super) struct RequestEvent<'a> {
    pub(super) code: EventCode,
    pub(super) action: &'static str,
    pub(super) request_id: Uuid,
    pub(super) subject: Uuid,
    pub(super) changes: Vec<FieldChange>,
    pub(super) outcome: Outcome,
    pub(super) context: &'a AuditContext,
}

pub(super) fn request_event(
    principal: &Principal,
    e: RequestEvent<'_>,
) -> Result<AuditEvent, ProfileError> {
    let action = Code::new(e.action).map_err(|_| ProfileError::Internal("audit_action"))?;
    let mut event = AuditEvent::new(
        e.code,
        action,
        actor(principal)?,
        ObjectRef::with_uuid(&IDENTITY_VERIFICATION_REQUEST_POLICY, e.request_id),
    )
    .subject(Subject::care_recipient(e.subject))
    .outcome(e.outcome)
    .context(e.context);
    for c in e.changes {
        event = event.change(c);
    }
    Ok(event)
}

pub(super) fn status_change(
    from: Option<VerificationStatus>,
    to: VerificationStatus,
) -> Result<FieldChange, ProfileError> {
    let v = |s: VerificationStatus| {
        Value::code(s.as_str()).map_err(|_| ProfileError::Internal("audit_value"))
    };
    Ok(FieldChange::new(
        "status",
        from.map(v).transpose()?,
        Some(v(to)?),
    ))
}

/// Menulis event hasil gagal di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah jawaban
/// (coding-standards §4.4 butir 3).
pub(super) async fn record_failed(pool: &PgPool, clock: &dyn Clock, event: AuditEvent) {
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

/// Kepemilikan penerima layanan oleh akun pasien pemanggil (ADR-012 butir 1 dan 4, KU-03).
pub(super) async fn owned_recipient(
    pool: &PgPool,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
    sensitivity: Sensitivity,
) -> Result<authz::OwnedCareRecipient, ProfileError> {
    let owner = repo::care_recipient_owner(pool, care_recipient_id)
        .await
        .map_err(|_| ProfileError::Database)?
        .map(|r| CareRecipientOwner::new(care_recipient_id, r.account_id, r.is_account_owner));
    care_recipient_access(principal, route, care_recipient_id, owner, sensitivity)
        .map_err(|_| ProfileError::NotFound)
}

/// Pagar sisi server "belum terkonfirmasi" (US-101 AC1d, KEPUTUSAN-536): selama `patient.profile_confirmed_at`
/// kosong, aksi yang bergantung pada data diri pendaftaran (pengajuan identitas, unggah foto KTP) ditolak
/// `ProfileNotConfirmed` tanpa efek. Akun tanpa `patient` lolos supaya jawabannya tetap `NotFound` seperti semula.
pub(super) async fn require_profile_confirmed(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<(), ProfileError> {
    match repo::profile_confirmed(pool, account_id)
        .await
        .map_err(|_| ProfileError::Database)?
    {
        Some(false) => Err(ProfileError::ProfileNotConfirmed),
        Some(true) | None => Ok(()),
    }
}

/// Keputusan gerbang status pemrosesan untuk perubahan data (US-1601 AC2, US-1603 AC6; TD-708). Pasien tidak ada lolos
/// supaya jawaban alurnya tetap `NotFound` seperti semula.
fn processing_gate(
    status: Result<Option<ProcessingStatus>, ProcessingStatusError>,
) -> Result<(), ProfileError> {
    match status {
        Ok(Some(ProcessingStatus::Normal) | None) => Ok(()),
        Ok(Some(ProcessingStatus::ConsentWithdrawn)) => Err(ProfileError::ConsentWithdrawn),
        Ok(Some(ProcessingStatus::Restricted)) => Err(ProfileError::ProcessingRestricted),
        Err(ProcessingStatusError::Database) => Err(ProfileError::Database),
        Err(ProcessingStatusError::Corrupt) => {
            Err(ProfileError::Internal("processing_status_corrupt"))
        }
        Err(ProcessingStatusError::NotFound) => Err(ProfileError::NotFound),
    }
}

/// Gerbang status pemrosesan untuk perubahan data pasien (US-1601 AC2: akun "Persetujuan ditarik" hanya dapat melihat
/// riwayat dan status, mengajukan hak subjek data, dan memberi persetujuan kembali; US-1603 AC6: "Pemrosesan dibatasi"
/// berefek sama; TD-708). Pemeriksaan awal tanpa kunci untuk slot foto KTP, pengajuan identitas, dan tambah/ubah
/// anggota keluarga: sesudah validasi dan kepemilikan, sebelum berkas, kunci data, atau kuota dipakai; ditolak tanpa
/// efek. Ubah/konfirmasi data diri, tambah/ubah alamat, dan tambah anggota keluarga memeriksa ulang di transaksi
/// ([`require_processing_allowed_in_tx`]); ubah anggota keluarga dan pengajuan identitas juga
/// ([`lock_processing_allowed_in_tx`], TD-1160/TD-1161). Slot foto KTP hanya diperiksa di sini: slot tidak mengubah data
/// pasien dan berkasnya baru dipakai oleh pengajuan identitas yang digerbang di transaksi (TD-1161). Hapus alamat, hapus
/// anggota keluarga, dan batalkan pengajuan identitas tidak digerbang karena mengurangi data yang diproses.
pub(super) async fn require_processing_allowed(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<(), ProfileError> {
    let Some(patient_id) = repo::patient_id_of_account(pool, account_id)
        .await
        .map_err(|_| ProfileError::Database)?
    else {
        return Ok(());
    };
    let mut conn = pool.acquire().await.map_err(|_| ProfileError::Database)?;
    processing_gate(processing_status(&mut conn, patient_id).await)
}

/// Pemeriksaan ulang [`require_processing_allowed`] di transaksi pemanggil **sesudah** baris `patient` dikunci
/// `FOR UPDATE` (`repo::lock_patient`, `repo::lock_own_profile`). Penarikan, persetujuan kembali, dan pembatasan juga
/// mengunci baris itu (`processing::transition`), sehingga perubahan yang lolos sudah tersimpan sebelum status berubah,
/// atau melihat status sesudahnya.
pub(super) async fn require_processing_allowed_in_tx(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<(), ProfileError> {
    processing_gate(processing_status(conn, patient_id).await)
}

/// Gerbang [`require_processing_allowed`] di transaksi pemanggil untuk alur yang tidak mengunci baris `patient`
/// `FOR UPDATE` (ubah anggota keluarga, pengajuan identitas; TD-1160, TD-1161): baris `patient` akun `account_id`
/// dikunci `FOR SHARE` **sebelum** baris `care_recipient` (urutan kunci pasien → penerima layanan, sama dengan tambah
/// anggota keluarga), sehingga tarik persetujuan/pembatasan yang sedang berjalan selesai lebih dulu dan terlihat di
/// sini, atau menunggu sampai perubahan ini tersimpan. `FOR SHARE` tidak bentrok dengan kunci kunci-asing pemesanan,
/// jadi tidak menambah tunggu atau deadlock dengan transaksi pemesanan yang mengunci `care_recipient` lebih dulu.
/// Akun tanpa pasien lolos (jawaban alurnya tetap `NotFound`).
pub(super) async fn lock_processing_allowed_in_tx(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<(), ProfileError> {
    processing_gate(share_locked_processing_status(conn, account_id).await)
}

// ----------------------------------------------------------------------------------------------------
// Batas NIK berlapis (US-106 AC4, KEPUTUSAN-192) di Valkey: penghitung jendela tetap sejak penolakan
// pertama + kunci penahanan. Nilai NIK tidak pernah menjadi kunci: kunci memakai SHA-256 dari blind index
// versi terbaru.

struct LimitKeys {
    account_count: String,
    account_hold: String,
    nik_count: String,
    nik_hold: String,
    ip_count: String,
}

impl LimitKeys {
    fn new(account_id: Uuid, nik_bidx_current: &[u8], ip: IpAddr) -> Self {
        let nik: String = crypto::sha256(nik_bidx_current)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let account = account_id.hyphenated();
        Self {
            account_count: format!("rs:profile:nik-limit:account:{account}:count"),
            account_hold: format!("rs:profile:nik-limit:account:{account}:hold"),
            nik_count: format!("rs:profile:nik-limit:nik:{nik}:count"),
            nik_hold: format!("rs:profile:nik-limit:nik:{nik}:hold"),
            ip_count: format!("rs:profile:nik-limit:ip:{ip}:count"),
        }
    }
}

fn global_key(clock: &dyn Clock) -> String {
    format!(
        "rs:profile:nik-limit:global:{}",
        clock.now().unix_timestamp().div_euclid(3600)
    )
}

fn as_count(v: Option<&Vec<u8>>) -> i64 {
    v.and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
}

/// Apakah pengajuan NIK tertahan (per akun, per NIK lintas akun, atau per IP). Tertahan bila kunci
/// penahanan ada **atau** penghitung jendela sudah mencapai ambang: kunci penahanan yang gagal ditulis tepat
/// saat ambang tercapai tidak membuka penahanan (gagal-tertutup, review N1 F1-T60). Valkey tidak tersedia =
/// gagal-tertutup (`503`): kontrol anti-enumerasi tidak dilewati diam-diam.
async fn is_held(s: &IdentityServices, keys: &LimitKeys) -> Result<bool, ProfileError> {
    let values = s
        .valkey
        .get_many(&[
            keys.account_hold.as_str(),
            keys.nik_hold.as_str(),
            keys.account_count.as_str(),
            keys.nik_count.as_str(),
            keys.ip_count.as_str(),
        ])
        .await
        .map_err(|_| ProfileError::Database)?;
    let present = |i: usize| values.get(i).is_some_and(Option::is_some);
    let count = |i: usize| as_count(values.get(i).and_then(Option::as_ref));
    let held = present(0)
        || present(1)
        || count(2) >= ACCOUNT_REJECTIONS_BEFORE_HOLD
        || count(3) >= NIK_REJECTIONS_BEFORE_HOLD
        || count(4) >= IP_REJECTIONS_LIMIT;
    Ok(held)
}

/// Mencatat satu penolakan `nik_unavailable`: penahanan dipasang tepat saat ambang tercapai dan dicatat
/// sebagai kejadian keamanan; ambang global memicu peringatan sekali per jam. Galat Valkey hanya dicatat
/// di log (jawaban ke pasien tetap penolakan yang sama).
async fn record_rejection(s: &IdentityServices, account_id: Uuid, keys: &LimitKeys) {
    let v = &s.valkey;
    let mut failed = false;
    match v
        .incr_with_ttl(&keys.account_count, NIK_REJECTION_WINDOW)
        .await
    {
        Ok(n) if n == ACCOUNT_REJECTIONS_BEFORE_HOLD => {
            failed |= v.set(&keys.account_hold, b"1", NIK_HOLD).await.is_err();
            security::identity_submission_held(Some(account_id), "account");
        }
        Ok(_) => {}
        Err(_) => failed = true,
    }
    match v.incr_with_ttl(&keys.nik_count, NIK_REJECTION_WINDOW).await {
        Ok(n) if n == NIK_REJECTIONS_BEFORE_HOLD => {
            failed |= v.set(&keys.nik_hold, b"1", NIK_HOLD).await.is_err();
            security::identity_submission_held(Some(account_id), "identity_number");
        }
        Ok(_) => {}
        Err(_) => failed = true,
    }
    match v.incr_with_ttl(&keys.ip_count, NIK_REJECTION_WINDOW).await {
        Ok(n) if n == IP_REJECTIONS_LIMIT => {
            security::identity_submission_held(Some(account_id), "ip");
        }
        Ok(_) => {}
        Err(_) => failed = true,
    }
    match v
        .incr_with_ttl(&global_key(s.clock.as_ref()), GLOBAL_COUNTER_TTL)
        .await
    {
        Ok(n) if n == GLOBAL_REJECTION_ALERT_PER_HOUR + 1 => {
            security::identity_rejection_surge(n.unsigned_abs());
        }
        Ok(_) => {}
        Err(_) => failed = true,
    }
    if failed {
        tracing::error!("identity_rejection_counter_failed");
    }
}

// ----------------------------------------------------------------------------------------------------

pub(super) async fn discard(s: &IdentityServices, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(s.clock.as_ref(), &s.files, u)
                .await
                .is_err()
            {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("identity_upload_discard_failed");
            }
        }
        Err(_) => tracing::error!("identity_upload_still_shared"),
    }
}

/// Membuang berkas tervalidasi pengajuan (foto dokumen dan swafoto bila ada) saat pengajuan gagal.
async fn discard_files(
    s: &IdentityServices,
    upload: Arc<ValidatedUpload>,
    selfie: Option<Arc<ValidatedUpload>>,
) {
    discard(s, upload).await;
    if let Some(selfie) = selfie {
        discard(s, selfie).await;
    }
}

/// Slot unggah satu pengajuan identitas: foto dokumen (KTP/KK) dan swafoto memegang KTP (KEPUTUSAN-4007, opsional).
pub(super) struct SubmissionFiles {
    /// Slot foto dokumen (US-106 AC3).
    pub(super) document_slot: Uuid,
    /// Slot swafoto memegang KTP; hanya pemilik akun (dokumen KTP).
    pub(super) selfie_slot: Option<Uuid>,
}

fn selfie_field_error(code: &'static str, message: &'static str) -> ProfileError {
    ProfileError::Validation(vec![FieldError::new(
        "selfie_upload_slot_id",
        code,
        message,
    )])
}

/// Aturan swafoto sebelum berkas apa pun disentuh (KEPUTUSAN-4007): hanya untuk pemilik akun (penautan peserta
/// korporat selalu merujuk penerima layanan pemilik akun, ADR-028 butir 2) dan bukan slot yang sama dengan foto KTP.
fn check_selfie_slot(files: &SubmissionFiles, is_account_owner: bool) -> Result<(), ProfileError> {
    let Some(selfie) = files.selfie_slot else {
        return Ok(());
    };
    if !is_account_owner {
        return Err(selfie_field_error(
            "not_allowed",
            "Swafoto dengan KTP hanya untuk pemilik akun",
        ));
    }
    if selfie == files.document_slot {
        return Err(selfie_field_error(
            "same_as_document",
            "Swafoto harus berkas yang berbeda dari foto KTP",
        ));
    }
    Ok(())
}

/// US-106 AC1-AC5: pengajuan NIK + foto KTP (dan swafoto memegang KTP bila ada, KEPUTUSAN-4007) untuk penerima layanan
/// milik pemanggil.
pub(super) async fn submit(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
    nik_input: &str,
    files_in: SubmissionFiles,
) -> Result<SubmissionAccepted, ProfileError> {
    let upload_slot_id = files_in.document_slot;
    let nik = Nik::parse(nik_input).map_err(|_| {
        ProfileError::Validation(vec![FieldError::new(
            "nik",
            "invalid_format",
            "NIK harus 16 digit angka",
        )])
    })?;
    let ip = client_ip(principal, route)?;
    let owned = owned_recipient(
        &s.pool,
        principal,
        route,
        care_recipient_id,
        Sensitivity::Sensitive,
    )
    .await?;
    let account_id = principal.account_id();
    // KEPUTUSAN-4007: sesudah kepemilikan (penerima layanan akun lain tetap 404), sebelum berkas apa pun disentuh.
    check_selfie_slot(&files_in, owned.is_account_owner())?;
    require_profile_confirmed(&s.pool, account_id).await?;
    // TD-708: sesudah kepemilikan (penerima layanan akun lain tetap 404), sebelum berkas dan kunci data dipakai.
    require_processing_allowed(&s.pool, account_id).await?;
    let facts = family_repo::recipient_facts(&s.pool, care_recipient_id)
        .await?
        .ok_or(ProfileError::NotFound)?;
    // AB-02/AB-03: pemilik akun dan anggota keluarga dewasa dengan KTP; anggota keluarga anak dengan Kartu Keluarga.
    // Kelompok usia anggota keluarga ditentukan dari tanggal lahirnya hari ini (US-108 AC6).
    let document_type = if owned.is_account_owner() {
        DocumentType::Ktp
    } else {
        family_rules::age_group(facts.birth_date, today_wib(s.clock.as_ref())?).document_type()
    };
    let purpose = match document_type {
        DocumentType::Ktp => UploadPurpose::KtpPhoto,
        DocumentType::Kk => UploadPurpose::KkPhoto,
    };
    let current = s.blind_index.compute(&nik).map_err(crypto_error)?;
    let keys = LimitKeys::new(account_id, &current.value, ip);
    if is_held(s, &keys).await? {
        security::rate_limited(Some(account_id), route);
        return Err(ProfileError::NikUnavailable);
    }
    let candidates: Vec<(Vec<u8>, i16)> = s
        .blind_index
        .lookup_candidates(&nik)
        .into_iter()
        .map(|b| (b.value.to_vec(), b.key_version))
        .collect();

    let upload = files::validate_upload(
        &s.pool,
        s.clock.as_ref(),
        &s.files,
        account_id,
        upload_slot_id,
        purpose,
    )
    .await
    .map_err(ProfileError::File)?;
    let upload = Arc::new(upload);
    // KEPUTUSAN-4007: swafoto divalidasi dengan aturan foto yang sama (JPG/PNG ≤ 5 MiB, dikode ulang tanpa metadata);
    // gagal = foto KTP yang sudah tervalidasi ikut dibuang.
    let selfie = match files_in.selfie_slot {
        None => None,
        Some(slot) => match files::validate_upload(
            &s.pool,
            s.clock.as_ref(),
            &s.files,
            account_id,
            slot,
            UploadPurpose::KtpSelfie,
        )
        .await
        {
            Ok(v) => Some(Arc::new(v)),
            Err(e) => {
                discard(s, upload).await;
                return Err(ProfileError::File(e));
            }
        },
    };

    if owned.is_account_owner() {
        let holder = match s.pool.acquire().await {
            Ok(mut c) => repo::registry_holder(&mut c, &candidates).await,
            Err(_) => Err(RepoError::Database),
        };
        let holder = match holder {
            Ok(h) => h,
            Err(e) => {
                discard_files(s, upload, selfie).await;
                return Err(repo_error(e));
            }
        };
        if owner_nik_conflict(true, care_recipient_id, holder) {
            discard_files(s, upload, selfie).await;
            record_rejection(s, account_id, &keys).await;
            return Err(ProfileError::NikUnavailable);
        }
    }

    let document_id = new_id();
    let request_id = new_id();
    let (data_key_row, data_key) = match s
        .keyring
        .create_data_key(Container::new(ContainerType::IdentityDocument, document_id))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            discard_files(s, upload, selfie).await;
            return Err(crypto_error(e));
        }
    };
    let nik_enc = match data_key.seal(
        EncryptionContext::IDENTITY_DOCUMENT_NIK,
        document_id,
        nik.expose().as_bytes(),
    ) {
        Ok(c) => c,
        Err(e) => {
            discard_files(s, upload, selfie).await;
            return Err(crypto_error(e));
        }
    };
    let last4 = nik.last4();
    let nik_digits = Sensitive::new(nik.expose().to_string());
    let context = audit_context(principal, ip);
    let event_actor = principal.clone();
    let clock = Arc::clone(&s.clock);
    let work_upload = Arc::clone(&upload);
    let work_selfie = selfie.as_ref().map(Arc::clone);
    let bidx = current;

    let result = in_audited_tx(&s.pool, s.clock.as_ref(), move |conn| {
        Box::pin(async move {
            // TD-1161: gerbang diulang di transaksi (baris patient dikunci bersama sebelum baris penerima layanan);
            // ditolak = berkas unggahan dibuang seperti galat lain di sini.
            lock_processing_allowed_in_tx(conn, account_id).await?;
            let locked = repo::lock_care_recipient(conn, care_recipient_id)
                .await?
                .ok_or(ProfileError::NotFound)?;
            if let Some(latest) = locked.latest_verification_request_id {
                let state = repo::request_state(conn, latest)
                    .await?
                    .ok_or(ProfileError::Internal("dangling_latest_request"))?;
                let shown = IdentityStatus::from_effective(Some(state.status))
                    .ok_or(ProfileError::Internal("cancelled_effective_request"))?;
                if !shown.accepts_new_submission() {
                    return Err(ProfileError::SubmissionLocked);
                }
            }
            // US-108 AC4, AC5: NIK yang sama dengan penerima layanan aktif lain di akun ini (pemilik akun atau anggota
            // keluarga), dicocokkan dengan semua versi kunci blind index; indeks unik menjadi lapis kedua.
            if family_repo::nik_in_account(
                conn,
                facts.patient_id,
                &candidates,
                Some(care_recipient_id),
            )
            .await?
            {
                return Err(ProfileError::DuplicateNikInAccount);
            }
            let file_id = files::record_stored_file(
                conn,
                clock.as_ref(),
                &work_upload,
                Some(FileContainer {
                    container_type: ContainerType::IdentityDocument,
                    container_id: document_id,
                }),
            )
            .await
            .map_err(ProfileError::File)?;
            // KEPUTUSAN-4007: swafoto dicatat di wadah dokumen yang sama dengan foto KTP (retensi dan pemusnahan
            // per wadah mencakup keduanya, ADR-018).
            let selfie_file_id = match &work_selfie {
                None => None,
                Some(selfie) => Some(
                    files::record_stored_file(
                        conn,
                        clock.as_ref(),
                        selfie,
                        Some(FileContainer {
                            container_type: ContainerType::IdentityDocument,
                            container_id: document_id,
                        }),
                    )
                    .await
                    .map_err(ProfileError::File)?,
                ),
            };
            insert_data_key(conn, &data_key_row)
                .await
                .map_err(crypto_error)?;
            repo::insert_identity_document(
                conn,
                &repo::NewIdentityDocument {
                    id: document_id,
                    created_by: account_id,
                    care_recipient_id,
                    document_type,
                    nik_enc: &nik_enc,
                    nik_bidx: &bidx.value,
                    nik_bidx_key_version: bidx.key_version,
                    nik_last4: &last4,
                    data_key_id: data_key_row.id,
                    file_id,
                    selfie_file_id,
                },
            )
            .await?;
            repo::insert_request(
                conn,
                request_id,
                account_id,
                care_recipient_id,
                document_id,
                TriggerType::DocumentSubmitted,
            )
            .await?;
            let step = {
                let mut store = IvrStatusStore {
                    conn: &mut *conn,
                    request_id,
                    details: EventDetails {
                        event_id: new_id(),
                        actor_type: "patient",
                        actor_account_id: account_id,
                        reason_code: None,
                        note_enc: None,
                        note_data_key_id: None,
                        correlation_id: event_actor.correlation_id(),
                    },
                };
                status_flow::transition(
                    &mut store,
                    &VerificationRules::new(
                        VerificationActor::Patient,
                        TriggerType::DocumentSubmitted,
                    ),
                    VerificationStatus::Pending,
                )
                .await
                .map_err(transition_error)?
            };
            repo::set_effective_request(
                conn,
                care_recipient_id,
                Some(request_id),
                Some(RecipientNik {
                    bidx: &bidx.value,
                    key_version: bidx.key_version,
                    last4: &last4,
                }),
                account_id,
            )
            .await?;
            let document_type = Value::code(document_type.as_str())
                .map_err(|_| ProfileError::Internal("audit_value"))?;
            let mut changes = vec![
                status_change(step.from, step.to)?,
                FieldChange::new("nik", None, Some(Value::digits(nik_digits))),
                FieldChange::new("document_type", None, Some(document_type)),
            ];
            if selfie_file_id.is_some() {
                let included =
                    Value::code("included").map_err(|_| ProfileError::Internal("audit_value"))?;
                changes.push(FieldChange::new("selfie", None, Some(included)));
            }
            let event = request_event(
                &event_actor,
                RequestEvent {
                    code: EventCode::E10,
                    action: "identity_document_submitted",
                    request_id,
                    subject: care_recipient_id,
                    changes,
                    outcome: Outcome::success(),
                    context: &context,
                },
            )?;
            Ok((
                SubmissionAccepted {
                    identity_verification_request_id: request_id,
                    identity_document_id: document_id,
                    status: IdentityStatus::Pending.as_str(),
                },
                vec![event],
            ))
        })
    })
    .await;

    match result {
        Ok(accepted) => {
            drop(upload);
            drop(selfie);
            Ok(accepted)
        }
        Err(e) => {
            discard_files(s, upload, selfie).await;
            let e = audited_error(e);
            if matches!(e, ProfileError::ProjectionMismatch) {
                security::status_projection_mismatch("identity_verification_request", request_id);
            }
            Err(e)
        }
    }
}

/// US-106 AC5: pasien membatalkan pengajuan dokumen yang masih menunggu.
pub(super) async fn cancel(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<IdentityStatusView, ProfileError> {
    let ip = client_ip(principal, route)?;
    owned_recipient(
        &s.pool,
        principal,
        route,
        care_recipient_id,
        Sensitivity::NonSensitive,
    )
    .await?;
    let account_id = principal.account_id();
    let context = audit_context(principal, ip);
    let event_actor = principal.clone();
    let failed_context = context.clone();

    let result = in_audited_tx(&s.pool, s.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_care_recipient(conn, care_recipient_id)
                .await?
                .ok_or(ProfileError::NotFound)?;
            let latest = locked
                .latest_verification_request_id
                .ok_or(ProfileError::TransitionConflict)?;
            let state = repo::request_state(conn, latest)
                .await?
                .ok_or(ProfileError::Internal("dangling_latest_request"))?;
            let step = {
                let mut store = IvrStatusStore {
                    conn: &mut *conn,
                    request_id: state.id,
                    details: EventDetails {
                        event_id: new_id(),
                        actor_type: "patient",
                        actor_account_id: account_id,
                        reason_code: None,
                        note_enc: None,
                        note_data_key_id: None,
                        correlation_id: event_actor.correlation_id(),
                    },
                };
                status_flow::transition(
                    &mut store,
                    &VerificationRules::new(VerificationActor::Patient, state.trigger),
                    VerificationStatus::Cancelled,
                )
                .await
                .map_err(transition_error)?
            };
            let previous =
                repo::previous_effective_request(conn, care_recipient_id, state.id).await?;
            repo::set_effective_request(
                conn,
                care_recipient_id,
                previous.as_ref().map(|p| p.request_id),
                previous.as_ref().map(|p| RecipientNik {
                    bidx: &p.nik_bidx,
                    key_version: p.nik_bidx_key_version,
                    last4: &p.nik_last4,
                }),
                account_id,
            )
            .await?;
            let event = request_event(
                &event_actor,
                RequestEvent {
                    code: EventCode::E10,
                    action: "identity_submission_cancelled",
                    request_id: state.id,
                    subject: care_recipient_id,
                    changes: vec![status_change(step.from, step.to)?],
                    outcome: Outcome::success(),
                    context: &context,
                },
            )?;
            Ok(((), vec![event]))
        })
    })
    .await;

    match result {
        Ok(()) => identity_status_unchecked(s, care_recipient_id).await,
        Err(e) => {
            let e = audited_error(e);
            if matches!(e, ProfileError::TransitionConflict) {
                // AB-36: transisi yang kalah dicatat dengan hasil gagal di transaksi tersendiri.
                if let Ok(event) =
                    cancel_conflict_event(principal, care_recipient_id, &failed_context)
                {
                    record_failed(&s.pool, s.clock.as_ref(), event).await;
                }
            }
            Err(e)
        }
    }
}

/// US-106 AC3 (F1-T61): slot unggah foto KTP milik akun pemanggil. Jenis dan ukuran yang dinyatakan
/// diperiksa di sini (`1004`/`1005`); isi berkas diperiksa ulang saat pengajuan (ADR-018). Slot
/// belum terikat ke penerima layanan mana pun; relasi diperiksa saat pengajuan.
///
/// Kuota per akun (review F1-T61 N3) memakai pola penghitung Valkey batas NIK: jendela tetap, dihitung
/// sebelum slot dibuat; terlampaui = `429` dan satu entri security log per jendela. Valkey tidak tersedia =
/// gagal-tertutup (`503`).
pub(super) async fn create_ktp_upload_slot(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, ProfileError> {
    let account_id = principal.account_id();
    require_profile_confirmed(&s.pool, account_id).await?;
    // TD-708: sebelum kuota slot terpakai.
    require_processing_allowed(&s.pool, account_id).await?;
    let key = format!(
        "rs:profile:ktp-upload-slot:account:{}:count",
        account_id.hyphenated()
    );
    let n = s
        .valkey
        .incr_with_ttl(&key, KTP_UPLOAD_SLOT_WINDOW)
        .await
        .map_err(|_| ProfileError::Database)?;
    if n > KTP_UPLOAD_SLOTS_PER_WINDOW {
        if n == KTP_UPLOAD_SLOTS_PER_WINDOW + 1 {
            security::rate_limited(Some(account_id), route);
        }
        return Err(ProfileError::RateLimited);
    }
    files::create_upload_slot(
        &s.pool,
        s.clock.as_ref(),
        &s.files,
        UploadSlotRequest {
            owner_account_id: principal.account_id(),
            purpose: UploadPurpose::KtpPhoto,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(ProfileError::File)
}

/// Status identitas penerima layanan milik pemanggil (AB-05).
pub(super) async fn status(
    s: &IdentityServices,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<IdentityStatusView, ProfileError> {
    owned_recipient(
        &s.pool,
        principal,
        route,
        care_recipient_id,
        Sensitivity::NonSensitive,
    )
    .await?;
    identity_status_unchecked(s, care_recipient_id).await
}

/// Status tanpa pemeriksaan relasi: hanya dipanggil setelah relasi diperiksa di use case yang sama.
async fn identity_status_unchecked(
    s: &IdentityServices,
    care_recipient_id: Uuid,
) -> Result<IdentityStatusView, ProfileError> {
    let row = repo::identity_status(&s.pool, care_recipient_id)
        .await?
        .ok_or(ProfileError::NotFound)?;
    let status = row
        .status
        .as_deref()
        .map(|c| VerificationStatus::parse(c).ok_or(ProfileError::Internal("corrupt_row")))
        .transpose()?;
    let trigger = row
        .trigger_type
        .as_deref()
        .map(|c| TriggerType::parse(c).ok_or(ProfileError::Internal("corrupt_row")))
        .transpose()?;
    let shown = IdentityStatus::from_effective(status)
        .ok_or(ProfileError::Internal("cancelled_effective_request"))?;
    // US-201 AC3a: keterangan penolakan tampil ke pasien (didekripsi hanya bila status Ditolak).
    let rejection_note = match (
        shown,
        row.request_id,
        row.event_id,
        &row.note_enc,
        row.note_data_key_id,
    ) {
        (IdentityStatus::Rejected, Some(request_id), Some(event_id), Some(enc), Some(key_id)) => {
            Some(open_status_note(s, request_id, event_id, key_id, enc).await?)
        }
        _ => None,
    };
    Ok(IdentityStatusView {
        rejection_note,
        status: shown.as_str(),
        identity_verification_request_id: row.request_id,
        rejection_reason: if shown == IdentityStatus::Rejected {
            row.reason_code
        } else {
            None
        },
        nik_last4: row.request_id.and(row.nik_last4),
        submitted_at: row.submitted_at,
        can_submit: shown.accepts_new_submission(),
        can_cancel: shown == IdentityStatus::Pending
            && trigger == Some(TriggerType::DocumentSubmitted),
        selfie_included: row.selfie_included,
    })
}

/// Membuka keterangan riwayat status (DEK wadah `status_note` permintaan, AAD = baris event; F1-T62).
async fn open_status_note(
    s: &IdentityServices,
    request_id: Uuid,
    event_id: Uuid,
    data_key_id: Uuid,
    note_enc: &[u8],
) -> Result<String, ProfileError> {
    let mut conn = s.pool.acquire().await.map_err(|_| ProfileError::Database)?;
    let record = crypto::load_data_key(&mut conn, data_key_id)
        .await
        .map_err(crypto_error)?
        .ok_or(ProfileError::Internal("data_key_missing"))?;
    drop(conn);
    let key = s
        .keyring
        .open_data_key(
            &record,
            Container::new(ContainerType::StatusNote, request_id),
        )
        .await
        .map_err(crypto_error)?;
    let plain = key
        .open(
            EncryptionContext::IDENTITY_VERIFICATION_REQUEST_STATUS_EVENT_NOTE,
            event_id,
            note_enc,
        )
        .map_err(crypto_error)?;
    String::from_utf8(plain.expose().to_vec()).map_err(|_| ProfileError::Internal("note"))
}

/// Objek penerima layanan untuk event hasil gagal yang permintaannya tidak dapat dipastikan (pembatalan
/// yang kalah atau tanpa pengajuan yang menunggu). Tanpa nilai field.
static CARE_RECIPIENT_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical("care_recipient", &[]);

fn cancel_conflict_event(
    principal: &Principal,
    care_recipient_id: Uuid,
    context: &AuditContext,
) -> Result<AuditEvent, ProfileError> {
    let code = |v: &str| Code::new(v).map_err(|_| ProfileError::Internal("audit_action"));
    Ok(AuditEvent::new(
        EventCode::E10,
        code("identity_submission_cancelled")?,
        actor(principal)?,
        ObjectRef::with_uuid(&CARE_RECIPIENT_OBJECT, care_recipient_id),
    )
    .subject(Subject::care_recipient(care_recipient_id))
    .outcome(Outcome::failure(code("transition_conflict")?))
    .context(context))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1601 AC2, US-1603 AC6 (TD-708): hanya status normal yang boleh mengubah data; pasien tidak ada lolos
    // supaya alurnya tetap menjawab 404; galat baca gagal-tertutup.
    #[test]
    fn processing_gate_allows_only_normal_accounts() {
        assert!(processing_gate(Ok(Some(ProcessingStatus::Normal))).is_ok());
        assert!(processing_gate(Ok(None)).is_ok());
        assert!(matches!(
            processing_gate(Ok(Some(ProcessingStatus::ConsentWithdrawn))),
            Err(ProfileError::ConsentWithdrawn)
        ));
        assert!(matches!(
            processing_gate(Ok(Some(ProcessingStatus::Restricted))),
            Err(ProfileError::ProcessingRestricted)
        ));
        assert!(matches!(
            processing_gate(Err(ProcessingStatusError::Database)),
            Err(ProfileError::Database)
        ));
        assert!(matches!(
            processing_gate(Err(ProcessingStatusError::Corrupt)),
            Err(ProfileError::Internal(_))
        ));
    }
}
