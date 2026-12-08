//! Use case grup peserta perusahaan oleh HR (CR-051 P3, US-1919; T1 isolasi tenant ADR-028).
//!
//! **Isolasi tenant** (US-1919 AC9, KU-03): perusahaan selalu dari `CorporateScope`. Rute ber-ID grup membaca pemilik
//! lalu `authz::corporate_object` sebelum badan permintaan dibaca (grup perusahaan lain = `404` `3001` identik dengan
//! tidak ada, tercatat di security log, KEPUTUSAN-1452). ID peserta di kiriman anggota diperiksa dengan cara yang sama:
//! satu saja yang bukan peserta aktif perusahaan pemanggil (perusahaan lain, tidak ada, atau terhapus, AC10) membuat
//! seluruh kiriman `404` tanpa perubahan apa pun (KEPUTUSAN-1501). Di database, FK komposit tenant keanggotaan menolak
//! grup dan peserta dari perusahaan berbeda.
//!
//! **Kunci**: penulisan keanggotaan mengunci grup (`FOR UPDATE`) lalu peserta (`FOR SHARE`, urut ID), sehingga hapus
//! grup, hapus peserta, dan tambah/keluarkan anggota pada grup yang sama berurutan, dan jumlah anggota di audit tepat.
//!
//! **Audit** (US-1919 AC2, AC4-AC7, KEPUTUSAN-1421, ADR-005): buat dan ganti nama = E-18 dengan nama field `name` saja
//! (nama grup tidak pernah dicatat); tambah/keluarkan anggota = E-18 dengan jumlah anggota sebelum dan sesudah, tanpa
//! ID atau data peserta; hapus = E-16 dengan `deleted_at`, nama field `delete_reason`, dan jumlah keanggotaan yang ikut
//! berakhir. Kiriman tanpa perubahan (semua sudah/bukan anggota, nama sama) tidak menulis dan tanpa event.
//!
//! **Kiriman ganda** (KU-05, coding-standards §5.2): klien membuat `corporate_participant_group_id` (UUIDv7); ID yang
//! sudah dipakai perusahaan yang sama, belum dihapus, dengan nama sama = ulangan (`200`); selain itu `409` `3006`.

use super::domain;
use super::group_repo::{self as repo, GroupRow};
use super::service::{
    self, ListInput, ListItem, actor, audited, client_ip, context, db, invalid, require_active,
};
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Value, in_audited_tx,
};
use authz::{CorporateScope, corporate_object};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Pola rute (security log; bukan URL berisi ID).
pub(super) const LIST_ROUTE: &str = "/v1/corporate/participant-groups";
pub(super) const DETAIL_ROUTE: &str =
    "/v1/corporate/participant-groups/{corporate_participant_group_id}";
pub(super) const DELETE_ROUTE: &str =
    "/v1/corporate/participant-groups/{corporate_participant_group_id}/delete";
pub(super) const MEMBERS_ROUTE: &str =
    "/v1/corporate/participant-groups/{corporate_participant_group_id}/members";
pub(super) const MEMBERS_REMOVE_ROUTE: &str =
    "/v1/corporate/participant-groups/{corporate_participant_group_id}/members/remove";

/// Jenis objek audit grup peserta (DD A20 `corporate_participant_group`).
const GROUP_OBJECT_TYPE: &str = "corporate_participant_group";
const CREATED_ACTION: &str = "corporate_participant_group_created";
const RENAMED_ACTION: &str = "corporate_participant_group_renamed";
const DELETED_ACTION: &str = "corporate_participant_group_deleted";
const MEMBERS_ADDED_ACTION: &str = "corporate_participant_group_members_added";
const MEMBERS_REMOVED_ACTION: &str = "corporate_participant_group_members_removed";

