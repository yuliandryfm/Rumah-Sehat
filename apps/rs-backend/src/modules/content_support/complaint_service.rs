//! Use case tiket keluhan: sisi pasien (US-1103, `/patient/v1`) dan sisi Layanan Pelanggan (US-1104,
//! `/backoffice/v1`). Aturan inti:
//!
//! - **Isolasi data (ADR-012 butir 1, KU-03)**: pasien hanya mengakses tiket milik akunnya. Tiket yang tidak
//!   ada dan tiket milik pasien lain memakai query yang sama dan dijawab `NotFound` (404) yang tidak dapat
//!   dibedakan. Sisi Layanan Pelanggan dijaga kebijakan rute `Policy::rs_admin(&[CustomerService])` (default
//!   deny, Super Admin tidak otomatis berhak) dan diperiksa ulang di sini.
//! - **Enkripsi (ADR-013, KEPUTUSAN-43)**: teks pesan dienkripsi dengan DEK wadah `complaint_ticket` (satu per
//!   tiket), AAD = ID baris pesan. Panggilan ke OpenBao Transit (membuat atau membuka DEK) dilakukan **sebelum**
//!   transaksi dibuka (KEPUTUSAN-125). DEK yang sudah dimusnahkan (crypto-shredding) membuat isi tampil kosong.
//! - **Jalur tulis status (ADR-008 butir 2-3)**: setiap perubahan status lewat `status_flow::transition` di dalam
//!   transaksi yang mengunci proyeksi tiket (`FOR UPDATE`), sehingga balasan, perubahan status, dan penerusan
//!   atas tiket yang sama berjalan berurutan.
//! - **Waktu dari `Clock` (KEPUTUSAN-131, KEPUTUSAN-562)**: semua `created_at` dan `updated_at` diisi dari jam
//!   server yang disuntikkan, bukan `now()` database, sehingga jendela 7 hari pembukaan kembali (US-1104 AC3)
//!   dapat diuji dengan jam tetap. Waktu penutupan = `complaint_ticket_state.updated_at` saat status `closed`.
//! - **Tanpa data klinis ke rekanan (US-1104 AC2, KEPUTUSAN-53)**: pesan pasien tidak pernah ditandai untuk
//!   rekanan (CHECK database); penerusan hanya membawa catatan yang ditulis Layanan Pelanggan.
//! - **Log tanpa data pribadi**: tidak ada log berisi teks pesan, ID pasien, atau nomor tiket; galat hanya
//!   mencatat nama bagian.
//!
//! PRD menyatakan US-1103/US-1104 tanpa aksi sensitif (audit: tidak ada), sehingga tidak ada event audit
//! (TD-95 mencatat pertanyaan E-05 untuk pembacaan isi oleh staf).
//!
//! Lampiran foto (US-1103 AC1) ikut pesan pasien: divalidasi sebelum transaksi dan dicatat di transaksi pesan
//! (`complaint_attachment`). Pemeriksaan murah (kepemilikan, jendela 7 hari, kuota) dijalankan lebih dulu supaya
//! permintaan yang pasti ditolak tidak memakai slot foto pasien.

use super::api::ComplaintLimits;
use super::complaint_attachment::{discard_photos, record_photos, validate_photos};
use super::complaint_domain::{
    Actor, Category, ComplaintRules, TICKET_NUMBER_ATTEMPTS, TicketStatus, may_reopen,
    normalize_body, ticket_number,
};
use super::complaint_repo::{
    self as repo, AttachmentRow, ComplaintStatusStore, EventDetails, MessageRow, NewMessage,
    NewTicket, QueuePosition, RepoError, TicketHeader,
};
use super::error::ContentError;
use crate::modules::notification::api as notification;
use crate::modules::ordering::api::{self as ordering, OrderingError, PatientOrderRef};
use crate::modules::platform::api::{FileStorage, ValidatedUpload};
use crate::modules::profile::api::{self as profile, ProfileError};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectPolicy,
    ObjectRef, Outcome, Source, SourceComponent, Subject, in_audited_tx,
};
use authz::{AccountType, AdminSubRole, Principal};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, DataKeyring, EncryptionContext, fill_random,
    insert_data_key, load_data_key,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use status_flow::TransitionError;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use std::time::Duration;
use time::OffsetDateTime;
use valkey::Valkey;

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Ketergantungan satu pemanggilan use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) keyring: &'a dyn DataKeyring,
    pub(super) files: &'a FileStorage,
    pub(super) valkey: &'a Valkey,
    pub(super) limits: ComplaintLimits,
    pub(super) partner_forwarding: bool,
}

/// Jendela penghitung batas harian (jendela tetap, dimulai pada penambahan pertama).
const LIMIT_WINDOW: Duration = Duration::from_secs(86_400);

/// Penghitung harian per pasien di Valkey (pola batas NIK, `incr_with_ttl`), GAGAL-TERTUTUP: Valkey tidak
/// tersedia = `503`, bukan dilewati. Nilai melewati `limit` = `429`. Kunci hanya memuat jenis dan ID pasien
/// (UUID), tanpa teks atau nomor tiket. Log hanya nama peristiwa.
async fn count_within(
    ctx: &Ctx<'_>,
    kind: &str,
    patient_id: Uuid,
    limit: i64,
) -> Result<(), ContentError> {
    let key = format!("complaint:{kind}:{}", patient_id.hyphenated());
    let n = ctx
        .valkey
        .incr_with_ttl(&key, LIMIT_WINDOW)
        .await
        .map_err(|_| ContentError::Unavailable)?;
    if n > limit {
        tracing::warn!(kind, "complaint_rate_limited");
        return Err(ContentError::RateLimited);
    }
    Ok(())
}

