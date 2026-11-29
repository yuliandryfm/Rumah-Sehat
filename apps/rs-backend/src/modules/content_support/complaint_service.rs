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

use super::complaint_domain::{
    Actor, Category, ComplaintRules, TICKET_NUMBER_ATTEMPTS, TicketStatus, may_reopen,
    normalize_body, ticket_number,
};
use super::complaint_repo::{
    self as repo, ComplaintStatusStore, EventDetails, MessageRow, NewMessage, NewTicket, RepoError,
    TicketHeader,
};
use super::error::ContentError;
use crate::modules::profile::api::{self as profile, ProfileError};
use authz::{AccountType, AdminSubRole, Principal};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, DataKeyring, EncryptionContext, fill_random,
    insert_data_key, load_data_key,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use status_flow::TransitionError;
use time::OffsetDateTime;

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Ketergantungan satu pemanggilan use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) keyring: &'a dyn DataKeyring,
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
async fn require_patient(ctx: &Ctx<'_>, p: &Principal) -> Result<(Uuid, Uuid), ContentError> {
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
fn require_staff(p: &Principal) -> Result<Uuid, ContentError> {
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
) -> Result<(Vec<TicketHeader>, Meta), ContentError> {
    let keep = usize::try_from(limit).map_err(|_| ContentError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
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
) -> Result<(Vec<TicketSummary>, Meta), ContentError> {
    let (rows, meta) = paginate(rows, limit)?;
    let items = rows.iter().map(summary).collect::<Result<Vec<_>, _>>()?;
    Ok((items, meta))
}

/// Satu pesan untuk tampilan. `body` kosong bila DEK tiket sudah dimusnahkan.
#[derive(Debug, Clone)]
pub(super) struct MessageView {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) author_type: &'static str,
    pub(super) visible_to_partner: bool,
    pub(super) body: Option<String>,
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
}

/// US-1103 AC1: pasien mengajukan tiket (kategori + deskripsi); status "Baru" dan nomor tiket tampil.
/// Tiket hanya dapat dibuat untuk akun pemanggil sendiri (`patient_id` diturunkan dari akun, bukan dari masukan).
pub(super) async fn create_ticket(
    ctx: &Ctx<'_>,
    principal: &Principal,
    category: Category,
    body: &str,
) -> Result<TicketCreated, ContentError> {
    let (account_id, patient_id) = require_patient(ctx, principal).await?;
    let body = normalize_body("body", body).map_err(validation)?;

    let ticket_id = new_id();
    let message_id = new_id();
    let (key_row, key) = ctx
        .keyring
        .create_data_key(Container::new(ContainerType::ComplaintTicket, ticket_id))
        .await
        .map_err(crypto_error)?;
    let body_enc = seal_body(Some(&key), message_id, &body)?;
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
    summaries(rows, limit)
}

/// Detail tiket untuk pasien.
#[derive(Debug, Clone)]
pub(super) struct PatientTicketView {
    pub(super) summary: TicketSummary,
    /// Pasien masih dapat membalas: tiket belum Selesai, atau Selesai dalam jendela 7 hari (US-1104 AC3).
    pub(super) can_reply: bool,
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
    let header = repo::owned_ticket(ctx.pool, ticket_id, patient_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    let summary = summary(&header)?;
    let rows = repo::messages(ctx.pool, ticket_id, true).await?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
    let can_reply =
        summary.status != TicketStatus::Closed || may_reopen(summary.status_since, ctx.clock.now());
    Ok(PatientTicketView {
        summary,
        can_reply,
        messages: open_messages(key.as_ref(), rows)?,
    })
}

/// Hasil balasan.
#[derive(Debug, Clone)]
pub(super) struct ReplyAccepted {
    pub(super) message_id: Uuid,
    /// Status tiket sesudah balasan.
    pub(super) status: TicketStatus,
    /// Balasan membuka kembali tiket Selesai (US-1104 AC3).
    pub(super) reopened: bool,
}

/// US-1103 AC2 dan US-1104 AC3: pasien membalas tiketnya. Tiket "Menunggu pasien" kembali "Diproses"
/// (KEPUTUSAN-561); tiket "Selesai" dibuka kembali (`closed → in_progress`, KEPUTUSAN-54) bila balasan datang
/// paling lambat 7 hari sesudah penutupan menurut `Clock`; lewat dari itu `4091101` tanpa efek.
pub(super) async fn patient_reply(
    ctx: &Ctx<'_>,
    principal: &Principal,
    ticket_id: Uuid,
    body: &str,
) -> Result<ReplyAccepted, ContentError> {
    let (account_id, patient_id) = require_patient(ctx, principal).await?;
    let body = normalize_body("body", body).map_err(validation)?;
    let header = repo::owned_ticket(ctx.pool, ticket_id, patient_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
    let message_id = new_id();
    let body_enc = seal_body(key.as_ref(), message_id, &body)?;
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
            data_key_id: header.data_key_id,
        },
    )
    .await?;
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
    })
}

// ----- sisi Layanan Pelanggan (US-1104) -----

/// US-1104 AC1: antrean tiket, terlama lebih dulu (menurut waktu masuk status terkini). Tanpa `status` =
/// semua yang belum Selesai.
pub(super) async fn queue(
    ctx: &Ctx<'_>,
    principal: &Principal,
    status: Option<TicketStatus>,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<TicketSummary>, Meta), ContentError> {
    require_staff(principal)?;
    let limit = page_size(limit)?;
    let rows = repo::staff_queue(
        ctx.pool,
        status.map(TicketStatus::as_str),
        cursor,
        limit.saturating_add(1),
    )
    .await?;
    summaries(rows, limit)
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
#[derive(Debug, Clone)]
pub(super) struct StaffTicketView {
    pub(super) summary: TicketSummary,
    pub(super) patient_id: Uuid,
    pub(super) messages: Vec<MessageView>,
    pub(super) forwards: Vec<ForwardView>,
    pub(super) history: Vec<HistoryView>,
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
    let summary = summary(&header)?;
    let rows = repo::messages(ctx.pool, ticket_id, false).await?;
    let forwards = repo::forwards(ctx.pool, ticket_id).await?;
    let events = repo::status_events(ctx.pool, ticket_id).await?;
    let key = open_ticket_key(ctx, ticket_id, header.data_key_id).await?;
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
        messages: open_messages(key.as_ref(), rows)?,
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
    commit(tx).await?;
    Ok(message_id)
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
/// yang sudah diteruskan (kalau belum: `4220001` galat isian `ticket`); tiket Selesai = `409`.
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