/// Kebijakan audit objek grup (daftar izin, ADR-009 butir 7): nama grup hanya nama field (teks bebas HR yang dapat
/// memuat informasi sensitif, CR-051 §6.5); jumlah anggota sebagai bilangan.
static GROUP_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    GROUP_OBJECT_TYPE,
    &[
        FieldRule::name_only("name"),
        FieldRule::value("member_count"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Hasil pembuatan grup.
pub(super) enum GroupCreated {
    New(GroupRow),
    /// Kiriman ulang KU-05: grup yang sama, tanpa efek.
    Replayed(GroupRow),
}

/// Hasil tambah/keluarkan anggota.
pub(super) struct MembersChanged {
    /// Jumlah keanggotaan yang baru dibuat atau baru berakhir oleh kiriman ini.
    pub(super) changed: i64,
    /// Jumlah anggota aktif sesudahnya.
    pub(super) member_count: i64,
}

fn group_event(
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
        ObjectRef::with_uuid(&GROUP_POLICY, id).version(version),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(ctx))
}

fn member_count_change(before: i64, after: i64) -> FieldChange {
    FieldChange::new(
        "member_count",
        Some(Value::Int(before)),
        Some(Value::Int(after)),
    )
}

fn name_duplicate() -> CorporateError {
    CorporateError::ParticipantGroupNameDuplicate(vec![FieldError::new(
        "name",
        "duplicate",
        "Nama grup sudah dipakai grup lain di perusahaan Anda",
    )])
}

/// Pelanggaran indeks unik nama dari penulisan bersamaan = galat nama ganda yang sama.
fn is_constraint(e: &sqlx::Error, name: &str) -> bool {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .is_some_and(|c| c == name)
}

/// Pemilik grup `id` lewat `authz::corporate_object` (perusahaan lain = `404`, tercatat).
async fn owned(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    id: Uuid,
) -> Result<Uuid, CorporateError> {
    let owner = repo::group_owner(pool, id).await.map_err(db)?;
    corporate_object(scope, route, owner, |c| *c).map_err(|_| CorporateError::NotFound)
}

/// Pemeriksaan kepemilikan rute ber-ID grup sebelum badan permintaan dibaca (harness isolasi H-18). ID bukan UUID =
/// `404`. Grup terhapus milik sendiri lolos di sini dan dijawab `404` oleh use case (filter `deleted_at`).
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

/// Grup `id` harus aktif milik perusahaan pemanggil (saringan daftar peserta, US-1918 AC2/AC11).
pub(super) async fn require_active_group(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    id: Uuid,
) -> Result<(), CorporateError> {
    let client_id = owned(pool, scope, route, id).await?;
    repo::find(pool, client_id, id)
        .await
        .map_err(db)?
        .map(|_| ())
        .ok_or(CorporateError::NotFound)
}

/// Semua `ids` harus objek milik perusahaan pemanggil menurut `owners` (`(id, perusahaan)` yang ada); setiap ID milik
/// perusahaan lain dicatat lewat `authz::corporate_object`. Ada yang tidak cocok = `404`.
fn require_all_owned(
    scope: &CorporateScope,
    route: &'static str,
    ids: &[Uuid],
    owners: &[(Uuid, Uuid)],
) -> Result<(), CorporateError> {
    let mut ok = true;
    for id in ids {
        let found = owners.iter().find(|(i, _)| i == id).map(|(_, c)| *c);
        if corporate_object(scope, route, found, |c| *c).is_err() {
            ok = false;
        }
    }
    if ok {
        Ok(())
    } else {
        Err(CorporateError::NotFound)
    }
}

/// Grup `ids` harus milik perusahaan pemanggil (tambah peserta dengan grup, US-1918 AC3/AC11). Status hapus diperiksa
/// di transaksi ([`join_groups`]).
pub(super) async fn require_owned_groups(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    ids: &[Uuid],
) -> Result<(), CorporateError> {
    if ids.is_empty() {
        return Ok(());
    }
    let owners = repo::group_owners(pool, ids).await.map_err(db)?;
    require_all_owned(scope, route, ids, &owners)
}

/// Memasukkan peserta baru `participant_id` ke grup `group_ids` di transaksi pembuatan peserta: semua grup harus aktif
/// milik `client_id` (selain itu `404`, transaksi batal). Satu E-18 tambah anggota per grup.
pub(super) async fn join_groups(
    conn: &mut PgConnection,
    actor: &Actor,
    ctx: &AuditContext,
    client_id: Uuid,
    by: Uuid,
    group_ids: &[Uuid],
    participant_id: Uuid,
) -> Result<Vec<AuditEvent>, CorporateError> {
    let locked = repo::lock_groups(&mut *conn, client_id, group_ids)
        .await
        .map_err(db)?;
    if locked.len() != group_ids.len() {
        return Err(CorporateError::NotFound);
    }
    let mut events = Vec::with_capacity(locked.len());
    for (group_id, version) in locked {
        let before = repo::member_count(&mut *conn, client_id, group_id)
            .await
            .map_err(db)?;
        let added = repo::add_members(&mut *conn, client_id, group_id, &[participant_id], by)
            .await
            .map_err(db)?;
        let after = before.saturating_add(i64::try_from(added).unwrap_or(0));
        events.push(
            group_event(
                EventCode::E18,
                MEMBERS_ADDED_ACTION,
                actor.clone(),
                ctx,
                client_id,
                group_id,
                version,
            )?
            .change(member_count_change(before, after)),
        );
    }
    Ok(events)
}

/// E-18 tambah anggota grup `group_id` (versi `version`) dengan jumlah anggota sebelum dan sesudah (impor dengan grup
/// tujuan, CR-051 P5).
pub(super) fn members_added_event(
    actor: Actor,
    ctx: &AuditContext,
    client_id: Uuid,
    group_id: Uuid,
    version: i32,
    before: i64,
    after: i64,
) -> Result<AuditEvent, CorporateError> {
    Ok(group_event(
        EventCode::E18,
        MEMBERS_ADDED_ACTION,
        actor,
        ctx,
        client_id,
        group_id,
        version,
    )?
    .change(member_count_change(before, after)))
}

/// Daftar grup aktif perusahaan pemanggil dengan jumlah anggota, urut nama, berhalaman kursor (US-1919 AC1).
pub(super) async fn list(
    pool: &PgPool,
    scope: &CorporateScope,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<(Vec<GroupRow>, Meta), CorporateError> {
    require_active(scope)?;
    let mut errors = Vec::new();
    let cursor = domain::parse_cursor(cursor).unwrap_or_else(|e| {
        errors.push(e);
        None
    });
    let limit = domain::page_size(limit).unwrap_or_else(|e| {
        errors.push(e);
        domain::DEFAULT_PAGE_SIZE
    });
    if !errors.is_empty() {
        return Err(CorporateError::Validation(errors));
    }
    let client_id = scope.corporate_client_id();
    let after = match cursor {
        None => None,
        Some(id) => match repo::cursor_key(pool, client_id, id).await.map_err(db)? {
            Some(k) => Some((k, id)),
            None => {
                return Err(invalid(FieldError::new(
                    "cursor",
                    "invalid_format",
                    "Cursor tidak valid",
                )));
            }
        },
    };
    let mut rows = repo::list(pool, client_id, after, limit.saturating_add(1))
        .await
        .map_err(db)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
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

/// Keputusan KU-05 atas ID grup yang sudah ada: ulangan atau konflik `3006`.
async fn replay(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
    name: &str,
) -> Result<Option<GroupRow>, CorporateError> {
    let Some(any) = repo::group_by_id_any_company(pool, id).await.map_err(db)? else {
        return Ok(None);
    };
    if any.corporate_client_id == client_id && !any.deleted && any.name == name {
        repo::find(pool, client_id, id)
            .await
            .map_err(db)?
            .map(Some)
            .ok_or(CorporateError::IdempotencyConflict)
    } else {
        Err(CorporateError::IdempotencyConflict)
    }
}

/// Membuat grup (US-1919 AC2, AC3) dengan ID dari klien.
pub(super) async fn create(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    raw_id: &str,
    raw_name: &str,
) -> Result<GroupCreated, CorporateError> {
    require_active(scope)?;
    let mut errors = Vec::new();
    let id = domain::group_client_id(raw_id)
        .map_err(|e| errors.push(e))
        .ok();
    let name = domain::group_name(raw_name)
        .map_err(|e| errors.push(e))
        .ok();
    let (Some(id), Some(name)) = (id, name) else {
        return Err(CorporateError::Validation(errors));
    };
    let client_id = scope.corporate_client_id();
    if let Some(row) = replay(pool, client_id, id, &name).await? {
        return Ok(GroupCreated::Replayed(row));
    }
    let ip = client_ip(scope, LIST_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    let tx_name = name.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            if repo::name_taken(&mut *conn, client_id, id, &tx_name)
                .await
                .map_err(db)?
            {
                return Err(name_duplicate());
            }
            let row = repo::insert(&mut *conn, id, client_id, account_id, &tx_name)
                .await
                .map_err(|e| {
                    if is_constraint(&e, repo::PK) {
                        CorporateError::IdempotencyConflict
                    } else if is_constraint(&e, repo::UNIQUE_NAME) {
                        name_duplicate()
                    } else {
                        CorporateError::Database
                    }
                })?;
            let e = group_event(
                EventCode::E18,
                CREATED_ACTION,
                tx_actor,
                &ctx,
                client_id,
                row.id,
                row.version,
            )?
            .change(FieldChange::changed("name"));
            Ok((row, vec![e]))
        })
    })
    .await;
    match result {
        Ok(row) => Ok(GroupCreated::New(row)),
        // Kalah bersaing atas ID yang sama: transaksi sudah batal; diputuskan seperti kiriman ulang.
        Err(AuditedTxError::Work(CorporateError::IdempotencyConflict)) => {
            replay(pool, client_id, id, &name)
                .await?
                .map(GroupCreated::Replayed)
                .ok_or(CorporateError::Internal("participant_group_id_race"))
        }
        other => audited(other).map(GroupCreated::New),
    }
}

