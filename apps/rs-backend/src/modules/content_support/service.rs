//! Use case CMS backoffice (US-1101 AC1-AC4, US-1802 AC1-AC5): draf, pratinjau (baca konten apa pun yang
//! tidak terhapus), jadwal, arsip, soft delete dan pulihkan (E-16, ADR-003).
//!
//! - Satu transaksi per use case (coding-standards §5.2); hapus dan pulihkan lewat `audit::in_audited_tx`
//!   sehingga event E-16 ter-commit bersama perubahannya (ADR-009 butir 2).
//! - Waktu hanya dari `Clock` (KEPUTUSAN-131); status "Tayang" dihitung terhadap jam server.
//! - Isi konten tidak pernah ditulis ke log (ADR-010); yang dicatat hanya ID konten.

use super::domain::{
    self, Channel, ContentFields, ContentType, DisplayStatus, EditorialStatus, FixedPagePlan,
    LinkTargetType, OtherVersion, PublishWindow, SitePage, TextSlot,
};
use super::error::ContentError;
use super::markdown;
use super::repo::{self, ContentRow, Fields};
use crate::modules::platform::api::{
    self as platform, FileError, FileStorage, PublicFile, UploadPurpose, UploadSlotRequest,
    UploadTicket,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Value,
};
use authz::Principal;
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use std::collections::BTreeMap;
use time::OffsetDateTime;

/// Daftar izin before/after objek `cms_content` di audit (ADR-009 butir 7): waktu hapus dicatat nilainya,
/// alasan hapus hanya namanya (teks bebas admin tidak masuk audit).
pub(super) static CMS_CONTENT_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "cms_content",
    &[
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Batas bawaan dan maksimum jumlah item per halaman daftar.
pub(super) const DEFAULT_PAGE_SIZE: i64 = 20;
pub(super) const MAX_PAGE_SIZE: i64 = 100;

/// Jumlah item per halaman: bawaan 20, di luar 1..=100 ditolak (422), tidak dipotong diam-diam.
fn page_size(limit: Option<i64>) -> Result<i64, ContentError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(ContentError::Validation(vec![envelope::FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// Konten untuk backoffice (termasuk isi, untuk pratinjau).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContentView {
    pub(super) id: Uuid,
    pub(super) content_type: ContentType,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) category: Option<String>,
    pub(super) channel: Channel,
    pub(super) site_page: Option<SitePage>,
    pub(super) image_file_id: Option<Uuid>,
    pub(super) image_alt_text: Option<String>,
    pub(super) link_target_type: Option<LinkTargetType>,
    pub(super) link_target_ref: Option<String>,
    pub(super) text_slot: Option<TextSlot>,
    pub(super) text_fields: Option<BTreeMap<String, String>>,
    pub(super) publish_start_at: Option<OffsetDateTime>,
    pub(super) publish_end_at: Option<OffsetDateTime>,
    pub(super) editorial_status: EditorialStatus,
    pub(super) display_status: DisplayStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
    pub(super) deleted_at: Option<OffsetDateTime>,
    pub(super) delete_reason: Option<String>,
}

fn parse<T>(v: Option<T>, what: &'static str) -> Result<T, ContentError> {
    v.ok_or(ContentError::Internal(what))
}

fn parse_opt<T>(
    v: Option<&str>,
    f: fn(&str) -> Option<T>,
    what: &'static str,
) -> Result<Option<T>, ContentError> {
    v.map(|s| parse(f(s), what)).transpose()
}

impl ContentView {
    pub(super) fn from_row(r: ContentRow, now: OffsetDateTime) -> Result<Self, ContentError> {
        let editorial_status = parse(
            EditorialStatus::parse(&r.editorial_status),
            "editorial_status",
        )?;
        let display_status = domain::display_status(
            editorial_status,
            r.publish_start_at,
            r.publish_end_at,
            r.deleted_at.is_some(),
            now,
        );
        Ok(Self {
            id: r.id,
            content_type: parse(ContentType::parse(&r.content_type), "content_type")?,
            title: r.title,
            body: r.body,
            category: r.category,
            channel: parse(Channel::parse(&r.channel), "channel")?,
            site_page: parse_opt(r.site_page.as_deref(), SitePage::parse, "site_page")?,
            image_file_id: r.image_file_id,
            image_alt_text: r.image_alt_text,
            link_target_type: parse_opt(
                r.link_target_type.as_deref(),
                LinkTargetType::parse,
                "link_target_type",
            )?,
            link_target_ref: r.link_target_ref,
            text_slot: parse_opt(r.text_slot.as_deref(), TextSlot::parse, "text_slot")?,
            text_fields: r
                .text_fields
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| ContentError::Internal("text_fields"))?,
            publish_start_at: r.publish_start_at,
            publish_end_at: r.publish_end_at,
            editorial_status,
            display_status,
            created_at: r.created_at,
            updated_at: r.updated_at,
            deleted_at: r.deleted_at,
            delete_reason: r.delete_reason,
        })
    }
}

fn fields(f: &ContentFields) -> Result<Fields<'_>, ContentError> {
    Ok(Fields {
        content_type: f.content_type.as_str(),
        title: &f.title,
        body: f.body.as_deref(),
        category: f.category.as_deref(),
        image_alt_text: f.image_alt_text.as_deref(),
        link_target_type: f.link_target_type.map(LinkTargetType::as_str),
        link_target_ref: f.link_target_ref.as_deref(),
        channel: f.channel.as_str(),
        site_page: f.site_page.map(SitePage::as_str),
        text_slot: f.text_slot.map(TextSlot::as_str),
        text_fields: f
            .text_fields
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ContentError::Internal("text_fields"))?,
    })
}

