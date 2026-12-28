//! Peserta pesanan korporat (CR-051 P4, US-1906 AC1, AC1b-AC1e, AC2, AC4; T1 isolasi tenant dan data pribadi).
//!
//! - [`resolve`]: himpunan peserta dari pilihan HR dihitung server (gabungan anggota aktif grup aktif, orang di dua grup
//!   sekali; atau semua peserta aktif perusahaan, U-13). Grup perusahaan lain = `404` untuk seluruh permintaan dan
//!   percobaannya tercatat (`authz::corporate_object`, [`require_owned_groups`]); grup terhapus = `404` (KU-04).
//! - [`require_selectable`]: grup kosong tidak dapat dipilih dan gabungan nol ditolak (`422`, KEPUTUSAN-1424).
//! - [`preview`]: pratinjau gabungan (nama, kontak tersamar, grup asal) berhalaman, total, penanda minimal/maksimal
//!   paket, dan sidik himpunan (`participant_set_version`). Tidak menulis apa pun; tanpa E-05 karena kontak tersamar
//!   (sama dengan daftar peserta, KEPUTUSAN-1422). Respons `no-store`.
//! - [`order_participants`]: daftar snapshot peserta pesanan (tab Peserta detail pesanan), kontak tersamar, dengan
//!   saringan status undangan dan ringkasan jumlah per status untuk seluruh pesanan (TD-1360). Peserta yang baris
//!   snapshot-nya dihapus atau dianonimkan dikirim tanpa nama, nomor induk, dan kontak, tanpa kirim ulang
//!   (KEPUTUSAN-3106, TD-2081), diurutkan sesudah peserta terdaftar menurut ID peserta, bukan nama (TD-2122).
//!
//! Ringkasan dan konfirmasi (`confirm.rs`) memakai [`resolve`] yang sama; konfirmasi menghitungnya di transaksi
//! konfirmasi lalu menulis snapshot ([`write_snapshot`]).

use super::confirm::quote_error;
use super::domain::ParticipantIdentity;
use super::participant_repo::{self as repo, SelectedGroup};
use super::selection::{self, CountStatus, Member, Selection};
use super::service::{db_error, require_active};
use crate::modules::catalog::api as catalog;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::invitation::domain::{
    HrInvitationFilter, HrInvitationStatus, InvitationSettings,
};
use crate::modules::corporate::invitation::service::{
    self as invitation_service, HrInvitationView,
};
use crate::modules::corporate::participant::domain::{mask_email, mask_phone};
use authz::{CorporateScope, corporate_object};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid};
use sqlx::{PgConnection, PgPool};

/// Pola rute pratinjau (security log; bukan URL berisi ID).
pub(super) const PREVIEW_ROUTE: &str = "/v1/corporate/order-participant-previews";
/// Pola rute daftar peserta pesanan.
pub(super) const ORDER_PARTICIPANTS_ROUTE: &str =
    "/v1/corporate/orders/{corporate_order_id}/participants";

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Himpunan peserta pilihan HR yang sudah dihitung server.
pub(super) struct ResolvedSet {
    pub(super) selection: Selection,
    /// Grup terpilih yang aktif (kosong untuk "Semua peserta"), urut nama.
    pub(super) groups: Vec<SelectedGroup>,
    pub(super) members: Vec<Member>,
    /// Sidik himpunan ([`selection::participant_set_version`]).
    pub(super) version: String,
}

impl ResolvedSet {
    /// Jumlah orang unik (≤ jumlah baris peserta satu perusahaan; batas teknis pesanan diperiksa pemanggil).
    pub(super) fn count(&self) -> i64 {
        i64::try_from(self.members.len()).unwrap_or(i64::MAX)
    }
}

