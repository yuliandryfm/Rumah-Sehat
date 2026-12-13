//! Dokumen NIB, NPWP, dan bukti kewenangan perusahaan oleh HR (F1-T102, US-1901 AC2, T1; ADR-018, ADR-028
//! butir 1; keputusan user Q8 dan Q9, 2026-11-26).
//!
//! **Alur** (tiga langkah ADR-018): HR yang sudah aktivasi akun (password dan TOTP) dan masuk lewat sesi
//! korporat (1) meminta slot unggah, (2) mengunggah langsung ke object storage, (3) mengonfirmasi dengan jenis
//! dokumen. Tidak ada slot unggah anonim: pendaftaran publik (F1-T101) tidak memuat berkas, dan perusahaan
//! berstatus "Menunggu verifikasi" baru tampil di antrean Verifikator sebagai "siap diverifikasi" setelah ketiga
//! jenis dokumen ada (`verification.rs`). Bukti kewenangan = surat kuasa atau surat penugasan dari direksi
//! berbentuk PDF atau foto yang ditandatangani; sistem tidak memeriksa tanda tangan (tugas Verifikator, Q9).
//!
//! **Isolasi tenant.** Perusahaan selalu dari keanggotaan aktif sesi (`authz::CorporateScope`), tidak pernah dari
//! isi permintaan; tidak ada ID dokumen atau perusahaan di permintaan. Slot unggah milik akun pembuatnya
//! (modul `platform`): slot akun lain dijawab `404` yang sama dengan slot tidak ada (KU-03). Status perusahaan
//! diperiksa dua kali: dari cakupan sesi (cepat) dan ulang di transaksi yang mengunci baris perusahaan, sehingga
//! keputusan Verifikator yang bersamaan (yang mengunci baris yang sama) tidak menyelipkan perubahan dokumen.
//!
//! **Penggantian.** Satu dokumen aktif per jenis (`uqp_corp_client_doc_corporate_client_id_document_kind`):
//! mengonfirmasi jenis yang sudah ada menghapus lunak baris dokumen lama dan `stored_file`-nya (alasan
//! `replaced`, ADR-003) di transaksi yang sama dengan penyisipan yang baru; objek lama dimusnahkan retensi.
//!
//! **Audit** (modul kritis, ADR-005/ADR-009): E-10 `corporate_document_uploaded` (jenis dokumen dan apakah
//! mengganti; tanpa nama berkas, ukuran, isi, atau kunci objek) di transaksi yang sama dengan penulisan; unggahan
//! yang ditolak validasi isi (413/415, termasuk PDF berkonten aktif) tercatat E-10 hasil gagal dengan kode
//! tertutup di transaksi tersendiri. Unduhan HR dicatat E-12 oleh modul `platform` sebelum URL terbit.
//! Penggantian juga mencatat E-16 `corporate_document_soft_deleted` atas dokumen lama (waktu dan kode alasan
//! hapus lunak, ADR-003) di transaksi yang sama; pengajuan ulang yang ditolak aturan (dokumen belum lengkap,
//! sudah diajukan) tercatat E-10 hasil gagal di transaksi tersendiri (F1-T109, KEPUTUSAN-384, KEPUTUSAN-383).
//!
//! **Koreksi data saat Ditolak** (CR-036, KEPUTUSAN-410): satu aksi dengan pengajuan ulang
//! ([`correct_and_resubmit`]); aturan, validasi, dan kebijakan auditnya di `correction.rs`.

use super::api::{
    CompanyProfileView, CorporateDocuments, DocumentStatusView, DocumentsOverviewView,
};
use super::correction::{
    self, CORRECTED_ACTION, CORRECTION_POLICY, CompanyCorrectionInput, ValidatedCorrection,
};
use super::domain::{
    self, DOCUMENT_SLOT_WINDOW, DOCUMENT_SLOTS_PER_WINDOW, DocumentKind, may_manage_documents,
    may_resubmit,
};
use super::error::CorporateError;
use super::repo::{self, NewDocument};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileError, UploadPurpose,
    UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use crate::rate_limit::Verdict;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{CorporateClientStatus, CorporateScope};
