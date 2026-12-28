//! Use case sinkron slot rekanan (US-1402 AC1, AC2; ADR-014 butir 4 dan 6): satu pesan = satu transaksi. Baris rekanan
//! dikunci lebih dulu, sehingga pesan rekanan yang sama berurutan dan pemeriksaan kunci idempotensi tidak berbalapan.
//! Kunci sama + hash sama = respons tersimpan dikembalikan tanpa efek kedua; hash berbeda = `3006` tanpa efek.
//! Pesan hasil lab (US-901, [`record_lab_result`]) memakai pola yang sama, ditambah berkas PDF yang divalidasi di luar
//! transaksi (KEPUTUSAN-125) dan dibuang bila transaksi tidak jadi mencatatnya.

use super::domain::{IDEMPOTENCY_TTL, SlotChanges};
use super::error::GatewayError;
use super::repo::{self, NewKey, RepoError};
use crate::modules::catalog::api::{self as catalog, CatalogError, SlotSyncCounts, SlotUpsert};
use crate::modules::corporate::api as corporate;
use crate::modules::lab_result::api as lab;
use crate::modules::ordering::api as ordering;
use crate::modules::platform::api::{self as platform, FileError, FileStorage, UploadPurpose};
use audit::{AuditContext, AuditedTxError, Source, SourceComponent, in_audited_tx};
use authz::PartnerClient;
use crypto::DataKeyring;
use envelope::FieldError;
use foundation::{Clock, Uuid};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Pesan sinkron yang sudah divalidasi.
pub(super) enum SyncMessage {
    /// Perubahan slot (`POST /partner/v1/slot-changes`).
    Changes(SlotChanges),
    /// Snapshot slot satu layanan (`PUT /partner/v1/services/{service_external_id}/slots`).
    Snapshot {
        service_external_id: String,
        slots: Vec<SlotUpsert>,
    },
}

/// Kunci idempotensi dan hash permintaan.
pub(super) struct Idempotency<'a> {
    pub(super) key: &'a str,
    pub(super) request_hash: [u8; 32],
}

fn repo_error(e: RepoError) -> GatewayError {
    match e {
        RepoError::Unavailable => GatewayError::Unavailable,
        RepoError::Database => GatewayError::Internal("integration_gateway_repo"),
    }
}

fn catalog_error(e: CatalogError) -> GatewayError {
    match e {
        CatalogError::Database => GatewayError::Unavailable,
        _ => GatewayError::Internal("partner_slot_sync"),
    }
}

fn tx_error(e: sqlx::Error) -> GatewayError {
    repo_error(repo::map_db(e))
}

