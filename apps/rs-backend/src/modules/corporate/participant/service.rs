//! Use case peserta perusahaan oleh HR (CR-051 US-1918; T1 isolasi tenant ADR-028 dan data pribadi).
//!
//! **Isolasi tenant** (ADR-028 butir 1, US-1918 AC11): perusahaan selalu dari `CorporateScope` (keanggotaan sesi), tidak
//! pernah dari permintaan. Daftar memfilter perusahaan di query; rute ber-ID membaca pemilik lalu
//! `authz::corporate_object` (peserta perusahaan lain = `404` yang sama dengan tidak ada, percobaannya dicatat di
//! security log, KEPUTUSAN-1452), kemudian membaca/menulis dengan filter perusahaan lagi (pertahanan berlapis).
//!
//! **Audit** (US-1918 AC7, AC8; ADR-005): buat dan ubah = E-18 berisi nama field saja; hapus lunak = E-16 berisi
//! `deleted_at` dan nama field `delete_reason`; buka detail = E-05 yang di-commit sebelum data dikembalikan (gagal
//! mencatat = tanpa data). Nilai data pribadi tidak pernah masuk event atau log ([`PARTICIPANT_POLICY`] hanya
//! `name_only`). Subjek data setiap event = peserta itu (`corporate_participant`, ADR-028 butir 7, TD-510).
//!
//! **Kiriman ganda** (US-1918 AC13, KU-05, coding-standards §5.2): klien membuat `corporate_participant_id` (UUIDv7). ID yang sudah
//! dipakai perusahaan yang sama, belum dihapus, dengan data normal yang sama = ulangan (`200`, tanpa efek); selain itu
//! (perusahaan lain, sudah dihapus, data berbeda) `409` `3006` tanpa membuka isinya. Grup pilihan tidak ikut
//! dibandingkan: ulangan mengembalikan peserta dengan grupnya saat ini (KEPUTUSAN-1503).
//!
//! **Duplikat** (US-1918 AC5, KEPUTUSAN-1420): email, nomor HP, atau nomor induk karyawan yang sama dengan peserta aktif
//! lain di perusahaan yang sama = `409` `3126` dengan galat per field; perusahaan lain tidak diperiksa (tanpa bocor).
//! Dua penulisan bersamaan diputuskan indeks unik parsial; yang kalah dipetakan ke galat yang sama.
//!
//! **Grup** (CR-051 P3; US-1918 AC1-AC3, AC10, AC11): daftar dan detail memuat grup aktif peserta; daftar dapat disaring
//! satu grup milik perusahaan (grup perusahaan lain, tidak ada, atau terhapus `404`, yang lain tercatat) atau "Tanpa
//! grup"; tambah peserta dapat sekaligus memasukkannya ke grup (semua grup harus aktif milik perusahaan, selain itu
//! `404` tanpa efek, dengan E-18 per grup seperti tambah anggota); hapus peserta mengakhiri semua keanggotaannya di
//! transaksi yang sama (KEPUTUSAN-1426).

use super::domain::{
    self, GroupFilter, ParticipantData, RawParticipant, Search, changed_fields, filled_fields,
};
use super::group_service;
use super::repo::{self, ListQuery, ParticipantRow};
use crate::modules::corporate::billing::domain::wib_date;
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{CorporateClientStatus, CorporateScope, corporate_object};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid};
use sqlx::PgPool;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Pola rute (security log; bukan URL berisi ID).
pub(super) const LIST_ROUTE: &str = "/v1/corporate/participants";
pub(super) const DETAIL_ROUTE: &str = "/v1/corporate/participants/{corporate_participant_id}";
pub(super) const DELETE_ROUTE: &str =
    "/v1/corporate/participants/{corporate_participant_id}/delete";

const CREATED_ACTION: &str = "corporate_participant_created";
const UPDATED_ACTION: &str = "corporate_participant_updated";
const DELETED_ACTION: &str = "corporate_participant_deleted";
const OPENED_ACTION: &str = "corporate_participant_opened";