use envelope::FieldError;
use foundation::{Clock, FixedClock, Sensitive, Uuid, new_id};
use observability::security;
use sqlx::PgPool;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;

/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: usize = 3;
pub(super) const UPLOADED_ACTION: &str = "corporate_document_uploaded";
const RESUBMITTED_ACTION: &str = "corporate_verification_resubmitted";
const SOFT_DELETED_ACTION: &str = "corporate_document_soft_deleted";
/// Kode alasan E-10 gagal pengajuan ulang (F1-T109, KEPUTUSAN-383).
const RESUBMISSION_INCOMPLETE_REASON: &str = "documents_incomplete";
const NOT_RESUBMITTABLE_REASON: &str = "not_resubmittable";
/// Alasan penghapusan lunak dokumen yang digantikan (kolom `delete_reason`).
const REPLACED_REASON: &str = "replaced";

/// Kebijakan audit objek dokumen perusahaan (daftar izin before/after, ADR-009 butir 7): hanya jenis dokumen
/// dan penanda penggantian. Nama berkas, ukuran, checksum, kunci objek, NIB, dan NPWP tidak terdaftar sehingga
/// pustaka menolak event yang mencoba mencatatnya.
pub(super) static DOCUMENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_client_document",
    &[
        FieldRule::value("document_kind"),
        FieldRule::value("replaced"),
        FieldRule::value("deleted_at"),
        FieldRule::value("delete_reason"),
    ],
);
/// Kebijakan audit objek perusahaan untuk event hasil gagal (tanpa perubahan field).
static CLIENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical("corporate_client", &[]);
/// Kebijakan audit pengajuan ulang (F1-T102b): hanya status dan putaran, sama dengan kebijakan keputusan
/// Verifikator (`verification.rs`). Nama, NIB, NPWP, alamat, dan telepon tidak terdaftar.
static RESUBMISSION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_client",
    &[
        FieldRule::value("status"),
        FieldRule::value("submission_round"),
    ],
);

fn db_error(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan ke log maupun respons (TD-03).
    CorporateError::Database
}

fn audited_error(e: AuditedTxError<CorporateError>) -> CorporateError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    }
}

fn corrupt<T>(v: Option<T>) -> Result<T, CorporateError> {
    v.ok_or(CorporateError::Internal("corrupt_row"))
}

/// IP klien wajib (TD-22, gagal-tertutup): tanpa IP, event audit aksi pengguna tidak dapat ditulis (PRD §7.2).
fn client_ip(scope: &CorporateScope, route: &str) -> Result<IpAddr, CorporateError> {
    scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

/// Konteks audit HR: komponen member area korporat (PRD §7.2, F1-T100).
fn audit_context(scope: &CorporateScope, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    )
}

fn actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
    let principal = scope.principal();
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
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

fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

/// Jenis dokumen dari isi permintaan; di luar daftar = `422` per field.
fn parse_kind(raw: &str) -> Result<DocumentKind, CorporateError> {
    DocumentKind::parse(raw).ok_or_else(|| {
        CorporateError::Validation(vec![FieldError::new(
            "document_kind",
            "invalid_choice",
            "Pilih jenis dokumen: nib, npwp, atau authority_proof",
        )])
    })
}

/// Gerbang cepat dari cakupan sesi: dokumen hanya untuk perusahaan Menunggu verifikasi atau Ditolak.
fn gate(scope: &CorporateScope) -> Result<(), CorporateError> {
    if may_manage_documents(scope.client_status()) {
        Ok(())
    } else {
        Err(CorporateError::DocumentsNotManageable)
    }
}

/// Ringkasan status dan dokumen perusahaan pemanggil (US-1901 AC6: status verifikasi dan alasan penolakan).
pub(super) async fn overview(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
) -> Result<DocumentsOverviewView, CorporateError> {
    gate(scope)?;
    let client_id = scope.corporate_client_id();
    let mut conn = s.pool.acquire().await.map_err(db_error)?;
    read_overview(&mut conn, client_id).await
}

