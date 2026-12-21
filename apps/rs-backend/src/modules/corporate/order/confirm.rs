//! Ringkasan dan konfirmasi pesanan korporat oleh HR (CR-047 Paket 3, US-1906 AC1-AC4, AB-81; T1 harga dan margin
//! ADR-015, isolasi tenant ADR-028).
//!
//! **Ringkasan** ([`quote`]): isian divalidasi, lalu `catalog::api::corporate_quote` menghitung harga per peserta,
//! jumlah ditagih (maks(jumlah, minimal), KEPUTUSAN-737), PPN sebagai baris terpisah (KEPUTUSAN-675/676), dan total dari
//! satu snapshot database (TD-123 R-3/R-4). Tidak menulis apa pun. Respons membawa `quote_id` baru (UUIDv7) dan sidik
//! `quote_version` (KEPUTUSAN-1220, -1221). Margin dan harga rekanan tidak pernah keluar (AB-13).
//!
//! **Peserta (CR-051 P4).** Jumlah peserta tidak pernah dari klien: ringkasan dan konfirmasi membawa pilihan peserta
//! (grup atau semua peserta) dan `participant_set_version` dari pratinjau; server menghitung ulang himpunan
//! (`participants::resolve`). Grup perusahaan lain atau terhapus = `404`; himpunan berbeda dari pratinjau = `409`
//! `3131` (US-1906 AC4); grup kosong atau gabungan nol = `422`. Sidik ringkasan memuat sidik himpunan dan jumlahnya.
//!
//! **Konfirmasi** ([`confirm`]): SATU transaksi `audit::in_audited_tx` (TD-354 butir 1, TD-352 butir 1):
//! 1. himpunan peserta dan ringkasan dihitung ulang di koneksi transaksi; himpunan berbeda = `3131`, sidik ringkasan
//!    berbeda dari yang disetujui HR = `409` `3123`, keduanya tanpa efek (US-1906 AC4, pola AB-15);
//! 2. baris `corporate_order` (tenant dan pembuat dari sesi, ADR-028 butir 1) dan nomor pesanan `PK-YYMMDD-XXXXXX`
//!    (`corporate_order_number`, TD-573, KEPUTUSAN-1883; tanggal WIB jam database, nomor bentrok diulang di savepoint);
//! 3. status versi 1 "Menunggu pembayaran" dan proyeksinya lewat jalur tulis status (`service::transition`,
//!    KEPUTUSAN-1164) di dalam savepoint (`Connection::begin` pada koneksi transaksi pustaka, kontrak TD-352 butir 1);
//! 4. harga terkunci `corporate_order_price_lock` (ID baris harga, margin, tarif beserta nilainya, nama paket dan rekanan
//!    saat itu; AB-81, KEPUTUSAN-1145, TD-353) dengan `quote_id` unik global, dan kunci pajak per pihak
//!    `corporate_order_tax_lock` (profil pajak klinik dan Ruang Sehat, perlakuan, dasar, PPN; CR-057, US-1926 AC2);
//! 5. event audit E-09 `corporate_order_confirmed` (status, lokasi, jumlah, jumlah ditagih, tarif, total, `quote_id`;
//!    tanpa alamat, harga rekanan, dan margin);
//! 6. invoice B2B terbit (CR-047 Paket 5a, US-1906 AC2, US-1909 AC1): `billing::service::issue_in_tx` dengan nominal
//!    dari harga terkunci, event E-08 `b2b_invoice_issued`, dan email `corporate_invoice_issued` ke HR aktif di
//!    transaksi yang sama (TD-421 butir 1). Email hanya dijadwalkan di jalur `Created`; ulangan KU-05 dan pihak yang
//!    kalah bersaing tidak menulis apa pun, sehingga satu invoice dan satu jadwal email per pesanan (TD-421 butir 4,
//!    KEPUTUSAN-1328);
//! 7. snapshot peserta (`corporate_order_participant`) dan grup terpilih (`corporate_order_group_snapshot`) dari
//!    himpunan yang sama (US-1906 AC2, CR-051 P4); peserta yang berubah di antara hitungan dan penulisan = `3131`.
//!
//! Penagihan tidak aktif (rekening tujuan belum dikonfigurasi, PT-59) = `409` `3124` tanpa efek, karena pesanan tanpa
//! invoice melanggar AC2 (KEPUTUSAN-1321). Ulangan pesanan yang sudah dibuat tetap dijawab.
//!
//! Galat di langkah mana pun membatalkan seluruhnya, sehingga tidak ada pesanan tanpa status, tanpa harga terkunci, atau
//! tanpa event (TD-354 butir 1). Peta galat jalur tulis status mengikuti TD-352 butir 4.
//!
//! **Kiriman ganda** (US-1906 AC3, KU-05): `quote_id` yang sudah dipakai perusahaan yang sama dengan isian sama =
//! ulangan, dijawab pesanan yang sama (`200`) tanpa menulis apa pun; isian berbeda atau perusahaan lain = `409` `3006`
//! tanpa membuka isi pesanan itu. Dua konfirmasi bersamaan diputuskan UQ `uq_co_price_lock_quote_id`: yang kalah batal
//! seluruhnya lalu dijawab sebagai ulangan.
//!