/// Kebijakan audit objek peserta (daftar izin, ADR-009 butir 7): semua data pribadi hanya nama field; NIK tidak
/// terdaftar sehingga pustaka menolak event yang mencoba mencatatnya.
static PARTICIPANT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    audit::CORPORATE_PARTICIPANT_OBJECT_TYPE,
    &[
        FieldRule::name_only("full_name"),
        FieldRule::name_only("email"),
        FieldRule::name_only("phone"),
        FieldRule::name_only("birth_date"),
        FieldRule::name_only("employee_number"),
        FieldRule::name_only("delete_reason"),
        FieldRule::value("deleted_at"),
        // CR-051 P3: jumlah grup aktif peserta (tambah dengan grup, hapus mengakhiri keanggotaan); tanpa nama grup.
        FieldRule::value("group_count"),
    ],
);

/// Grup aktif tempat peserta menjadi anggota (US-1918 AC1).
pub(super) struct GroupTag {
    pub(super) id: Uuid,
    pub(super) name: String,
}

/// Peserta lengkap beserta grupnya.
pub(super) struct ParticipantView {
    pub(super) row: ParticipantRow,
    pub(super) groups: Vec<GroupTag>,
    /// Pesanan aktif yang memuat peserta (snapshot; US-1918 AC10, KEPUTUSAN-1611).
    pub(super) active_order_count: i64,
}

/// Satu peserta di daftar: kontak tersamar (KEPUTUSAN-1422).
pub(super) struct ListItem {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) email_masked: Option<String>,
    pub(super) phone_masked: Option<String>,
    pub(super) employee_number: Option<String>,
    pub(super) groups: Vec<GroupTag>,
}

/// Isian daftar yang sudah dibaca handler.
pub(super) struct ListInput<'a> {
    pub(super) q: Option<&'a str>,
    pub(super) group_id: Option<&'a str>,
    pub(super) ungrouped: Option<bool>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Hasil pembuatan.
pub(super) enum Created {
    New(ParticipantView),
    /// Kiriman ulang KU-05: peserta yang sama, tanpa efek.
    Replayed(ParticipantView),
}

pub(super) fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL, misalnya email pada pelanggaran unik); tidak diteruskan (TD-03).
    CorporateError::Database
}

pub(super) fn invalid(e: FieldError) -> CorporateError {
    CorporateError::Validation(vec![e])
}

/// Pertahanan berlapis: middleware kebijakan `corporate_hr` sudah hanya meloloskan perusahaan Aktif (US-1918 AC12).
pub(super) fn require_active(scope: &CorporateScope) -> Result<(), CorporateError> {
    if scope.client_status() == CorporateClientStatus::Active {
        Ok(())
    } else {
        Err(CorporateError::Forbidden)
    }
}

/// IP klien wajib (TD-22, gagal-tertutup): tanpa IP event audit aksi pengguna tidak dapat ditulis (PRD §7.2).
pub(super) fn client_ip(
    scope: &CorporateScope,
    route: &'static str,
) -> Result<IpAddr, CorporateError> {
    scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

pub(super) fn actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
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

pub(super) fn context(scope: &CorporateScope, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    )
}

fn event(
    code: EventCode,
    action: &'static str,
    actor: Actor,
    ctx: &AuditContext,
    client_id: Uuid,
    id: Uuid,
    version: i32,
) -> Result<AuditEvent, CorporateError> {
    let action = Code::new(action).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        code,
        action,
        actor,
        ObjectRef::with_uuid(&PARTICIPANT_POLICY, id).version(version),
    )
    .subject(Subject::corporate_participant(id))
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(ctx))
}

/// E-18 pembuatan peserta berisi nama field yang terisi (tambah satu peserta dan impor, CR-051 P5).
pub(super) fn created_event(
    actor: Actor,
    ctx: &AuditContext,
    client_id: Uuid,
    id: Uuid,
    data: &ParticipantData,
) -> Result<AuditEvent, CorporateError> {
    Ok(with_fields(
        event(EventCode::E18, CREATED_ACTION, actor, ctx, client_id, id, 1)?,
        &filled_fields(data),
    ))
}