/// Membaca profil, dokumen aktif, dan alasan penolakan perusahaan `client_id` lalu menyusun ringkasan. Dipakai
/// juga di dalam transaksi yang mengunci baris perusahaan (respons konfirmasi dan pengajuan ulang dibangun dari
/// data di dalam transaksi, review T1 F1-T102). Status di luar Menunggu verifikasi/Ditolak = `3112`.
async fn read_overview(
    conn: &mut sqlx::PgConnection,
    client_id: Uuid,
) -> Result<DocumentsOverviewView, CorporateError> {
    let profile = repo::client_profile(&mut *conn, client_id)
        .await
        .map_err(db_error)?
        .ok_or(CorporateError::NotFound)?;
    let status = corrupt(CorporateClientStatus::parse(&profile.status))?;
    if !may_manage_documents(status) {
        return Err(CorporateError::DocumentsNotManageable);
    }
    let docs = repo::active_documents(&mut *conn, client_id)
        .await
        .map_err(db_error)?;
    let rejection_reason = if status == CorporateClientStatus::Rejected {
        repo::round_decision(&mut *conn, client_id, profile.submission_round)
            .await
            .map_err(db_error)?
            .filter(|d| d.decision == domain::Decision::Rejected.as_str())
            .and_then(|d| d.reason_code)
    } else {
        None
    };
    let submission_round = profile.submission_round;
    Ok(build_overview(
        profile,
        status,
        submission_round,
        &docs,
        rejection_reason,
    ))
}

/// Ringkasan dari data yang sudah dibaca. NPWP dibungkus [`Sensitive`] segera.
fn build_overview(
    profile: repo::ClientProfileRow,
    status: CorporateClientStatus,
    submission_round: i32,
    docs: &[repo::DocumentRow],
    rejection_reason: Option<String>,
) -> DocumentsOverviewView {
    let documents: Vec<DocumentStatusView> = DocumentKind::ALL
        .into_iter()
        .map(|k| {
            let found = docs.iter().find(|d| d.document_kind == k.as_str());
            DocumentStatusView {
                kind: k.as_str(),
                uploaded: found.is_some(),
                uploaded_at: found.map(|d| d.created_at),
            }
        })
        .collect();
    let complete = documents.iter().all(|d| d.uploaded);
    DocumentsOverviewView {
        company: CompanyProfileView {
            legal_name: profile.legal_name,
            nib: profile.nib,
            npwp: Sensitive::new(profile.npwp),
            office_address: profile.office_address,
            office_phone: profile.office_phone,
            submitted_at: profile.submitted_at,
        },
        status: status.as_str(),
        submission_round,
        rejection_reason,
        documents,
        complete,
    }
}

/// Langkah 1: slot unggah untuk akun HR pemanggil. Jenis dan ukuran dinyatakan diperiksa modul `platform`
/// (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB, NFR-SEC-08); kuota per akun per jam dihitung dari `upload_slot`.
pub(super) async fn create_slot(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CorporateError> {
    gate(scope)?;
    let account_id = scope.account_id();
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
        security::rate_limited(Some(account_id), route);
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

async fn discard(s: &CorporateDocuments<'_>, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(s.clock, s.files, u).await.is_err() {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("corporate_document_discard_failed");
            }
        }
        Err(_) => tracing::error!("corporate_document_upload_still_shared"),
    }
}

