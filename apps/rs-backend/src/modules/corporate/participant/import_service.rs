//! Use case impor peserta ke daftar peserta perusahaan oleh HR (CR-051 P5, US-1907 slice 2; T1 impor data peserta dan
//! isolasi tenant ADR-028).
//!
//! **Dua langkah tanpa penyimpanan pratinjau** (usulan adendum ADR-028 butir 6, menunggu persetujuan): (1) pratinjau =
//! berkas CSV diurai dan dicocokkan, hasil per baris dikembalikan bersama sidik pratinjau; TIDAK ada yang disimpan
//! (US-1907 AC1). (2) Konfirmasi = berkas yang sama dikirim ulang bersama sidik itu; server mengurai dan mencocokkan
//! ulang di transaksi konfirmasi, lalu menolak `409` `3132` tanpa efek bila sidiknya berbeda (peserta tersimpan atau
//! keanggotaan grup berubah, atau berkas berbeda). Berkas mentah dan baris pratinjau tidak pernah ditulis ke database,
//! object storage, atau log (AC7); yang disimpan hanya `participant_import_batch` berisi jumlah.
//!
//! **Isolasi tenant** (AC8, AC14): perusahaan selalu dari `CorporateScope`. Grup tujuan diperiksa milik perusahaan dan
//! belum dihapus SEBELUM berkas diurai (grup perusahaan lain = `404` `3001` identik dengan tidak ada, tercatat di
//! security log); di transaksi grup dikunci lagi dengan filter perusahaan. Pencarian peserta tersimpan selalu memfilter
//! perusahaan pemanggil, jadi data perusahaan lain tidak pernah dianggap cocok.
//!
//! **Hasil** (AC2, AC5, KEPUTUSAN-1431/1433): baris sah tanpa padanan = peserta baru; baris yang cocok dengan satu
//! peserta tersimpan tidak membuat peserta baru dan tidak menimpa datanya, tetapi dimasukkan ke grup tujuan bila ada.
//! Semua tulisan dalam satu `audit::in_audited_tx`.
//!
//! **Audit** (AC2, ADR-005, ADR-028 butir 7): E-18 `participant_import_confirmed` atas objek batch berisi jumlah per hasil
//! dan ID grup tujuan, tanpa isi baris; E-18 `corporate_participant_created` per peserta baru (subjek peserta itu, nama
//! field saja, sama dengan tambah satu peserta); E-18 tambah anggota grup dengan jumlah sebelum/sesudah. Pratinjau tidak
//! membuka data tersimpan (hanya ID peserta yang cocok dan nama field yang berbeda), sehingga tanpa E-05.
//!
//! **Kiriman ganda** (KU-05): `participant_import_id` (UUIDv7) dari klien. ID yang sudah dipakai perusahaan yang sama
//! dengan grup dan berkas sama = hasil yang tersimpan (`200`, tanpa efek dan tanpa event); grup atau berkas berbeda
//! `409` `3006`; ID batch milik perusahaan lain `404` `3001` tercatat di security log (AC8).
//!
//! **Batas laju** (TD-589): pratinjau dan konfirmasi berbagi anggaran per akun HR
//! ([`crate::app::CORPORATE_PARTICIPANT_IMPORT_BUDGET`]); lewat = `429` `1006` sebelum grup atau berkas diproses.

use super::domain::ParticipantData;
use super::group_repo;
use super::group_service;
use super::import_domain::{
    self, ImportCounts, ImportPlan, RowPlan, import_limits, import_rules, preview_version,
    request_digest,
};
use super::import_repo::{self as repo, BatchRow};
use super::service::{
    actor, audited, client_ip, context, count_value, created_event, db, invalid, require_active,
};
use crate::modules::corporate::billing::domain::wib_date;
use crate::modules::corporate::error::CorporateError;
use crate::modules::platform::api::FileError as PlatformFileError;
use crate::rate_limit::{RateLimiter, Verdict};
use audit::{
    AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef,
    Outcome, Value, in_audited_tx,
};
use authz::{CorporateScope, corporate_object};
use axum::body::Bytes;
use envelope::FieldError;
use foundation::{Clock, Uuid, new_id};
use observability::security;
use participant_import::{FileError, ParsedUpload};
use sqlx::PgPool;
use std::collections::HashSet;
use std::time::Duration;
use time::{Date, OffsetDateTime};
use tokio::sync::Semaphore;