/// Detail grup aktif `id` milik pemanggil (nama, versi, jumlah anggota). Tanpa data peserta, sehingga tanpa E-05.
pub(super) async fn detail(
    pool: &PgPool,
    scope: &CorporateScope,
    id: Uuid,
) -> Result<GroupRow, CorporateError> {
    require_active(scope)?;
    let client_id = owned(pool, scope, DETAIL_ROUTE, id).await?;
    repo::find(pool, client_id, id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)
}

/// Kiriman tanpa perubahan: tidak ditulis dan tanpa event (pustaka audit menolak transaksi tanpa event).
enum Fail<T> {
    Corporate(CorporateError),
    Unchanged(T),
}

impl<T> From<CorporateError> for Fail<T> {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

fn settle<T>(r: Result<T, AuditedTxError<Fail<T>>>) -> Result<T, CorporateError> {
    match r {
        Ok(v) | Err(AuditedTxError::Work(Fail::Unchanged(v))) => Ok(v),
        Err(AuditedTxError::Work(Fail::Corporate(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

/// Mengganti nama grup `id` (US-1919 AC3, AC4). `version` dari detail atau daftar; berbeda = `409` `3129`. Nama sama
/// persis = jawaban versi tersimpan tanpa penulisan. Pesanan terkonfirmasi memakai snapshot nama (P4), tidak berubah.
pub(super) async fn rename(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    id: Uuid,
    version: i32,
    raw_name: &str,
) -> Result<GroupRow, CorporateError> {
    require_active(scope)?;
    let name = domain::group_name(raw_name).map_err(invalid)?;
    let client_id = scope.corporate_client_id();
    let ip = client_ip(scope, DETAIL_ROUTE)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    settle(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let (current_name, current_version) = repo::lock_group(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                if current_version != version {
                    return Err(CorporateError::ParticipantGroupVersionConflict.into());
                }
                if current_name == name {
                    let row = repo::find(&mut *conn, client_id, id)
                        .await
                        .map_err(db)?
                        .ok_or(CorporateError::NotFound)?;
                    return Err(Fail::Unchanged(row));
                }
                if repo::name_taken(&mut *conn, client_id, id, &name)
                    .await
                    .map_err(db)?
                {
                    return Err(name_duplicate().into());
                }
                let new_version =
                    repo::rename(&mut *conn, client_id, id, version, account_id, &name)
                        .await
                        .map_err(|e| {
                            if is_constraint(&e, repo::UNIQUE_NAME) {
                                name_duplicate()
                            } else {
                                CorporateError::Database
                            }
                        })?
                        .ok_or(CorporateError::ParticipantGroupVersionConflict)?;
                let row = repo::find(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                let e = group_event(
                    EventCode::E18,
                    RENAMED_ACTION,
                    tx_actor,
                    &ctx,
                    client_id,
                    id,
                    new_version,
                )?
                .change(FieldChange::changed("name"));
                Ok((row, vec![e]))
            })
        })
        .await,
    )
}

/// Hapus lunak grup `id` dengan alasan wajib (US-1919 AC7, ADR-003): semua keanggotaannya berakhir di transaksi yang
/// sama, pesertanya tidak terhapus, snapshot pesanan tidak tersentuh (KEPUTUSAN-1426).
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
                let (_, version) = repo::lock_group(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                let before = repo::member_count(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?;
                let deleted_at = repo::soft_delete(&mut *conn, client_id, id, account_id, &reason)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                repo::end_memberships_of_group(&mut *conn, client_id, id, account_id)
                    .await
                    .map_err(db)?;
                let e = group_event(
                    EventCode::E16,
                    DELETED_ACTION,
                    tx_actor,
                    &ctx,
                    client_id,
                    id,
                    version.saturating_add(1),
                )?
                .change(FieldChange::new(
                    "deleted_at",
                    None,
                    Some(Value::Timestamp(deleted_at)),
                ))
                .change(FieldChange::changed("delete_reason"))
                .change(member_count_change(before, 0));
                Ok((deleted_at, vec![e]))
            })
        })
        .await,
    )
}