/// Validasi isian draf: bentuk dan aturan kanal (domain), lalu aturan render aman isi Markdown (F1-T111,
/// M-40, US-1802 AC6): HTML mentah, skema tautan di luar daftar izin, dan gambar di luar endpoint gambar
/// publik ditolak saat simpan, sehingga tidak ada markup aktif yang tersimpan.
fn validate(input: ContentFields) -> Result<ContentFields, ContentError> {
    let f = input.normalized().map_err(ContentError::Validation)?;
    let unsafe_body = f
        .body
        .as_deref()
        .map(|b| markdown::field_errors("body", b))
        .unwrap_or_default();
    if unsafe_body.is_empty() {
        Ok(f)
    } else {
        Err(ContentError::Validation(unsafe_body))
    }
}

/// AC1 (US-1101): konten baru selalu berstatus draf.
pub(super) async fn create(
    pool: &PgPool,
    clock: &dyn Clock,
    actor: &Principal,
    input: ContentFields,
) -> Result<ContentView, ContentError> {
    let f = validate(input)?;
    let id = new_id();
    repo::insert_draft(pool, id, actor.account_id(), &fields(&f)?).await?;
    tracing::info!(cms_content_id = %id, "cms_content_created");
    get(pool, clock, id).await
}

/// Pratinjau dan detail: konten apa pun yang tidak terhapus (AC1 "dapat dipratinjau").
pub(super) async fn get(
    pool: &PgPool,
    clock: &dyn Clock,
    id: Uuid,
) -> Result<ContentView, ContentError> {
    let row = repo::find(pool, id).await?.ok_or(ContentError::NotFound)?;
    ContentView::from_row(row, clock.now())
}