use super::domain::{CorporateOrderStatus, order_number};
use super::participants::{self, ResolvedSet};
use super::quote::{self, OrderRequest, PARTICIPANTS_MAX, RawOrderRequest, StoredRequest};
use super::repo::{
    self, NewOrder, NewPriceLock, NewTaxLock, ORDER_NUMBER_UNIQUE, OrderActor, QUOTE_ID_UNIQUE,
};
use super::service::{self, OrderTransitionError, require_active};
use crate::modules::catalog::api::{
    self as catalog, CatalogError, CorporateQuote, CorporateQuoteError, MarginSource, MarginTerms,
    QuoteRejection,
};
use crate::modules::corporate::billing::config::CorporateBilling;
use crate::modules::corporate::billing::repo::InvoiceActor;
use crate::modules::corporate::billing::service::{IssueRequest, issue_in_tx, issued_event};
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::CorporateScope;
use envelope::FieldError;
use foundation::{Clock, CorrelationId, Idr, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{Connection, PgConnection, PgPool};
use std::net::IpAddr;
use std::sync::Arc;

/// Pola rute konfirmasi (security log; bukan URL berisi ID).
pub(super) const CONFIRM_ROUTE: &str = "/v1/corporate/orders";
/// Pola rute ringkasan.
pub(super) const QUOTE_ROUTE: &str = "/v1/corporate/order-quotes";
const CONFIRMED_ACTION: &str = "corporate_order_confirmed";
/// Percobaan nomor pesanan acak sebelum menyerah (bentrok 30 bit acak per hari sangat jarang; pola nomor invoice).
const ORDER_NUMBER_ATTEMPTS: usize = 5;

/// Kebijakan audit objek pesanan korporat (daftar izin before/after, ADR-009 butir 7). Alamat on-site, harga rekanan,
/// margin, dan pembagian PPN tidak terdaftar sehingga pustaka menolak event yang mencoba mencatatnya.
pub(in crate::modules::corporate) static ORDER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_order",
    &[
        FieldRule::value("status"),
        FieldRule::value("location_kind"),
        FieldRule::value("participant_count"),
        FieldRule::value("billed_participants"),
        FieldRule::value("tax_rate_bp"),
        FieldRule::value("total_idr"),
        FieldRule::value("quote_id"),
        // Kode alasan pembatalan pesanan oleh HR (US-1920, KEPUTUSAN-1434); kode sebab perubahan jadwal (KEPUTUSAN-1791).
        FieldRule::value("reason_code"),
        // Perubahan jadwal oleh Layanan Pelanggan (KEPUTUSAN-1791): revisi dan waktu mulai lama/baru (bukan data pribadi).
        FieldRule::value("schedule_revision"),
        FieldRule::value("starts_at"),
    ],
);

/// Ringkasan pesanan untuk HR (US-1906 AC1).
pub(super) struct QuoteView {
    pub(super) quote_id: Uuid,
    pub(super) quote_version: String,
    pub(super) request: OrderRequest,
    /// Jumlah peserta hasil hitungan server.
    pub(super) participants: i32,
    pub(super) quote: CorporateQuote,
}

/// Isian konfirmasi mentah.
pub(super) struct ConfirmInput<'a> {
    pub(super) order: RawOrderRequest<'a>,
    pub(super) quote_id: &'a str,
    pub(super) quote_version: &'a str,
}