fn with_fields(mut e: AuditEvent, fields: &[&'static str]) -> AuditEvent {
    for f in fields {
        e = e.change(FieldChange::changed(f));
    }
    e
}

/// Jumlah sebagai nilai audit (bilangan kecil; tanpa data pribadi).
pub(super) fn count_value(n: u64) -> Result<Value, CorporateError> {
    i64::try_from(n)
        .map(Value::Int)
        .map_err(|_| CorporateError::Internal("count"))
}

pub(super) fn audited<T>(
    r: Result<T, AuditedTxError<CorporateError>>,
) -> Result<T, CorporateError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    })
}

/// Pemilik peserta `id` lewat `authz::corporate_object` (perusahaan lain = `404`, tercatat).
async fn owned(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    id: Uuid,
) -> Result<Uuid, CorporateError> {
    let owner = repo::participant_owner(pool, id).await.map_err(db)?;
    corporate_object(scope, route, owner, |c| *c).map_err(|_| CorporateError::NotFound)
}

/// Pemeriksaan kepemilikan rute ber-ID sebelum badan permintaan dibaca (harness isolasi H-18: objek perusahaan lain
/// selalu `404`, apa pun isinya). ID bukan UUID = `404`.
pub(super) async fn authorize(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    raw_id: &str,
) -> Result<Uuid, CorporateError> {
    require_active(scope)?;
    let id = Uuid::parse_str(raw_id).map_err(|_| CorporateError::NotFound)?;
    owned(pool, scope, route, id).await?;
    Ok(id)
}

fn duplicate_errors(c: &repo::Conflicts) -> Vec<FieldError> {
    let mut v = Vec::new();
    if c.email {
        v.push(FieldError::new(
            "email",
            "duplicate",
            "Email sudah dipakai peserta lain di perusahaan Anda",
        ));
    }
    if c.phone {
        v.push(FieldError::new(
            "phone",
            "duplicate",
            "Nomor HP sudah dipakai peserta lain di perusahaan Anda",
        ));
    }
    if c.employee_number {
        v.push(FieldError::new(
            "employee_number",
            "duplicate",
            "Nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda",
        ));
    }
    v
}

/// Pelanggaran indeks unik parsial dari penulisan bersamaan = galat duplikat per field yang sama.
fn unique_violation(e: &sqlx::Error) -> Option<CorporateError> {
    let c = e.as_database_error().and_then(|d| d.constraint())?;
    let conflicts = repo::Conflicts {
        email: c == repo::UNIQUE_EMAIL,
        phone: c == repo::UNIQUE_PHONE,
        employee_number: c == repo::UNIQUE_EMPLOYEE_NUMBER,
    };
    let errors = duplicate_errors(&conflicts);
    (!errors.is_empty()).then_some(CorporateError::ParticipantDuplicate(errors))
}

fn is_pk_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .is_some_and(|c| c == repo::PK)
}

fn validated(
    raw: &RawParticipant<'_>,
    clock: &dyn Clock,
) -> Result<ParticipantData, CorporateError> {
    domain::validate(raw, wib_date(clock.now())).map_err(CorporateError::Validation)
}