/// Pra-periksa murah kuota harian: membaca penghitung TANPA menaikkannya, supaya pasien yang kuotanya sudah habis
/// ditolak sebelum memanggil OpenBao Transit (membuka DEK). Penghitungan sebenarnya tetap di [`count_within`]
/// setelah jendela 7 hari dan batas pesan lolos. Gagal-tertutup: Valkey tidak tersedia = `503`.
async fn peek_within(
    ctx: &Ctx<'_>,
    kind: &str,
    patient_id: Uuid,
    limit: i64,
) -> Result<(), ContentError> {
    let key = format!("complaint:{kind}:{}", patient_id.hyphenated());
    let raw = ctx
        .valkey
        .get(&key)
        .await
        .map_err(|_| ContentError::Unavailable)?;
    let used = raw
        .as_deref()
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|t| t.trim().parse::<i64>().ok())
        .unwrap_or(0);
    if used >= limit {
        tracing::warn!(kind, "complaint_rate_limited");
        return Err(ContentError::RateLimited);
    }
    Ok(())
}

/// Batas pesan per tiket (teknis) untuk satu sisi, dibaca setelah proyeksi dikunci. Sisi pasien dan sisi staf
/// dihitung terpisah (tiket yang dipenuhi pasien tetap dapat dibalas dan diteruskan staf).
async fn ensure_room(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    ticket_id: Uuid,
    patient_side: bool,
) -> Result<(), ContentError> {
    if repo::message_count(conn, ticket_id, patient_side).await? >= ctx.limits.messages_per_ticket {
        return Err(ContentError::RateLimited);
    }
    Ok(())
}

/// Objek tiket pada event akses (tanpa nilai field: E-05 hanya mencatat akses, bukan isi pesan).
static COMPLAINT_ACCESS: ObjectPolicy = ObjectPolicy::non_clinical("complaint_ticket", &[]);

const OPENED_ACTION: &str = "complaint_ticket_opened";
const DENIED_ACTION: &str = "complaint_ticket_open_denied";
const FAILED_AUDIT_ATTEMPTS: usize = 3;

/// Subjek data tiket = penerima layanan pemilik akun milik pasien pengaju (PRD §7.2: subjek adalah orang;
/// `subject_kind` hanya `care_recipient`/`rme_patient`). Tanpa pemilik = galat internal (gagal-tertutup).
pub(super) async fn owner_subject(
    ctx: &Ctx<'_>,
    patient_id: Uuid,
) -> Result<Subject, ContentError> {
    let owner = profile::owner_care_recipient_of_patient(ctx.pool, patient_id)
        .await
        .map_err(|_| ContentError::Unavailable)?
        .ok_or(ContentError::Internal("audit_subject_missing"))?;
    Ok(Subject::care_recipient(owner))
}

/// Event E-05 atas satu tiket: pelaku, ID tiket, ID subjek data, sumber (komponen dan IP); tanpa teks pesan.
fn access_event(
    principal: &Principal,
    ip: IpAddr,
    ticket_id: Uuid,
    subject: Subject,
    action: &str,
    outcome: Outcome,
) -> Result<AuditEvent, ContentError> {
    let code = |v: &str| Code::new(v).map_err(|_| ContentError::Internal("audit_code"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    let actor = AuditActor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    );
    let component = match principal.account_type() {
        AccountType::Patient => SourceComponent::PatientApp,
        AccountType::HealthWorker => SourceComponent::PractitionerApp,
        AccountType::RsAdmin => SourceComponent::Backoffice,
        AccountType::PartnerAdmin => SourceComponent::PartnerPortal,
        AccountType::CorporateAdmin => SourceComponent::CorporatePortal,
    };
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(component).ip(ip),
    );
    Ok(AuditEvent::new(
        EventCode::E05,
        code(action)?,
        actor,
        ObjectRef::with_uuid(&COMPLAINT_ACCESS, ticket_id),
    )
    .subject(subject)
    .outcome(outcome)
    .context(&context))
}

async fn write_event(ctx: &Ctx<'_>, event: AuditEvent) -> Result<(), ContentError> {
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => ContentError::Internal("audit"),
        AuditedTxError::Database { .. } => ContentError::Unavailable,
    })
}

/// KEPUTUSAN-580 (menyelesaikan TD-95): staf membuka isi tiket = E-05 berhasil yang SUDAH di-commit ke outbox sebelum
/// isi pesan didekripsi (pola `document_photo_url`): gagal mencatat = tanpa data. IP klien wajib (fail-closed).
async fn audit_staff_open(
    ctx: &Ctx<'_>,
    principal: &Principal,
    header: &TicketHeader,
) -> Result<(), ContentError> {
    let ip = principal
        .client_ip()
        .ok_or(ContentError::Internal("client_ip_missing"))?;
    let subject = owner_subject(ctx, header.patient_id).await?;
    let event = access_event(
        principal,
        ip,
        header.id,
        subject,
        OPENED_ACTION,
        Outcome::success(),
    )?;
    write_event(ctx, event).await
}

/// Tiket milik pasien pemanggil. Bila bukan miliknya, jawaban `NotFound` identik untuk tiket tidak ada dan tiket
/// pasien lain (KU-03); khusus tiket pasien lain yang benar-benar ada dicatat E-05 hasil gagal (`access_denied`)
/// atas subjek pemiliknya, tanpa mengubah jawaban.
pub(super) async fn owned_or_audit(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    patient_id: Uuid,
) -> Result<TicketHeader, ContentError> {
    if let Some(h) = repo::owned_ticket(ctx.pool, ticket_id, patient_id).await? {
        return Ok(h);
    }
    if audit_foreign_attempt(ctx, principal, ticket_id)
        .await
        .is_err()
    {
        // Jawaban tetap 404; hanya kegagalan mencatat yang dilaporkan di log (tanpa ID).
        tracing::error!("complaint_denied_access_audit_not_written");
    }
    Err(ContentError::NotFound)
}

async fn audit_foreign_attempt(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
) -> Result<(), ContentError> {
    let Some(foreign) = repo::any_ticket(ctx.pool, ticket_id).await? else {
        return Ok(());
    };
    let ip = principal
        .client_ip()
        .ok_or(ContentError::Internal("client_ip_missing"))?;
    let subject = owner_subject(ctx, foreign.patient_id).await?;
    let reason = Code::new("access_denied").map_err(|_| ContentError::Internal("audit_code"))?;
    let event = access_event(
        principal,
        ip,
        ticket_id,
        subject,
        DENIED_ACTION,
        Outcome::failure(reason),
    )?;
    let mut last = Ok(());
    for _ in 0..FAILED_AUDIT_ATTEMPTS {
        last = write_event(ctx, event.clone()).await;
        if last.is_ok() {
            break;
        }
    }
    last
}