/// Pola rute (security log).
pub(super) const PREVIEW_ROUTE: &str = "/v1/corporate/participant-import-previews";
pub(super) const CONFIRM_ROUTE: &str = "/v1/corporate/participant-imports";

/// Jenis objek audit batch impor (DD A20 `participant_import_batch`).
const BATCH_OBJECT_TYPE: &str = "participant_import_batch";
const CONFIRMED_ACTION: &str = "participant_import_confirmed";

/// Kebijakan audit batch (daftar izin, ADR-009 butir 7): hanya jumlah dan ID grup tujuan.
static BATCH_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    BATCH_OBJECT_TYPE,
    &[
        FieldRule::value("row_count"),
        FieldRule::value("created_count"),
        FieldRule::value("matched_count"),
        FieldRule::value("added_to_group_count"),
        FieldRule::value("invalid_count"),
        FieldRule::value("duplicate_count"),
        FieldRule::value("participant_group_id"),
    ],
);

/// Pratinjau yang dikembalikan ke HR.
pub(super) struct Preview {
    pub(super) group_id: Option<Uuid>,
    pub(super) version: String,
    pub(super) plan: ImportPlan,
}

/// Hasil konfirmasi (baru atau kiriman ulang).
pub(super) struct Confirmed {
    pub(super) id: Uuid,
    pub(super) group_id: Option<Uuid>,
    pub(super) counts: ImportCounts,
    pub(super) created_at: OffsetDateTime,
}

pub(super) enum ConfirmOutcome {
    New(Confirmed),
    Replayed(Confirmed),
}

/// Batas laju penguraian berkas per akun HR (TD-589): pratinjau dan konfirmasi berbagi satu anggaran karena keduanya
/// mengurai berkas. Diperiksa sebelum grup, database, atau penguraian; security log sekali per jendela.
pub(super) fn check_rate(
    limiter: &RateLimiter<Uuid>,
    scope: &CorporateScope,
    route: &'static str,
) -> Result<(), CorporateError> {
    if let Verdict::Limited { first } = limiter.check(scope.account_id()) {
        if first {
            security::rate_limited(Some(scope.account_id()), route);
        }
        return Err(CorporateError::RateLimited);
    }
    Ok(())
}

/// Galat isian `participant_group_id` (bukan UUID).
fn group_param(raw: Option<&str>) -> Result<Option<Uuid>, FieldError> {
    raw.map(|g| {
        Uuid::parse_str(g).map_err(|_| {
            FieldError::new(
                "participant_group_id",
                "invalid_format",
                "ID grup tidak valid",
            )
        })
    })
    .transpose()
}

