//! Nomor faktur pajak klinik per invoice B2B (US-1926 AC4-AC5, CR-057 Paket 4A; ADR-036 butir 4, `[USER]` P8, Q4 = A,
//! KEPUTUSAN-1619, KEPUTUSAN-1637). Klinik menerbitkan faktur pajaknya di luar aplikasi; tim Keuangan Ruang Sehat
//! mencatat nomornya di Back Office. Aplikasi tidak menerbitkan faktur pajak DJP.
//!
//! - Tabel `b2b_invoice_tax_invoice_ref` (T): baris asal (nomor + tanggal) dan baris pembalik (koreksi, ADR-004).
//! - Pencatatan: SATU transaksi `audit::in_audited_tx`; proyeksi invoice dikunci `FOR UPDATE` (urutan kunci sama dengan
//!   alokasi dan percobaan bayar), invoice harus Lunas (selain itu `409` `3005`, AC5), satu nomor berlaku per invoice
//!   (`409` `3260`). Trigger `tg_b2b_tax_inv_ref_guard` menegakkan hal yang sama di database.
//! - Pembalik: hanya atas baris asal di invoice yang sama (lainnya `404`); baris yang sudah dibalik `409` `3005`.
//!   Pembalik tidak mensyaratkan Lunas: invoice Lunas dapat kembali Terbit lewat pembalik alokasi (US-1910), dan nomor
//!   yang keliru tetap harus dapat dikoreksi.
//! - Format nomor `[TIDAK DIKETAHUI]` (konsultan pajak, PT-73): aplikasi hanya menerima 1-64 karakter huruf/angka ASCII,
//!   titik, tanda hubung, dan garis miring (cukup untuk bentuk lama `010.000-26.12345678` dan 17 digit tanpa tanda
//!   baca) tanpa memeriksa struktur. Tanggal faktur tidak boleh setelah hari ini WIB.
//! - Audit E-08 (PRD §7.1 penagihan) bertenant perusahaan invoice: objek = baris nomor faktur, ID invoice, dan ID baris
//!   yang dibalik. Nomor dan tanggal faktur hanya dicatat namanya (format belum pasti dan deret digitnya panjang,
//!   PRD §7.3; nilainya ada di tabel T).
//! - Otorisasi: kebijakan rute Keuangan (`policy::finance_invoices`; lainnya `403` tercatat di security log oleh
//!   middleware), lalu pemeriksaan sub-peran lagi di sini (pertahanan berlapis).

use super::domain::wib_date;
use super::repo;
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{Clock, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

/// Pola rute pencatatan (security log; bukan URL berisi ID).
pub(super) const RECORD_ROUTE: &str =
    "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs";
/// Pola rute pembalik.
pub(super) const REVERSE_ROUTE: &str = "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs/{tax_invoice_ref_id}/reversal";

/// Panjang nomor faktur (batas database `ck_b2b_tax_inv_ref_number`).
pub(super) const NUMBER_MAX_CHARS: usize = 64;

const RECORDED_ACTION: &str = "b2b_tax_invoice_ref_recorded";
const REVERSED_ACTION: &str = "b2b_tax_invoice_ref_reversed";

/// Kebijakan audit baris nomor faktur (daftar izin ADR-009 butir 7). Nomor dan tanggal faktur hanya nama field.
pub(super) static TAX_INVOICE_REF_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "b2b_invoice_tax_invoice_ref",
    &[
        FieldRule::value("b2b_invoice_id"),
        FieldRule::value("reverses_id"),
        FieldRule::name_only("tax_invoice_number"),
        FieldRule::name_only("tax_invoice_date"),
    ],
);

/// Isian pencatatan dari permintaan (belum divalidasi).
pub(super) struct NewTaxInvoiceRef {
    pub(super) number: String,
    pub(super) date: Option<Date>,
}

/// Nomor faktur yang sudah divalidasi.
#[derive(Debug)]
struct CleanRef {
    number: String,
    date: Date,
}

fn number_char_ok(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '/')
}