/// Saringan daftar.
#[derive(Debug, Clone, Default)]
pub(super) struct ListQuery {
    pub(super) status: Option<DisplayStatus>,
    pub(super) channel: Option<Channel>,
    pub(super) site_page: Option<SitePage>,
    pub(super) content_type: Option<ContentType>,
    pub(super) cursor: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

pub(super) async fn list(
    pool: &PgPool,
    clock: &dyn Clock,
    q: ListQuery,
) -> Result<(Vec<ContentView>, Meta), ContentError> {
    let limit = page_size(q.limit)?;
    let now = clock.now();
    let mut rows = repo::list(
        pool,
        &repo::ListFilter {
            status: q.status.map(DisplayStatus::as_str),
            channel: q.channel.map(Channel::as_str),
            site_page: q.site_page.map(SitePage::as_str),
            content_type: q.content_type.map(ContentType::as_str),
            before_id: q.cursor,
            limit: limit.saturating_add(1),
            now,
        },
    )
    .await?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| ContentError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|r| ContentView::from_row(r, now))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Mengubah draf (status lain = 409; mengubah konten tayang = versi baru).
pub(super) async fn update(
    pool: &PgPool,
    clock: &dyn Clock,
    actor: &Principal,
    id: Uuid,
    input: ContentFields,
) -> Result<ContentView, ContentError> {
    let f = validate(input)?;
    let mut tx = pool.begin().await?;
    let row = repo::lock(&mut tx, id)
        .await?
        .filter(|r| r.deleted_at.is_none())
        .ok_or(ContentError::NotFound)?;
    let status = parse(
        EditorialStatus::parse(&row.editorial_status),
        "editorial_status",
    )?;
    if !domain::can_edit(status) {
        return Err(ContentError::StatusConflict);
    }
    if !repo::update_draft(&mut tx, id, actor.account_id(), &fields(&f)?).await? {
        return Err(ContentError::StatusConflict);
    }
    tx.commit().await?;
    tracing::info!(cms_content_id = %id, "cms_content_updated");
    get(pool, clock, id).await
}

/// Menjadwalkan draf (US-1101 AC2): `start = None` = tayang sekarang. Gambar wajib bertekst alternatif
/// (US-1802 AC5). Halaman tetap situs: versi lama berakhir saat versi baru mulai (US-1802 AC2).
pub(super) async fn schedule(
    pool: &PgPool,
    clock: &dyn Clock,
    actor: &Principal,
    id: Uuid,
    start: Option<OffsetDateTime>,
    end: Option<OffsetDateTime>,
) -> Result<ContentView, ContentError> {
    let now = clock.now();
    let window = PublishWindow::new(start, end, now).map_err(ContentError::Validation)?;
    let mut tx = pool.begin().await?;
    let row = repo::lock(&mut tx, id)
        .await?
        .filter(|r| r.deleted_at.is_none())
        .ok_or(ContentError::NotFound)?;
    let view = ContentView::from_row(row, now)?;
    if !domain::can_schedule(view.editorial_status) {
        return Err(ContentError::StatusConflict);
    }
    domain::publish_requirements(view.image_file_id.is_some(), view.image_alt_text.as_deref())
        .map_err(ContentError::Validation)?;
    // Halaman tetap (`info_page`) dan slot teks situs (`site_text`) memakai aturan versi yang sama: satu versi
    // terbuka per kunci. Nomor kunci slot dimulai di 100 supaya tidak bentrok dengan nomor halaman.
    let fixed_key: Option<(i32, &'static str, bool)> =
        if let Some(page) = domain::fixed_site_page(view.content_type, view.site_page) {
            let no = SitePage::ALL
                .iter()
                .position(|p| *p == page)
                .and_then(|i| i32::try_from(i).ok())
                .ok_or(ContentError::Internal("site_page"))?;
            Some((no, page.as_str(), false))
        } else if let (ContentType::SiteText, Some(slot)) = (view.content_type, view.text_slot) {
            let no = TextSlot::ALL
                .iter()
                .position(|p| *p == slot)
                .and_then(|i| i32::try_from(i + 100).ok())
                .ok_or(ContentError::Internal("text_slot"))?;
            Some((no, slot.as_str(), true))
        } else {
            None
        };
    if let Some((page_no, key, is_slot)) = fixed_key {
        repo::lock_fixed_page(&mut tx, page_no).await?;
        let versions = if is_slot {
            repo::scheduled_slot_versions(&mut tx, key, id).await?
        } else {
            repo::scheduled_fixed_versions(&mut tx, key, id).await?
        };
        let others = versions
            .into_iter()
            .map(|v| {
                Ok(OtherVersion {
                    id: v.id,
                    start: parse(v.publish_start_at, "publish_start_at")?,
                    end: v.publish_end_at,
                })
            })
            .collect::<Result<Vec<_>, ContentError>>()?;
        match domain::plan_fixed_page(&window, &others) {
            FixedPagePlan::Conflict => return Err(ContentError::StatusConflict),
            FixedPagePlan::Proceed { end_previous } if !end_previous.is_empty() => {
                repo::end_versions(&mut tx, &end_previous, actor.account_id(), window.start)
                    .await?;
            }
            FixedPagePlan::Proceed { .. } => {}
        }
    }
    if !repo::schedule(&mut tx, id, actor.account_id(), window.start, window.end).await? {
        return Err(ContentError::StatusConflict);
    }
    tx.commit().await?;
    tracing::info!(cms_content_id = %id, "cms_content_scheduled");
    get(pool, clock, id).await
}

/// Mengarsipkan draf atau konten terjadwal (US-1101 AC2: tidak tampil lagi).
pub(super) async fn archive(
    pool: &PgPool,
    clock: &dyn Clock,
    actor: &Principal,
    id: Uuid,
) -> Result<ContentView, ContentError> {
    let mut tx = pool.begin().await?;
    let row = repo::lock(&mut tx, id)
        .await?
        .filter(|r| r.deleted_at.is_none())
        .ok_or(ContentError::NotFound)?;
    let status = parse(
        EditorialStatus::parse(&row.editorial_status),
        "editorial_status",
    )?;
    if !domain::can_archive(status) || !repo::archive(&mut tx, id, actor.account_id()).await? {
        return Err(ContentError::StatusConflict);
    }
    tx.commit().await?;
    tracing::info!(cms_content_id = %id, "cms_content_archived");
    get(pool, clock, id).await
}

fn audit_actor(p: &Principal) -> Result<Actor, ContentError> {
    let account_type =
        Code::new(p.account_type().as_str()).map_err(|_| ContentError::Internal("actor"))?;
    let roles = p
        .sub_roles()
        .iter()
        .map(|r| Code::new(r.as_str()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ContentError::Internal("actor"))?;
    Ok(Actor::account(p.account_id(), account_type, roles))
}

/// Aksi E-16 atas konten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SoftDeleteAction {
    Deleted,
    Restored,
}

/// Event E-16 (PRD §7.1) untuk soft delete atau pemulihan konten: waktu hapus sebagai nilai after (hapus)
/// atau before (pulihkan); alasan hanya nama field (teks bebas tidak masuk audit, ADR-009 butir 7).
pub(super) fn e16_event(
    action: SoftDeleteAction,
    actor: Actor,
    id: Uuid,
    deleted_at: OffsetDateTime,
    ctx: &AuditContext,
) -> Result<AuditEvent, ContentError> {
    let (name, before, after) = match action {
        SoftDeleteAction::Deleted => ("cms_content_deleted", None, Some(deleted_at)),
        SoftDeleteAction::Restored => ("cms_content_restored", Some(deleted_at), None),
    };
    let code = Code::new(name).map_err(|_| ContentError::Internal("code"))?;
    Ok(AuditEvent::new(
        EventCode::E16,
        code,
        actor,
        ObjectRef::with_uuid(&CMS_CONTENT_OBJECT, id),
    )
    .change(FieldChange::new(
        "deleted_at",
        before.map(Value::Timestamp),
        after.map(Value::Timestamp),
    ))
    .change(FieldChange::changed("delete_reason"))
    .outcome(Outcome::success())
    .context(ctx))
}

fn audited<T>(r: Result<T, AuditedTxError<ContentError>>) -> Result<T, ContentError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => ContentError::Internal("audit"),
        AuditedTxError::Database { .. } => ContentError::Internal("database"),
    })
}