/// Menerapkan `message` rekanan `client` sekali untuk kunci idempotensi `idem`. Mengembalikan objek `data` respons
/// (baru, atau yang tersimpan untuk kiriman ulang).
pub(super) async fn sync(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: Idempotency<'_>,
    message: SyncMessage,
) -> Result<Value, GatewayError> {
    let mut tx = pool.begin().await.map_err(tx_error)?;
    let Some(time_zone) = catalog::lock_partner_for_sync(&mut tx, client.scope())
        .await
        .map_err(catalog_error)?
    else {
        // Rekanan dihapus di antara penegakan dan transaksi ini.
        return Err(GatewayError::NotFound);
    };
    let now = clock.now();
    if let Some(stored) = repo::find_key(&mut tx, client.integration_client_id(), idem.key)
        .await
        .map_err(repo_error)?
    {
        if stored.expires_at > now {
            if stored.request_hash.as_slice() != idem.request_hash.as_slice() {
                return Err(GatewayError::IdempotencyConflict);
            }
            if stored.response_status != 200 {
                return Err(GatewayError::Internal("idempotency_stored_status"));
            }
            return Ok(stored.response_body.unwrap_or_else(|| json!({})));
        }
        // Kedaluwarsa (lebih dari 7 hari): kunci boleh dipakai lagi sebagai pesan baru.
        repo::delete_key(&mut tx, stored.id)
            .await
            .map_err(repo_error)?;
    }
    let counts: SlotSyncCounts = match &message {
        SyncMessage::Changes(c) => catalog::apply_slot_changes(
            &mut tx,
            client.scope(),
            &time_zone,
            now,
            &c.upserts,
            &c.removals,
        )
        .await
        .map_err(catalog_error)?,
        SyncMessage::Snapshot {
            service_external_id,
            slots,
        } => catalog::replace_service_slots(
            &mut tx,
            client.scope(),
            &time_zone,
            now,
            service_external_id,
            slots,
        )
        .await
        .map_err(catalog_error)?,
    };
    // TD-1080 butir 2: layanan yang slotnya disimpan tetapi tidak terpetakan ke pilihan layanan Ruang Sehat
    // (KEPUTUSAN-2061) dikembalikan ke rekanan, tidak lagi tersembunyi diam-diam.
    let mut saved_services: Vec<String> = match &message {
        SyncMessage::Changes(c) => c
            .upserts
            .iter()
            .map(|s| s.service_external_id.clone())
            .collect(),
        SyncMessage::Snapshot {
            service_external_id,
            slots,
        } if !slots.is_empty() => vec![service_external_id.clone()],
        SyncMessage::Snapshot { .. } => Vec::new(),
    };
    saved_services.sort_unstable();
    saved_services.dedup();
    let unmapped = catalog::unmapped_slot_services(&mut tx, client.scope(), &saved_services)
        .await
        .map_err(catalog_error)?;
    if !unmapped.is_empty() {
        // Tanpa nilai ID dari pesan rekanan di log; jumlah saja.
        tracing::warn!(
            partner_id = %client.partner_id(),
            unmapped_services = unmapped.len(),
            "partner_slot_unmapped_service"
        );
    }
    let expires_at = now
        .checked_add(IDEMPOTENCY_TTL)
        .ok_or(GatewayError::Internal("idempotency_expiry"))?;
    let synced_at = now
        .format(&Rfc3339)
        .map_err(|_| GatewayError::Internal("synced_at_format"))?;
    let data = json!({
        "upserted_count": counts.upserted,
        "removed_count": counts.removed,
        "synced_at": synced_at,
        "unmapped_service_external_ids": unmapped,
    });
    repo::insert_key(
        &mut tx,
        &NewKey {
            client_id: client.integration_client_id(),
            key: idem.key,
            request_hash: &idem.request_hash,
            created_at: now,
            expires_at,
            response_status: 200,
            response_body: &data,
        },
    )
    .await
    .map_err(repo_error)?;
    tx.commit().await.map_err(tx_error)?;
    Ok(data)
}

/// Kegagalan di dalam transaksi pesan kehadiran: galat sungguhan, kiriman ulang (respons tersimpan), atau pesan tanpa
/// perubahan (transaksi beraudit tidak boleh tanpa event; kunci disimpan di transaksi biasa).
enum AttendanceTxFail {
    Gateway(GatewayError),
    Replay(Value),
    Unchanged(Value),
}

impl From<GatewayError> for AttendanceTxFail {
    fn from(e: GatewayError) -> Self {
        Self::Gateway(e)
    }
}

fn attendance_error(e: corporate::PartnerAttendanceError) -> GatewayError {
    use corporate::PartnerAttendanceError as E;
    match e {
        E::UnknownReferences(indices) => GatewayError::Validation(
            indices
                .into_iter()
                .map(|i| {
                    FieldError::new(
                        format!("records[{i}].participant_ref"),
                        "unknown_participant_ref",
                        "Peserta tidak dikenal untuk rekanan ini",
                    )
                })
                .collect(),
        ),
        E::OrderNotRecordable => GatewayError::AttendanceUnavailable,
        E::BeforeServiceDay => GatewayError::AttendanceBeforeServiceDay,
        E::Unavailable => GatewayError::Unavailable,
        E::Internal(w) => GatewayError::Internal(w),
    }
}

