//! Use case modul `catalog` (CR-047 C8, US-1905): master jenis layanan, pilihan layanan dan harga rekanan oleh
//! staf Ruang Sehat (KEPUTUSAN-547), dan katalog paket korporat untuk HR.
//!
//! - Satu transaksi per use case (coding-standards §5.2): perubahan dan event audit (E-14, E-16) di
//!   `audit::in_audited_tx`, sehingga event ter-commit bersama perubahan (ADR-009 butir 2). IP klien wajib
//!   (gagal-tertutup, PRD §7.2).
//! - Event audit tanpa data pribadi: hanya ID objek, kode, nilai Rupiah, dan nama field (teks bebas tidak
//!   masuk, ADR-009 butir 7).
//! - Harga ke HR dihitung server dari harga rekanan dan margin berlaku (AB-80); margin dan harga rekanan tidak
//!   keluar dari modul ini ke respons korporat (AB-13).

use super::domain::{self, PackageKind, TaxTreatment};
use super::error::CatalogError;
use super::pricing::{
    self, CorporateQuote, CorporateQuoteError, CorporateTerms, EffectiveTaxRate, FeeTreatmentTerms,
    MarginColumns, QuoteRejection, TaxProfileTerms, TaxRateError,
};
use super::repo::{self, CatalogRow, OfferRow, PartnerRow, PriceTerms, ServiceTypeRow, TaxRateRow};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value,
};
use authz::{AdminSubRole, CorporateClientStatus, CorporateScope, Principal};
use foundation::{Clock, Idr, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use std::net::IpAddr;
use time::OffsetDateTime;

/// Daftar izin before/after objek `service_type` di audit (ADR-009 butir 7): nama dan deskripsi hanya nama
/// field (teks bebas admin tidak masuk audit).
pub(super) static SERVICE_TYPE_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "service_type",
    &[
        FieldRule::value("code"),
        FieldRule::name_only("name"),
        FieldRule::name_only("description"),
        FieldRule::value("package_kind"),
        FieldRule::value("tax_treatment"),
        // KEPUTUSAN-1471: rujukan berkas gambar paket (UUID `stored_file`, bukan isi atau kunci objek).
        FieldRule::value("image_file_id"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Daftar izin objek `partner_service_offer`: harga rekanan (nilai Rupiah), ketersediaan on-site, rujukan
/// rekanan dan jenis layanan. Tanpa teks bebas.
static OFFER_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_service_offer",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("service_type_id"),
        FieldRule::value("price_idr"),
        FieldRule::value("min_participants"),
        FieldRule::value("max_participants"),
        FieldRule::value("onsite_available"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Dependensi bersama use case.
pub(super) struct Deps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
}

/// Masukan tambah atau ubah jenis layanan (sudah dinormalkan oleh [`ServiceTypeInput::new`]).
pub(super) struct ServiceTypeInput {
    pub(super) name: String,
    pub(super) description: Option<String>,
    pub(super) package_kind: Option<PackageKind>,
}

impl ServiceTypeInput {
    pub(super) fn new(
        name: &str,
        description: Option<&str>,
        package_kind: Option<PackageKind>,
    ) -> Result<Self, CatalogError> {
        let mut errors = Vec::new();
        let name = domain::service_name(name).map_err(|e| errors.push(e)).ok();
        let description = domain::service_description(description)
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        match name {
            Some(name) if errors.is_empty() => Ok(Self {
                name,
                description,
                package_kind,
            }),
            _ => Err(CatalogError::Validation(errors)),
        }
    }
}

/// Masukan memilih layanan rekanan (belum divalidasi): harga per peserta (KEPUTUSAN-736), peserta minimum dan maksimum per paket,
/// dan ketersediaan on-site.
#[derive(Debug, Clone, Copy)]
pub(super) struct PartnerServiceInput {
    pub(super) price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) max_participants: i32,
    pub(super) onsite_available: bool,
}

/// Satu baris katalog korporat untuk HR: harga satu angka, tanpa margin dan tanpa harga rekanan (AB-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CatalogItem {
    pub(super) offer_id: Uuid,
    pub(super) package_kind: PackageKind,
    pub(super) service_name: String,
    pub(super) service_description: Option<String>,
    pub(super) partner_name: String,
    pub(super) partner_city: String,
    pub(super) partner_province: String,
    pub(super) onsite_available: bool,
    pub(super) unit_price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) max_participants: i32,
    /// Gambar paket jenis layanan (KEPUTUSAN-1471); `None` = kartu memakai ilustrasi bawaan.
    pub(super) image_file_id: Option<Uuid>,
}