/// Cursor antrean staf: `<mikrodetik unix>.<UUID>` dari baris terakhir halaman (nilai, bukan baca ulang ID).
fn queue_cursor(h: &TicketHeader) -> String {
    format!(
        "{}.{}",
        h.status_since.unix_timestamp_nanos() / 1000,
        h.id.hyphenated()
    )
}

fn parse_queue_cursor(raw: &str) -> Result<QueuePosition, ContentError> {
    let bad = || {
        validation(FieldError::new(
            "cursor",
            "invalid_format",
            "Cursor tidak valid",
        ))
    };
    let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
    let micros: i128 = micros.parse().map_err(|_| bad())?;
    let nanos = micros.checked_mul(1000).ok_or_else(bad)?;
    let at = OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| bad())?;
    let id = Uuid::parse_str(id).map_err(|_| bad())?;
    Ok((at, id))
}

fn id_cursor(h: &TicketHeader) -> String {
    h.id.hyphenated().to_string()
}

fn repo_error(e: RepoError) -> ContentError {
    match e {
        RepoError::Unavailable => ContentError::Unavailable,
        RepoError::AlreadyForwarded => ContentError::StatusConflict,
        RepoError::NumberTaken => ContentError::Internal("ticket_number_conflict"),
        RepoError::Corrupt => ContentError::Internal("corrupt_row"),
        RepoError::Database => ContentError::Internal("database"),
    }
}

fn crypto_error(e: CryptoError) -> ContentError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            ContentError::Unavailable
        }
        _ => ContentError::Internal("crypto"),
    }
}

fn transition_error(e: TransitionError<TicketStatus, RepoError>) -> ContentError {
    match e {
        TransitionError::NotAllowed { .. } | TransitionError::Contended => {
            ContentError::StatusConflict
        }
        TransitionError::ProjectionMismatch => ContentError::Internal("projection_mismatch"),
        TransitionError::VersionOverflow => ContentError::Internal("version_overflow"),
        TransitionError::Store(e) => repo_error(e),
    }
}

impl From<RepoError> for ContentError {
    fn from(e: RepoError) -> Self {
        repo_error(e)
    }
}

fn validation(field: FieldError) -> ContentError {
    ContentError::Validation(vec![field])
}

/// Pasien: akun berjenis pasien (kebijakan rute sudah menjamin; diperiksa ulang sebagai lapis kedua). Hasilnya
/// ID akun dan ID pasien milik akun itu (dari modul profile; tabel `patient` bukan milik modul ini). Akun
/// tanpa data pasien = `NotFound`.
pub(super) async fn require_patient(
    ctx: &Ctx<'_>,
    p: &Principal,
) -> Result<(Uuid, Uuid), ContentError> {
    if p.account_type() != AccountType::Patient {
        return Err(ContentError::NotFound);
    }
    let patient_id = profile::patient_id_of_account(ctx.pool, p.account_id())
        .await
        .map_err(|e| match e {
            ProfileError::Database => ContentError::Unavailable,
            _ => ContentError::Internal("patient_lookup"),
        })?
        .ok_or(ContentError::NotFound)?;
    Ok((p.account_id(), patient_id))
}

/// Layanan Pelanggan: admin Ruang Sehat bersub-peran Layanan Pelanggan (Super Admin tidak otomatis berhak).
pub(super) fn require_staff(p: &Principal) -> Result<Uuid, ContentError> {
    if p.account_type() == AccountType::RsAdmin && p.has_sub_role(AdminSubRole::CustomerService) {
        Ok(p.account_id())
    } else {
        Err(ContentError::NotFound)
    }
}

fn page_size(limit: Option<i64>) -> Result<i64, ContentError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(validation(FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        ))),
    }
}

fn paginate(
    mut rows: Vec<TicketHeader>,
    limit: i64,
    cursor_of: fn(&TicketHeader) -> String,
) -> Result<(Vec<TicketHeader>, Meta), ContentError> {
    let keep = usize::try_from(limit).map_err(|_| ContentError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(cursor_of)
    } else {
        None
    };
    Ok((
        rows,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Ringkasan satu tiket (daftar pasien dan antrean Layanan Pelanggan). Tanpa teks dan tanpa data pasien.
#[derive(Debug, Clone)]
pub(super) struct TicketSummary {
    pub(super) id: Uuid,
    pub(super) ticket_number: String,
    pub(super) category: Category,
    pub(super) status: TicketStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) status_since: OffsetDateTime,
}

fn summary(h: &TicketHeader) -> Result<TicketSummary, ContentError> {
    Ok(TicketSummary {
        id: h.id,
        ticket_number: h.ticket_number.clone(),
        category: Category::parse(&h.category).ok_or(ContentError::Internal("corrupt_row"))?,
        status: TicketStatus::parse(&h.status).ok_or(ContentError::Internal("corrupt_row"))?,
        created_at: h.created_at,
        status_since: h.status_since,
    })
}

fn summaries(
    rows: Vec<TicketHeader>,
    limit: i64,
    cursor_of: fn(&TicketHeader) -> String,
) -> Result<(Vec<TicketSummary>, Meta), ContentError> {
    let (rows, meta) = paginate(rows, limit, cursor_of)?;
    let items = rows.iter().map(summary).collect::<Result<Vec<_>, _>>()?;
    Ok((items, meta))
}

/// Satu pesan untuk tampilan. `body` kosong bila DEK tiket sudah dimusnahkan. `Debug` manual: isi pesan (dapat
/// memuat data kesehatan) tidak pernah tercetak.
#[derive(Clone)]
pub(super) struct MessageView {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) author_type: &'static str,
    pub(super) visible_to_partner: bool,
    pub(super) body: Option<String>,
    /// ID lampiran foto pesan ini (US-1103 AC1), urut waktu.
    pub(super) attachments: Vec<Uuid>,
}

impl fmt::Debug for MessageView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageView")
            .field("id", &self.id)
            .field("author_type", &self.author_type)
            .field("body", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

/// DEK wadah tiket (`None` bila sudah dimusnahkan). Dipanggil sebelum transaksi (KEPUTUSAN-125).
async fn open_ticket_key(
    ctx: &Ctx<'_>,
    ticket_id: Uuid,
    data_key_id: Uuid,
) -> Result<Option<DataKey>, ContentError> {
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let record = load_data_key(&mut conn, data_key_id)
        .await
        .map_err(crypto_error)?
        .ok_or(ContentError::Internal("data_key_missing"))?;
    drop(conn);
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(None);
    }
    let key = ctx
        .keyring
        .open_data_key(
            &record,
            Container::new(ContainerType::ComplaintTicket, ticket_id),
        )
        .await
        .map_err(crypto_error)?;
    Ok(Some(key))
}

fn author_label(raw: &str) -> Result<&'static str, ContentError> {
    match raw {
        "patient" => Ok("patient"),
        "rs_admin" => Ok("rs_admin"),
        "partner_response_record" => Ok("partner_response_record"),
        _ => Err(ContentError::Internal("corrupt_row")),
    }
}