/// Galat seluruh berkas (AC3, AC11) tanpa isi: terlalu besar `413`; XLS lama atau XLSX terkunci password (wadah OLE)
/// dan ZIP yang bukan buku kerja XLSX `415`; sisanya `422` per isian `file`.
fn file_error(e: FileError) -> CorporateError {
    let msg: String = match e {
        FileError::TooLarge => return CorporateError::PayloadTooLarge,
        FileError::OleContainer | FileError::XlsxUnsupported => {
            return CorporateError::UnsupportedMediaType;
        }
        FileError::InvalidRules | FileError::NikIndex => {
            return CorporateError::Internal("participant_import_rules");
        }
        FileError::Empty | FileError::NoRows => "Berkas tidak berisi baris peserta".into(),
        FileError::InvalidEncoding => {
            "Berkas harus berupa teks CSV UTF-8 atau Excel .xlsx. Di Excel, simpan sebagai \"CSV UTF-8\" atau \"Buku Kerja Excel\"".into()
        }
        FileError::NulByte => "Berkas bukan teks CSV".into(),
        FileError::Malformed { row } => {
            format!("Berkas rusak di baris {row}: tanda kutip atau akhir baris tidak sah")
        }
        FileError::XlsxMalformed => "Berkas Excel rusak atau tidak dapat dibaca. Simpan ulang sebagai Buku Kerja Excel (.xlsx)".into(),
        FileError::XlsxMacro => "Berkas Excel bermakro tidak diterima. Simpan sebagai Buku Kerja Excel (.xlsx) tanpa makro".into(),
        FileError::ArchiveLimit => "Isi berkas Excel terlalu besar setelah dibuka, atau formatnya terlalu banyak. Salin data peserta ke buku kerja baru (tempel nilai saja), atau simpan sebagai CSV".into(),
        FileError::XmlDtd => "Berkas Excel memuat bagian yang tidak diizinkan. Salin data peserta ke buku kerja baru".into(),
        FileError::CellTooLong { row } => {
            format!("Ada sel lebih dari 1.024 byte di baris {row}")
        }
        FileError::TooManyColumns { row } => {
            format!("Baris {row} berisi lebih dari 32 kolom")
        }
        FileError::TooManyRows => "Berkas berisi lebih dari 2.000 baris peserta. Bagi menjadi beberapa berkas".into(),
        FileError::HeaderNotRecognized => {
            "Baris pertama harus berisi kolom nama, tanggal_lahir, dan email dan/atau nomor_hp. Pakai templat".into()
        }
        FileError::DuplicateHeader(_) => "Ada nama kolom yang tertulis dua kali".into(),
    };
    CorporateError::Validation(vec![FieldError::new("file", e.code(), msg)])
}

/// Penguraian berkas impor yang boleh berjalan bersamaan per proses (TD-143, review keamanan US-1907): puncak memori
/// satu penguraian XLSX dibatasi batas arsip (32 MiB terurai ditambah salinan calamine), jadi dua slot menahan
/// puncak gabungan. Menunggu slot paling lama [`PARSE_QUEUE_WAIT`]; lebih dari itu `503` `9003`.
const PARSE_SLOTS: usize = 2;
const PARSE_QUEUE_WAIT: Duration = Duration::from_secs(5);
/// Batas waktu tunggu hasil penguraian. Thread blocking tidak dapat dihentikan dari luar: bila lewat, permintaan
/// dijawab `503` `9003` dan slot tetap dipegang thread itu sampai selesai, sehingga penguraian yang macet tidak
/// menambah beban baru.
const PARSE_TIMEOUT: Duration = Duration::from_secs(20);
static PARSE_PERMITS: Semaphore = Semaphore::const_new(PARSE_SLOTS);

/// Mengurai berkas CSV atau XLSX di thread blocking dengan slot dan batas waktu (XLSX: dekompresi dan XML sampai batas
/// arsip), supaya runtime async tidak tertahan. Batas memori per penguraian di tingkat OS belum ada (TD-143).
async fn parse_file(bytes: &Bytes, today_wib: Date) -> Result<ParsedUpload, CorporateError> {
    let busy = || CorporateError::File(PlatformFileError::Busy);
    let permit = match tokio::time::timeout(PARSE_QUEUE_WAIT, PARSE_PERMITS.acquire()).await {
        Ok(Ok(p)) => p,
        Ok(Err(_)) => return Err(CorporateError::Internal("participant_import_permit")),
        Err(_) => {
            tracing::warn!("participant_import_queue_timeout");
            return Err(busy());
        }
    };
    let bytes = bytes.clone();
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        participant_import::parse(&bytes, &import_limits(), &import_rules(today_wib))
    });
    match tokio::time::timeout(PARSE_TIMEOUT, task).await {
        Ok(joined) => joined
            .map_err(|_| CorporateError::Internal("participant_import_task"))?
            .map_err(file_error),
        Err(_) => {
            tracing::warn!("participant_import_parse_timeout");
            Err(busy())
        }
    }
}