/// Soft delete dengan alasan wajib (US-1101 AC3, ADR-003) + E-16 dalam satu transaksi.
pub(super) async fn delete(
    pool: &PgPool,
    clock: &dyn Clock,
    actor: &Principal,
    ctx: AuditContext,
    id: Uuid,
    reason: &str,
) -> Result<(), ContentError> {
    let reason = domain::delete_reason(reason).map_err(ContentError::Validation)?;
    let audit_actor = audit_actor(actor)?;
    let actor_id = actor.account_id();
    audited(
        audit::in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let deleted_at = repo::soft_delete(conn, id, actor_id, &reason)
                    .await?
                    .ok_or(ContentError::NotFound)?;
                let event =
                    e16_event(SoftDeleteAction::Deleted, audit_actor, id, deleted_at, &ctx)?;
                Ok(((), vec![event]))
            })
        })
        .await,
    )?;
    tracing::info!(cms_content_id = %id, "cms_content_deleted");
    Ok(())
}

/// Memulihkan konten terhapus (US-1101 AC3) + E-16. Status editorial tidak berubah; halaman tetap yang
/// bentrok dengan versi terbuka lain ditolak `409` (uqp, pertanyaan S-7 wireframe C14 masih terbuka).
pub(super) async fn restore(
    pool: &PgPool,
    clock: &dyn Clock,
    actor: &Principal,
    ctx: AuditContext,
    id: Uuid,
) -> Result<ContentView, ContentError> {
    let audit_actor = audit_actor(actor)?;
    let actor_id = actor.account_id();
    audited(
        audit::in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let row = repo::lock(conn, id).await?.ok_or(ContentError::NotFound)?;
                let Some(deleted_at) = row.deleted_at else {
                    return Err(ContentError::NotFound);
                };
                if !repo::restore(conn, id, actor_id).await? {
                    return Err(ContentError::NotFound);
                }
                let event = e16_event(
                    SoftDeleteAction::Restored,
                    audit_actor,
                    id,
                    deleted_at,
                    &ctx,
                )?;
                Ok(((), vec![event]))
            })
        })
        .await,
    )?;
    tracing::info!(cms_content_id = %id, "cms_content_restored");
    get(pool, clock, id).await
}