/// Event E-10 hasil gagal atas perusahaan pemanggil tanpa perubahan field: unggahan yang ditolak isinya (tanpa
/// data berkas) atau pengajuan ulang yang ditolak aturan.
fn rejected_event(
    scope: &CorporateScope,
    context: &AuditContext,
    action: &'static str,
    reason: &'static str,
) -> Result<AuditEvent, CorporateError> {
    let action = Code::new(action).map_err(|_| CorporateError::Internal("audit_action"))?;
    let reason = Code::new(reason).map_err(|_| CorporateError::Internal("audit_reason"))?;
    let client_id = scope.corporate_client_id();
    Ok(AuditEvent::new(
        EventCode::E10,
        action,
        actor(scope)?,
        ObjectRef::with_uuid(&CLIENT_POLICY, client_id),
    )
    .tenant(client_id)
    .outcome(Outcome::failure(reason))
    .context(context))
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

/// Alasan tertutup untuk audit penolakan unggahan; hanya penolakan isi (bukan galat infrastruktur).
fn rejection_reason(e: &FileError) -> Option<&'static str> {
    match e {
        FileError::TooLarge => Some("file_too_large"),
        FileError::UnsupportedType => Some("file_type_rejected"),
        _ => None,
    }
}

/// Langkah 3: memvalidasi berkas yang sudah diunggah, lalu mencatatnya sebagai dokumen aktif `kind`
/// (menggantikan yang lama) bersama E-10 dalam satu transaksi.
pub(super) async fn confirm(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    kind: &str,
    upload_slot_id: Uuid,
) -> Result<DocumentsOverviewView, CorporateError> {
    let kind = parse_kind(kind)?;
    let ip = client_ip(scope, route)?;
    gate(scope)?;
    let context = audit_context(scope, ip);
    let account_id = scope.account_id();
    let client_id = scope.corporate_client_id();

    let upload = match files::validate_upload(
        s.pool,
        s.clock,
        s.files,
        account_id,
        upload_slot_id,
        UploadPurpose::CorporateDocument,
    )
    .await
    {
        Ok(u) => Arc::new(u),
        Err(e) => {
            if let Some(reason) = rejection_reason(&e)
                && let Ok(event) = rejected_event(scope, &context, UPLOADED_ACTION, reason)
            {
                record_failed(s.pool, s.clock, event).await;
            }
            return Err(CorporateError::File(e));
        }
    };

    let tx_upload = Arc::clone(&upload);
    let tx_actor = actor(scope)?;
    let tx_context = context.clone();
    // Jam dibekukan di awal transaksi: future transaksi tidak boleh meminjam `s.clock` (tidak statis).
    let now = s.clock.now();
    let result = in_audited_tx(s.pool, s.clock, move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            // Kunci baris perusahaan: status diperiksa ulang dan unggahan serta keputusan Verifikator
            // (juga mengunci baris ini) berurutan.
            let locked = repo::lock_client(conn, client_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let status = corrupt(CorporateClientStatus::parse(&locked.status))?;
            if !may_manage_documents(status) {
                return Err(CorporateError::DocumentsNotManageable);
            }
            let current = repo::active_documents(&mut *conn, client_id)
                .await
                .map_err(db_error)?;
            let old = current.iter().find(|d| d.document_kind == kind.as_str());
            if let Some(old) = old {
                if !repo::soft_delete_document(
                    conn,
                    old.id,
                    client_id,
                    account_id,
                    REPLACED_REASON,
                    now,
                )
                .await
                .map_err(db_error)?
                {
                    return Err(CorporateError::Internal("document_not_replaced"));
                }
                files::soft_delete_stored_file(
                    conn,
                    clock,
                    old.stored_file_id,
                    account_id,
                    REPLACED_REASON,
                )
                .await
                .map_err(CorporateError::File)?;
            }
            // Wadah retensi berkas: DD §0.7 belum memuat wadah dokumen perusahaan, jadi tanpa wadah (NULL);
            // pemilik berkas = akun HR pengunggah.
            let stored_file_id = files::record_stored_file(conn, clock, &tx_upload, None)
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
                    by: account_id,
                    now,
                },
            )
            .await
            .map_err(db_error)?;
            let mut events = Vec::with_capacity(2);
            if let Some(old) = old {
                // E-16: dokumen lama dihapus lunak (ADR-003); hanya waktu dan kode alasan tertutup.
                let action = Code::new(SOFT_DELETED_ACTION)
                    .map_err(|_| CorporateError::Internal("audit_action"))?;
                events.push(
                    AuditEvent::new(
                        EventCode::E16,
                        action,
                        tx_actor.clone(),
                        ObjectRef::with_uuid(&DOCUMENT_POLICY, old.id),
                    )
                    .tenant(client_id)
                    .outcome(Outcome::success())
                    .context(&tx_context)
                    // Jenis dokumen tidak berubah oleh hapus lunak: sebelum = sesudah (penanda objek, bukan perubahan).
                    .change(FieldChange::new(
                        "document_kind",
                        Some(code_value(kind.as_str())?),
                        Some(code_value(kind.as_str())?),
                    ))
                    .change(FieldChange::new(
                        "deleted_at",
                        None,
                        Some(Value::Timestamp(now)),
                    ))
                    .change(FieldChange::new(
                        "delete_reason",
                        None,
                        Some(code_value(REPLACED_REASON)?),
                    )),
                );
            }
            let action =
                Code::new(UPLOADED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
            let event = AuditEvent::new(
                EventCode::E10,
                action,
                tx_actor,
                ObjectRef::with_uuid(&DOCUMENT_POLICY, document_id),
            )
            .tenant(client_id)
            .outcome(Outcome::success())
            .context(&tx_context)
            .change(FieldChange::new(
                "document_kind",
                None,
                Some(code_value(kind.as_str())?),
            ))
            .change(FieldChange::new(
                "replaced",
                None,
                Some(Value::Bool(old.is_some())),
            ));
            events.push(event);
            // Respons dibangun dari data di dalam transaksi (baris perusahaan masih terkunci), bukan dibaca
            // ulang setelah commit.
            let view = read_overview(&mut *conn, client_id).await?;
            Ok((view, events))
        })
    })
    .await;
    match result {
        Ok(view) => {
            tracing::info!(document_kind = kind.as_str(), "corporate_document_uploaded");
            Ok(view)
        }
        Err(e) => {
            // Transaksi gagal: berkas tervalidasi dibuang (slot dapat dipakai ulang tidak: tombstone/klaim).
            discard(s, upload).await;
            Err(audited_error(e))
        }
    }
}