/// Kunci idempotensi `idem` milik klien: `Some(respons)` untuk kiriman ulang yang sah, `Err` untuk isi berbeda; kunci
/// kedaluwarsa dihapus supaya dapat dipakai lagi. Dipanggil setelah baris rekanan dikunci.
async fn check_key(
    conn: &mut PgConnection,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    now: OffsetDateTime,
) -> Result<Option<Value>, GatewayError> {
    let Some(stored) = repo::find_key(conn, client.integration_client_id(), idem.key)
        .await
        .map_err(repo_error)?
    else {
        return Ok(None);
    };
    if stored.expires_at > now {
        if stored.request_hash.as_slice() != idem.request_hash.as_slice() {
            return Err(GatewayError::IdempotencyConflict);
        }
        if stored.response_status != 200 {
            return Err(GatewayError::Internal("idempotency_stored_status"));
        }
        return Ok(Some(stored.response_body.unwrap_or_else(|| json!({}))));
    }
    repo::delete_key(conn, stored.id)
        .await
        .map_err(repo_error)?;
    Ok(None)
}

async fn store_key(
    conn: &mut PgConnection,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    now: OffsetDateTime,
    data: &Value,
) -> Result<(), GatewayError> {
    let expires_at = now
        .checked_add(IDEMPOTENCY_TTL)
        .ok_or(GatewayError::Internal("idempotency_expiry"))?;
    repo::insert_key(
        conn,
        &NewKey {
            client_id: client.integration_client_id(),
            key: idem.key,
            request_hash: &idem.request_hash,
            created_at: now,
            expires_at,
            response_status: 200,
            response_body: data,
        },
    )
    .await
    .map_err(repo_error)
}

async fn lock_partner(conn: &mut PgConnection, client: &PartnerClient) -> Result<(), GatewayError> {
    catalog::lock_partner_for_sync(conn, client.scope())
        .await
        .map_err(catalog_error)?
        // Rekanan dihapus di antara penegakan dan transaksi ini.
        .ok_or(GatewayError::NotFound)
        .map(|_| ())
}

/// Kehadiran peserta pesanan korporat dari klinik pelaksana (US-1917 AC4, KEPUTUSAN-1788): satu transaksi beraudit
/// (E-09 per pesanan dan status) dengan kunci idempotensi; baris rekanan dikunci lebih dulu sehingga pesan rekanan yang
/// sama berurutan. Kiriman ulang = respons tersimpan; pesan tanpa perubahan tetap menyimpan kuncinya.
pub(super) async fn record_attendance(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: Idempotency<'_>,
    records: Vec<corporate::PartnerAttendanceRecord>,
) -> Result<Value, GatewayError> {
    let now = clock.now();
    let received_at = now
        .format(&Rfc3339)
        .map_err(|_| GatewayError::Internal("received_at_format"))?;
    let owned_key = idem.key.to_owned();
    let hash = idem.request_hash;
    let tx_client = client.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let idem = Idempotency {
                key: &owned_key,
                request_hash: hash,
            };
            lock_partner(&mut *conn, &tx_client).await?;
            if let Some(stored) = check_key(&mut *conn, &tx_client, &idem, now).await? {
                return Err(AttendanceTxFail::Replay(stored));
            }
            let (counts, events) = corporate::record_partner_attendance(
                &mut *conn,
                tx_client.partner_id(),
                &records,
                tx_client.correlation_id(),
                tx_client.client_ip(),
                now,
            )
            .await
            .map_err(attendance_error)?;
            let data = json!({
                "recorded_count": counts.recorded,
                "unchanged_count": counts.unchanged,
                "received_at": received_at,
            });
            if events.is_empty() {
                return Err(AttendanceTxFail::Unchanged(data));
            }
            store_key(&mut *conn, &tx_client, &idem, now, &data).await?;
            Ok((data, events))
        })
    })
    .await;
    match result {
        Ok(data) | Err(AuditedTxError::Work(AttendanceTxFail::Replay(data))) => Ok(data),
        Err(AuditedTxError::Work(AttendanceTxFail::Gateway(e))) => Err(e),
        Err(AuditedTxError::Work(AttendanceTxFail::Unchanged(data))) => {
            // Tanpa perubahan: simpan kunci saja (transaksi biasa, berurutan lewat kunci baris rekanan).
            let mut tx = pool.begin().await.map_err(tx_error)?;
            lock_partner(&mut tx, client).await?;
            if let Some(stored) = check_key(&mut tx, client, &idem, now).await? {
                return Ok(stored);
            }
            store_key(&mut tx, client, &idem, now, &data).await?;
            tx.commit().await.map_err(tx_error)?;
            Ok(data)
        }
        Err(AuditedTxError::Audit(_)) => Err(GatewayError::Internal("attendance_audit")),
        Err(AuditedTxError::Database { .. }) => Err(GatewayError::Unavailable),
    }
}