// ---------------------------------------------------------------- jalur publik (F1-T94)

/// Konten situs yang sedang tayang untuk pengunjung tanpa login: tanpa status editorial, pelaku, atau data
/// hapus (US-1801 AC5: tanpa data pribadi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PublicContent {
    pub(super) id: Uuid,
    pub(super) content_type: ContentType,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) category: Option<String>,
    pub(super) site_page: Option<SitePage>,
    pub(super) image: Option<(Uuid, String)>,
    pub(super) link_target_type: Option<LinkTargetType>,
    pub(super) link_target_ref: Option<String>,
    pub(super) publish_start_at: OffsetDateTime,
    /// Batas akhir tayang, hanya untuk promo ("Berlaku sampai", TD-668 Q1); jenis lain selalu `None` (DTO
    /// menghilangkan field untuk jenis selain promo).
    pub(super) publish_end_at: Option<OffsetDateTime>,
}

/// Pertahanan kedua di atas query: hanya baris yang menurut aturan domain sedang tayang di kanal yang diminta
/// (`in_channel`: situs atau aplikasi pasien) yang keluar.
fn public_view(
    row: ContentRow,
    now: OffsetDateTime,
    in_channel: fn(Channel) -> bool,
) -> Result<Option<PublicContent>, ContentError> {
    let v = ContentView::from_row(row, now)?;
    if v.display_status != DisplayStatus::Live || !in_channel(v.channel) {
        return Ok(None);
    }
    let image = match (v.image_file_id, v.image_alt_text) {
        (Some(id), Some(alt)) => Some((id, alt)),
        // Dicegah ck_cms_content_image_alt_text untuk konten terjadwal.
        (Some(_), None) => return Err(ContentError::Internal("image_alt_text")),
        (None, _) => None,
    };
    Ok(Some(PublicContent {
        id: v.id,
        content_type: v.content_type,
        title: v.title,
        body: v.body,
        category: v.category,
        site_page: v.site_page,
        image,
        link_target_type: v.link_target_type,
        link_target_ref: v.link_target_ref,
        publish_start_at: parse(v.publish_start_at, "publish_start_at")?,
        publish_end_at: if v.content_type == ContentType::Promo {
            v.publish_end_at
        } else {
            None
        },
    }))
}

/// Halaman tetap situs yang sedang tayang (US-1801 AC1); tidak ada = 404 tanpa membedakan draf (AC3).
pub(super) async fn public_page(
    pool: &PgPool,
    clock: &dyn Clock,
    page: SitePage,
) -> Result<PublicContent, ContentError> {
    let now = clock.now();
    let row = repo::live_site_page(pool, page.as_str(), now)
        .await?
        .ok_or(ContentError::NotFound)?;
    public_view(row, now, Channel::includes_site)?.ok_or(ContentError::NotFound)
}