/// Pengajuan ulang setelah ditolak (US-1902 AC3, F1-T102b, TD-47 a; keputusan user Q14=A): HR perusahaan
/// Ditolak menekan "Ajukan ulang" setelah memperbaiki dokumen. Satu transaksi `in_audited_tx`: kunci baris
/// perusahaan (berurutan dengan unggahan dokumen dan keputusan Verifikator yang mengunci baris yang sama), status
/// diperiksa ulang (`domain::may_resubmit`), ketiga dokumen wajib ada (`3115`, pola Q8), lalu status kembali
/// "Menunggu verifikasi" dengan `submission_round` + 1 dan `submitted_at` baru (`UPDATE ... WHERE status =
/// 'rejected' AND submission_round = $n` wajib mengubah tepat satu baris), bersama E-10
/// `corporate_verification_resubmitted` (status dan putaran; tanpa data perusahaan). Pengajuan ulang ganda (klik
/// dua kali) = yang kedua `3005` tanpa efek. Jalur status mengikuti pola keputusan Verifikator
/// (`verification.rs`: kolom status Master + kunci baris, bukan `status-flow`, karena skema F1-T98 tidak memakai
/// pasangan `_status_event`/`_state`).
///
/// Data perusahaan TIDAK diubah di sini; koreksi data saat Ditolak (CR-036) memakai [`correct_and_resubmit`],
/// yang menjalankan jalur yang sama dengan koreksi di dalam `UPDATE` yang sama.
pub(super) async fn resubmit(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
) -> Result<DocumentsOverviewView, CorporateError> {
    resubmit_with(s, scope, route, None).await
}