/// Validasi isian (AC4): nomor dipangkas spasi tepinya, 1-64 karakter yang diizinkan; tanggal wajib dan tidak setelah
/// `today` (WIB).
fn clean(input: NewTaxInvoiceRef, today: Date) -> Result<CleanRef, CorporateError> {
    let mut errors = Vec::new();
    let number = input.number.trim().to_string();
    if number.is_empty() {
        errors.push(FieldError::new(
            "tax_invoice_number",
            "required",
            "Isi nomor faktur pajak dari klinik",
        ));
    } else if number.chars().count() > NUMBER_MAX_CHARS || !number.chars().all(number_char_ok) {
        errors.push(FieldError::new(
            "tax_invoice_number",
            "invalid_format",
            "Nomor faktur pajak hanya berisi huruf, angka, titik, tanda hubung, atau garis miring (maksimal 64 karakter)",
        ));
    }
    let date = match input.date {
        Some(d) if d <= today => Some(d),
        Some(_) => {
            errors.push(FieldError::new(
                "tax_invoice_date",
                "out_of_range",
                "Tanggal faktur pajak tidak boleh setelah hari ini",
            ));
            None
        }
        None => {
            errors.push(FieldError::new(
                "tax_invoice_date",
                "required",
                "Isi tanggal faktur pajak dengan format TTTT-BB-HH",
            ));
            None
        }
    };
    match date {
        Some(date) if errors.is_empty() => Ok(CleanRef { number, date }),
        _ => Err(CorporateError::Validation(errors)),
    }
}

/// Baris nomor faktur yang tercatat atau dibalik.
#[derive(Debug, Clone)]
pub(super) struct TaxInvoiceRefView {
    pub(super) id: Uuid,
    pub(super) number: String,
    pub(super) date: Date,
    pub(super) recorded_at: OffsetDateTime,
    pub(super) recorded_by: Uuid,
    pub(super) reversed_at: Option<OffsetDateTime>,
    pub(super) reversed_by: Option<Uuid>,
}

/// Nomor faktur berlaku untuk HR (layar dan unduhan, AC4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ActiveTaxInvoiceRef {
    pub(super) number: String,
    pub(super) date: Date,
}

fn db(_: sqlx::Error) -> CorporateError {
    CorporateError::Database
}

fn require_finance(principal: &Principal, route: &'static str) -> Result<(), CorporateError> {
    if principal.has_sub_role(AdminSubRole::Finance) {
        return Ok(());
    }
    observability::security::access_denied(
        Some(principal.account_id()),
        route,
        observability::security::AccessDenial::RoleNotAllowed,
    );
    Err(CorporateError::Forbidden)
}