/// Mengurai berkas dan mencocokkan dengan peserta tersimpan (di luar transaksi; pratinjau).
async fn build(
    pool: &PgPool,
    clock: &dyn Clock,
    client_id: Uuid,
    group_id: Option<Uuid>,
    bytes: &Bytes,
) -> Result<ImportPlan, CorporateError> {
    let parsed = parse_file(bytes, wib_date(clock.now())).await?;
    let keys = import_domain::keys(&parsed);
    let stored = repo::matching(pool, client_id, &keys).await.map_err(db)?;
    let members: HashSet<Uuid> = match group_id {
        Some(g) => {
            let ids: Vec<Uuid> = stored.iter().map(|s| s.id).collect();
            repo::group_members(pool, client_id, g, &ids)
                .await
                .map_err(db)?
                .into_iter()
                .collect()
        }
        None => HashSet::new(),
    };
    Ok(import_domain::plan(
        &parsed,
        &stored,
        &members,
        group_id.is_some(),
    ))
}

/// Grup tujuan harus aktif milik perusahaan pemanggil, sebelum berkas diurai (AC14).
async fn checked_group(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    raw: Option<&str>,
) -> Result<Option<Uuid>, CorporateError> {
    let group_id = group_param(raw).map_err(invalid)?;
    if let Some(g) = group_id {
        group_service::require_active_group(pool, scope, route, g).await?;
    }
    Ok(group_id)
}

/// Hanya pemeriksaan perusahaan Aktif dan grup tujuan (badan permintaan gagal dibaca: grup tetap `404` lebih dulu).
pub(super) async fn check_group_only(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    raw_group_id: Option<&str>,
) -> Result<(), CorporateError> {
    require_active(scope)?;
    checked_group(pool, scope, route, raw_group_id)
        .await
        .map(|_| ())
}

/// Pratinjau impor (US-1907 AC1, AC3-AC6, AC10, AC12, AC14, AC15). Tidak menyimpan apa pun.
pub(super) async fn preview(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    raw_group_id: Option<&str>,
    bytes: &Bytes,
) -> Result<Preview, CorporateError> {
    require_active(scope)?;
    let group_id = checked_group(pool, scope, PREVIEW_ROUTE, raw_group_id).await?;
    let client_id = scope.corporate_client_id();
    let plan = build(pool, clock, client_id, group_id, bytes).await?;
    let version = preview_version(&request_digest(group_id, bytes), &plan);
    Ok(Preview {
        group_id,
        version,
        plan,
    })
}

fn count(n: usize) -> Result<Value, CorporateError> {
    count_value(u64::try_from(n).map_err(|_| CorporateError::Internal("count"))?)
}

fn confirmed_event(
    actor: audit::Actor,
    ctx: &audit::AuditContext,
    client_id: Uuid,
    id: Uuid,
    group_id: Option<Uuid>,
    c: &ImportCounts,
) -> Result<AuditEvent, CorporateError> {
    let action =
        Code::new(CONFIRMED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
    let mut e = AuditEvent::new(
        EventCode::E18,
        action,
        actor,
        ObjectRef::with_uuid(&BATCH_POLICY, id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(ctx);
    for (field, n) in [
        ("row_count", c.rows),
        ("created_count", c.new),
        ("matched_count", c.matched),
        ("added_to_group_count", c.added_to_group),
        ("invalid_count", c.invalid),
        ("duplicate_count", c.duplicate),
    ] {
        e = e.change(FieldChange::new(field, None, Some(count(n)?)));
    }
    if let Some(g) = group_id {
        e = e.change(FieldChange::new(
            "participant_group_id",
            None,
            Some(Value::Uuid(g)),
        ));
    }
    Ok(e)
}

fn counts_of(b: &BatchRow) -> ImportCounts {
    let n = |v: i32| usize::try_from(v).unwrap_or(0);
    ImportCounts {
        rows: n(b.row_count),
        new: n(b.created_count),
        matched: n(b.matched_count),
        added_to_group: n(b.added_to_group_count),
        invalid: n(b.invalid_count),
        duplicate: n(b.duplicate_count),
    }
}

/// Keputusan KU-05 atas ID batch yang sudah ada: hasil tersimpan atau konflik `3006`. Batch perusahaan lain = `404`
/// tercatat lewat `authz::corporate_object` (AC8: batch perusahaan lain tidak dapat dibuka atau dipakai).
async fn replay(
    pool: &PgPool,
    scope: &CorporateScope,
    id: Uuid,
    group_id: Option<Uuid>,
    digest: &[u8; 32],
) -> Result<Option<Confirmed>, CorporateError> {
    let Some(b) = repo::batch_by_id_any_company(pool, id).await.map_err(db)? else {
        return Ok(None);
    };
    let b = corporate_object(scope, CONFIRM_ROUTE, Some(b), |b| b.corporate_client_id)
        .map_err(|_| CorporateError::NotFound)?;
    if b.corporate_participant_group_id == group_id
        && b.request_sha256.as_slice() == digest.as_slice()
    {
        Ok(Some(Confirmed {
            id,
            group_id,
            counts: counts_of(&b),
            created_at: b.created_at,
        }))
    } else {
        Err(CorporateError::IdempotencyConflict)
    }
}

fn import_id(raw: &str) -> Result<Uuid, FieldError> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|u| u.get_version_num() == 7)
        .ok_or_else(|| {
            FieldError::new(
                "participant_import_id",
                "invalid_format",
                "ID impor harus UUIDv7",
            )
        })
}

fn is_constraint(e: &sqlx::Error, name: &str) -> bool {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .is_some_and(|c| c == name)
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .is_some_and(|d| d.kind() == sqlx::error::ErrorKind::UniqueViolation)
}

/// Isian konfirmasi yang sudah dibaca handler.
pub(super) struct ConfirmInput<'a> {
    pub(super) participant_import_id: &'a str,
    pub(super) preview_version: &'a str,
    pub(super) participant_group_id: Option<&'a str>,
}