/// Koreksi data perusahaan sekaligus pengajuan ulang (CR-036, Q20 = A, KEPUTUSAN-410): jalur [`resubmit`]
/// ditambah validasi isian (422 per field, setelah batas laju dan sebelum database) dan koreksi di `UPDATE`
/// pengajuan ulang yang sama. Lihat `correction.rs`.
pub(super) async fn correct_and_resubmit(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    input: &CompanyCorrectionInput,
) -> Result<DocumentsOverviewView, CorporateError> {
    resubmit_with(s, scope, route, Some(input)).await
}

async fn resubmit_with(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    input: Option<&CompanyCorrectionInput>,
) -> Result<DocumentsOverviewView, CorporateError> {
    let ip = client_ip(scope, route)?;
    // Batas laju per akun HR lebih dulu (KEPUTUSAN-389): percobaan berulang, termasuk yang ditolak aturan dan
    // dicatat E-10 gagal, dibatasi sebelum menyentuh database atau audit. Security log sekali per jendela.
    // Koreksi data (CR-036) memakai anggaran yang sama (KEPUTUSAN-412).
    if let Verdict::Limited { first } = s.resubmission_limit.check(scope.account_id()) {
        if first {
            security::rate_limited(Some(scope.account_id()), route);
        }
        return Err(CorporateError::RateLimited);
    }
    // Validasi isian koreksi: galat masukan (422), tanpa efek dan tanpa event aksi (bukan penolakan aturan).
    let correction = input.map(correction::validate).transpose()?;
    let corrected = correction.is_some();
    // Gerbang cepat dari cakupan sesi: Aktif = 3112 (seperti endpoint dokumen lain), Menunggu = 3005.
    gate(scope)?;
    let context = audit_context(scope, ip);
    if !may_resubmit(scope.client_status()) {
        record_refused_resubmission(s, scope, &context, NOT_RESUBMITTABLE_REASON, corrected).await;
        return Err(CorporateError::NotResubmittable);
    }
    let account_id = scope.account_id();
    let client_id = scope.corporate_client_id();
    let tx_actor = actor(scope)?;
    let tx_context = context.clone();
    let result = in_audited_tx(s.pool, s.clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_client(conn, client_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let from = corrupt(CorporateClientStatus::parse(&locked.status))?;
            if !may_manage_documents(from) {
                return Err(CorporateError::DocumentsNotManageable);
            }
            if !may_resubmit(from) {
                return Err(CorporateError::NotResubmittable);
            }
            let docs = repo::active_documents(&mut *conn, client_id)
                .await
                .map_err(db_error)?;
            let kinds: Vec<&str> = docs.iter().map(|d| d.document_kind.as_str()).collect();
            if !domain::documents_complete(&kinds) {
                return Err(CorporateError::ResubmissionIncomplete);
            }
            // Field yang benar-benar berubah dibandingkan dengan baris yang sudah dikunci (bukan dari klien),
            // beserta nilai sebelum/sesudah sesuai kebijakan objek (KEPUTUSAN-416) dan nilai sebelumnya untuk
            // penanda "Data dikoreksi" Verifikator (CR-040, KEPUTUSAN-442).
            let (changes, previous) = match &correction {
                Some(c) => {
                    let current = repo::client_profile(&mut *conn, client_id)
                        .await
                        .map_err(db_error)?
                        .ok_or(CorporateError::NotFound)?;
                    (c.changes(&current), c.previous(&current))
                }
                None => (Vec::new(), None),
            };
            let repo_correction = correction
                .as_ref()
                .map(ValidatedCorrection::as_repo)
                .unwrap_or_default();
            let changed = repo::resubmit_client(
                conn,
                client_id,
                locked.submission_round,
                account_id,
                &repo_correction,
            )
            .await
            .map_err(db_error)?;
            if changed != 1 {
                // Baris terkunci dan statusnya sudah diperiksa; selisih berarti data tidak konsisten.
                return Err(CorporateError::Internal("status_not_updated"));
            }
            let next_round = locked
                .submission_round
                .checked_add(1)
                .ok_or(CorporateError::Internal("submission_round_overflow"))?;
            if let Some(previous) = &previous {
                // CR-040: catatan koreksi putaran baru, di transaksi yang sama dengan UPDATE dan E-10 (gagal = semua
                // dibatalkan). Hanya bila ada field yang benar-benar berubah.
                repo::insert_correction(
                    conn,
                    new_id(),
                    client_id,
                    next_round,
                    account_id,
                    previous,
                )
                .await
                .map_err(db_error)?;
            }
            let to = CorporateClientStatus::PendingVerification;
            let action = Code::new(RESUBMITTED_ACTION)
                .map_err(|_| CorporateError::Internal("audit_action"))?;
            let mut events = Vec::with_capacity(2);
            if !changes.is_empty() {
                // KEPUTUSAN-411 (diubah KEPUTUSAN-416): before/after nama, NIB (4 digit terakhir), alamat, telepon
                // (teks disaring pustaka audit); NPWP hanya 4 digit terakhir.
                let action = Code::new(CORRECTED_ACTION)
                    .map_err(|_| CorporateError::Internal("audit_action"))?;
                let mut event = AuditEvent::new(
                    EventCode::E10,
                    action,
                    tx_actor.clone(),
                    ObjectRef::with_uuid(&CORRECTION_POLICY, client_id),
                )
                .tenant(client_id)
                .outcome(Outcome::success())
                .context(&tx_context);
                for change in changes {
                    event = event.change(change);
                }
                events.push(event);
            }
            events.push(
                AuditEvent::new(
                    EventCode::E10,
                    action,
                    tx_actor,
                    ObjectRef::with_uuid(&RESUBMISSION_POLICY, client_id),
                )
                .tenant(client_id)
                .outcome(Outcome::success())
                .context(&tx_context)
                .change(FieldChange::new(
                    "status",
                    Some(code_value(from.as_str())?),
                    Some(code_value(to.as_str())?),
                ))
                .change(FieldChange::new(
                    "submission_round",
                    Some(Value::Int(i64::from(locked.submission_round))),
                    Some(Value::Int(i64::from(next_round))),
                )),
            );
            let view = read_overview(&mut *conn, client_id).await?;
            Ok((view, events))
        })
    })
    .await;
    match result {
        Ok(view) => {
            tracing::info!(
                submission_round = view.submission_round,
                corrected = corrected,
                "corporate_verification_resubmitted"
            );
            Ok(view)
        }
        Err(e) => {
            let e = audited_error(e);
            let reason = match e {
                CorporateError::ResubmissionIncomplete => Some(RESUBMISSION_INCOMPLETE_REASON),
                CorporateError::NotResubmittable => Some(NOT_RESUBMITTABLE_REASON),
                _ => None,
            };
            if let Some(reason) = reason {
                record_refused_resubmission(s, scope, &context, reason, corrected).await;
            }
            Err(e)
        }
    }
}