fn open_messages(
    key: Option<&DataKey>,
    rows: Vec<MessageRow>,
    attachments: &[AttachmentRow],
) -> Result<Vec<MessageView>, ContentError> {
    rows.into_iter()
        .map(|m| {
            let body = match key {
                None => None,
                Some(k) => {
                    let plain = k
                        .open(
                            EncryptionContext::COMPLAINT_TICKET_MESSAGE_BODY,
                            m.id,
                            &m.body_enc,
                        )
                        .map_err(crypto_error)?;
                    Some(
                        String::from_utf8(plain.expose().to_vec())
                            .map_err(|_| ContentError::Internal("body_utf8"))?,
                    )
                }
            };
            Ok(MessageView {
                id: m.id,
                created_at: m.created_at,
                author_type: author_label(&m.author_type)?,
                visible_to_partner: m.visible_to_partner,
                body,
                attachments: attachments
                    .iter()
                    .filter(|a| a.message_id == m.id)
                    .map(|a| a.id)
                    .collect(),
            })
        })
        .collect()
}

/// Mengenkripsi teks pesan baru; DEK harus masih ada (tiket yang DEK-nya dimusnahkan tidak menerima pesan).
fn seal_body(key: Option<&DataKey>, message_id: Uuid, body: &str) -> Result<Vec<u8>, ContentError> {
    let key = key.ok_or(ContentError::StatusConflict)?;
    key.seal(
        EncryptionContext::COMPLAINT_TICKET_MESSAGE_BODY,
        message_id,
        body.as_bytes(),
    )
    .map_err(crypto_error)
}

async fn transition(
    conn: &mut PgConnection,
    ticket_id: Uuid,
    actor: Actor,
    actor_account_id: Uuid,
    correlation_id: CorrelationId,
    at: OffsetDateTime,
    to: TicketStatus,
) -> Result<(), ContentError> {
    let mut store = ComplaintStatusStore {
        conn,
        ticket_id,
        details: EventDetails {
            event_id: new_id(),
            actor,
            actor_account_id,
            correlation_id,
            at,
        },
    };
    status_flow::transition(&mut store, &ComplaintRules::new(actor), to)
        .await
        .map_err(transition_error)?;
    Ok(())
}

async fn begin(ctx: &Ctx<'_>) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ContentError> {
    ctx.pool
        .begin()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))
}

async fn commit(tx: sqlx::Transaction<'static, sqlx::Postgres>) -> Result<(), ContentError> {
    tx.commit().await.map_err(|e| repo_error(repo::map_db(e)))
}

fn status_of(raw: &str) -> Result<TicketStatus, ContentError> {
    TicketStatus::parse(raw).ok_or(ContentError::Internal("corrupt_row"))
}

// ----- sisi pasien (US-1103) -----

/// Tiket yang baru dibuat.
#[derive(Debug, Clone)]
pub(super) struct TicketCreated {
    pub(super) id: Uuid,
    pub(super) ticket_number: String,
    pub(super) status: TicketStatus,
    pub(super) created_at: OffsetDateTime,
    /// ID lampiran foto pesan pertama (urut masukan).
    pub(super) photo_ids: Vec<Uuid>,
}

/// US-1103 AC1: pasien mengajukan tiket (kategori + deskripsi, pesanan terkait dan lampiran foto opsional); status
/// "Baru" dan nomor tiket tampil. Tiket hanya dapat dibuat untuk akun pemanggil sendiri (`patient_id` diturunkan dari akun, bukan
/// dari masukan). Foto divalidasi setelah batas penggunaan lolos; bila langkah sesudahnya gagal, foto dibuang.
pub(super) async fn create_ticket(
    ctx: &Ctx<'_>,
    principal: &Principal,
    category: Category,
    body: &str,
    patient_order: Option<Uuid>,
    photo_slots: &[Uuid],
) -> Result<TicketCreated, ContentError> {
    let (account_id, patient_id) = require_patient(ctx, principal).await?;
    let body = normalize_body("body", body).map_err(validation)?;
    // Pesanan terkait (opsional) wajib milik pasien pemanggil; tidak ada dan milik pasien lain = 404 yang sama (KU-03),
    // diperiksa sebelum kuota dan foto supaya permintaan yang pasti ditolak tidak memakai keduanya.
    if let Some(order_id) = patient_order {
        related_order(ctx, patient_id, order_id)
            .await?
            .ok_or(ContentError::NotFound)?;
    }
    // Batas penggunaan (KEPUTUSAN-568): tiket terbuka dari database, lalu penghitung harian di Valkey (gagal-tertutup).
    if repo::open_ticket_count(ctx.pool, patient_id).await? >= ctx.limits.open_tickets {
        return Err(ContentError::RateLimited);
    }
    if photo_slots.is_empty() {
        count_within(ctx, "ticket", patient_id, ctx.limits.tickets_per_day).await?;
        let new = TicketInput {
            account_id,
            patient_id,
            category,
            patient_order,
        };
        return create_ticket_with(ctx, principal, &new, &body, &[]).await;
    }
    // Pra-periksa kuota tanpa menaikkannya, supaya slot foto tidak terpakai untuk tiket yang pasti ditolak.
    peek_within(ctx, "ticket", patient_id, ctx.limits.tickets_per_day).await?;
    let photos = validate_photos(ctx, account_id, photo_slots).await?;
    let result = match count_within(ctx, "ticket", patient_id, ctx.limits.tickets_per_day).await {
        Ok(()) => {
            let new = TicketInput {
                account_id,
                patient_id,
                category,
                patient_order,
            };
            create_ticket_with(ctx, principal, &new, &body, &photos).await
        }
        Err(e) => Err(e),
    };
    if result.is_err() {
        discard_photos(ctx, photos).await;
    }
    result
}