/// Hasil konfirmasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfirmOutcome {
    /// Pesanan baru dibuat.
    Created(Uuid),
    /// `quote_id` sudah dipakai untuk isian yang sama (KU-05): pesanan yang sama, tanpa efek.
    Replayed(Uuid),
}

impl ConfirmOutcome {
    pub(super) fn order_id(self) -> Uuid {
        match self {
            Self::Created(id) | Self::Replayed(id) => id,
        }
    }
}

/// Galat di dalam transaksi konfirmasi: galat modul, atau kalah bersaing atas `quote_id` (diputuskan sesudah batal).
enum ConfirmFail {
    Corporate(CorporateError),
    QuoteIdTaken,
}

impl From<CorporateError> for ConfirmFail {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    CorporateError::Database
}

fn participant_error() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "participant_group_ids",
        "out_of_range",
        "Jumlah peserta harus 1 sampai 100.000",
    )])
}

/// Galat ringkasan katalog ke galat modul (TD-342). Paket yang belum ditandai PPN tersembunyi dari katalog HR
/// (KEPUTUSAN-1149), jadi dijawab sama dengan paket yang tidak ada (`3001`).
pub(super) fn quote_error(e: CorporateQuoteError) -> CorporateError {
    match e {
        CorporateQuoteError::NotAvailable
        | CorporateQuoteError::Rejected(QuoteRejection::TaxTreatmentNotSet) => {
            CorporateError::NotFound
        }
        CorporateQuoteError::Rejected(QuoteRejection::InvalidQuantity) => participant_error(),
        CorporateQuoteError::Rejected(QuoteRejection::AboveMaximum) => {
            CorporateError::OrderAboveMaximum
        }
        // Tarif, profil pajak klinik/Ruang Sehat, atau perlakuan biaya platform belum diisi: `3122`, tidak pernah 0%
        // (US-1906 AC1f, KEPUTUSAN-1628).
        CorporateQuoteError::Rejected(
            QuoteRejection::TaxRateNotSet | QuoteRejection::TaxSettingsNotSet,
        ) => CorporateError::OrderTaxRateNotSet,
        CorporateQuoteError::Rejected(QuoteRejection::InvalidTerms) => {
            CorporateError::Internal("quote_terms_invalid")
        }
        CorporateQuoteError::Catalog(CatalogError::Database) => CorporateError::Database,
        CorporateQuoteError::Catalog(_) => CorporateError::Internal("corporate_quote"),
    }
}

fn validated(raw: &RawOrderRequest<'_>) -> Result<OrderRequest, CorporateError> {
    quote::validate(raw).map_err(CorporateError::Validation)
}

async fn priced(
    conn: &mut PgConnection,
    req: &OrderRequest,
    participants: i32,
) -> Result<CorporateQuote, CorporateError> {
    let q = catalog::corporate_quote(conn, req.offer_id, participants)
        .await
        .map_err(quote_error)?;
    quote::check_location(req, &q).map_err(|f| CorporateError::Validation(vec![f]))?;
    Ok(q)
}

/// Ringkasan pesanan (US-1906 AC1) untuk perusahaan Aktif pemanggil. Tidak menulis apa pun.
pub(super) async fn quote(
    pool: &PgPool,
    scope: &CorporateScope,
    raw: &RawOrderRequest<'_>,
) -> Result<QuoteView, CorporateError> {
    require_active(scope)?;
    let request = validated(raw)?;
    participants::require_owned_groups(pool, scope, QUOTE_ROUTE, &request.selection).await?;
    let mut conn = pool.acquire().await.map_err(db)?;
    let (set, count) = participant_set(&mut conn, scope.corporate_client_id(), &request).await?;
    let quote = priced(&mut conn, &request, count).await?;
    participants::require_same_set(&set, &request.set_version)?;
    Ok(QuoteView {
        quote_id: new_id(),
        quote_version: quote::quote_version(&request, count, &quote),
        request,
        participants: count,
        quote,
    })
}