/// Pengajuan ulang yang ditolak aturan (dokumen belum lengkap `3115`, atau sudah diajukan/bukan Ditolak
/// `3005`): E-10 hasil gagal di transaksi tersendiri, dicoba ulang, tanpa mengubah jawaban (coding-standards
/// §4.4 butir 3; F1-T109, KEPUTUSAN-383). Bila permintaan membawa koreksi data (CR-036), aksi koreksi juga
/// tercatat gagal dengan alasan yang sama (KEPUTUSAN-411), tanpa field.
async fn record_refused_resubmission(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    context: &AuditContext,
    reason: &'static str,
    corrected: bool,
) {
    if corrected && let Ok(event) = rejected_event(scope, context, CORRECTED_ACTION, reason) {
        record_failed(s.pool, s.clock, event).await;
    }
    if let Ok(event) = rejected_event(scope, context, RESUBMITTED_ACTION, reason) {
        record_failed(s.pool, s.clock, event).await;
    }
}

/// URL unduh dokumen aktif `kind` milik perusahaan pemanggil (E-12 dulu, modul `platform`). Jenis di luar
/// daftar atau dokumen belum ada = `404` yang sama.
pub(super) async fn download_url(
    s: &CorporateDocuments<'_>,
    scope: &CorporateScope,
    route: &str,
    kind: &str,
) -> Result<DownloadTicket, CorporateError> {
    gate(scope)?;
    let ip = client_ip(scope, route)?;
    let kind = DocumentKind::parse(kind).ok_or(CorporateError::NotFound)?;
    let client_id = scope.corporate_client_id();
    let stored_file_id = repo::document_file(s.pool, client_id, kind.as_str())
        .await
        .map_err(db_error)?
        .ok_or(CorporateError::NotFound)?;
    let context = audit_context(scope, ip);
    files::issue_download_url(
        s.pool,
        s.clock,
        s.files,
        scope.principal(),
        &context,
        DownloadRequest {
            stored_file_id,
            purpose: UploadPurpose::CorporateDocument,
            route,
            access: FileAccess::CorporateHr {
                corporate_client_id: client_id,
            },
        },
    )
    .await
    .map_err(CorporateError::File)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: ADR-005, DD A20 (audit dokumen tidak memuat berkas, NIB, atau NPWP)
    #[test]
    fn audit_policies_admit_no_file_or_company_identifier() {
        assert!(DOCUMENT_POLICY.validate().is_ok());
        assert!(CLIENT_POLICY.validate().is_ok());
        for f in [
            "npwp",
            "nib",
            "legal_name",
            "file_name",
            "size_bytes",
            "sha256",
            "object_key",
            "stored_file_id",
            "mime_type",
        ] {
            assert!(
                DOCUMENT_POLICY.fields().iter().all(|r| r.name() != f),
                "{f}"
            );
        }
        assert!(Code::new(UPLOADED_ACTION).is_ok());
        assert!(Code::new(RESUBMITTED_ACTION).is_ok());
        // F1-T109: E-16 penggantian dan alasan pengajuan ulang yang ditolak berupa kode sah.
        for c in [
            SOFT_DELETED_ACTION,
            REPLACED_REASON,
            RESUBMISSION_INCOMPLETE_REASON,
            NOT_RESUBMITTABLE_REASON,
        ] {
            assert!(Code::new(c).is_ok(), "{c}");
        }
        // Hapus lunak hanya waktu dan kode alasan; pelaku hapus sudah di field aktor.
        for f in ["deleted_at", "delete_reason"] {
            assert!(
                DOCUMENT_POLICY
                    .fields()
                    .iter()
                    .any(|r| r.name() == f && r.kind() == audit::FieldKind::Value),
                "{f}"
            );
        }
        assert!(RESUBMISSION_POLICY.validate().is_ok());
        for f in [
            "npwp",
            "nib",
            "legal_name",
            "office_address",
            "office_phone",
        ] {
            assert!(
                RESUBMISSION_POLICY.fields().iter().all(|r| r.name() != f),
                "{f}"
            );
        }
        for reason in ["file_too_large", "file_type_rejected"] {
            assert!(Code::new(reason).is_ok(), "{reason}");
        }
    }

    #[test]
    fn only_content_rejections_are_audited_as_failed_uploads() {
        assert_eq!(
            rejection_reason(&FileError::TooLarge),
            Some("file_too_large")
        );
        assert_eq!(
            rejection_reason(&FileError::UnsupportedType),
            Some("file_type_rejected")
        );
        for e in [
            FileError::NotFound,
            FileError::StorageUnavailable,
            FileError::Busy,
            FileError::Internal("x"),
            FileError::Validation(vec![]),
        ] {
            assert_eq!(rejection_reason(&e), None, "{e}");
        }
    }

    #[test]
    fn unknown_document_kind_is_a_field_error() {
        for bad in ["", "ktp", "NIB", "authority-proof"] {
            assert!(
                matches!(parse_kind(bad), Err(CorporateError::Validation(_))),
                "{bad}"
            );
        }
        assert!(parse_kind("npwp").is_ok());
    }
}