/// Grup `ids` harus milik perusahaan pemanggil; setiap ID milik perusahaan lain dicatat lewat
/// `authz::corporate_object` dan seluruh permintaan dijawab `404` (US-1906 AC1c, KU-03). Status hapus diperiksa
/// [`resolve`].
pub(super) async fn require_owned_groups(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    selection: &Selection,
) -> Result<(), CorporateError> {
    let ids = selection.group_ids();
    if ids.is_empty() {
        return Ok(());
    }
    let owners = repo::group_owners(pool, ids).await.map_err(db_error)?;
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

/// Menghitung himpunan peserta pilihan `selection` perusahaan `client_id` pada `conn` (boleh di dalam transaksi
/// pemanggil). Grup yang sudah dihapus (atau tidak ada) = `404`, HR diminta memilih ulang (US-1906 AC1c).
pub(super) async fn resolve(
    conn: &mut PgConnection,
    client_id: Uuid,
    selection: &Selection,
) -> Result<ResolvedSet, CorporateError> {
    let ids = selection.group_ids();
    let groups = if ids.is_empty() {
        Vec::new()
    } else {
        repo::active_groups(&mut *conn, client_id, ids)
            .await
            .map_err(db_error)?
    };
    if groups.len() != ids.len() {
        return Err(CorporateError::NotFound);
    }
    let members = repo::members(&mut *conn, client_id, selection.is_all(), ids)
        .await
        .map_err(db_error)?;
    let version = selection::participant_set_version(selection, &members);
    Ok(ResolvedSet {
        selection: selection.clone(),
        groups,
        members,
        version,
    })
}

/// Grup kosong tidak dapat dipilih dan gabungan nol ditolak (US-1906 AC1c, KEPUTUSAN-1424): `422` per isian
/// `participant_group_ids`.
pub(super) fn require_selectable(set: &ResolvedSet) -> Result<(), CorporateError> {
    if set.groups.iter().any(|g| g.member_count == 0) {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "participant_group_ids",
            "empty_group",
            "Grup tanpa peserta tidak dapat dipilih",
        )]));
    }
    if set.members.is_empty() {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "participant_group_ids",
            "empty_selection",
            "Belum ada peserta di pilihan ini. Tambah peserta atau pilih grup lain",
        )]));
    }
    Ok(())
}

/// Sidik himpunan yang dibawa klien harus sama dengan hitungan server (US-1906 AC4): selain itu `409` `3131`.
pub(super) fn require_same_set(
    set: &ResolvedSet,
    client_version: &str,
) -> Result<(), CorporateError> {
    if set.version == client_version {
        Ok(())
    } else {
        Err(CorporateError::OrderParticipantsChanged)
    }
}

/// Menulis snapshot peserta dan grup pesanan `order_id` di transaksi konfirmasi (US-1906 AC2). Peserta yang berubah atau
/// dihapus di antara hitungan dan penulisan = `3131`; grup yang terhapus di antaranya = `404`. Pemanggil membatalkan
/// seluruh transaksi bila galat.
pub(super) async fn write_snapshot(
    conn: &mut PgConnection,
    order_id: Uuid,
    client_id: Uuid,
    by: Uuid,
    set: &ResolvedSet,
) -> Result<(), CorporateError> {
    let copied =
        repo::insert_participant_snapshot(&mut *conn, order_id, client_id, by, &set.members)
            .await
            .map_err(db_error)?;
    if usize::try_from(copied).ok() != Some(set.members.len()) {
        return Err(CorporateError::OrderParticipantsChanged);
    }
    let ids = set.selection.group_ids();
    if !ids.is_empty() {
        let copied = repo::insert_group_snapshot(&mut *conn, order_id, client_id, by, ids)
            .await
            .map_err(db_error)?;
        if usize::try_from(copied).ok() != Some(ids.len()) {
            return Err(CorporateError::NotFound);
        }
    }
    Ok(())
}

fn page_size(limit: Option<i64>) -> Result<i64, CorporateError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(CorporateError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

fn parse_cursor(c: Option<&str>) -> Result<Option<Uuid>, CorporateError> {
    c.map(|s| {
        Uuid::parse_str(s).map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "cursor",
                "invalid_format",
                "Cursor tidak valid",
            )])
        })
    })
    .transpose()
}

fn cursor_invalid() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "cursor",
        "invalid_format",
        "Cursor tidak valid",
    )])
}

/// Satu peserta di pratinjau: kontak tersamar (KEPUTUSAN-1422) dan grup asal.
pub(super) struct PreviewItem {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) email_masked: Option<String>,
    pub(super) phone_masked: Option<String>,
    pub(super) group_names: Vec<String>,
}

/// Pratinjau pilihan peserta untuk satu paket.
pub(super) struct PreviewView {
    pub(super) set_version: String,
    pub(super) count: i64,
    pub(super) min_participants: i32,
    pub(super) max_participants: i32,
    pub(super) status: CountStatus,
    pub(super) groups: Vec<SelectedGroup>,
    pub(super) items: Vec<PreviewItem>,
    pub(super) meta: Meta,
}