/// Himpunan peserta pilihan `req` dihitung ulang pada `conn` dan wajib dapat dipesan (`422`). Mengembalikan himpunan dan
/// jumlahnya; lebih dari batas teknis pesanan = `3121`. Pemanggil membandingkan sidiknya dengan pratinjau
/// (`participants::require_same_set`, `3131`) setelah harga dihitung, sehingga paket tidak tersedia (`404`) dan tarif
/// belum diatur (`3122`) dilaporkan lebih dulu.
async fn participant_set(
    conn: &mut PgConnection,
    client_id: Uuid,
    req: &OrderRequest,
) -> Result<(ResolvedSet, i32), CorporateError> {
    let set = participants::resolve(conn, client_id, &req.selection).await?;
    participants::require_selectable(&set)?;
    let count = i32::try_from(set.count())
        .ok()
        .filter(|n| *n <= PARTICIPANTS_MAX)
        .ok_or(CorporateError::OrderAboveMaximum)?;
    Ok((set, count))
}

/// IP klien wajib (TD-22, gagal-tertutup): tanpa IP event audit aksi pengguna tidak dapat ditulis (PRD §7.2).
fn client_ip(scope: &CorporateScope) -> Result<IpAddr, CorporateError> {
    scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = CONFIRM_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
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

/// Peta galat jalur tulis status (TD-352 butir 4).
fn transition_error(e: OrderTransitionError, order_id: Uuid, account_id: Uuid) -> CorporateError {
    match e {
        OrderTransitionError::OrderNotFound => CorporateError::NotFound,
        OrderTransitionError::ActorNotAllowed => {
            security::access_denied(
                Some(account_id),
                CONFIRM_ROUTE,
                AccessDenial::RoleNotAllowed,
            );
            CorporateError::Forbidden
        }
        OrderTransitionError::ProjectionMismatch => {
            security::status_projection_mismatch("corporate_order", order_id);
            CorporateError::Internal("status_projection_mismatch")
        }
        OrderTransitionError::Contended | OrderTransitionError::NotAllowed => {
            CorporateError::StatusConflict
        }
        OrderTransitionError::Storage => CorporateError::Database,
    }
}

/// Keputusan KU-05 atas `quote_id` yang sudah dipakai: ulangan (perusahaan dan isian sama) atau konflik `3006`.
async fn replay(
    pool: &PgPool,
    scope: &CorporateScope,
    quote_id: Uuid,
    req: &OrderRequest,
) -> Result<Option<ConfirmOutcome>, CorporateError> {
    let Some(used) = repo::order_by_quote(pool, quote_id).await.map_err(db)? else {
        return Ok(None);
    };
    if used.corporate_client_id != scope.corporate_client_id() {
        // Perusahaan lain: tanpa membaca isi pesanan itu.
        return Err(CorporateError::IdempotencyConflict);
    }
    let stored_selection =
        participants::stored_selection(pool, used.corporate_client_id, used.corporate_order_id)
            .await?;
    let stored = StoredRequest {
        corporate_client_id: used.corporate_client_id,
        offer_id: used.partner_service_offer_id,
        location: super::domain::LocationKind::parse(&used.location_kind),
        onsite_address: used.onsite_address,
        selection: stored_selection.selection,
    };
    if quote::same_request(&stored, scope.corporate_client_id(), req) {
        Ok(Some(ConfirmOutcome::Replayed(used.corporate_order_id)))
    } else {
        Err(CorporateError::IdempotencyConflict)
    }
}

fn parse_confirm(input: &ConfirmInput<'_>) -> Result<(OrderRequest, Uuid), CorporateError> {
    let mut errors = Vec::new();
    let quote_id = Uuid::parse_str(input.quote_id).ok();
    if quote_id.is_none() {
        errors.push(FieldError::new(
            "quote_id",
            "invalid_format",
            "Rujukan ringkasan tidak valid",
        ));
    }
    if !quote::is_quote_version(input.quote_version) {
        errors.push(FieldError::new(
            "quote_version",
            "invalid_format",
            "Versi ringkasan tidak valid",
        ));
    }
    let request = match quote::validate(&input.order) {
        Ok(r) => Some(r),
        Err(mut e) => {
            errors.append(&mut e);
            None
        }
    };
    match (request, quote_id) {
        (Some(r), Some(q)) if errors.is_empty() => Ok((r, q)),
        _ => Err(CorporateError::Validation(errors)),
    }
}

fn margin_columns(m: MarginTerms) -> (&'static str, Option<i32>, Option<i64>) {
    match m {
        MarginTerms::PercentBp(bp) => ("percent", Some(bp), None),
        MarginTerms::FixedIdr(v) => ("fixed", None, Some(v)),
    }
}

/// Kolom sumber margin harga terkunci (`margin_rule_id`, `default_margin_id`): tepat satu terisi
/// (CHECK `ck_co_price_lock_margin_source`, KEPUTUSAN-1312).
fn margin_source_columns(s: MarginSource) -> (Option<Uuid>, Option<Uuid>) {
    match s {
        MarginSource::Rule(id) => (Some(id), None),
        MarginSource::Default(id) => (None, Some(id)),
    }
}

/// Nomor pesanan `PK-YYMMDD-XXXXXX` untuk pesanan baru di transaksi konfirmasi (TD-573, KEPUTUSAN-1883). Tanggal = tanggal
/// WIB jam database (sama dengan `created_at` pesanan); nomor yang bentrok hanya membatalkan savepoint sisipannya lalu
/// diulang dengan nomor acak baru. Habis percobaan = galat internal (transaksi konfirmasi batal seluruhnya).
async fn insert_number(
    conn: &mut PgConnection,
    order_id: Uuid,
    client_id: Uuid,
    account_id: Uuid,
) -> Result<(), CorporateError> {
    let date = repo::db_date_wib(&mut *conn).await.map_err(db)?;
    for _ in 0..ORDER_NUMBER_ATTEMPTS {
        let mut random = [0u8; 6];
        crypto::fill_random(&mut random)
            .map_err(|_| CorporateError::Internal("order_number_rng"))?;
        let candidate = order_number(date, random);
        let mut sp = conn.begin().await.map_err(db)?;
        match repo::insert_order_number(
            &mut sp,
            new_id(),
            account_id,
            order_id,
            client_id,
            &candidate,
        )
        .await
        {
            Ok(()) => {
                sp.commit().await.map_err(db)?;
                return Ok(());
            }
            Err(e)
                if e.as_database_error()
                    .and_then(|d| d.constraint())
                    .is_some_and(|c| c == ORDER_NUMBER_UNIQUE) =>
            {
                sp.rollback().await.map_err(db)?;
            }
            Err(_) => return Err(CorporateError::Database),
        }
    }
    Err(CorporateError::Internal("order_number_exhausted"))
}

/// Hasil konfirmasi di dalam transaksi.
struct Confirmed {
    order_id: Uuid,
    participants: i32,
    quote: CorporateQuote,
}

/// Satu konfirmasi dalam transaksi pemanggil: hitung ulang himpunan peserta dan ringkasan, bandingkan sidik, pesanan,
/// status versi 1, harga terkunci, snapshot peserta dan grup.
async fn confirm_in_tx(
    conn: &mut PgConnection,
    req: &OrderRequest,
    quote_id: Uuid,
    quote_version: &str,
    client_id: Uuid,
    account_id: Uuid,
    correlation_id: CorrelationId,
) -> Result<Confirmed, ConfirmFail> {
    let (set, participants) = participant_set(&mut *conn, client_id, req).await?;
    let q = priced(&mut *conn, req, participants).await?;
    participants::require_same_set(&set, &req.set_version)?;
    if quote::quote_version(req, participants, &q) != quote_version {
        return Err(CorporateError::OrderQuoteChanged.into());
    }
    let order_id = new_id();
    repo::insert_order(
        &mut *conn,
        &NewOrder {
            id: order_id,
            created_by: account_id,
            corporate_client_id: client_id,
            partner_service_offer_id: q.offer_id,
            partner_id: q.partner_id,
            location_kind: req.location.as_str(),
            onsite_address: req.onsite_address.as_deref(),
            participant_count: participants,
        },
    )
    .await
    .map_err(db)?;
    insert_number(&mut *conn, order_id, client_id, account_id).await?;
    // Savepoint di dalam transaksi pustaka audit (TD-352 butir 1): jalur tulis status menuntut `Transaction`.
    let mut savepoint = conn.begin().await.map_err(db)?;
    let step = service::transition(
        &mut savepoint,
        order_id,
        client_id,
        CorporateOrderStatus::AwaitingPayment,
        OrderActor::CorporateAdmin(account_id),
        None,
        correlation_id,
    )
    .await
    .map_err(|e| transition_error(e, order_id, account_id))?;
    savepoint.commit().await.map_err(db)?;
    if step.version != 1 {
        return Err(CorporateError::Internal("order_status_not_initial").into());
    }
    let (margin_type, margin_percent_bp, margin_fixed_idr) = margin_columns(q.margin);
    let (margin_rule_id, default_margin_id) = margin_source_columns(q.margin_source);
    let unit_margin_idr = q
        .unit_price_idr
        .checked_sub(q.partner_unit_price_idr)
        .ok_or(CorporateError::Internal("unit_margin"))?;
    let lock = NewPriceLock {
        id: new_id(),
        created_by: account_id,
        corporate_order_id: order_id,
        quote_id,
        priced_at: q.at,
        partner_service_offer_id: q.offer_id,
        partner_id: q.partner_id,
        service_name: &q.service_name,
        partner_name: &q.partner_name,
        partner_service_price_id: q.partner_service_price_id,
        partner_unit_price_idr: q.partner_unit_price_idr,
        margin_rule_id,
        default_margin_id,
        margin_type,
        margin_percent_bp,
        margin_fixed_idr,
        unit_margin_idr,
        unit_price_idr: q.unit_price_idr,
        min_participants: q.min_participants,
        max_participants: q.max_participants,
        billed_participants: q.billed_participants,
        subtotal_idr: q.subtotal_idr,
        tax_treatment: q.tax_treatment.as_str(),
        tax_rate_id: q.tax_rate_id,
        tax_rate_bp: q.tax_rate_bp,
        tax_base_idr: q.tax_base_idr,
        tax_idr: q.ppn.tax_idr,
        partner_tax_idr: q.ppn.partner_tax_idr,
        platform_tax_idr: q.ppn.platform_tax_idr,
        total_idr: q.total_idr,
    };
    if let Err(e) = repo::insert_price_lock(&mut *conn, &lock).await {
        let taken = e
            .as_database_error()
            .and_then(|d| d.constraint())
            .is_some_and(|c| c == QUOTE_ID_UNIQUE);
        return Err(if taken {
            ConfirmFail::QuoteIdTaken
        } else {
            ConfirmFail::Corporate(CorporateError::Database)
        });
    }
    // Kunci pajak per pihak di transaksi yang sama (CR-057, US-1926 AC2; constraint trigger tertunda
    // `tg_co_price_lock_requires_tax_lock` menolak commit tanpa baris ini).
    repo::insert_tax_lock(&mut *conn, &tax_lock_row(account_id, order_id, &q))
        .await
        .map_err(db)?;
    participants::write_snapshot(&mut *conn, order_id, client_id, account_id, &set).await?;
    Ok(Confirmed {
        order_id,
        participants,
        quote: q,
    })
}

/// Baris kunci pajak dari ringkasan yang sama dengan harga terkunci.
fn tax_lock_row(account_id: Uuid, order_id: Uuid, q: &CorporateQuote) -> NewTaxLock {
    NewTaxLock {
        id: new_id(),
        created_by: account_id,
        corporate_order_id: order_id,
        partner_id: q.partner_id,
        partner_tax_profile_id: q.partner_tax.profile.id,
        platform_tax_profile_id: q.platform_tax.profile.id,
        platform_fee_tax_treatment_id: q.platform_fee_treatment_id,
        partner_is_pkp: q.partner_tax.profile.is_pkp,
        platform_is_pkp: q.platform_tax.profile.is_pkp,
        partner_tax_treatment: q.partner_tax.tax_treatment.as_str(),
        platform_tax_treatment: q.platform_tax.tax_treatment.as_str(),
        tax_rate_id: q.tax_rate_id,
        tax_rate_bp: q.tax_rate_bp,
        partner_tax_base_idr: q.partner_tax.tax_base_idr,
        platform_tax_base_idr: q.platform_tax.tax_base_idr,
        partner_tax_idr: q.partner_tax.tax_idr,
        platform_tax_idr: q.platform_tax.tax_idr,
    }
}

fn confirmed_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    quote_id: Uuid,
    req: &OrderRequest,
    done: &Confirmed,
) -> Result<AuditEvent, CorporateError> {
    let (order_id, participants, q) = (done.order_id, done.participants, &done.quote);
    let action =
        Code::new(CONFIRMED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        EventCode::E09,
        action,
        actor,
        ObjectRef::with_uuid(&ORDER_POLICY, order_id).version(1),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        None,
        Some(code_value(CorporateOrderStatus::AwaitingPayment.as_str())?),
    ))
    .change(FieldChange::new(
        "location_kind",
        None,
        Some(code_value(req.location.as_str())?),
    ))
    .change(FieldChange::new(
        "participant_count",
        None,
        Some(Value::Int(i64::from(participants))),
    ))
    .change(FieldChange::new(
        "billed_participants",
        None,
        Some(Value::Int(i64::from(q.billed_participants))),
    ))
    .change(FieldChange::new(
        "tax_rate_bp",
        None,
        Some(Value::Int(i64::from(q.tax_rate_bp))),
    ))
    .change(FieldChange::new(
        "total_idr",
        None,
        Some(Value::Idr(Idr::new(q.total_idr))),
    ))
    .change(FieldChange::new(
        "quote_id",
        None,
        Some(Value::Uuid(quote_id)),
    )))
}