fn actor(principal: &Principal) -> Result<Actor, CorporateError> {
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

fn context(principal: &Principal, route: &'static str) -> Result<AuditContext, CorporateError> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

fn action(name: &str) -> Result<Code, CorporateError> {
    Code::new(name).map_err(|_| CorporateError::Internal("audit_action"))
}

fn event(
    name: &str,
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    ref_id: Uuid,
    changes: Vec<FieldChange>,
) -> Result<AuditEvent, CorporateError> {
    let mut e = AuditEvent::new(
        EventCode::E08,
        action(name)?,
        actor,
        ObjectRef::with_uuid(&TAX_INVOICE_REF_POLICY, ref_id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context);
    for c in changes {
        e = e.change(c);
    }
    Ok(e)
}

/// Galat database tulis: pelanggaran penjaga = konflik (dua permintaan bersamaan yang lolos pemeriksaan aplikasi).
fn write_error(e: &sqlx::Error) -> CorporateError {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some("ck_b2b_tax_inv_ref_one_active") => CorporateError::TaxInvoiceRefActive,
        Some(
            "ck_b2b_tax_inv_ref_invoice_paid"
            | "uq_b2b_tax_inv_ref_reverses_id"
            | "ck_b2b_tax_inv_ref_reverses_original",
        ) => CorporateError::StatusConflict,
        _ => CorporateError::Database,
    }
}

fn finish<T>(result: Result<T, AuditedTxError<CorporateError>>) -> Result<T, CorporateError> {
    match result {
        Ok(v) => Ok(v),
        Err(AuditedTxError::Work(e)) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

/// Mencatat nomor faktur pajak klinik atas invoice `invoice_id` (AC4). Lihat dokumentasi modul.
pub(super) async fn record(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    invoice_id: Uuid,
    input: NewTaxInvoiceRef,
) -> Result<TaxInvoiceRefView, CorporateError> {
    require_finance(principal, RECORD_ROUTE)?;
    let input = clean(input, wib_date(clock.now()))?;
    let context = context(principal, RECORD_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_invoice(&mut *conn, invoice_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            if locked.status != "paid" {
                return Err(CorporateError::StatusConflict);
            }
            if active_ref_id(&mut *conn, locked.id).await?.is_some() {
                return Err(CorporateError::TaxInvoiceRefActive);
            }
            let id = new_id();
            let recorded_at = sqlx::query_scalar!(
                "INSERT INTO app.b2b_invoice_tax_invoice_ref \
                     (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date) \
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING created_at",
                id,
                account_id,
                locked.id,
                locked.corporate_client_id,
                input.number,
                input.date,
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| write_error(&e))?;
            let events = vec![event(
                RECORDED_ACTION,
                tx_actor,
                &context,
                locked.corporate_client_id,
                id,
                vec![
                    FieldChange::new("b2b_invoice_id", None, Some(Value::Uuid(locked.id))),
                    FieldChange::changed("tax_invoice_number"),
                    FieldChange::changed("tax_invoice_date"),
                ],
            )?];
            Ok((
                TaxInvoiceRefView {
                    id,
                    number: input.number,
                    date: input.date,
                    recorded_at,
                    recorded_by: account_id,
                    reversed_at: None,
                    reversed_by: None,
                },
                events,
            ))
        })
    })
    .await;
    let view = finish(result)?;
    tracing::info!(
        b2b_invoice_id = %invoice_id,
        tax_invoice_ref_id = %view.id,
        "b2b_tax_invoice_ref_recorded"
    );
    Ok(view)
}

/// Membalik nomor faktur `ref_id` milik invoice `invoice_id` (koreksi AC4). Lihat dokumentasi modul.
pub(super) async fn reverse(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    invoice_id: Uuid,
    ref_id: Uuid,
) -> Result<TaxInvoiceRefView, CorporateError> {
    require_finance(principal, REVERSE_ROUTE)?;
    let context = context(principal, REVERSE_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_invoice(&mut *conn, invoice_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            // Hanya baris asal di invoice ini; baris pembalik dan baris invoice lain = tidak ada.
            let original = sqlx::query!(
                r#"SELECT o.tax_invoice_number AS "number!", o.tax_invoice_date AS "date!", o.created_at, o.created_by,
                          EXISTS (SELECT 1 FROM app.b2b_invoice_tax_invoice_ref r WHERE r.reverses_id = o.id) AS "reversed!"
                   FROM app.b2b_invoice_tax_invoice_ref o
                   WHERE o.id = $1 AND o.b2b_invoice_id = $2 AND o.reverses_id IS NULL"#,
                ref_id,
                locked.id,
            )
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .ok_or(CorporateError::NotFound)?;
            if original.reversed {
                return Err(CorporateError::StatusConflict);
            }
            let id = new_id();
            let reversed_at = sqlx::query_scalar!(
                "INSERT INTO app.b2b_invoice_tax_invoice_ref \
                     (id, created_by, b2b_invoice_id, corporate_client_id, reverses_id) \
                 VALUES ($1, $2, $3, $4, $5) RETURNING created_at",
                id,
                account_id,
                locked.id,
                locked.corporate_client_id,
                ref_id,
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(|e| write_error(&e))?;
            let events = vec![event(
                REVERSED_ACTION,
                tx_actor,
                &context,
                locked.corporate_client_id,
                id,
                vec![
                    FieldChange::new("b2b_invoice_id", None, Some(Value::Uuid(locked.id))),
                    FieldChange::new("reverses_id", None, Some(Value::Uuid(ref_id))),
                ],
            )?];
            Ok((
                TaxInvoiceRefView {
                    id: ref_id,
                    number: original.number,
                    date: original.date,
                    recorded_at: original.created_at,
                    recorded_by: original.created_by,
                    reversed_at: Some(reversed_at),
                    reversed_by: Some(account_id),
                },
                events,
            ))
        })
    })
    .await;
    let view = finish(result)?;
    tracing::info!(
        b2b_invoice_id = %invoice_id,
        tax_invoice_ref_id = %ref_id,
        "b2b_tax_invoice_ref_reversed"
    );
    Ok(view)
}

/// ID baris asal yang belum dibalik untuk invoice `invoice_id`, di transaksi pemanggil (sesudah kunci invoice).
async fn active_ref_id(
    conn: &mut PgConnection,
    invoice_id: Uuid,
) -> Result<Option<Uuid>, CorporateError> {
    sqlx::query_scalar!(
        "SELECT o.id FROM app.b2b_invoice_tax_invoice_ref o \
         WHERE o.b2b_invoice_id = $1 AND o.reverses_id IS NULL \
           AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice_tax_invoice_ref r WHERE r.reverses_id = o.id)",
        invoice_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(db)
}

/// Semua nomor faktur invoice `invoice_id` (baris asal beserta pembaliknya), terbaru dulu, untuk Keuangan.
pub(super) async fn history(
    pool: &PgPool,
    invoice_id: Uuid,
) -> Result<Vec<TaxInvoiceRefView>, CorporateError> {
    let rows = sqlx::query!(
        r#"SELECT o.id, o.tax_invoice_number AS "number!", o.tax_invoice_date AS "date!", o.created_at, o.created_by,
                  r.created_at AS "reversed_at?", r.created_by AS "reversed_by?"
           FROM app.b2b_invoice_tax_invoice_ref o
           LEFT JOIN app.b2b_invoice_tax_invoice_ref r ON r.reverses_id = o.id
           WHERE o.b2b_invoice_id = $1 AND o.reverses_id IS NULL
           ORDER BY o.created_at DESC, o.id DESC"#,
        invoice_id,
    )
    .fetch_all(pool)
    .await
    .map_err(db)?;
    Ok(rows
        .into_iter()
        .map(|r| TaxInvoiceRefView {
            id: r.id,
            number: r.number,
            date: r.date,
            recorded_at: r.created_at,
            recorded_by: r.created_by,
            reversed_at: r.reversed_at,
            reversed_by: r.reversed_by,
        })
        .collect())
}

/// Nomor faktur berlaku invoice `invoice_id` milik perusahaan `client_id` (sudah diputuskan pemanggil), bila ada.
pub(super) async fn active_for_company(
    pool: &PgPool,
    client_id: Uuid,
    invoice_id: Uuid,
) -> Result<Option<ActiveTaxInvoiceRef>, CorporateError> {
    let row = sqlx::query!(
        r#"SELECT o.tax_invoice_number AS "number!", o.tax_invoice_date AS "date!"
           FROM app.b2b_invoice_tax_invoice_ref o
           WHERE o.b2b_invoice_id = $1 AND o.corporate_client_id = $2 AND o.reverses_id IS NULL
             AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice_tax_invoice_ref r WHERE r.reverses_id = o.id)"#,
        invoice_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    Ok(row.map(|r| ActiveTaxInvoiceRef {
        number: r.number,
        date: r.date,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const TODAY: Date = date!(2026 - 12 - 16);

    fn input(number: &str, date: Option<Date>) -> NewTaxInvoiceRef {
        NewTaxInvoiceRef {
            number: number.into(),
            date,
        }
    }

    fn fields(e: CorporateError) -> Vec<(String, String)> {
        use envelope::ApiError;
        assert_eq!(e.response_code().as_str(), "1001");
        e.field_errors()
            .iter()
            .map(|f| (f.field.clone(), f.code.clone()))
            .collect()
    }

    // trace: US-1926 AC4 (format nomor [TIDAK DIKETAHUI] PT-73: hanya panjang dan karakter), skema ck_b2b_tax_inv_ref_number
    #[test]
    fn number_is_trimmed_and_accepts_known_shapes_up_to_64_chars() {
        for ok in [
            "010.000-26.12345678",
            "04002600000012345",
            " 010.000-26.12345678 ",
            "A/1",
            &"7".repeat(64),
        ] {
            let c = clean(input(ok, Some(TODAY)), TODAY).unwrap();
            assert_eq!(c.number, ok.trim());
            assert_eq!(c.date, TODAY);
        }
    }

    // trace: US-1926 AC4 (negatif: terlalu panjang, karakter lain, kosong, tanggal masa depan atau kosong)
    #[test]
    fn invalid_numbers_and_dates_are_rejected_with_field_errors() {
        for bad in [
            "7".repeat(65),
            "010 000".into(),
            "010.000_26".into(),
            "nomor<script>".into(),
            "０１０".into(),
            "010\n000".into(),
        ] {
            assert_eq!(
                fields(clean(input(&bad, Some(TODAY)), TODAY).unwrap_err()),
                vec![("tax_invoice_number".into(), "invalid_format".into())],
                "{bad:?}"
            );
        }
        assert_eq!(
            fields(clean(input("   ", Some(TODAY)), TODAY).unwrap_err()),
            vec![("tax_invoice_number".into(), "required".into())]
        );
        assert_eq!(
            fields(clean(input("010.000-26.1", Some(date!(2026 - 12 - 17))), TODAY).unwrap_err()),
            vec![("tax_invoice_date".into(), "out_of_range".into())]
        );
        assert_eq!(
            fields(clean(input("", None), TODAY).unwrap_err()),
            vec![
                ("tax_invoice_number".into(), "required".into()),
                ("tax_invoice_date".into(), "required".into())
            ]
        );
    }

    // trace: ADR-009 butir 7, PRD §7.3 (nomor faktur dan tanggalnya hanya nama field di audit)
    #[test]
    fn audit_policy_records_only_ids_and_field_names() {
        assert!(TAX_INVOICE_REF_POLICY.validate().is_ok());
        for f in TAX_INVOICE_REF_POLICY.fields() {
            if f.name().starts_with("tax_invoice_") {
                assert_eq!(f.kind(), audit::FieldKind::NameOnly, "{}", f.name());
            }
        }
    }

    // trace: US-1926 AC4-AC5 (pelanggaran penjaga database = konflik, bukan 503)
    #[test]
    fn write_errors_without_a_known_constraint_are_unavailable() {
        assert!(matches!(
            write_error(&sqlx::Error::RowNotFound),
            CorporateError::Database
        ));
    }
}