pub(super) fn audited<T>(r: Result<T, AuditedTxError<CatalogError>>) -> Result<T, CatalogError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => CatalogError::Internal("audit"),
        AuditedTxError::Database { .. } => CatalogError::Database,
    })
}

/// Permintaan yang tidak mengubah apa pun membatalkan transaksinya dengan [`CatalogError::Unchanged`] (pustaka audit
/// menolak transaksi tanpa event, dan aksi tanpa perubahan tidak boleh menulis event); bagi pemanggil itu sukses.
fn unchanged_is_ok(r: Result<(), CatalogError>) -> Result<(), CatalogError> {
    match r {
        Err(CatalogError::Unchanged) => Ok(()),
        other => other,
    }
}

/// Pertahanan berlapis (T1): penulisan master, pilihan layanan, dan harga rekanan hanya Super Admin
/// (KEPUTUSAN-577, KEPUTUSAN-578). Kebijakan statis di middleware sudah menolak yang lain; pemeriksaan ini menjaga
/// bila use case kelak dipanggil dari rute lain. Gagal = `403` `2003` yang sama, tanpa menyebut alasan.
fn super_admin_gate(held: impl Fn(AdminSubRole) -> bool) -> Result<(), CatalogError> {
    if held(AdminSubRole::SuperAdmin) {
        Ok(())
    } else {
        Err(CatalogError::Forbidden)
    }
}

pub(super) fn require_super_admin(principal: &Principal) -> Result<(), CatalogError> {
    super_admin_gate(|r| principal.has_sub_role(r)).inspect_err(|_| {
        observability::security::access_denied(
            Some(principal.account_id()),
            "catalog_use_case",
            observability::security::AccessDenial::RoleNotAllowed,
        );
    })
}

/// IP klien wajib (gagal-tertutup): tanpa IP event audit aksi pengguna tidak dapat ditulis (PRD §7.2).
pub(super) fn client_ip(principal: &Principal) -> Result<IpAddr, CatalogError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        CatalogError::Internal("client_ip_missing")
    })
}

pub(super) fn audit_context(principal: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    )
}