/// Konfirmasi impor (US-1907 AC2, AC5, AC14): hanya baris sah; peserta baru dibuat dan, bila ada grup tujuan, peserta
/// baru serta peserta tersimpan yang cocok menjadi anggota grup, semuanya di satu transaksi beraudit.
pub(super) async fn confirm(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    input: &ConfirmInput<'_>,
    bytes: &Bytes,
) -> Result<ConfirmOutcome, CorporateError> {
    require_active(scope)?;
    let mut errors = Vec::new();
    let id = import_id(input.participant_import_id)
        .map_err(|e| errors.push(e))
        .ok();
    let version = import_domain::parse_preview_version(input.preview_version);
    if version.is_none() {
        errors.push(FieldError::new(
            "preview_version",
            "invalid_format",
            "Sidik pratinjau tidak valid",
        ));
    }
    let group_param = group_param(input.participant_group_id)
        .map_err(|e| errors.push(e))
        .ok();
    let (Some(id), Some(expected), Some(group_param)) = (id, version, group_param) else {
        return Err(CorporateError::Validation(errors));
    };
    let client_id = scope.corporate_client_id();
    let digest = request_digest(group_param, bytes);
    if let Some(done) = replay(pool, scope, id, group_param, &digest).await? {
        return Ok(ConfirmOutcome::Replayed(done));
    }
    let group_id = checked_group(pool, scope, CONFIRM_ROUTE, input.participant_group_id).await?;
    // Urai di luar transaksi (tanpa I/O); pencocokan diulang di transaksi dengan kunci.
    let parsed = parse_file(bytes, wib_date(clock.now())).await?;
    let keys = import_domain::keys(&parsed);
    let ip = client_ip(scope, CONFIRM_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let group_version = match group_id {
                Some(g) => Some(
                    group_repo::lock_group(&mut *conn, client_id, g)
                        .await
                        .map_err(db)?
                        .ok_or(CorporateError::NotFound)?
                        .1,
                ),
                None => None,
            };
            let stored = repo::lock_matching(&mut *conn, client_id, &keys)
                .await
                .map_err(db)?;
            let members: HashSet<Uuid> = match group_id {
                Some(g) => {
                    let ids: Vec<Uuid> = stored.iter().map(|s| s.id).collect();
                    repo::group_members(&mut *conn, client_id, g, &ids)
                        .await
                        .map_err(db)?
                        .into_iter()
                        .collect()
                }
                None => HashSet::new(),
            };
            let plan = import_domain::plan(&parsed, &stored, &members, group_id.is_some());
            if preview_version(&digest, &plan) != expected {
                return Err(CorporateError::ParticipantImportChanged);
            }
            if !plan.counts.has_effect() {
                return Err(invalid(FieldError::new(
                    "file",
                    "nothing_to_import",
                    "Tidak ada peserta baru atau anggota grup baru di berkas ini",
                )));
            }
            let mut new_ids = Vec::with_capacity(plan.counts.new);
            let mut new_data: Vec<ParticipantData> = Vec::with_capacity(plan.counts.new);
            let mut join: Vec<Uuid> = Vec::new();
            for r in &plan.rows {
                match &r.plan {
                    RowPlan::New(d) => {
                        let pid = new_id();
                        new_ids.push(pid);
                        new_data.push(d.clone());
                        join.push(pid);
                    }
                    RowPlan::Matched {
                        id,
                        already_in_group: false,
                        ..
                    } => join.push(*id),
                    _ => {}
                }
            }
            if !new_ids.is_empty() {
                repo::insert_participants(&mut *conn, client_id, account_id, &new_ids, &new_data)
                    .await
                    .map_err(|e| {
                        // Peserta lain dengan pengenal yang sama tersimpan sesudah pencocokan (penulisan bersamaan).
                        if is_unique_violation(&e) {
                            CorporateError::ParticipantImportChanged
                        } else {
                            CorporateError::Database
                        }
                    })?;
            }
            let mut events: Vec<AuditEvent> = Vec::with_capacity(new_ids.len() + 2);
            if let (Some(g), Some(gv)) = (group_id, group_version) {
                let before = group_repo::member_count(&mut *conn, client_id, g)
                    .await
                    .map_err(db)?;
                let added = group_repo::add_members(&mut *conn, client_id, g, &join, account_id)
                    .await
                    .map_err(db)?;
                if usize::try_from(added).ok() != Some(plan.counts.added_to_group) {
                    // Rencana dihitung dengan kunci grup dan peserta; selisih berarti keadaan tak terduga.
                    return Err(CorporateError::Internal("import_group_count"));
                }
                let after = before.saturating_add(i64::try_from(added).unwrap_or(0));
                events.push(group_service::members_added_event(
                    tx_actor.clone(),
                    &ctx,
                    client_id,
                    g,
                    gv,
                    before,
                    after,
                )?);
            }
            let created_at = repo::insert_batch(
                &mut *conn,
                id,
                client_id,
                account_id,
                group_id,
                &digest,
                &plan.counts,
            )
            .await
            .map_err(|e| {
                if is_constraint(&e, repo::BATCH_PK) {
                    CorporateError::IdempotencyConflict
                } else {
                    CorporateError::Database
                }
            })?;
            for (pid, d) in new_ids.iter().zip(&new_data) {
                events.push(created_event(tx_actor.clone(), &ctx, client_id, *pid, d)?);
            }
            events.insert(
                0,
                confirmed_event(tx_actor, &ctx, client_id, id, group_id, &plan.counts)?,
            );
            Ok((
                Confirmed {
                    id,
                    group_id,
                    counts: plan.counts,
                    created_at,
                },
                events,
            ))
        })
    })
    .await;
    match result {
        Ok(c) => Ok(ConfirmOutcome::New(c)),
        // Kalah bersaing atas ID batch yang sama: transaksi sudah batal; diputuskan seperti kiriman ulang.
        Err(AuditedTxError::Work(CorporateError::IdempotencyConflict)) => {
            match replay(pool, scope, id, group_id, &digest).await? {
                Some(c) => Ok(ConfirmOutcome::Replayed(c)),
                None => Err(CorporateError::Internal("participant_import_id_race")),
            }
        }
        // Kiriman bersamaan dengan ID sama yang menunggu kunci melihat hasil kiriman pertama sebagai "data berubah"
        // (atau bentrok unik peserta); bila batch ID ini sudah tersimpan, jawab seperti kiriman ulang (KU-05).
        Err(AuditedTxError::Work(CorporateError::ParticipantImportChanged)) => {
            match replay(pool, scope, id, group_id, &digest).await? {
                Some(c) => Ok(ConfirmOutcome::Replayed(c)),
                None => Err(CorporateError::ParticipantImportChanged),
            }
        }
        other => audited(other).map(ConfirmOutcome::New),
    }
}