/// Isian tiket yang sudah diperiksa (pasien dari akun pemanggil, pesanan terkait milik pasien itu).
struct TicketInput {
    account_id: Uuid,
    patient_id: Uuid,
    category: Category,
    patient_order: Option<Uuid>,
}

/// Pesanan `order_id` milik pasien `patient_id` lewat `ordering::api` (modul ini tidak membaca tabel pesanan).
async fn related_order(
    ctx: &Ctx<'_>,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<PatientOrderRef>, ContentError> {
    ordering::patient_order_ref(ctx.pool, patient_id, order_id)
        .await
        .map_err(|e| match e {
            OrderingError::Database => ContentError::Unavailable,
            _ => ContentError::Internal("related_order"),
        })
}

/// Pesanan terkait tiket untuk tampilan detail. Rujukan yang tersimpan selalu milik pemilik tiket (diperiksa saat
/// dibuat, kedua baris immutable), jadi tidak ditemukan = galat internal, bukan disembunyikan.
async fn header_order(
    ctx: &Ctx<'_>,
    header: &TicketHeader,
) -> Result<Option<PatientOrderRef>, ContentError> {
    match header.patient_order_id {
        None => Ok(None),
        Some(order_id) => related_order(ctx, header.patient_id, order_id)
            .await?
            .ok_or(ContentError::Internal("related_order_missing"))
            .map(Some),
    }
}

async fn create_ticket_with(
    ctx: &Ctx<'_>,
    principal: &Principal,
    input: &TicketInput,
    body: &str,
    photos: &[ValidatedUpload],
) -> Result<TicketCreated, ContentError> {
    let TicketInput {
        account_id,
        patient_id,
        category,
        patient_order,
    } = *input;
    let ticket_id = new_id();
    let message_id = new_id();
    let (key_row, key) = ctx
        .keyring
        .create_data_key(Container::new(ContainerType::ComplaintTicket, ticket_id))
        .await
        .map_err(crypto_error)?;
    let body_enc = seal_body(Some(&key), message_id, body)?;
    let now = ctx.clock.now();
    let correlation_id = principal.correlation_id();

    for _ in 0..TICKET_NUMBER_ATTEMPTS {
        let mut random = [0u8; 6];
        fill_random(&mut random).map_err(crypto_error)?;
        let number = ticket_number(now, random);
        let mut tx = begin(ctx).await?;
        insert_data_key(&mut tx, &key_row)
            .await
            .map_err(crypto_error)?;
        let inserted = repo::insert_ticket(
            &mut tx,
            &NewTicket {
                id: ticket_id,
                created_at: now,
                created_by: account_id,
                ticket_number: &number,
                patient_id,
                category: category.as_str(),
                data_key_id: key.id(),
                patient_order_id: patient_order,
            },
        )
        .await;
        match inserted {
            Ok(()) => {}
            // Nomor bentrok: transaksi dibuang, bangkitkan ulang (skema fisik §8).
            Err(RepoError::NumberTaken) => continue,
            Err(e) => return Err(repo_error(e)),
        }
        repo::insert_message(
            &mut tx,
            &NewMessage {
                id: message_id,
                created_at: now,
                ticket_id,
                author_type: "patient",
                author_account_id: account_id,
                body_enc: &body_enc,
                visible_to_partner: false,
                data_key_id: key.id(),
            },
        )
        .await?;
        let photo_ids =
            record_photos(&mut tx, ctx, account_id, ticket_id, message_id, now, photos).await?;
        transition(
            &mut tx,
            ticket_id,
            Actor::Patient,
            account_id,
            correlation_id,
            now,
            TicketStatus::New,
        )
        .await?;
        commit(tx).await?;
        return Ok(TicketCreated {
            id: ticket_id,
            ticket_number: number,
            status: TicketStatus::New,
            created_at: now,
            photo_ids,
        });
    }
    Err(ContentError::Internal("ticket_number_exhausted"))
}

/// Tiket milik pemanggil, terbaru lebih dulu.
pub(super) async fn list_own(
    ctx: &Ctx<'_>,
    principal: &Principal,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<TicketSummary>, Meta), ContentError> {
    let (_, patient_id) = require_patient(ctx, principal).await?;
    let limit = page_size(limit)?;
    let rows = repo::owned_tickets(ctx.pool, patient_id, cursor, limit.saturating_add(1)).await?;
    summaries(rows, limit, id_cursor)
}

/// Detail tiket untuk pasien.
#[derive(Clone)]
pub(super) struct PatientTicketView {
    pub(super) summary: TicketSummary,
    /// Pasien masih dapat membalas: tiket belum Selesai, atau Selesai dalam jendela 7 hari (US-1104 AC3).
    pub(super) can_reply: bool,
    /// Pesanan terkait (US-1103 AC1), bila ada.
    pub(super) related_order: Option<PatientOrderRef>,
    pub(super) messages: Vec<MessageView>,
}

/// Detail tiket milik pemanggil. Pasien melihat pesannya sendiri dan balasan Layanan Pelanggan; catatan
/// penerusan dan catatan tanggapan rekanan tidak ditampilkan.
pub(super) async fn own_ticket(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
) -> Result<PatientTicketView, ContentError> {
    let (_, patient_id) = require_patient(ctx, principal).await?;
    let header = owned_or_audit(ctx, principal, ticket_id, patient_id).await?;
    let summary = summary(&header)?;
    let rows = repo::messages(
        ctx.pool,
        ticket_id,
        true,
        ctx.limits.messages_per_ticket.saturating_mul(2),
    )
    .await?;
    let attachments = repo::attachments(ctx.pool, ticket_id).await?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
    let can_reply =
        summary.status != TicketStatus::Closed || may_reopen(summary.status_since, ctx.clock.now());
    let related_order = header_order(ctx, &header).await?;
    Ok(PatientTicketView {
        summary,
        can_reply,
        related_order,
        messages: open_messages(key.as_ref(), rows, &attachments)?,
    })
}