/// Kegagalan di dalam transaksi pesan status pendaftaran: galat tanpa event, kiriman ulang (respons tersimpan), atau
/// status sudah tercatat (transaksi beraudit tidak boleh tanpa event; kunci disimpan di transaksi biasa).
enum RegistrationTxFail {
    Gateway(GatewayError),
    Replay(Value),
    Unchanged(Value),
}

impl From<GatewayError> for RegistrationTxFail {
    fn from(e: GatewayError) -> Self {
        Self::Gateway(e)
    }
}

/// Hasil transaksi beraudit yang di-commit: perubahan (dengan respons) atau penolakan yang dicatat E-09 hasil gagal.
enum RegistrationCommitted {
    Changed(Value),
    Rejected(ordering::PartnerStatusRejection),
}

fn registration_error(e: ordering::PartnerStatusError) -> GatewayError {
    use ordering::PartnerStatusError as E;
    match e {
        E::UnknownCode => GatewayError::Validation(vec![FieldError::new(
            "check_in_code",
            "unknown_check_in_code",
            "Kode check-in tidak dikenal untuk rekanan ini",
        )]),
        E::Unavailable => GatewayError::Unavailable,
        E::Internal(w) => GatewayError::Internal(w),
    }
}

fn registration_data(
    view: &ordering::PartnerRegistrationView,
    changed: bool,
    received_at: &str,
) -> Result<Value, GatewayError> {
    let fmt = |t: OffsetDateTime| {
        t.format(&Rfc3339)
            .map_err(|_| GatewayError::Internal("schedule_format"))
    };
    Ok(json!({
        "order_number": view.order_number,
        "status": view.status,
        "changed": changed,
        "service_external_id": view.service_external_id,
        "slot_external_id": view.slot_external_id,
        "scheduled_start_at": fmt(view.scheduled_start_at)?,
        "scheduled_end_at": fmt(view.scheduled_end_at)?,
        "time_zone": view.time_zone,
        "received_at": received_at,
    }))
}