/// Isian pratinjau mentah (sudah lolos bentuk JSON).
pub(super) struct PreviewInput<'a> {
    pub(super) offer_id: &'a str,
    pub(super) selection: selection::RawSelection<'a>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

fn parse_preview(
    input: &PreviewInput<'_>,
) -> Result<(Uuid, Selection, Option<Uuid>, i64), CorporateError> {
    let mut errors = Vec::new();
    let offer = Uuid::parse_str(input.offer_id).ok();
    if offer.is_none() {
        errors.push(FieldError::new(
            "catalog_item_id",
            "invalid_format",
            "Paket tidak valid",
        ));
    }
    let sel = match selection::parse_selection(&input.selection) {
        Ok(s) => Some(s),
        Err(e) => {
            errors.push(e);
            None
        }
    };
    let cursor = match parse_cursor(input.cursor) {
        Ok(c) => c,
        Err(CorporateError::Validation(mut e)) => {
            errors.append(&mut e);
            None
        }
        Err(e) => return Err(e),
    };
    let limit = match page_size(input.limit) {
        Ok(l) => Some(l),
        Err(CorporateError::Validation(mut e)) => {
            errors.append(&mut e);
            None
        }
        Err(e) => return Err(e),
    };
    match (offer, sel, limit) {
        (Some(o), Some(s), Some(l)) if errors.is_empty() => Ok((o, s, cursor, l)),
        _ => Err(CorporateError::Validation(errors)),
    }
}

/// Pratinjau gabungan peserta untuk paket `offer_id` (US-1906 AC1b, AC1c, AC1e). Tidak menulis apa pun.
pub(super) async fn preview(
    pool: &PgPool,
    scope: &CorporateScope,
    input: &PreviewInput<'_>,
) -> Result<PreviewView, CorporateError> {
    require_active(scope)?;
    let (offer_id, sel, cursor, limit) = parse_preview(input)?;
    require_owned_groups(pool, scope, PREVIEW_ROUTE, &sel).await?;
    let client_id = scope.corporate_client_id();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    // Kapasitas paket (minimal/maksimal) dari ringkasan harga satu peserta: paket yang tidak tersedia = 404, tarif belum
    // diatur = 3122, sama dengan ringkasan (TD-342).
    let capacity = catalog::corporate_quote(&mut conn, offer_id, 1)
        .await
        .map_err(quote_error)?;
    let set = resolve(&mut conn, client_id, &sel).await?;
    drop(conn);
    require_selectable(&set)?;
    let after = match cursor {
        None => None,
        Some(id) => {
            let key = repo::participant_sort_key(pool, client_id, id)
                .await
                .map_err(db_error)?
                .ok_or_else(cursor_invalid)?;
            Some((key, id))
        }
    };
    let mut rows = repo::preview_page(
        pool,
        client_id,
        sel.is_all(),
        sel.group_ids(),
        after,
        limit.saturating_add(1),
    )
    .await
    .map_err(db_error)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let count = set.count();
    Ok(PreviewView {
        status: selection::count_status(
            count,
            capacity.min_participants,
            capacity.max_participants,
        ),
        set_version: set.version,
        count,
        min_participants: capacity.min_participants,
        max_participants: capacity.max_participants,
        groups: set.groups,
        items: rows
            .into_iter()
            .map(|r| PreviewItem {
                id: r.id,
                email_masked: r.email.as_deref().map(mask_email),
                phone_masked: r.phone.as_deref().map(mask_phone),
                full_name: r.full_name,
                group_names: r.group_names,
            })
            .collect(),
        meta: Meta {
            next_cursor,
            has_more,
        },
    })
}

/// Satu peserta snapshot pesanan untuk HR: kontak tersamar (KEPUTUSAN-1422).
pub(super) struct OrderParticipantItem {
    pub(super) participant_id: Uuid,
    /// Tanpa nama dan nomor induk bila peserta tidak lagi terdaftar (KEPUTUSAN-3106).
    pub(super) identity: ParticipantIdentity,
    /// `None` juga bila peserta tidak lagi terdaftar.
    pub(super) email_masked: Option<String>,
    /// `None` juga bila peserta tidak lagi terdaftar.
    pub(super) phone_masked: Option<String>,
    /// Status undangan peserta (US-1908 AC6-AC8), tanpa data akun pasien. Kirim ulang tidak ditawarkan untuk peserta
    /// yang tidak lagi terdaftar.
    pub(super) invitation: HrInvitationView,
}