/// Satu konten situs yang sedang tayang (misalnya artikel); selain itu 404 (US-1801 AC3).
pub(super) async fn public_item(
    pool: &PgPool,
    clock: &dyn Clock,
    id: Uuid,
) -> Result<PublicContent, ContentError> {
    let now = clock.now();
    let row = repo::live_site_item(pool, id, now)
        .await?
        .ok_or(ContentError::NotFound)?;
    public_view(row, now, Channel::includes_site)?.ok_or(ContentError::NotFound)
}

/// Satu slot teks situs yang sedang tayang (CR-043).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PublicSiteText {
    pub(super) slot: TextSlot,
    pub(super) fields: BTreeMap<String, String>,
}

/// Semua teks situs yang sedang tayang (paling banyak satu per slot). Slot tanpa versi tayang tidak muncul;
/// situs memakai teks bawaannya. Pertahanan kedua di atas query: baris yang menurut aturan domain tidak tayang
/// atau tidak lengkap tidak dikeluarkan.
pub(super) async fn public_site_texts(
    pool: &PgPool,
    clock: &dyn Clock,
) -> Result<Vec<PublicSiteText>, ContentError> {
    let now = clock.now();
    let rows = repo::live_site_texts(pool, now).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let v = ContentView::from_row(row, now)?;
        if v.display_status != DisplayStatus::Live || v.content_type != ContentType::SiteText {
            continue;
        }
        let (Some(slot), Some(fields)) = (v.text_slot, v.text_fields) else {
            return Err(ContentError::Internal("text_fields"));
        };
        out.push(PublicSiteText { slot, fields });
    }
    Ok(out)
}