/// Grup aktif peserta `ids` milik `client_id`, dikelompokkan per peserta (urutan `ids`).
async fn groups_by_participant(
    pool: &PgPool,
    client_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<Vec<GroupTag>>, CorporateError> {
    let refs = repo::groups_of(pool, client_id, ids).await.map_err(db)?;
    let mut out: Vec<Vec<GroupTag>> = ids.iter().map(|_| Vec::new()).collect();
    for r in refs {
        if let Some(slot) = ids
            .iter()
            .position(|i| *i == r.participant_id)
            .and_then(|p| out.get_mut(p))
        {
            slot.push(GroupTag {
                id: r.group_id,
                name: r.name,
            });
        }
    }
    Ok(out)
}

/// Peserta `row` milik `client_id` beserta grup aktifnya.
async fn view(
    pool: &PgPool,
    client_id: Uuid,
    row: ParticipantRow,
) -> Result<ParticipantView, CorporateError> {
    let groups = groups_by_participant(pool, client_id, &[row.id])
        .await?
        .pop()
        .unwrap_or_default();
    let active_order_count = repo::active_order_count(pool, client_id, row.id)
        .await
        .map_err(db)?;
    Ok(ParticipantView {
        row,
        groups,
        active_order_count,
    })
}

/// Daftar peserta aktif perusahaan pemanggil, urut nama, berhalaman kursor (US-1918 AC1, AC2; US-1919 AC8).
pub(super) async fn list(
    pool: &PgPool,
    scope: &CorporateScope,
    input: &ListInput<'_>,
) -> Result<(Vec<ListItem>, Meta), CorporateError> {
    require_active(scope)?;
    let mut errors = Vec::new();
    let search = domain::parse_search(input.q).unwrap_or_else(|e| {
        errors.push(e);
        None
    });
    let group = domain::parse_group_filter(input.group_id, input.ungrouped).unwrap_or_else(|e| {
        errors.push(e);
        GroupFilter::All
    });
    let cursor = domain::parse_cursor(input.cursor).unwrap_or_else(|e| {
        errors.push(e);
        None
    });
    let limit = domain::page_size(input.limit).unwrap_or_else(|e| {
        errors.push(e);
        domain::DEFAULT_PAGE_SIZE
    });
    if !errors.is_empty() {
        return Err(CorporateError::Validation(errors));
    }
    let client_id = scope.corporate_client_id();
    // US-1918 AC2, AC11: grup harus aktif milik perusahaan pemanggil; perusahaan lain, tidak ada, atau terhapus = 404
    // (perusahaan lain tercatat di security log).
    let (group_id, ungrouped) = match group {
        GroupFilter::Group(g) => {
            group_service::require_active_group(pool, scope, LIST_ROUTE, g).await?;
            (Some(g), false)
        }
        GroupFilter::Ungrouped => (None, true),
        GroupFilter::All => (None, false),
    };
    let after = match cursor {
        None => None,
        Some(id) => {
            let key = repo::cursor_key(pool, client_id, id).await.map_err(db)?;
            match key {
                Some(k) => Some((k, id)),
                None => {
                    return Err(invalid(FieldError::new(
                        "cursor",
                        "invalid_format",
                        "Cursor tidak valid",
                    )));
                }
            }
        }
    };
    let (text, phone) = match &search {
        Some(Search {
            text_pattern,
            phone_pattern,
        }) => (Some(text_pattern.as_str()), phone_pattern.as_deref()),
        None => (None, None),
    };
    let mut rows = repo::list(
        pool,
        &ListQuery {
            client_id,
            text_pattern: text,
            phone_pattern: phone,
            after,
            limit: limit.saturating_add(1),
            group: group_id,
            ungrouped,
        },
    )
    .await
    .map_err(db)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let groups = groups_by_participant(pool, client_id, &ids).await?;
    let items = rows
        .into_iter()
        .zip(groups)
        .map(|(r, groups)| ListItem {
            id: r.id,
            full_name: r.full_name,
            email_masked: r.email.as_deref().map(domain::mask_email),
            phone_masked: r.phone.as_deref().map(domain::mask_phone),
            employee_number: r.employee_number,
            groups,
        })
        .collect();
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Keputusan KU-05 atas ID yang sudah ada: ulangan atau konflik `3006`.
async fn replay(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
    data: &ParticipantData,
) -> Result<Option<ParticipantRow>, CorporateError> {
    let Some(any) = repo::by_id_any_company(pool, id).await.map_err(db)? else {
        return Ok(None);
    };
    if any.corporate_client_id == client_id && !any.deleted && any.row.data() == *data {
        Ok(Some(any.row))
    } else {
        Err(CorporateError::IdempotencyConflict)
    }
}

/// Membuat peserta (US-1918 AC3-AC6) dengan ID dari klien, opsional langsung menjadi anggota `raw_group_ids`.
pub(super) async fn create(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    raw_id: &str,
    raw: &RawParticipant<'_>,
    raw_group_ids: Option<&[String]>,
) -> Result<Created, CorporateError> {
    require_active(scope)?;
    let mut errors = Vec::new();
    let id = domain::client_id(raw_id).map_err(|e| errors.push(e)).ok();
    let data = match domain::validate(raw, wib_date(clock.now())) {
        Ok(d) => Some(d),
        Err(mut e) => {
            errors.append(&mut e);
            None
        }
    };
    let group_ids = domain::create_group_ids(raw_group_ids)
        .map_err(|e| errors.push(e))
        .ok();
    let (Some(id), Some(data), Some(group_ids)) = (id, data, group_ids) else {
        return Err(CorporateError::Validation(errors));
    };
    let client_id = scope.corporate_client_id();
    if let Some(row) = replay(pool, client_id, id, &data).await? {
        return Ok(Created::Replayed(view(pool, client_id, row).await?));
    }
    // US-1918 AC11: grup perusahaan lain = 404 seperti tidak ada (tercatat), sebelum transaksi.
    group_service::require_owned_groups(pool, scope, LIST_ROUTE, &group_ids).await?;
    let ip = client_ip(scope, LIST_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    let tx_data = data.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let c = repo::conflicts(&mut *conn, client_id, id, &tx_data)
                .await
                .map_err(db)?;
            let dup = duplicate_errors(&c);
            if !dup.is_empty() {
                return Err(CorporateError::ParticipantDuplicate(dup));
            }
            let row = repo::insert(&mut *conn, id, client_id, account_id, &tx_data)
                .await
                .map_err(|e| {
                    if is_pk_violation(&e) {
                        CorporateError::IdempotencyConflict
                    } else {
                        unique_violation(&e).unwrap_or(CorporateError::Database)
                    }
                })?;
            let mut created = with_fields(
                event(
                    EventCode::E18,
                    CREATED_ACTION,
                    tx_actor.clone(),
                    &ctx,
                    client_id,
                    row.id,
                    row.version,
                )?,
                &filled_fields(&tx_data),
            );
            let mut events = Vec::new();
            if !group_ids.is_empty() {
                events = group_service::join_groups(
                    &mut *conn, &tx_actor, &ctx, client_id, account_id, &group_ids, row.id,
                )
                .await?;
                created = created.change(FieldChange::new(
                    "group_count",
                    None,
                    Some(count_value(
                        u64::try_from(group_ids.len()).unwrap_or(u64::MAX),
                    )?),
                ));
            }
            events.insert(0, created);
            Ok((row, events))
        })
    })
    .await;
    match result {
        Ok(row) => Ok(Created::New(view(pool, client_id, row).await?)),
        // Kalah bersaing atas ID yang sama: transaksi sudah batal; diputuskan seperti kiriman ulang.
        Err(AuditedTxError::Work(CorporateError::IdempotencyConflict)) => {
            match replay(pool, client_id, id, &data).await? {
                Some(row) => Ok(Created::Replayed(view(pool, client_id, row).await?)),
                None => Err(CorporateError::Internal("participant_id_race")),
            }
        }
        other => {
            let row = audited(other)?;
            Ok(Created::New(view(pool, client_id, row).await?))
        }
    }
}