impl OrderParticipantItem {
    /// Butir untuk HR dari baris snapshot. Baris yang dihapus atau dianonimkan (KEPUTUSAN-3106, TD-2081) tidak membawa
    /// nama, nomor induk, maupun kontak tersamar, dan tidak menawarkan kirim ulang undangan (tanpa aksi di baris itu);
    /// status undangan tetap dikirim supaya ringkasan jumlah per status tetap sama dengan daftar.
    fn from_row(r: repo::SnapshotRow, mut invitation: HrInvitationView) -> Self {
        let identity = ParticipantIdentity::of(r.full_name, r.employee_number, r.removed);
        let registered = identity.registered();
        if !registered {
            invitation.resend_available = false;
        }
        Self {
            participant_id: r.corporate_participant_id,
            email_masked: r.email.as_deref().filter(|_| registered).map(mask_email),
            phone_masked: r.phone.as_deref().filter(|_| registered).map(mask_phone),
            identity,
            invitation,
        }
    }
}

/// Parameter daftar peserta pesanan yang sudah lolos bentuk query.
pub(super) struct OrderParticipantQuery<'a> {
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
    /// Saringan status undangan HR (TD-1360); `None` = semua peserta.
    pub(super) filter: Option<HrInvitationFilter>,
}

/// Jumlah peserta seluruh pesanan per status undangan HR (TD-1360), tidak dipengaruhi saringan dan halaman.
pub(super) struct InvitationCounts {
    /// Semua peserta beku pesanan.
    pub(super) total: i64,
    by_status: [(HrInvitationStatus, i64); 9],
}

impl InvitationCounts {
    fn from_rows(rows: Vec<(String, i64)>) -> Result<Self, CorporateError> {
        let mut parsed = Vec::with_capacity(rows.len());
        for (code, n) in rows {
            let s = HrInvitationStatus::parse(&code).ok_or_else(|| {
                tracing::error!(
                    error = "corrupt",
                    "corporate_invitation_status_count_invalid"
                );
                CorporateError::Internal("corporate_invitation_status_count_invalid")
            })?;
            parsed.push((s, n));
        }
        let by_status = HrInvitationStatus::ALL.map(|s| {
            (
                s,
                parsed
                    .iter()
                    .filter(|(p, _)| *p == s)
                    .map(|(_, n)| *n)
                    .sum::<i64>(),
            )
        });
        let total = by_status.iter().map(|(_, n)| *n).sum();
        Ok(Self { total, by_status })
    }

    /// Jumlah peserta berstatus `s`.
    pub(super) fn get(&self, s: HrInvitationStatus) -> i64 {
        self.by_status
            .iter()
            .find(|(p, _)| *p == s)
            .map_or(0, |(_, n)| *n)
    }

    /// Jumlah peserta "Perlu tindakan" (gagal kirim dan kedaluwarsa).
    pub(super) fn needs_action(&self) -> i64 {
        self.by_status
            .iter()
            .filter(|(s, _)| s.needs_action())
            .map(|(_, n)| *n)
            .sum()
    }
}

/// Satu halaman peserta pesanan beserta ringkasan jumlah status undangan seluruh pesanan.
pub(super) struct OrderParticipantPage {
    pub(super) items: Vec<OrderParticipantItem>,
    pub(super) meta: Meta,
    /// Hanya halaman pertama (tanpa cursor, TD-2762); halaman lanjutan `None` dan klien memakai jumlah halaman pertama.
    pub(super) counts: Option<InvitationCounts>,
}