/// Konfirmasi pesanan oleh HR perusahaan Aktif pemanggil (US-1906 AC2-AC4). Lihat dokumentasi modul.
pub(super) async fn confirm(
    pool: &PgPool,
    clock: Arc<dyn Clock>,
    billing: &CorporateBilling,
    scope: &CorporateScope,
    input: &ConfirmInput<'_>,
) -> Result<ConfirmOutcome, CorporateError> {
    require_active(scope)?;
    let (request, quote_id) = parse_confirm(input)?;
    let ip = client_ip(scope)?;
    if let Some(outcome) = replay(pool, scope, quote_id, &request).await? {
        return Ok(outcome);
    }
    // KEPUTUSAN-1321: tanpa rekening tujuan tidak ada invoice, jadi tidak ada pesanan (US-1906 AC2).
    if billing.account().is_none() {
        return Err(CorporateError::BillingInactive);
    }
    participants::require_owned_groups(pool, scope, CONFIRM_ROUTE, &request.selection).await?;
    let billing = billing.clone();
    let work_clock = Arc::clone(&clock);
    let client_id = scope.corporate_client_id();
    let account_id = scope.account_id();
    let tx_actor = actor(scope)?;
    let correlation_id = scope.principal().correlation_id();
    let context = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let quote_version = input.quote_version.to_string();
    let tx_request = request.clone();
    let result = in_audited_tx(pool, clock.as_ref(), move |conn| {
        Box::pin(async move {
            let done = confirm_in_tx(
                conn,
                &tx_request,
                quote_id,
                &quote_version,
                client_id,
                account_id,
                correlation_id,
            )
            .await?;
            let order_id = done.order_id;
            let invoice = issue_in_tx(
                &mut *conn,
                &billing,
                work_clock.as_ref(),
                &IssueRequest {
                    corporate_client_id: client_id,
                    corporate_order_id: order_id,
                    replaces_invoice_id: None,
                    actor: InvoiceActor::CorporateAdmin(account_id),
                    correlation_id,
                },
                CONFIRM_ROUTE,
            )
            .await?;
            let order_event = confirmed_event(
                tx_actor.clone(),
                &context,
                client_id,
                quote_id,
                &tx_request,
                &done,
            )?;
            let invoice_event = issued_event(tx_actor, &context, client_id, &invoice)?;
            Ok((order_id, vec![order_event, invoice_event]))
        })
    })
    .await;
    match result {
        Ok(order_id) => {
            tracing::info!(corporate_order_id = %order_id, "corporate_order_confirmed");
            Ok(ConfirmOutcome::Created(order_id))
        }
        // Kalah bersaing atas quote_id: transaksi sudah batal seluruhnya; diputuskan seperti kiriman ulang.
        Err(AuditedTxError::Work(ConfirmFail::QuoteIdTaken)) => {
            replay(pool, scope, quote_id, &request)
                .await?
                .ok_or(CorporateError::Internal("quote_id_race"))
        }
        Err(AuditedTxError::Work(ConfirmFail::Corporate(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-342 (AboveMaximum dan TaxRateNotSet ke kode respons HR), KEPUTUSAN-1143, KEPUTUSAN-1142,
    // KEPUTUSAN-1149 (belum ditandai PPN = tersembunyi, 3001)
    #[test]
    fn quote_rejections_map_to_hr_response_codes() {
        use envelope::ApiError;
        let cases = [
            (CorporateQuoteError::NotAvailable, "3001"),
            (
                CorporateQuoteError::Rejected(QuoteRejection::TaxTreatmentNotSet),
                "3001",
            ),
            (
                CorporateQuoteError::Rejected(QuoteRejection::InvalidQuantity),
                "1001",
            ),
            (
                CorporateQuoteError::Rejected(QuoteRejection::AboveMaximum),
                "3121",
            ),
            (
                CorporateQuoteError::Rejected(QuoteRejection::TaxRateNotSet),
                "3122",
            ),
            // trace: US-1906 AC1f, US-1926 AC3 (pengaturan pajak pihak belum lengkap -> 3122)
            (
                CorporateQuoteError::Rejected(QuoteRejection::TaxSettingsNotSet),
                "3122",
            ),
            (
                CorporateQuoteError::Rejected(QuoteRejection::InvalidTerms),
                "9001",
            ),
            (CorporateQuoteError::Catalog(CatalogError::Database), "9003"),
        ];
        for (e, rc) in cases {
            let label = format!("{e:?}");
            assert_eq!(quote_error(e).response_code().as_str(), rc, "{label}");
        }
    }

    // trace: TD-352 butir 4 (peta galat jalur tulis status)
    #[test]
    fn status_write_errors_follow_the_caller_contract() {
        use envelope::ApiError;
        let cases = [
            (OrderTransitionError::OrderNotFound, "3001"),
            (OrderTransitionError::ActorNotAllowed, "2003"),
            (OrderTransitionError::ProjectionMismatch, "9001"),
            (OrderTransitionError::Contended, "3005"),
            (OrderTransitionError::NotAllowed, "3005"),
            (OrderTransitionError::Storage, "9003"),
        ];
        for (e, rc) in cases {
            let label = format!("{e:?}");
            assert_eq!(
                transition_error(e, new_id(), new_id())
                    .response_code()
                    .as_str(),
                rc,
                "{label}"
            );
        }
    }

    // trace: US-1906 AC3 (quote_id wajib), AC4 (versi ringkasan wajib), KU-01
    #[test]
    fn confirmation_requires_a_quote_reference_and_version() {
        let offer = new_id().to_string();
        let good_version = "a".repeat(64);
        let input = |qid: &'static str, ver: String| (qid, ver);
        for (qid, ver, fields) in [
            ("bukan-uuid", good_version.clone(), vec!["quote_id"]),
            (
                "01890a5d-ac96-774b-bcce-b302099a8057",
                "zz".to_string(),
                vec!["quote_version"],
            ),
            ("", String::new(), vec!["quote_id", "quote_version"]),
        ] {
            let (qid, ver) = input(qid, ver);
            let i = ConfirmInput {
                order: RawOrderRequest {
                    offer_id: &offer,
                    location_kind: super::super::domain::LocationKind::PartnerSite,
                    onsite_address: None,
                    selection: super::super::selection::RawSelection {
                        group_ids: None,
                        all_participants: Some(true),
                    },
                    participant_set_version: &good_version,
                },
                quote_id: qid,
                quote_version: &ver,
            };
            match parse_confirm(&i) {
                Err(CorporateError::Validation(e)) => {
                    let got: Vec<&str> = e.iter().map(|f| f.field.as_str()).collect();
                    assert_eq!(got, fields);
                }
                Err(other) => panic!("diharapkan 422, didapat {other:?}"),
                Ok(_) => panic!("diharapkan 422"),
            }
        }
        let ok = ConfirmInput {
            order: RawOrderRequest {
                offer_id: &offer,
                location_kind: super::super::domain::LocationKind::PartnerSite,
                onsite_address: None,
                selection: super::super::selection::RawSelection {
                    group_ids: None,
                    all_participants: Some(true),
                },
                participant_set_version: &good_version,
            },
            quote_id: "01890a5d-ac96-774b-bcce-b302099a8057",
            quote_version: &good_version,
        };
        assert!(parse_confirm(&ok).is_ok());
    }
}