/// Saringan daftar publik.
#[derive(Debug, Clone, Default)]
pub(super) struct PublicQuery {
    pub(super) site_page: Option<SitePage>,
    pub(super) content_type: Option<ContentType>,
    pub(super) cursor: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

/// Daftar konten situs yang sedang tayang, urut jadwal tayang terbaru.
pub(super) async fn public_items(
    pool: &PgPool,
    clock: &dyn Clock,
    q: PublicQuery,
) -> Result<(Vec<PublicContent>, Meta), ContentError> {
    let limit = page_size(q.limit)?;
    let now = clock.now();
    let mut rows = repo::live_site_items(
        pool,
        &repo::PublicFilter {
            site_page: q.site_page.map(SitePage::as_str),
            content_type: q.content_type.map(ContentType::as_str),
            after_id: q.cursor,
            limit: limit.saturating_add(1),
            now,
        },
    )
    .await?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| ContentError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(p) = public_view(r, now, Channel::includes_site)? {
            items.push(p);
        }
    }
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

// ---------------------------------------------------------------- aplikasi pasien (US-1102)

/// Satu konten kanal aplikasi pasien yang sedang tayang (US-1102 AC1, AC2: tujuan tautan banner yang tidak lagi
/// tersedia = 404, aplikasi menampilkan "konten tidak tersedia").
pub(super) async fn app_item(
    pool: &PgPool,
    clock: &dyn Clock,
    id: Uuid,
) -> Result<PublicContent, ContentError> {
    let now = clock.now();
    let row = repo::live_app_item(pool, id, now)
        .await?
        .ok_or(ContentError::NotFound)?;
    public_view(row, now, Channel::includes_app)?.ok_or(ContentError::NotFound)
}

/// Saringan daftar konten aplikasi pasien.
#[derive(Debug, Clone, Default)]
pub(super) struct AppQuery {
    pub(super) content_type: Option<ContentType>,
    pub(super) cursor: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

/// Daftar konten kanal aplikasi pasien yang sedang tayang (banner, halaman info, artikel, promo), urut jadwal tayang
/// terbaru (US-1102 AC1).
pub(super) async fn app_items(
    pool: &PgPool,
    clock: &dyn Clock,
    q: AppQuery,
) -> Result<(Vec<PublicContent>, Meta), ContentError> {
    let limit = page_size(q.limit)?;
    let now = clock.now();
    let mut rows = repo::live_app_items(
        pool,
        &repo::AppFilter {
            content_type: q.content_type.map(ContentType::as_str),
            after_id: q.cursor,
            limit: limit.saturating_add(1),
            now,
        },
    )
    .await?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| ContentError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(p) = public_view(r, now, Channel::includes_app)? {
            items.push(p);
        }
    }
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

// ---------------------------------------------------------------- gambar konten (F1-T93)

pub(super) fn file_error(e: FileError) -> ContentError {
    match e {
        FileError::NotFound => ContentError::NotFound,
        FileError::TooLarge => ContentError::PayloadTooLarge,
        FileError::UnsupportedType => ContentError::UnsupportedMediaType,
        FileError::Validation(v) => ContentError::Validation(v),
        FileError::StorageUnavailable | FileError::Busy => ContentError::Unavailable,
        FileError::Internal(what) => ContentError::Internal(what),
    }
}

/// Slot unggah gambar konten (ADR-018: URL bertanda tangan berumur pendek, nama objek UUID; jenis dan
/// ukuran dari isi diperiksa setelah unggah). Pemilik slot = akun admin pemanggil.
pub(super) async fn create_image_slot(
    pool: &PgPool,
    clock: &dyn Clock,
    files: &FileStorage,
    actor: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, ContentError> {
    platform::create_upload_slot(
        pool,
        clock,
        files,
        UploadSlotRequest {
            owner_account_id: actor.account_id(),
            purpose: UploadPurpose::ContentImage,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(file_error)
}

/// Teks alternatif gambar: wajib saat gambar dipasang (US-1802 AC5, guideline §7), 1-300 karakter.
fn alt_text(raw: &str) -> Result<String, ContentError> {
    let a = raw.trim();
    if a.is_empty() {
        return Err(ContentError::Validation(vec![FieldError::new(
            "image_alt_text",
            "required",
            "Teks alternatif gambar wajib diisi",
        )]));
    }
    if a.chars().count() > domain::ALT_TEXT_MAX {
        return Err(ContentError::Validation(vec![FieldError::new(
            "image_alt_text",
            "too_long",
            format!("Maksimal {} karakter", domain::ALT_TEXT_MAX),
        )]));
    }
    Ok(a.to_string())
}

/// Memasang gambar ke draf: validasi isi berkas di luar transaksi (KEPUTUSAN-125), lalu satu transaksi
/// yang memakai slot sekali (`stored_file`) dan menautkan gambar beserta teks alternatifnya. Gagal setelah
/// validasi = berkas hasil kode ulang dibuang.
pub(super) async fn attach_image(
    pool: &PgPool,
    clock: &dyn Clock,
    files: &FileStorage,
    actor: &Principal,
    id: Uuid,
    upload_slot_id: Uuid,
    image_alt_text: &str,
) -> Result<ContentView, ContentError> {
    let alt = alt_text(image_alt_text)?;
    // Periksa lebih dulu supaya slot tidak terpakai untuk konten yang tidak ada atau bukan draf.
    let row = repo::find(pool, id).await?.ok_or(ContentError::NotFound)?;
    let status = parse(
        EditorialStatus::parse(&row.editorial_status),
        "editorial_status",
    )?;
    if !domain::can_edit(status) {
        return Err(ContentError::StatusConflict);
    }
    let upload = platform::validate_upload(
        pool,
        clock,
        files,
        actor.account_id(),
        upload_slot_id,
        UploadPurpose::ContentImage,
    )
    .await
    .map_err(file_error)?;
    let result: Result<Uuid, ContentError> = async {
        let mut tx = pool.begin().await?;
        let locked = repo::lock(&mut tx, id)
            .await?
            .filter(|r| r.deleted_at.is_none())
            .ok_or(ContentError::NotFound)?;
        let status = parse(
            EditorialStatus::parse(&locked.editorial_status),
            "editorial_status",
        )?;
        if !domain::can_edit(status) {
            return Err(ContentError::StatusConflict);
        }
        let file_id = platform::record_stored_file(&mut tx, clock, &upload, None)
            .await
            .map_err(file_error)?;
        if !repo::set_image(&mut tx, id, actor.account_id(), file_id, &alt).await? {
            return Err(ContentError::StatusConflict);
        }
        tx.commit().await?;
        Ok(file_id)
    }
    .await;
    match result {
        Ok(file_id) => {
            tracing::info!(cms_content_id = %id, stored_file_id = %file_id, "cms_content_image_attached");
            get(pool, clock, id).await
        }
        Err(e) => {
            if platform::discard_validated(clock, files, upload)
                .await
                .is_err()
            {
                tracing::error!(cms_content_id = %id, "cms_content_image_discard_failed");
            }
            Err(e)
        }
    }
}

/// Gambar untuk endpoint publik: hanya bila dipakai konten yang sedang tayang di situs atau aplikasi pasien
/// (ADR-027 butir 5, SIT-02; US-1102 AC1: konten aplikasi juga dibaca tanpa login). Gambar draf, terjadwal, berakhir, terhapus, atau ID tebakan = 404 yang sama.
pub(super) async fn public_image(
    pool: &PgPool,
    clock: &dyn Clock,
    files: &FileStorage,
    stored_file_id: Uuid,
) -> Result<PublicFile, ContentError> {
    if !repo::image_is_live_public(pool, stored_file_id, clock.now()).await? {
        return Err(ContentError::NotFound);
    }
    platform::read_public_content_file(pool, clock, files, stored_file_id)
        .await
        .map_err(file_error)?
        .ok_or(ContentError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audit::{Source, SourceComponent};
    use foundation::{CorrelationId, FixedClock};
    use std::net::{IpAddr, Ipv4Addr};
    use time::macros::datetime;

    fn ctx() -> AuditContext {
        AuditContext::new(
            CorrelationId::default(),
            Source::component(SourceComponent::Backoffice)
                .ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 7)))
                .user_agent("Mozilla/5.0 uji"),
        )
    }

    fn actor() -> Actor {
        Actor::account(
            Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e0a),
            Code::new("rs_admin").unwrap(),
            vec![Code::new("content").unwrap()],
        )
    }

    // trace: US-1101 AC3
    #[test]
    fn deletion_and_restore_events_are_e16_without_reason_text() {
        let at = datetime!(2027-03-01 01:00:00 UTC);
        let clock = FixedClock::new(at);
        let id = Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e0b);
        let del = e16_event(SoftDeleteAction::Deleted, actor(), id, at, &ctx())
            .unwrap()
            .finish(&clock)
            .unwrap();
        let p = del.payload();
        assert_eq!(p["event_code"], "e_16");
        assert_eq!(p["action_name"], "cms_content_deleted");
        assert_eq!(p["object_type"], "cms_content");
        assert_eq!(p["object_id"], id.hyphenated().to_string());
        assert_eq!(p["actor_account_type"], "rs_admin");
        assert_eq!(p["actor_roles"], serde_json::json!(["content"]));
        assert_eq!(p["source_component"], "backoffice");
        assert_eq!(p["source_ip"], "10.0.0.7");
        assert_eq!(p["outcome"], "success");
        assert_eq!(
            p["changed_fields"],
            serde_json::json!(["deleted_at", "delete_reason"])
        );
        assert_eq!(p["after_values"]["deleted_at"], "2027-03-01T01:00:00Z");
        assert!(p.get("before_values").is_none_or(|v| v.is_null()));
        assert!(p["after_values"].get("delete_reason").is_none());
        let res = e16_event(SoftDeleteAction::Restored, actor(), id, at, &ctx())
            .unwrap()
            .finish(&clock)
            .unwrap();
        let p = res.payload();
        assert_eq!(p["action_name"], "cms_content_restored");
        assert_eq!(p["before_values"]["deleted_at"], "2027-03-01T01:00:00Z");
    }

    #[test]
    fn audit_policy_is_valid_and_rejects_unknown_fields() {
        let at = datetime!(2027-03-01 01:00:00 UTC);
        let ev = AuditEvent::new(
            EventCode::E16,
            Code::new("cms_content_deleted").unwrap(),
            actor(),
            ObjectRef::with_uuid(&CMS_CONTENT_OBJECT, Uuid::from_u128(1)),
        )
        .change(FieldChange::new("title", None, Some(Value::text("x"))))
        .outcome(Outcome::success())
        .context(&ctx());
        assert!(ev.finish(&FixedClock::new(at)).is_err());
    }
}