/// Status pendaftaran klinik/lab dari rekanan pemanggil (US-404 AC1, AC2, AC4; US-1404 AC1, AC2): satu transaksi
/// beraudit dengan kunci idempotensi; baris rekanan dikunci lebih dulu sehingga pesan rekanan yang sama berurutan.
/// Kiriman ulang = respons tersimpan; status sudah tercatat tetap menyimpan kuncinya; penolakan transisi di-commit
/// bersama event E-09 hasil gagal tanpa menyimpan kunci.
pub(super) async fn record_registration_status(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: Idempotency<'_>,
    check_in_code: &str,
    reported: ordering::PartnerReportedStatus,
) -> Result<Value, GatewayError> {
    let now = clock.now();
    let received_at = now
        .format(&Rfc3339)
        .map_err(|_| GatewayError::Internal("received_at_format"))?;
    let owned_key = idem.key.to_owned();
    let hash = idem.request_hash;
    let tx_client = client.clone();
    let code = check_in_code.to_owned();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let idem = Idempotency {
                key: &owned_key,
                request_hash: hash,
            };
            lock_partner(&mut *conn, &tx_client).await?;
            if let Some(stored) = check_key(&mut *conn, &tx_client, &idem, now).await? {
                return Err(RegistrationTxFail::Replay(stored));
            }
            let source = Source::component(SourceComponent::Integration);
            let context = AuditContext::new(
                tx_client.correlation_id(),
                match tx_client.client_ip() {
                    Some(ip) => source.ip(ip),
                    None => source,
                },
            );
            let applied = ordering::apply_partner_status_in_tx(
                &mut *conn,
                tx_client.partner_id(),
                &code,
                reported,
                now,
                tx_client.correlation_id(),
                &context,
            )
            .await
            .map_err(registration_error)?;
            match applied {
                ordering::PartnerStatusResult::Changed { view, event } => {
                    let data = registration_data(&view, true, &received_at)?;
                    store_key(&mut *conn, &tx_client, &idem, now, &data).await?;
                    Ok((RegistrationCommitted::Changed(data), vec![event]))
                }
                ordering::PartnerStatusResult::Unchanged { view } => Err(
                    RegistrationTxFail::Unchanged(registration_data(&view, false, &received_at)?),
                ),
                ordering::PartnerStatusResult::Rejected { rejection, event } => {
                    Ok((RegistrationCommitted::Rejected(rejection), vec![event]))
                }
            }
        })
    })
    .await;
    match result {
        Ok(RegistrationCommitted::Changed(data))
        | Err(AuditedTxError::Work(RegistrationTxFail::Replay(data))) => Ok(data),
        Ok(RegistrationCommitted::Rejected(r)) => Err(match r {
            ordering::PartnerStatusRejection::NotServiceDay => {
                GatewayError::RegistrationNotServiceDay
            }
            ordering::PartnerStatusRejection::NotAllowed => {
                GatewayError::RegistrationStatusNotAllowed
            }
        }),
        Err(AuditedTxError::Work(RegistrationTxFail::Gateway(e))) => Err(e),
        Err(AuditedTxError::Work(RegistrationTxFail::Unchanged(data))) => {
            // Tanpa perubahan: simpan kunci saja (transaksi biasa, berurutan lewat kunci baris rekanan).
            let mut tx = pool.begin().await.map_err(tx_error)?;
            lock_partner(&mut tx, client).await?;
            if let Some(stored) = check_key(&mut tx, client, &idem, now).await? {
                return Ok(stored);
            }
            store_key(&mut tx, client, &idem, now, &data).await?;
            tx.commit().await.map_err(tx_error)?;
            Ok(data)
        }
        Err(AuditedTxError::Audit(_)) => Err(GatewayError::Internal("registration_status_audit")),
        Err(AuditedTxError::Database { .. }) => Err(GatewayError::Unavailable),
    }
}

/// Sasaran pesan hasil lab: pendaftaran lab (`POST /partner/v1/lab-results`) atau peserta pesanan korporat
/// (`POST /partner/v1/corporate-lab-results`, US-1915).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LabMessageTarget {
    LabOrder(String),
    CorporateParticipant(Uuid),
}

/// Pesan hasil lab yang isiannya sudah divalidasi bentuknya.
pub(super) struct LabResultMessage {
    pub(super) target: LabMessageTarget,
    pub(super) external_result_id: String,
    /// Slot PDF; `None` bila hasil hanya berisi nilai terstruktur.
    pub(super) upload_slot_id: Option<Uuid>,
    pub(super) correction_reason: Option<String>,
    /// Nilai terstruktur yang sudah dinormalkan (TD-1100); `None` bila hanya PDF.
    pub(super) tests: Option<Vec<lab::LabTest>>,
}

impl std::fmt::Debug for LabResultMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LabResultMessage")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("correction", &self.correction_reason.is_some())
            .field("tests", &self.tests.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}

/// Dependensi berkas dan kunci untuk pesan hasil lab.
pub(super) struct LabResultDeps<'a> {
    pub(super) storage: &'a FileStorage,
    pub(super) keyring: &'a dyn DataKeyring,
}

/// Kegagalan di dalam transaksi pesan hasil lab: galat tanpa event atau kiriman ulang (respons tersimpan).
enum LabTxFail {
    Gateway(GatewayError),
    Replay(Value),
}

impl From<GatewayError> for LabTxFail {
    fn from(e: GatewayError) -> Self {
        Self::Gateway(e)
    }
}