impl fmt::Debug for PatientTicketView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientTicketView")
            .field("ticket_id", &self.summary.id)
            .field("messages", &self.messages.len())
            .finish_non_exhaustive()
    }
}

/// Hasil balasan.
#[derive(Debug, Clone)]
pub(super) struct ReplyAccepted {
    pub(super) message_id: Uuid,
    /// Status tiket sesudah balasan.
    pub(super) status: TicketStatus,
    /// Balasan membuka kembali tiket Selesai (US-1104 AC3).
    pub(super) reopened: bool,
    /// ID lampiran foto balasan (urut masukan).
    pub(super) photo_ids: Vec<Uuid>,
}

/// US-1103 AC2 dan US-1104 AC3: pasien membalas tiketnya. Tiket "Menunggu pasien" kembali "Diproses"
/// (KEPUTUSAN-561); tiket "Selesai" dibuka kembali (`closed → in_progress`, KEPUTUSAN-54) bila balasan datang
/// paling lambat 7 hari sesudah penutupan menurut `Clock`; lewat dari itu `3701` tanpa efek.
pub(super) async fn patient_reply(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    body: &str,
    photo_slots: &[Uuid],
) -> Result<ReplyAccepted, ContentError> {
    let (account_id, patient_id) = require_patient(ctx, principal).await?;
    let body = normalize_body("body", body).map_err(validation)?;
    let header = owned_or_audit(ctx, principal, ticket_id, patient_id).await?;
    // Pra-periksa jendela 7 hari dari kepala tiket (tanpa kunci) sebelum foto divalidasi; diperiksa ulang di
    // transaksi setelah proyeksi dikunci.
    if status_of(&header.status)? == TicketStatus::Closed
        && !may_reopen(header.status_since, ctx.clock.now())
    {
        return Err(ContentError::ComplaintReopenWindowElapsed);
    }
    peek_within(ctx, "reply", patient_id, ctx.limits.replies_per_day).await?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
    let message_id = new_id();
    let body_enc = seal_body(key.as_ref(), message_id, &body)?;
    let photos = if photo_slots.is_empty() {
        Vec::new()
    } else {
        validate_photos(ctx, account_id, photo_slots).await?
    };
    let result = reply_tx(
        ctx,
        principal,
        &ReplyInput {
            account_id,
            patient_id,
            ticket_id,
            message_id,
            data_key_id: header.data_key_id,
            body_enc: &body_enc,
        },
        &photos,
    )
    .await;
    if result.is_err() && !photos.is_empty() {
        discard_photos(ctx, photos).await;
    }
    result
}

/// Masukan transaksi balasan pasien.
struct ReplyInput<'a> {
    account_id: Uuid,
    patient_id: Uuid,
    ticket_id: Uuid,
    message_id: Uuid,
    data_key_id: Uuid,
    body_enc: &'a [u8],
}

async fn reply_tx(
    ctx: &Ctx<'_>,
    principal: &Principal,
    input: &ReplyInput<'_>,
    photos: &[ValidatedUpload],
) -> Result<ReplyAccepted, ContentError> {
    let ReplyInput {
        account_id,
        patient_id,
        ticket_id,
        message_id,
        data_key_id,
        body_enc,
    } = *input;
    let now = ctx.clock.now();

    let mut tx = begin(ctx).await?;
    let locked = repo::lock_state(&mut tx, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    let status = status_of(&locked.status)?;
    let back_to_queue = match status {
        TicketStatus::New | TicketStatus::InProgress => false,
        TicketStatus::AwaitingPatient => true,
        TicketStatus::Closed => {
            if !may_reopen(locked.updated_at, now) {
                return Err(ContentError::ComplaintReopenWindowElapsed);
            }
            true
        }
    };
    ensure_room(&mut tx, ctx, ticket_id, true).await?;
    // Kuota harian dipakai SETELAH jendela 7 hari dan batas pesan lolos: balasan yang ditolak tidak memakai kuota.
    count_within(ctx, "reply", patient_id, ctx.limits.replies_per_day).await?;
    repo::insert_message(
        &mut tx,
        &NewMessage {
            id: message_id,
            created_at: now,
            ticket_id,
            author_type: "patient",
            author_account_id: account_id,
            body_enc,
            visible_to_partner: false,
            data_key_id,
        },
    )
    .await?;
    let photo_ids =
        record_photos(&mut tx, ctx, account_id, ticket_id, message_id, now, photos).await?;
    let mut after = status;
    if back_to_queue {
        transition(
            &mut tx,
            ticket_id,
            Actor::Patient,
            account_id,
            principal.correlation_id(),
            now,
            TicketStatus::InProgress,
        )
        .await?;
        after = TicketStatus::InProgress;
    }
    commit(tx).await?;
    Ok(ReplyAccepted {
        message_id,
        status: after,
        reopened: status == TicketStatus::Closed,
        photo_ids,
    })
}

// ----- sisi Layanan Pelanggan (US-1104) -----

/// US-1104 AC1: antrean tiket, terlama lebih dulu (menurut waktu masuk status terkini). Tanpa `status` =
/// semua yang belum Selesai. Cursor berisi nilai `(updated_at, id)` baris terakhir halaman (KEPUTUSAN-569).
pub(super) async fn queue(
    ctx: &Ctx<'_>,
    principal: &Principal,
    status: Option<TicketStatus>,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<(Vec<TicketSummary>, Meta), ContentError> {
    require_staff(principal)?;
    let limit = page_size(limit)?;
    let after = cursor.map(parse_queue_cursor).transpose()?;
    let fetch = limit.saturating_add(1);
    // Dua query statis (tanpa `OR` pada parameter): antrean bawaan dan antrean satu status.
    let rows = match status {
        None => repo::staff_queue_open(ctx.pool, after, fetch).await?,
        Some(s) => repo::staff_queue_by_status(ctx.pool, s.as_str(), after, fetch).await?,
    };
    summaries(rows, limit, queue_cursor)
}

/// Satu baris riwayat status untuk staf.
#[derive(Debug, Clone)]
pub(super) struct HistoryView {
    pub(super) version: i32,
    pub(super) from_status: Option<TicketStatus>,
    pub(super) to_status: TicketStatus,
    pub(super) actor_type: String,
    pub(super) created_at: OffsetDateTime,
}

/// Satu penerusan ke rekanan.
#[derive(Debug, Clone)]
pub(super) struct ForwardView {
    pub(super) partner_id: Uuid,
    pub(super) forwarded_at: OffsetDateTime,
}

/// Detail tiket untuk Layanan Pelanggan: semua pesan, penerusan, dan riwayat status. `patient_id` hanya ID
/// (tanpa nama atau kontak: minimasi data pribadi, KEPUTUSAN-565).
#[derive(Clone)]
pub(super) struct StaffTicketView {
    pub(super) summary: TicketSummary,
    pub(super) patient_id: Uuid,
    /// Pesanan terkait (US-1103 AC1), bila ada; dasar penerusan ke rekanan pelaksana (US-1104 AC2).
    pub(super) related_order: Option<PatientOrderRef>,
    pub(super) messages: Vec<MessageView>,
    pub(super) forwards: Vec<ForwardView>,
    pub(super) history: Vec<HistoryView>,
}

impl fmt::Debug for StaffTicketView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaffTicketView")
            .field("ticket_id", &self.summary.id)
            .field("messages", &self.messages.len())
            .finish_non_exhaustive()
    }
}