fn actor(principal: &Principal) -> Result<Actor, CatalogError> {
    let code = |v: &str| Code::new(v).map_err(|_| CatalogError::Internal("actor"));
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

fn action(name: &str) -> Result<Code, CatalogError> {
    Code::new(name).map_err(|_| CatalogError::Internal("audit_action"))
}

fn kind_value(kind: Option<&str>) -> Result<Option<Value>, CatalogError> {
    kind.map(|k| Value::code(k).map_err(|_| CatalogError::Internal("audit_value")))
        .transpose()
}

fn idr(v: i64) -> Value {
    Value::Idr(Idr::new(v))
}

pub(super) fn event(
    code: EventCode,
    name: &str,
    principal: &Principal,
    policy: &'static ObjectPolicy,
    object_id: Uuid,
    changes: Vec<FieldChange>,
    ctx: &AuditContext,
) -> Result<AuditEvent, CatalogError> {
    let mut e = AuditEvent::new(
        code,
        action(name)?,
        actor(principal)?,
        ObjectRef::with_uuid(policy, object_id),
    )
    .outcome(Outcome::success())
    .context(ctx);
    for c in changes {
        e = e.change(c);
    }
    Ok(e)
}

// ---------------------------------------------------------------- master jenis layanan

pub(super) async fn list_service_types(
    deps: &Deps<'_>,
) -> Result<Vec<ServiceTypeRow>, CatalogError> {
    Ok(repo::list_service_types(deps.pool).await?)
}

pub(super) async fn create_service_type(
    deps: &Deps<'_>,
    principal: &Principal,
    raw_code: &str,
    input: ServiceTypeInput,
) -> Result<ServiceTypeRow, CatalogError> {
    require_super_admin(principal)?;
    let code = domain::service_code(raw_code).map_err(|e| CatalogError::Validation(vec![e]))?;
    let ip = client_ip(principal)?;
    let ctx = audit_context(principal, ip);
    let id = new_id();
    let actor_id = principal.account_id();
    let kind = input.package_kind.map(PackageKind::as_str);
    let kind_after = kind_value(kind)?;
    let code_value = Value::code(&code).map_err(|_| CatalogError::Internal("audit_value"))?;
    let event = event(
        EventCode::E14,
        "service_type_created",
        principal,
        &SERVICE_TYPE_OBJECT,
        id,
        vec![
            FieldChange::new("code", None, Some(code_value)),
            FieldChange::changed("name"),
            FieldChange::new("package_kind", None, kind_after),
        ],
        &ctx,
    )?;
    audited(
        audit::in_audited_tx(deps.pool, deps.clock, move |conn| {
            Box::pin(async move {
                repo::insert_service_type(
                    conn,
                    id,
                    actor_id,
                    &code,
                    &input.name,
                    input.description.as_deref(),
                    kind,
                )
                .await?;
                Ok(((), vec![event]))
            })
        })
        .await,
    )?;
    tracing::info!(service_type_id = %id, "service_type_created");
    repo::find_service_type(deps.pool, id)
        .await?
        .ok_or(CatalogError::Internal("service_type_missing_after_insert"))
}

pub(super) async fn update_service_type(
    deps: &Deps<'_>,
    principal: &Principal,
    id: Uuid,
    input: ServiceTypeInput,
) -> Result<ServiceTypeRow, CatalogError> {
    require_super_admin(principal)?;
    let ip = client_ip(principal)?;
    let ctx = audit_context(principal, ip);
    let actor_id = principal.account_id();
    let kind = input.package_kind.map(PackageKind::as_str);
    let principal_for_event = principal.clone();
    unchanged_is_ok(audited(
        audit::in_audited_tx(deps.pool, deps.clock, move |conn| {
            Box::pin(async move {
                let before = repo::lock_service_type(conn, id)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                let mut changes = Vec::new();
                if before.name != input.name {
                    changes.push(FieldChange::changed("name"));
                }
                if before.description != input.description {
                    changes.push(FieldChange::changed("description"));
                }
                if before.package_kind.as_deref() != kind {
                    changes.push(FieldChange::new(
                        "package_kind",
                        kind_value(before.package_kind.as_deref())?,
                        kind_value(kind)?,
                    ));
                }
                if changes.is_empty() {
                    return Err(CatalogError::Unchanged);
                }
                // Isi layanan yang dinilai Keuangan berubah (jenis paket atau deskripsi): tanda PPN dikosongkan di
                // transaksi yang sama sampai Keuangan menilai ulang. Nama saja tidak (KEPUTUSAN-1150).
                let content_changed = before.package_kind.as_deref() != kind
                    || before.description != input.description;
                let reset_tax = content_changed && before.tax_treatment.is_some();
                if reset_tax {
                    changes.push(FieldChange::new(
                        "tax_treatment",
                        kind_value(before.tax_treatment.as_deref())?,
                        None,
                    ));
                }
                repo::update_service_type(
                    conn,
                    id,
                    actor_id,
                    &input.name,
                    input.description.as_deref(),
                    kind,
                    reset_tax,
                )
                .await?;
                let ev = event(
                    EventCode::E14,
                    "service_type_updated",
                    &principal_for_event,
                    &SERVICE_TYPE_OBJECT,
                    id,
                    changes,
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    ))?;
    repo::find_service_type(deps.pool, id)
        .await?
        .ok_or(CatalogError::NotFound)
}

pub(super) async fn delete_service_type(
    deps: &Deps<'_>,
    principal: &Principal,
    id: Uuid,
    reason: &str,
) -> Result<(), CatalogError> {
    require_super_admin(principal)?;
    let reason = domain::delete_reason(reason).map_err(|e| CatalogError::Validation(vec![e]))?;
    let ip = client_ip(principal)?;
    let ctx = audit_context(principal, ip);
    let actor_id = principal.account_id();
    let principal = principal.clone();
    audited(
        audit::in_audited_tx(deps.pool, deps.clock, move |conn| {
            Box::pin(async move {
                repo::lock_service_type(conn, id)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if repo::service_type_has_offers(conn, id).await? {
                    return Err(CatalogError::ServiceTypeInUse);
                }
                let deleted_at = repo::soft_delete_service_type(conn, id, actor_id, &reason)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                let ev = event(
                    EventCode::E16,
                    "service_type_deleted",
                    &principal,
                    &SERVICE_TYPE_OBJECT,
                    id,
                    vec![
                        FieldChange::new("deleted_at", None, Some(Value::Timestamp(deleted_at))),
                        FieldChange::changed("delete_reason"),
                    ],
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    )?;
    tracing::info!(service_type_id = %id, "service_type_deleted");
    Ok(())
}

// ---------------------------------------------------------------- rekanan memilih layanan dan harga

pub(super) async fn list_partners(deps: &Deps<'_>) -> Result<Vec<PartnerRow>, CatalogError> {
    Ok(repo::list_partners(deps.pool).await?)
}

pub(super) async fn list_partner_services(
    deps: &Deps<'_>,
    partner_id: Uuid,
) -> Result<Vec<OfferRow>, CatalogError> {
    if !repo::partner_exists(deps.pool, partner_id).await? {
        return Err(CatalogError::NotFound);
    }
    Ok(repo::list_offers(deps.pool, partner_id).await?)
}

/// Memilih jenis layanan untuk rekanan dan mengisi harga rekanan per peserta beserta peserta minimum dan maksimum (KEPUTUSAN-547, KEPUTUSAN-736, KEPUTUSAN-576, KEPUTUSAN-578).
/// Idempoten: bila pilihan dan harga sama dengan yang berlaku, tidak ada baris baru dan tidak ada event. Harga
/// berbeda menambah baris harga baru yang berlaku segera (DD §0.8); riwayat tetap.
pub(super) async fn set_partner_service(
    deps: &Deps<'_>,
    principal: &Principal,
    partner_id: Uuid,
    service_type_id: Uuid,
    input: PartnerServiceInput,
) -> Result<OfferRow, CatalogError> {
    require_super_admin(principal)?;
    let PartnerServiceInput {
        price_idr: price,
        min_participants,
        max_participants,
        onsite_available,
    } = input;
    let mut errors = Vec::new();
    let price = domain::price_idr(price).map_err(|e| errors.push(e)).ok();
    let range = domain::participant_range(min_participants, max_participants)
        .map_err(|e| errors.extend(e))
        .ok();
    let (Some(price), Some((min_participants, max_participants))) = (price, range) else {
        return Err(CatalogError::Validation(errors));
    };
    let terms = PriceTerms {
        price_idr: price,
        min_participants,
        max_participants,
    };
    let ip = client_ip(principal)?;
    let ctx = audit_context(principal, ip);
    let actor_id = principal.account_id();
    let principal_for_event = principal.clone();
    unchanged_is_ok(audited(
        audit::in_audited_tx(deps.pool, deps.clock, move |conn| {
            Box::pin(async move {
                if !repo::lock_partner(conn, partner_id).await?
                    || !repo::lock_service_type_shared(conn, service_type_id).await?
                {
                    return Err(CatalogError::NotFound);
                }
                let mut changes = Vec::new();
                let mut selected = false;
                let (offer_id, current_price) =
                    match repo::lock_offer(conn, partner_id, service_type_id).await? {
                        None => {
                            let offer_id = new_id();
                            repo::insert_offer(
                                conn,
                                offer_id,
                                actor_id,
                                partner_id,
                                service_type_id,
                                onsite_available,
                            )
                            .await?;
                            changes.push(FieldChange::new(
                                "partner_id",
                                None,
                                Some(Value::Uuid(partner_id)),
                            ));
                            changes.push(FieldChange::new(
                                "service_type_id",
                                None,
                                Some(Value::Uuid(service_type_id)),
                            ));
                            changes.push(FieldChange::new(
                                "onsite_available",
                                None,
                                Some(Value::Bool(onsite_available)),
                            ));
                            selected = true;
                            (offer_id, None)
                        }
                        Some(o) => {
                            if o.onsite_available != onsite_available {
                                repo::update_offer_onsite(conn, o.id, actor_id, onsite_available)
                                    .await?;
                                changes.push(FieldChange::new(
                                    "onsite_available",
                                    Some(Value::Bool(o.onsite_available)),
                                    Some(Value::Bool(onsite_available)),
                                ));
                            }
                            let cur = repo::current_price(conn, o.id).await?;
                            (o.id, cur)
                        }
                    };
                let price_changed = current_price != Some(terms);
                if price_changed {
                    if !repo::insert_price(conn, new_id(), actor_id, offer_id, terms).await? {
                        return Err(CatalogError::PriceChangedConcurrently);
                    }
                    for (field, before, after) in [
                        (
                            "price_idr",
                            current_price.map(|c| idr(c.price_idr)),
                            idr(terms.price_idr),
                        ),
                        (
                            "min_participants",
                            current_price.map(|c| Value::Int(i64::from(c.min_participants))),
                            Value::Int(i64::from(terms.min_participants)),
                        ),
                        (
                            "max_participants",
                            current_price.map(|c| Value::Int(i64::from(c.max_participants))),
                            Value::Int(i64::from(terms.max_participants)),
                        ),
                    ] {
                        let same = match (&before, &after) {
                            (Some(Value::Idr(b)), Value::Idr(a)) => b.get() == a.get(),
                            (Some(Value::Int(b)), Value::Int(a)) => b == a,
                            _ => false,
                        };
                        if !same {
                            changes.push(FieldChange::new(field, before, Some(after)));
                        }
                    }
                }
                if changes.is_empty() {
                    return Err(CatalogError::Unchanged);
                }
                let name = if selected {
                    "partner_service_selected"
                } else if price_changed {
                    "partner_service_price_changed"
                } else {
                    "partner_service_updated"
                };
                let ev = event(
                    EventCode::E14,
                    name,
                    &principal_for_event,
                    &OFFER_OBJECT,
                    offer_id,
                    changes,
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    ))?;
    tracing::info!(partner_id = %partner_id, service_type_id = %service_type_id, "partner_service_set");
    repo::find_offer(deps.pool, partner_id, service_type_id)
        .await?
        .ok_or(CatalogError::Internal("offer_missing_after_set"))
}

/// Mencabut pilihan layanan rekanan (hapus lunak dengan alasan, ADR-003); layanan itu hilang dari katalog.
pub(super) async fn remove_partner_service(
    deps: &Deps<'_>,
    principal: &Principal,
    partner_id: Uuid,
    service_type_id: Uuid,
    reason: &str,
) -> Result<(), CatalogError> {
    require_super_admin(principal)?;
    let reason = domain::delete_reason(reason).map_err(|e| CatalogError::Validation(vec![e]))?;
    let ip = client_ip(principal)?;
    let ctx = audit_context(principal, ip);
    let actor_id = principal.account_id();
    let principal = principal.clone();
    audited(
        audit::in_audited_tx(deps.pool, deps.clock, move |conn| {
            Box::pin(async move {
                if !repo::lock_partner(conn, partner_id).await? {
                    return Err(CatalogError::NotFound);
                }
                let offer = repo::lock_offer(conn, partner_id, service_type_id)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                let deleted_at = repo::soft_delete_offer(conn, offer.id, actor_id, &reason)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                let ev = event(
                    EventCode::E16,
                    "partner_service_removed",
                    &principal,
                    &OFFER_OBJECT,
                    offer.id,
                    vec![
                        FieldChange::new("deleted_at", None, Some(Value::Timestamp(deleted_at))),
                        FieldChange::changed("delete_reason"),
                    ],
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    )?;
    tracing::info!(partner_id = %partner_id, "partner_service_removed");
    Ok(())
}

// ---------------------------------------------------------------- katalog korporat (US-1905)

/// Mengubah baris katalog menjadi butir untuk HR. Baris yang datanya tidak sah (harga atau margin di luar
/// batas, jenis paket tak dikenal) dilewati dan dicatat sebagai galat, bukan ditampilkan dengan angka tebakan
/// (gagal-tertutup).
fn to_item(row: CatalogRow) -> Option<CatalogItem> {
    let Some(kind) = PackageKind::parse(&row.package_kind) else {
        tracing::error!(offer_id = %row.offer_id, "catalog_row_skipped_package_kind");
        return None;
    };
    let Some((_, margin)) = pricing::effective_margin(&MarginColumns {
        rule_id: row.margin_rule_id,
        rule_type: row.margin_type.as_deref(),
        rule_percent_bp: row.margin_percent_bp,
        rule_fixed_idr: row.margin_fixed_idr,
        default_id: row.default_margin_id,
        default_percent_bp: row.default_margin_percent_bp,
    }) else {
        tracing::error!(offer_id = %row.offer_id, "catalog_row_skipped_margin");
        return None;
    };
    let Some(unit_price_idr) = domain::retail_unit_price_idr(row.partner_price_idr, margin) else {
        tracing::error!(offer_id = %row.offer_id, "catalog_row_skipped_price");
        return None;
    };
    Some(CatalogItem {
        offer_id: row.offer_id,
        package_kind: kind,
        service_name: row.service_name,
        service_description: row.service_description,
        partner_name: row.partner_name,
        partner_city: row.partner_city,
        partner_province: row.partner_province,
        onsite_available: row.onsite_available,
        unit_price_idr,
        min_participants: row.min_participants,
        max_participants: row.max_participants,
        image_file_id: row.image_file_id,
    })
}

/// Katalog paket korporat untuk HR perusahaan **Aktif** (US-1905 AC1-AC4). Perusahaan lain status ditolak
/// middleware (`403`/`401`) dan sekali lagi di sini (pertahanan berlapis). Katalog sama untuk semua perusahaan
/// (tidak memuat data perusahaan mana pun), sehingga tidak ada filter tenant selain syarat Aktif.
pub(super) async fn corporate_catalog(
    deps: &Deps<'_>,
    scope: &CorporateScope,
) -> Result<Vec<CatalogItem>, CatalogError> {
    if scope.client_status() != CorporateClientStatus::Active {
        return Err(CatalogError::Forbidden);
    }
    let rows = repo::catalog_rows(deps.pool).await?;
    Ok(rows.into_iter().filter_map(to_item).collect())
}

/// Nama paket dan rekanan pilihan layanan yang dirujuk pesanan korporat (CR-047 Paket 2), termasuk pilihan yang sudah
/// dihapus lunak (rujukan historis). Jenis paket di luar CHECK (tidak seharusnya terjadi) = galat internal.
pub(super) async fn offer_labels(
    pool: &PgPool,
    offer_ids: &[Uuid],
) -> Result<Vec<crate::modules::catalog::api::OfferLabel>, CatalogError> {
    repo::offer_labels(pool, offer_ids)
        .await?
        .into_iter()
        .map(|r| {
            let package_kind = match r.package_kind.as_deref() {
                None => None,
                Some(k) => Some(
                    PackageKind::parse(k).ok_or(CatalogError::Internal("package_kind_invalid"))?,
                ),
            };
            Ok(crate::modules::catalog::api::OfferLabel {
                offer_id: r.offer_id,
                service_name: r.service_name,
                package_kind,
                partner_name: r.partner_name,
            })
        })
        .collect()
}

// ---------------------------------------------------------------- tarif pajak (EN-24)

/// Baris `tax_rate` menjadi tarif berlaku. Kolom di luar CHECK database (tidak seharusnya terjadi) = galat internal,
/// bukan tarif tebakan (gagal-tertutup, KEPUTUSAN-682).
fn to_effective_tax_rate(row: TaxRateRow) -> Result<EffectiveTaxRate, TaxRateError> {
    let id = row.id;
    EffectiveTaxRate::from_columns(id, row.tax_code, row.rate_bp, row.effective_from).ok_or_else(
        || {
            tracing::error!(tax_rate_id = %id, "tax_rate_row_invalid");
            TaxRateError::Catalog(CatalogError::Internal("tax_rate_row_invalid"))
        },
    )
}

/// Tarif PPN PB-21 yang berlaku pada instan `at` (DD A6.8). Tanpa baris berlaku = [`TaxRateError::NotSet`], tidak pernah 0%
/// (KEPUTUSAN-673 butir 5, KEPUTUSAN-682).
pub(super) async fn effective_tax_rate(
    conn: &mut PgConnection,
    at: OffsetDateTime,
) -> Result<EffectiveTaxRate, TaxRateError> {
    let row = repo::effective_tax_rate(conn, at)
        .await?
        .ok_or(TaxRateError::NotSet)?;
    to_effective_tax_rate(row)
}

// ---------------------------------------------------------------- tanda PPN per jenis layanan (CR-047 Paket 1)

/// Pertahanan berlapis (T1): tanda kena/bebas PPN hanya sub-peran Keuangan (KEPUTUSAN-674, KEPUTUSAN-1141); Super
/// Admin tanpa Keuangan ditolak. Gagal = `403` `2003` tanpa menyebut alasan.
fn finance_gate(held: impl Fn(AdminSubRole) -> bool) -> Result<(), CatalogError> {
    if held(AdminSubRole::Finance) {
        Ok(())
    } else {
        Err(CatalogError::Forbidden)
    }
}

fn require_finance(principal: &Principal) -> Result<(), CatalogError> {
    finance_gate(|r| principal.has_sub_role(r)).inspect_err(|_| {
        observability::security::access_denied(
            Some(principal.account_id()),
            "catalog_use_case",
            observability::security::AccessDenial::RoleNotAllowed,
        );
    })
}

/// Menandai jenis layanan kena atau bebas PPN (KEPUTUSAN-674, D2/KEPUTUSAN-1140). Hanya Keuangan. Nilai sama dengan
/// yang tersimpan = tanpa perubahan dan tanpa event; perubahan dicatat E-14 dalam transaksi yang sama (ADR-009 butir
/// 2) dengan nilai sebelum dan sesudah (kode, bukan data pribadi). Kembali ke "belum ditandai" tidak disediakan.
pub(super) async fn set_tax_treatment(
    deps: &Deps<'_>,
    principal: &Principal,
    id: Uuid,
    treatment: TaxTreatment,
) -> Result<ServiceTypeRow, CatalogError> {
    require_finance(principal)?;
    let ip = client_ip(principal)?;
    let ctx = audit_context(principal, ip);
    let actor_id = principal.account_id();
    let principal_for_event = principal.clone();
    let after = treatment.as_str();
    let outcome = audited(
        audit::in_audited_tx(deps.pool, deps.clock, move |conn| {
            Box::pin(async move {
                let before = repo::lock_service_type(conn, id)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if before.tax_treatment.as_deref() == Some(after) {
                    return Err(CatalogError::Unchanged);
                }
                if !repo::update_tax_treatment(conn, id, actor_id, after).await? {
                    return Err(CatalogError::NotFound);
                }
                let ev = event(
                    EventCode::E14,
                    "service_type_tax_treatment_set",
                    &principal_for_event,
                    &SERVICE_TYPE_OBJECT,
                    id,
                    vec![FieldChange::new(
                        "tax_treatment",
                        kind_value(before.tax_treatment.as_deref())?,
                        kind_value(Some(after))?,
                    )],
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    );
    // Permintaan tanpa perubahan = sukses tanpa event dan tanpa log perubahan (review kode C-4).
    match outcome {
        Ok(()) => {
            tracing::info!(service_type_id = %id, tax_treatment = after, "service_type_tax_treatment_set");
        }
        Err(CatalogError::Unchanged) => {}
        Err(e) => return Err(e),
    }
    repo::find_service_type(deps.pool, id)
        .await?
        .ok_or(CatalogError::NotFound)
}

// ---------------------------------------------------------------- harga pesanan korporat (CR-047 Paket 1)

/// Ringkasan harga satu pesanan korporat dari satu snapshot (satu pernyataan SQL, `at` dari jam database; TD-123
/// R-3/R-4, K-4). Hitungan di [`pricing::corporate_amounts`]. Tidak menulis apa pun; penguncian harga milik Paket 3
/// (kolom pajak harga terkunci: KEPUTUSAN-1145).
pub(super) async fn corporate_quote(
    conn: &mut PgConnection,
    offer_id: Uuid,
    requested_participants: i32,
) -> Result<CorporateQuote, CorporateQuoteError> {
    let row = repo::corporate_quote_row(conn, offer_id)
        .await?
        .ok_or(CorporateQuoteError::NotAvailable)?;
    let internal = |what: &'static str| {
        tracing::error!(offer_id = %offer_id, error = what, "corporate_quote_row_invalid");
        CorporateQuoteError::Catalog(CatalogError::Internal(what))
    };
    // Sumber margin: margin_rule berlaku menang, tanpa itu margin default (KEPUTUSAN-1310). Query hanya
    // mengembalikan baris yang punya salah satunya, jadi `None` di sini = kolom di luar CHECK (galat internal).
    let (margin_source, margin) = pricing::effective_margin(&MarginColumns {
        rule_id: row.margin_rule_id,
        rule_type: row.margin_type.as_deref(),
        rule_percent_bp: row.margin_percent_bp,
        rule_fixed_idr: row.margin_fixed_idr,
        default_id: row.default_margin_id,
        default_percent_bp: row.default_margin_percent_bp,
    })
    .ok_or_else(|| internal("margin_row_invalid"))?;
    let tax_treatment = match row.tax_treatment.as_deref() {
        None => None,
        Some(code) => {
            Some(TaxTreatment::parse(code).ok_or_else(|| internal("tax_treatment_invalid"))?)
        }
    };
    let rate = match (
        row.tax_rate_id,
        row.tax_code,
        row.rate_bp,
        row.tax_effective_from,
    ) {
        (Some(rid), Some(code), Some(bp), Some(from)) => Some(
            EffectiveTaxRate::from_columns(rid, code, bp, from)
                .ok_or_else(|| internal("tax_rate_row_invalid"))?,
        ),
        (None, None, None, None) => None,
        _ => return Err(internal("tax_rate_row_invalid")),
    };
    let profile = |id: Option<Uuid>, is_pkp: Option<bool>| match (id, is_pkp) {
        (Some(id), Some(is_pkp)) => Ok(Some(TaxProfileTerms { id, is_pkp })),
        (None, None) => Ok(None),
        _ => Err(internal("tax_profile_row_invalid")),
    };
    let platform_fee_treatment = match (
        row.platform_fee_treatment_id,
        row.platform_fee_tax_treatment.as_deref(),
    ) {
        (Some(id), Some(code)) => Some(FeeTreatmentTerms {
            id,
            tax_treatment: TaxTreatment::parse(code)
                .ok_or_else(|| internal("fee_tax_treatment_invalid"))?,
        }),
        (None, None) => None,
        _ => return Err(internal("fee_tax_treatment_invalid")),
    };
    let terms = CorporateTerms {
        partner_unit_price_idr: row.partner_price_idr,
        margin,
        min_participants: row.min_participants,
        max_participants: row.max_participants,
        tax_treatment,
        rate_bp: rate.as_ref().map(|r| r.rate_bp),
        partner_profile: profile(row.partner_tax_profile_id, row.partner_is_pkp)?,
        platform_profile: profile(row.platform_tax_profile_id, row.platform_is_pkp)?,
        platform_fee_treatment,
    };
    let amounts = match pricing::corporate_amounts(&terms, requested_participants) {
        Ok(a) => a,
        Err(QuoteRejection::InvalidTerms) => return Err(internal("quote_terms_invalid")),
        Err(r) => return Err(CorporateQuoteError::Rejected(r)),
    };
    let tax_rate_id = rate
        .map(|r| r.id)
        .ok_or_else(|| internal("tax_rate_missing_after_amounts"))?;
    let package_kind =
        PackageKind::parse(&row.package_kind).ok_or_else(|| internal("package_kind_invalid"))?;
    Ok(CorporateQuote {
        at: row.at,
        offer_id: row.offer_id,
        partner_id: row.partner_id,
        service_type_id: row.service_type_id,
        service_name: row.service_name,
        package_kind,
        partner_name: row.partner_name,
        issuer_name: row.partner_legal_name,
        onsite_available: row.onsite_available,
        partner_service_price_id: row.price_id,
        margin_source,
        margin: margin.into(),
        tax_rate_id,
        tax_treatment: amounts.tax_treatment,
        tax_rate_bp: amounts.rate_bp,
        requested_participants,
        billed_participants: amounts.billed_participants,
        min_participants: row.min_participants,
        max_participants: row.max_participants,
        unit_price_idr: amounts.unit_price_idr,
        partner_unit_price_idr: row.partner_price_idr,
        unit_margin_idr: amounts.unit_margin_idr,
        subtotal_idr: amounts.subtotal_idr,
        tax_base_idr: amounts.tax_base_idr,
        ppn: amounts.ppn,
        total_idr: amounts.total_idr,
        partner_tax: amounts.partner,
        platform_tax: amounts.platform,
        platform_fee_treatment_id: platform_fee_treatment
            .map(|f| f.id)
            .ok_or_else(|| internal("fee_treatment_missing_after_amounts"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: KEPUTUSAN-674, KEPUTUSAN-1141 (pertahanan berlapis: tanda PPN hanya Keuangan, Super Admin ditolak)
    #[test]
    fn only_finance_passes_the_tax_treatment_gate() {
        for role in AdminSubRole::ALL {
            let r = finance_gate(|held| held == role);
            if role == AdminSubRole::Finance {
                assert!(r.is_ok());
            } else {
                assert!(matches!(r, Err(CatalogError::Forbidden)), "{role}");
            }
        }
        assert!(matches!(
            finance_gate(|_| false),
            Err(CatalogError::Forbidden)
        ));
    }

    // trace: KEPUTUSAN-577, KEPUTUSAN-578 (pertahanan berlapis: gerbang use case, tanpa middleware)
    #[test]
    fn only_super_admin_passes_the_use_case_gate() {
        for role in AdminSubRole::ALL {
            let r = super_admin_gate(|held| held == role);
            if role == AdminSubRole::SuperAdmin {
                assert!(r.is_ok());
            } else {
                assert!(matches!(r, Err(CatalogError::Forbidden)), "{role}");
            }
        }
        // Tanpa sub-peran sama sekali (bukan admin Ruang Sehat) ditolak.
        assert!(matches!(
            super_admin_gate(|_| false),
            Err(CatalogError::Forbidden)
        ));
    }
}