fn lab_receive_error(e: lab::ReceiveError) -> GatewayError {
    use lab::ReceiveError as E;
    match e {
        E::UnknownOrder => GatewayError::Validation(vec![FieldError::new(
            "order_number",
            "unknown_order",
            "Nomor pesanan tidak dikenal sebagai pendaftaran lab rekanan ini",
        )]),
        E::UnknownParticipant => GatewayError::Validation(vec![FieldError::new(
            "participant_ref",
            "unknown_participant_ref",
            "Peserta tidak dikenal untuk rekanan ini",
        )]),
        E::NotAccepting => GatewayError::LabResultNotAccepted,
        E::CorrectionReasonRequired => GatewayError::Validation(vec![FieldError::new(
            "correction_reason",
            "required_for_correction",
            "Hasil dengan ID ini sudah ada; koreksi wajib menyertakan alasan",
        )]),
        E::NotACorrection => GatewayError::Validation(vec![FieldError::new(
            "correction_reason",
            "not_a_correction",
            "Hasil dengan ID ini belum ada; alasan koreksi hanya untuk koreksi",
        )]),
        E::UploadSlotGone => unknown_upload_slot(),
        E::Unavailable => GatewayError::Unavailable,
        E::Internal(w) => GatewayError::Internal(w),
    }
}

fn unknown_upload_slot() -> GatewayError {
    GatewayError::Validation(vec![FieldError::new(
        "upload_slot_id",
        "unknown_upload_slot",
        "Slot unggah tidak dikenal, sudah dipakai, atau kedaluwarsa",
    )])
}

/// Galat validasi berkas PDF hasil lab (ADR-018 butir 2 dan 6).
pub(super) fn lab_file_error(e: FileError) -> GatewayError {
    match e {
        // Slot rekanan lain, tidak ada, sudah dipakai, atau kedaluwarsa: jawaban sama (ADR-014 butir 3).
        FileError::NotFound => unknown_upload_slot(),
        FileError::TooLarge => GatewayError::PayloadTooLarge,
        FileError::UnsupportedType => GatewayError::UnsupportedMediaType,
        FileError::Validation(v) => GatewayError::Validation(v),
        FileError::StorageUnavailable | FileError::Busy => GatewayError::Unavailable,
        FileError::Internal(w) => GatewayError::Internal(w),
    }
}

/// Kiriman ulang dikenali sebelum berkas disentuh (slot unggah sekali pakai): `Some(respons)` untuk kunci dan isi sama,
/// `Err` untuk isi berbeda. Hanya baca; kunci kedaluwarsa diperlakukan seperti tidak ada (dihapus di transaksi).
async fn peek_key(
    pool: &PgPool,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    now: OffsetDateTime,
) -> Result<Option<Value>, GatewayError> {
    let mut conn = pool.acquire().await.map_err(tx_error)?;
    let Some(stored) = repo::find_key(&mut conn, client.integration_client_id(), idem.key)
        .await
        .map_err(repo_error)?
    else {
        return Ok(None);
    };
    if stored.expires_at <= now {
        return Ok(None);
    }
    if stored.request_hash.as_slice() != idem.request_hash.as_slice() {
        return Err(GatewayError::IdempotencyConflict);
    }
    if stored.response_status != 200 {
        return Err(GatewayError::Internal("idempotency_stored_status"));
    }
    Ok(Some(stored.response_body.unwrap_or_else(|| json!({}))))
}

/// Melepas berkas tervalidasi yang tidak jadi dicatat (TD-1108): dikembalikan ke slot supaya pesan yang sama dapat
/// dikirim ulang dengan slot yang sama. Gagal = berkas dibersihkan pembersih slot (TD-17). Tanpa berkas (hasil hanya
/// nilai terstruktur) = tidak ada yang dilepas.
async fn release_upload(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    upload: Option<Arc<platform::ValidatedUpload>>,
) {
    let Some(upload) = upload else {
        return;
    };
    match Arc::try_unwrap(upload) {
        Ok(upload) => {
            if platform::release_partner_upload(pool, clock, storage, upload)
                .await
                .is_err()
            {
                tracing::warn!("lab_result_upload_release_failed");
            }
        }
        Err(_) => tracing::error!("lab_result_upload_still_shared"),
    }
}