/// Anggota aktif grup `id` (US-1919 AC8): tampilan, halaman, dan pencarian sama dengan daftar peserta (US-1918 AC1,
/// AC2). Kepemilikan grup sudah diperiksa [`authorize`].
pub(super) async fn members(
    pool: &PgPool,
    scope: &CorporateScope,
    id: Uuid,
    q: Option<&str>,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<(Vec<ListItem>, Meta), CorporateError> {
    let group = id.hyphenated().to_string();
    service::list(
        pool,
        scope,
        &ListInput {
            q,
            group_id: Some(&group),
            ungrouped: None,
            cursor,
            limit,
        },
    )
    .await
}

/// Arah perubahan keanggotaan.
#[derive(Clone, Copy)]
pub(super) enum Membership {
    Add,
    Remove,
}

/// Menambah (US-1919 AC5) atau mengeluarkan (AC6) peserta `raw_ids` (1-500) di grup `id`. Semua ID harus peserta aktif
/// perusahaan pemanggil (selain itu `404` tanpa perubahan, AC9/AC10). Tambah: yang sudah anggota tidak digandakan;
/// keluarkan: yang bukan anggota dilewati; peserta tetap ada di daftar dan grup lain.
pub(super) async fn change_members(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    id: Uuid,
    raw_ids: &[String],
    direction: Membership,
) -> Result<MembersChanged, CorporateError> {
    require_active(scope)?;
    let ids = domain::member_ids(raw_ids).map_err(invalid)?;
    let route = match direction {
        Membership::Add => MEMBERS_ROUTE,
        Membership::Remove => MEMBERS_REMOVE_ROUTE,
    };
    let owners = repo::participant_owners(pool, &ids).await.map_err(db)?;
    require_all_owned(scope, route, &ids, &owners)?;
    let client_id = scope.corporate_client_id();
    let ip = client_ip(scope, route)?;
    let tx_actor = actor(scope)?;
    let ctx = context(scope, ip);
    let account_id = scope.account_id();
    settle(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let (_, version) = repo::lock_group(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                let locked = repo::lock_participants(&mut *conn, client_id, &ids)
                    .await
                    .map_err(db)?;
                if locked.len() != ids.len() {
                    return Err(CorporateError::NotFound.into());
                }
                let before = repo::member_count(&mut *conn, client_id, id)
                    .await
                    .map_err(db)?;
                let (changed, action) = match direction {
                    Membership::Add => (
                        repo::add_members(&mut *conn, client_id, id, &ids, account_id)
                            .await
                            .map_err(db)?,
                        MEMBERS_ADDED_ACTION,
                    ),
                    Membership::Remove => (
                        repo::remove_members(&mut *conn, client_id, id, &ids, account_id)
                            .await
                            .map_err(db)?,
                        MEMBERS_REMOVED_ACTION,
                    ),
                };
                let delta =
                    i64::try_from(changed).map_err(|_| CorporateError::Internal("count"))?;
                let after = match direction {
                    Membership::Add => before.saturating_add(delta),
                    Membership::Remove => before.saturating_sub(delta),
                };
                let result = MembersChanged {
                    changed: delta,
                    member_count: after,
                };
                if changed == 0 {
                    return Err(Fail::Unchanged(result));
                }
                let e = group_event(
                    EventCode::E18,
                    action,
                    tx_actor,
                    &ctx,
                    client_id,
                    id,
                    version,
                )?
                .change(member_count_change(before, after));
                Ok((result, vec![e]))
            })
        })
        .await,
    )
}