pub(super) async fn staff_ticket(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
) -> Result<StaffTicketView, ContentError> {
    require_staff(principal)?;
    let header = repo::any_ticket(ctx.pool, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    // E-05 di-commit SEBELUM isi pesan dibaca dan didekripsi (KEPUTUSAN-580).
    audit_staff_open(ctx, principal, &header).await?;
    let summary = summary(&header)?;
    let rows = repo::messages(
        ctx.pool,
        ticket_id,
        false,
        ctx.limits.messages_per_ticket.saturating_mul(2),
    )
    .await?;
    let attachments = repo::attachments(ctx.pool, ticket_id).await?;
    let forwards = repo::forwards(ctx.pool, ticket_id).await?;
    let events = repo::status_events(ctx.pool, ticket_id).await?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
    let related_order = header_order(ctx, &header).await?;
    let history = events
        .into_iter()
        .map(|e| {
            Ok(HistoryView {
                version: e.version,
                from_status: e.from_status.as_deref().map(status_of).transpose()?,
                to_status: status_of(&e.to_status)?,
                actor_type: e.actor_type,
                created_at: e.created_at,
            })
        })
        .collect::<Result<Vec<_>, ContentError>>()?;
    Ok(StaffTicketView {
        summary,
        patient_id: header.patient_id,
        related_order,
        messages: open_messages(key.as_ref(), rows, &attachments)?,
        forwards: forwards
            .into_iter()
            .map(|f| ForwardView {
                partner_id: f.partner_id,
                forwarded_at: f.created_at,
            })
            .collect(),
        history,
    })
}

/// US-1104 AC1: Layanan Pelanggan mengubah status (Diproses, Menunggu pasien, Selesai). Transisi tidak sah
/// (ke status yang sama, ke Baru, atau membuka tiket Selesai) = `409`.
pub(super) async fn change_status(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    to: TicketStatus,
) -> Result<TicketStatus, ContentError> {
    let account_id = require_staff(principal)?;
    let now = ctx.clock.now();
    let mut tx = begin(ctx).await?;
    repo::lock_state(&mut tx, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    transition(
        &mut tx,
        ticket_id,
        Actor::CustomerService,
        account_id,
        principal.correlation_id(),
        now,
        to,
    )
    .await?;
    commit(tx).await?;
    Ok(to)
}

/// Kunci dan kepala untuk menulis pesan staf (di luar transaksi).
async fn staff_write_prep(
    ctx: &Ctx<'_>,
    ticket_id: Uuid,
) -> Result<(TicketHeader, Option<DataKey>), ContentError> {
    let header = repo::any_ticket(ctx.pool, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
    Ok((header, key))
}

/// Balasan staf ke pasien (tidak terlihat rekanan). Tiket Selesai tidak menerima balasan (`409`).
pub(super) async fn staff_reply(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    body: &str,
) -> Result<Uuid, ContentError> {
    let account_id = require_staff(principal)?;
    let body = normalize_body("body", body).map_err(validation)?;
    let (header, key) = staff_write_prep(ctx, ticket_id).await?;
    let message_id = new_id();
    let body_enc = seal_body(key.as_ref(), message_id, &body)?;
    let now = ctx.clock.now();
    let mut tx = begin(ctx).await?;
    let locked = repo::lock_state(&mut tx, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    if status_of(&locked.status)? == TicketStatus::Closed {
        return Err(ContentError::StatusConflict);
    }
    ensure_room(&mut tx, ctx, ticket_id, false).await?;
    repo::insert_message(
        &mut tx,
        &NewMessage {
            id: message_id,
            created_at: now,
            ticket_id,
            author_type: "rs_admin",
            author_account_id: account_id,
            body_enc: &body_enc,
            visible_to_partner: false,
            data_key_id: header.data_key_id,
        },
    )
    .await?;
    notify_reply(&mut tx, ctx, header.patient_id, ticket_id).await?;
    commit(tx).await?;
    Ok(message_id)
}

/// US-1103 AC2 "pasien diberi tahu" (lewat US-1001): notifikasi balasan di transaksi balasan, sehingga balasan yang
/// batal tidak memberi tahu. Isi hanya kode kejadian dan ID tiket, tanpa teks balasan (AB-73). Pasien yang sudah
/// terhapus tidak diberi tahu (balasan tetap tersimpan).
async fn notify_reply(
    tx: &mut PgConnection,
    ctx: &Ctx<'_>,
    patient_id: Uuid,
    ticket_id: Uuid,
) -> Result<(), ContentError> {
    let account_id = match profile::account_id_of_patient(&mut *tx, patient_id).await {
        Ok(Some(a)) => a,
        Ok(None) => return Ok(()),
        Err(_) => return Err(ContentError::Internal("complaint_reply_recipient")),
    };
    notification::notify_patient(
        tx,
        notification::NotificationEvent::ComplaintReplied,
        account_id,
        ticket_id,
        ctx.clock,
    )
    .await
    .map_err(|_| ContentError::Internal("complaint_reply_notification"))
}

/// US-1104 AC2: meneruskan tiket ke rekanan. Yang diteruskan hanya penanda dan catatan yang ditulis Layanan
/// Pelanggan (terlihat rekanan); pesan pasien tidak pernah ikut (KEPUTUSAN-53). Portal rekanan (US-1203) di luar
/// cakupan (KEPUTUSAN-532, AC bertahap). Tiket Selesai atau sudah diteruskan ke rekanan itu = `409`.
pub(super) async fn forward_to_partner(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    partner_id: Uuid,
    partner_note: &str,
) -> Result<Uuid, ContentError> {
    let account_id = require_staff(principal)?;
    // Dimatikan lewat konfigurasi sampai tabel partner dan FK ada (KEPUTUSAN-567, TD-94): rekanan tidak divalidasi
    // dan baris penerusan tidak dapat dibersihkan (tabel transaksi).
    if !ctx.partner_forwarding {
        return Err(ContentError::ComplaintForwardingDisabled);
    }
    let note = normalize_body("partner_note", partner_note).map_err(validation)?;
    let (header, key) = staff_write_prep(ctx, ticket_id).await?;
    let message_id = new_id();
    let body_enc = seal_body(key.as_ref(), message_id, &note)?;
    let now = ctx.clock.now();
    let mut tx = begin(ctx).await?;
    let locked = repo::lock_state(&mut tx, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    if status_of(&locked.status)? == TicketStatus::Closed {
        return Err(ContentError::StatusConflict);
    }
    ensure_room(&mut tx, ctx, ticket_id, false).await?;
    repo::insert_forward(&mut tx, new_id(), now, account_id, ticket_id, partner_id).await?;
    repo::insert_message(
        &mut tx,
        &NewMessage {
            id: message_id,
            created_at: now,
            ticket_id,
            author_type: "rs_admin",
            author_account_id: account_id,
            body_enc: &body_enc,
            visible_to_partner: true,
            data_key_id: header.data_key_id,
        },
    )
    .await?;
    commit(tx).await?;
    Ok(message_id)
}

/// US-1104 AC2: Layanan Pelanggan mencatat tanggapan rekanan yang diterima di luar portal. Hanya untuk tiket
/// yang sudah diteruskan (kalau belum: `1001` galat isian `ticket`); tiket Selesai = `409`.
pub(super) async fn record_partner_response(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    body: &str,
) -> Result<Uuid, ContentError> {
    let account_id = require_staff(principal)?;
    let body = normalize_body("body", body).map_err(validation)?;
    let (header, key) = staff_write_prep(ctx, ticket_id).await?;
    let message_id = new_id();
    let body_enc = seal_body(key.as_ref(), message_id, &body)?;
    let now = ctx.clock.now();
    let mut tx = begin(ctx).await?;
    let locked = repo::lock_state(&mut tx, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    if status_of(&locked.status)? == TicketStatus::Closed {
        return Err(ContentError::StatusConflict);
    }
    ensure_room(&mut tx, ctx, ticket_id, false).await?;
    if !repo::has_forward(&mut tx, ticket_id).await? {
        return Err(validation(FieldError::new(
            "ticket",
            "not_forwarded",
            "Tiket belum diteruskan ke rekanan",
        )));
    }
    repo::insert_message(
        &mut tx,
        &NewMessage {
            id: message_id,
            created_at: now,
            ticket_id,
            author_type: "partner_response_record",
            author_account_id: account_id,
            body_enc: &body_enc,
            visible_to_partner: true,
            data_key_id: header.data_key_id,
        },
    )
    .await?;
    commit(tx).await?;
    Ok(message_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: KEPUTUSAN-569 (cursor antrean = nilai baris terakhir, bulat-balik tanpa kehilangan mikrodetik)
    #[test]
    fn queue_cursor_round_trips_the_last_row_values() {
        let h = TicketHeader {
            id: new_id(),
            ticket_number: "TK-270110-AAAAAA".into(),
            category: "service".into(),
            patient_id: new_id(),
            created_at: datetime!(2027-01-10 03:00:00 UTC),
            data_key_id: new_id(),
            patient_order_id: None,
            status: "new".into(),
            status_since: datetime!(2027-01-10 03:00:00.123456 UTC),
        };
        let raw = queue_cursor(&h);
        let (at, id) = parse_queue_cursor(&raw).unwrap();
        assert_eq!((at, id), (h.status_since, h.id));
        let nil = "00000000-0000-0000-0000-000000000000";
        for bad in [
            "".to_string(),
            "x".to_string(),
            "1.x".to_string(),
            format!("x.{nil}"),
            "1.2.3".to_string(),
            format!("{}.{nil}", "9".repeat(40)),
        ] {
            assert!(
                matches!(parse_queue_cursor(&bad), Err(ContentError::Validation(_))),
                "{bad}"
            );
        }
    }

    // trace: security L-1 (isi pesan tidak pernah tercetak)
    #[test]
    fn debug_of_views_never_prints_message_text() {
        let m = MessageView {
            id: new_id(),
            created_at: datetime!(2027-01-10 03:00:00 UTC),
            author_type: "patient",
            visible_to_partner: false,
            body: Some("RAHASIA-KESEHATAN".into()),
            attachments: vec![],
        };
        let s = TicketSummary {
            id: new_id(),
            ticket_number: "TK-270110-AAAAAA".into(),
            category: Category::Service,
            status: TicketStatus::New,
            created_at: m.created_at,
            status_since: m.created_at,
        };
        let p = PatientTicketView {
            summary: s.clone(),
            can_reply: true,
            related_order: None,
            messages: vec![m.clone()],
        };
        let st = StaffTicketView {
            summary: s,
            patient_id: new_id(),
            related_order: None,
            messages: vec![m.clone()],
            forwards: vec![],
            history: vec![],
        };
        for text in [format!("{m:?}"), format!("{p:?}"), format!("{st:?}")] {
            assert!(!text.contains("RAHASIA"), "{text}");
        }
    }
}