/// Slot tidak dapat divalidasi (`404` dari platform). Slot milik rekanan ini yang masih terbuka (sedang divalidasi atau
/// dicatat permintaan lain, atau klaimnya baru dilepas) = `503` (kirim ulang dengan kunci dan slot yang sama), bukan
/// `422` yang menyuruh rekanan meminta slot baru (TD-1108). Slot yang sudah tertutup diperiksa kuncinya: pesan identik
/// bersamaan yang menang sudah tersimpan = jawaban tersimpan; selain itu (slot dipakai pesan lain, ditolak,
/// kedaluwarsa, tidak ada, atau milik pihak lain) = `422` seperti sebelumnya.
///
/// Urutan "slot dulu, kunci sesudahnya" wajib (TD-2022): pemakaian slot (`consumed_at`) dan kunci idempotensi ditulis
/// di transaksi yang sama, jadi bila slot sudah terlihat tertutup karena pesan yang sama, kuncinya pasti terlihat di
/// pembacaan sesudahnya. Urutan sebaliknya berbalapan: kunci dibaca (belum ada), transaksi pemenang commit, lalu slot
/// dibaca (sudah dipakai) = `422 unknown_upload_slot` untuk pesan yang sebenarnya sudah tersimpan.
async fn slot_unavailable(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    upload_slot_id: Uuid,
) -> Result<Value, GatewayError> {
    if platform::partner_upload_in_validation(pool, clock, client.partner_id(), upload_slot_id)
        .await
        .map_err(lab_file_error)?
    {
        return Err(GatewayError::Unavailable);
    }
    if let Some(stored) = peek_key(pool, client, idem, clock.now()).await? {
        return Ok(stored);
    }
    Err(unknown_upload_slot())
}

/// Pemeriksaan pendaftaran dan versi menolak pesan. Kunci diperiksa lagi lebih dulu (TD-1483: pesan identik
/// bersamaan): pesan pertama bisa tersimpan di antara pemeriksaan kunci awal dan pemeriksaan versi, sehingga yang kalah
/// melihat hasilnya sendiri sebagai "sudah ada" (`422` `correction_reason`). Hasil dan kunci idempotensi ditulis di
/// transaksi yang sama dan pemeriksaan kunci ini berjalan sesudah pemeriksaan versi, jadi bila penolakan disebabkan
/// pesan yang sama, kuncinya pasti sudah terlihat di sini = jawaban tersimpan. Kunci tidak ada = penolakan asli. Galat
/// sementara dan internal tidak diperiksa ulang.
async fn plan_rejected(
    pool: &PgPool,
    clock: &dyn Clock,
    client: &PartnerClient,
    idem: &Idempotency<'_>,
    e: lab::ReceiveError,
) -> Result<Value, GatewayError> {
    use lab::ReceiveError as E;
    if matches!(
        e,
        E::UnknownOrder
            | E::UnknownParticipant
            | E::NotAccepting
            | E::CorrectionReasonRequired
            | E::NotACorrection
    ) && let Some(stored) = peek_key(pool, client, idem, clock.now()).await?
    {
        return Ok(stored);
    }
    Err(lab_receive_error(e))
}