/// Detail satu peserta perusahaan pemanggil (US-1918 AC7). E-05 di-commit sebelum data dikembalikan.
pub(super) async fn detail(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    id: Uuid,
) -> Result<ParticipantView, CorporateError> {
    require_active(scope)?;
    let client_id = owned(pool, scope, DETAIL_ROUTE, id).await?;
    let ip = client_ip(scope, DETAIL_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let row = audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let row = repo::find(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                let e = event(
                    EventCode::E05,
                    OPENED_ACTION,
                    tx_actor,
                    &ctx,
                    client_id,
                    row.id,
                    row.version,
                )?;
                Ok((row, vec![e]))
            })
        })
        .await,
    )?;
    view(pool, client_id, row).await
}

/// Ubah tanpa perubahan data: tidak ditulis dan tanpa event (pustaka audit menolak transaksi tanpa event).
enum UpdateFail {
    Corporate(CorporateError),
    Unchanged(ParticipantRow),
}

impl From<CorporateError> for UpdateFail {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

/// Mengubah peserta `id` (US-1918 AC3-AC6, AC8, AC9). `version` dari detail yang dilihat HR; berbeda dari versi tersimpan =
/// `409` `3127` (KEPUTUSAN-1450). Data sama persis = jawaban versi tersimpan tanpa penulisan. Grup tidak diubah di sini
/// (lewat endpoint anggota grup, US-1919 AC5-AC6).
pub(super) async fn update(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    id: Uuid,
    version: i32,
    raw: &RawParticipant<'_>,
) -> Result<ParticipantView, CorporateError> {
    require_active(scope)?;
    let data = validated(raw, clock)?;
    let client_id = scope.corporate_client_id();
    let ip = client_ip(scope, DETAIL_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let current = repo::lock(&mut *conn, client_id, id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            if current.version != version {
                return Err(CorporateError::ParticipantVersionConflict.into());
            }
            let changed = changed_fields(&current.data(), &data);
            if changed.is_empty() {
                return Err(UpdateFail::Unchanged(current));
            }
            let c = repo::conflicts(&mut *conn, client_id, id, &data)
                .await
                .map_err(db)?;
            let dup = duplicate_errors(&c);
            if !dup.is_empty() {
                return Err(CorporateError::ParticipantDuplicate(dup).into());
            }
            let row = repo::update(&mut *conn, client_id, id, version, account_id, &data)
                .await
                .map_err(|e| unique_violation(&e).unwrap_or(CorporateError::Database))?
                .ok_or(CorporateError::ParticipantVersionConflict)?;
            let e = with_fields(
                event(
                    EventCode::E18,
                    UPDATED_ACTION,
                    tx_actor,
                    &ctx,
                    client_id,
                    row.id,
                    row.version,
                )?,
                &changed,
            );
            Ok((row, vec![e]))
        })
    })
    .await;
    let row = match result {
        Ok(row) | Err(AuditedTxError::Work(UpdateFail::Unchanged(row))) => row,
        Err(AuditedTxError::Work(UpdateFail::Corporate(e))) => return Err(e),
        Err(AuditedTxError::Audit(_)) => return Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => return Err(CorporateError::Database),
    };
    view(pool, client_id, row).await
}