/// Daftar peserta beku pesanan `order_id` milik perusahaan pemanggil (US-1906 AC2, tab Peserta). Pesanan perusahaan
/// lain = `404` yang sama dengan tidak ada, percobaannya dicatat; `page` = parameter halaman (cursor, limit, saringan
/// status undangan) atau galat query. TD-1360: ringkasan jumlah per status undangan untuk seluruh pesanan dan saringan
/// status dihitung server pada satu `now` yang sama dengan status per butir. TD-2762: ringkasan hanya dihitung di
/// halaman pertama (tanpa cursor); kuerinya O(peserta pesanan) (±300-400 ms pada 100.000 peserta, physical schema §21)
/// dan halaman lanjutan tidak mengubah ringkasan yang sudah tampil, jadi "Muat lagi" tidak membayarnya lagi
/// (NFR-PERF-01). Pergantian saringan selalu memuat ulang halaman pertama, sehingga ringkasan tetap segar.
pub(super) async fn order_participants(
    pool: &PgPool,
    clock: &dyn Clock,
    invitations: &InvitationSettings,
    scope: &CorporateScope,
    order_id: Uuid,
    page: Result<OrderParticipantQuery<'_>, CorporateError>,
) -> Result<OrderParticipantPage, CorporateError> {
    require_active(scope)?;
    let owner = super::repo::order_owner(pool, order_id)
        .await
        .map_err(db_error)?;
    let client_id = corporate_object(scope, ORDER_PARTICIPANTS_ROUTE, owner, |c| *c)
        .map_err(|_| CorporateError::NotFound)?;
    // Parameter halaman diperiksa sesudah kepemilikan: pesanan perusahaan lain selalu `404`, apa pun query-nya.
    let q = page?;
    let limit = page_size(q.limit)?;
    let now = clock.now();
    // Kursor membawa posisi utuh (TD-2240): sah hanya untuk urutan HR pesanan ini dan peserta di snapshot-nya.
    let after = match q.cursor {
        None => None,
        Some(text) => {
            let c = repo::SnapshotCursor::decode(text, repo::SnapshotOrder::Hr, order_id)
                .ok_or_else(cursor_invalid)?;
            if !repo::snapshot_contains(pool, client_id, order_id, c.participant_id)
                .await
                .map_err(db_error)?
            {
                return Err(cursor_invalid());
            }
            Some(c)
        }
    };
    let counts = match after {
        Some(_) => None,
        None => Some(InvitationCounts::from_rows(
            repo::invitation_status_counts(pool, client_id, order_id, now)
                .await
                .map_err(db_error)?,
        )?),
    };
    let mut rows = match q.filter {
        None => repo::snapshot_page(
            pool,
            client_id,
            order_id,
            after.as_ref(),
            limit.saturating_add(1),
        )
        .await
        .map_err(db_error)?,
        Some(f) => {
            let statuses: Vec<String> = f
                .statuses()
                .into_iter()
                .map(|s| s.as_str().to_owned())
                .collect();
            repo::snapshot_page_by_invitation_status(
                pool,
                client_id,
                order_id,
                now,
                &statuses,
                after.as_ref(),
                limit.saturating_add(1),
            )
            .await
            .map_err(db_error)?
        }
    };
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last()
            .map(|r| r.cursor().encode(repo::SnapshotOrder::Hr, order_id))
    } else {
        None
    };
    let keys: Vec<(Uuid, bool)> = rows
        .iter()
        .map(|r| (r.corporate_participant_id, r.email.is_some()))
        .collect();
    let mut views =
        invitation_service::hr_views(pool, now, invitations, client_id, order_id, &keys).await?;
    let items = rows
        .into_iter()
        .map(|r| {
            let invitation = views
                .remove(&r.corporate_participant_id)
                .ok_or(CorporateError::Internal("participant_invitation_missing"))?;
            Ok(OrderParticipantItem::from_row(r, invitation))
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    Ok(OrderParticipantPage {
        items,
        meta: Meta {
            next_cursor,
            has_more,
        },
        counts,
    })
}

/// Pilihan peserta pesanan yang tersimpan (detail pesanan, kiriman ulang KU-05).
pub(super) struct StoredSelection {
    /// `None` = pesanan sebelum CR-051 tanpa snapshot (KEPUTUSAN-1427).
    pub(super) selection: Option<Selection>,
    /// Grup snapshot `(ID, nama saat konfirmasi)`.
    pub(super) groups: Vec<(Uuid, String)>,
}

/// Pilihan peserta pesanan `order_id` milik `client_id` dari snapshot: ada grup = pilihan grup; tanpa grup tetapi ada
/// peserta = "Semua peserta"; tanpa keduanya = pesanan lama tanpa snapshot.
pub(super) async fn stored_selection(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<StoredSelection, CorporateError> {
    let groups = repo::order_groups(pool, client_id, order_id)
        .await
        .map_err(db_error)?;
    let selection = if groups.is_empty() {
        let n = repo::order_participant_count(pool, client_id, order_id)
            .await
            .map_err(db_error)?;
        (n > 0).then_some(Selection::All)
    } else {
        let mut ids: Vec<Uuid> = groups.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        Some(Selection::Groups(ids))
    };
    Ok(StoredSelection { selection, groups })
}