/// Hasil lab berupa PDF dan/atau nilai terstruktur dari sistem lab rekanan (US-901, TD-1100; peserta pesanan korporat
/// US-1915; ADR-014 butir 2-4, ADR-018). Urutan: kiriman ulang dikenali dulu (tanpa menyentuh berkas); pendaftaran dan versi diperiksa
/// (`lab_result`, hanya database); PDF di slot milik rekanan pemanggil, bila dikirim, divalidasi (jenis dari isi,
/// ukuran, konten aktif); kunci wadah disiapkan dan nilai terstruktur dienkripsi (layanan kunci,
/// sesudah slot terbukti dapat dipakai, TD-1108); lalu satu transaksi beraudit (E-06) dengan kunci idempotensi, baris
/// rekanan dikunci lebih dulu. Berkas tervalidasi yang tidak jadi dicatat dilepas kembali ke slotnya, sehingga kiriman
/// ulang dengan kunci dan slot yang sama setelah `503` dapat berhasil (TD-1108).
pub(super) async fn record_lab_result(
    pool: &PgPool,
    clock: &dyn Clock,
    deps: LabResultDeps<'_>,
    client: &PartnerClient,
    idem: Idempotency<'_>,
    msg: LabResultMessage,
) -> Result<Value, GatewayError> {
    let now = clock.now();
    if let Some(stored) = peek_key(pool, client, &idem, now).await? {
        return Ok(stored);
    }
    let target = match &msg.target {
        LabMessageTarget::LabOrder(n) => lab::ResultTarget::LabOrder(n),
        LabMessageTarget::CorporateParticipant(r) => lab::ResultTarget::CorporateParticipant(*r),
    };
    let planned = match lab::plan_partner_result(
        pool,
        lab::PartnerLabResult {
            partner_id: client.partner_id(),
            target,
            external_result_id: &msg.external_result_id,
            correction_reason: msg.correction_reason.as_deref(),
            tests: msg.tests.as_deref(),
        },
    )
    .await
    {
        Ok(planned) => planned,
        Err(e) => return plan_rejected(pool, clock, client, &idem, e).await,
    };
    let upload = match msg.upload_slot_id {
        None => None,
        Some(slot_id) => match platform::validate_partner_upload(
            pool,
            clock,
            deps.storage,
            client.partner_id(),
            slot_id,
            UploadPurpose::LabResultPdf,
        )
        .await
        {
            Ok(upload) => Some(Arc::new(upload)),
            Err(FileError::NotFound) => {
                return slot_unavailable(pool, clock, client, &idem, slot_id).await;
            }
            Err(e) => return Err(lab_file_error(e)),
        },
    };
    let prepared = match lab::seal_partner_result(deps.keyring, planned).await {
        Ok(p) => p,
        Err(e) => {
            release_upload(pool, clock, deps.storage, upload).await;
            return Err(lab_receive_error(e));
        }
    };
    let received_at = match now.format(&Rfc3339) {
        Ok(v) => v,
        Err(_) => {
            release_upload(pool, clock, deps.storage, upload).await;
            return Err(GatewayError::Internal("received_at_format"));
        }
    };
    let tx_upload = upload.as_ref().map(Arc::clone);
    let owned_key = idem.key.to_owned();
    let hash = idem.request_hash;
    let tx_client = client.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let idem = Idempotency {
                key: &owned_key,
                request_hash: hash,
            };
            lock_partner(&mut *conn, &tx_client).await?;
            if let Some(stored) = check_key(&mut *conn, &tx_client, &idem, now).await? {
                return Err(LabTxFail::Replay(stored));
            }
            let source = Source::component(SourceComponent::Integration);
            let context = AuditContext::new(
                tx_client.correlation_id(),
                match tx_client.client_ip() {
                    Some(ip) => source.ip(ip),
                    None => source,
                },
            );
            let (recorded, event) = lab::record_partner_result_in_tx(
                &mut *conn,
                &prepared,
                tx_upload.as_deref(),
                &context,
                now,
            )
            .await
            .map_err(lab_receive_error)?;
            let data = match &recorded.target {
                lab::RecordedTarget::LabOrder(order_number) => json!({
                    "order_number": order_number,
                    "external_result_id": recorded.external_result_id,
                    "version": recorded.version,
                    "received_at": received_at,
                }),
                lab::RecordedTarget::CorporateParticipant(participant_ref) => json!({
                    "participant_ref": participant_ref.hyphenated().to_string(),
                    "external_result_id": recorded.external_result_id,
                    "version": recorded.version,
                    "received_at": received_at,
                }),
            };
            store_key(&mut *conn, &tx_client, &idem, now, &data).await?;
            Ok((data, vec![event]))
        })
    })
    .await;
    let outcome = match result {
        Ok(data) => return Ok(data),
        Err(AuditedTxError::Work(LabTxFail::Replay(data))) => Ok(data),
        Err(AuditedTxError::Work(LabTxFail::Gateway(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(GatewayError::Internal("lab_result_audit")),
        Err(AuditedTxError::Database { .. }) => Err(GatewayError::Unavailable),
    };
    // Transaksi batal (atau kiriman ulang bersamaan): berkas tervalidasi tidak dicatat dan dilepas kembali ke slotnya.
    release_upload(pool, clock, deps.storage, upload).await;
    outcome
}