/// Hapus lunak peserta `id` dengan alasan wajib (US-1918 AC10, ADR-003). Peserta hilang dari daftar dan detail; email,
/// nomor HP, dan nomor induk karyawannya dapat dipakai peserta baru. Semua keanggotaan grupnya berakhir di transaksi
/// yang sama (KEPUTUSAN-1426); snapshot pesanan tidak tersentuh.
pub(super) async fn delete(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    id: Uuid,
    raw_reason: &str,
) -> Result<OffsetDateTime, CorporateError> {
    require_active(scope)?;
    let reason = domain::delete_reason(raw_reason).map_err(invalid)?;
    let client_id = scope.corporate_client_id();
    let ip = client_ip(scope, DELETE_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let current = repo::lock(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                let deleted_at = repo::soft_delete(&mut *conn, client_id, id, account_id, &reason)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                let ended =
                    repo::end_memberships_of_participant(&mut *conn, client_id, id, account_id)
                        .await
                        .map_err(db)?;
                let mut e = event(
                    EventCode::E16,
                    DELETED_ACTION,
                    tx_actor,
                    &ctx,
                    client_id,
                    id,
                    current.version.saturating_add(1),
                )?
                .change(FieldChange::new(
                    "deleted_at",
                    None,
                    Some(Value::Timestamp(deleted_at)),
                ))
                .change(FieldChange::changed("delete_reason"));
                if ended > 0 {
                    e = e.change(FieldChange::new(
                        "group_count",
                        Some(count_value(ended)?),
                        Some(Value::Int(0)),
                    ));
                }
                Ok((deleted_at, vec![e]))
            })
        })
        .await,
    )
}
