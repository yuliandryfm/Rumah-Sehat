//! Ubah alamat dan telepon kantor oleh Super Admin HR (CR-054 paket 2 Bagian A; jawaban pemilik Q4 2026-12-08 10:17 UTC
//! "A"; adendum ADR-028 2026-12-08 butir 6). `PATCH /v1/corporate/company-profile/contact`.
//!
//! - **Berlaku langsung** tanpa pemeriksaan Verifikator dan tanpa mengubah status perusahaan (Q4). Nama badan usaha,
//!   NIB, dan NPWP tidak dapat diubah di jalur ini (pengajuan perubahan, Bagian B).
//! - **Kebijakan**: rute `Policy::corporate_super_admin` (HR biasa `403`). Di transaksi: baris perusahaan dikunci
//!   `FOR UPDATE` (status wajib Aktif), lalu peran pemanggil dibaca ulang dengan `FOR SHARE` pada baris keanggotaannya
//!   (perubahan peran mengunci baris yang sama, jadi Super Admin yang diturunkan bersamaan tidak sempat mengubah data).
//! - **Validasi** sama dengan pendaftaran dan koreksi (`admin_create::text`, batas 500/32 karakter, tanpa kontrol bidi).
//!   Field yang tidak dikirim tidak diubah; isian kosong atau tanpa perubahan ditolak `422`.
//! - **Jejak**: baris `corporate_client_contact_change` (T) berisi nilai sebelumnya field yang berubah, di transaksi yang
//!   sama dengan `UPDATE` (penjaga KEPUTUSAN-930 diperluas: aturan J3 pemulihan akses membaca tabel ini), dan E-10
//!   `corporate_client_contact_changed` dengan nilai sebelum/sesudah teks menurut [`CONTACT_POLICY`] (pola KEPUTUSAN-416;
//!   pustaka audit menyamarkan deret angka 4 digit atau lebih). Penolakan aturan tercatat E-10 hasil gagal.
//! - **Email** (keputusan pemilik KEPUTUSAN-1618, TD-605): di transaksi yang sama, email templat statis
//!   `corporate_office_contact_changed` ke semua HR aktif perusahaan termasuk pengubah (`notification::enqueue_corporate`,
//!   dedupe per baris `corporate_client_contact_change` dan akun). Tanpa perubahan (isian sama) ditolak `422` sebelum
//!   ada baris maupun email; kegagalan menjadwalkan membatalkan seluruh perubahan.
//! - **Invoice**: invoice yang sudah terbit menyalin alamat saat terbit (KEPUTUSAN-1323), jadi tidak berubah; invoice
//!   berikutnya memakai data baru.

use super::repo;
use crate::modules::corporate::admin_create::{ADDRESS_MAX, PHONE_MAX, field, text};
use crate::modules::corporate::error::CorporateError;
use crate::modules::notification::api::{CorporateNotificationEvent, enqueue_corporate};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{CorporateClientStatus, CorporateMemberRole, CorporateScope};
use foundation::{Clock, new_id};
use sqlx::PgPool;
use std::convert::Infallible;
use std::net::IpAddr;

/// Aksi E-10 ubah alamat/telepon kantor.
pub(super) const CONTACT_CHANGED_ACTION: &str = "corporate_client_contact_changed";

/// Kebijakan audit ubah kontak kantor: alamat dan telepon sebagai teks pendek yang disaring pustaka (pola
/// `correction::CORRECTION_POLICY`, KEPUTUSAN-416). Nama badan usaha, NIB, NPWP tidak terdaftar.
pub(super) static CONTACT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_client",
    &[
        FieldRule::text("office_address"),
        FieldRule::text("office_phone"),
    ],
);

/// Percobaan menulis event hasil gagal (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: u32 = 3;

/// Isian ubah kontak (sudah dipangkas). `None` = tidak diubah.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContactInput {
    pub(super) office_address: Option<String>,
    pub(super) office_phone: Option<String>,
}

/// Kontak kantor setelah perubahan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContactView {
    pub(super) office_address: String,
    pub(super) office_phone: String,
}

/// Validasi bentuk (fungsi murni). Minimal satu field dikirim.
pub(super) fn validate(
    office_address: Option<&str>,
    office_phone: Option<&str>,
) -> Result<ContactInput, CorporateError> {
    let mut errors = Vec::new();
    if office_address.is_none() && office_phone.is_none() {
        errors.push(field(
            "$",
            "required",
            "Isi alamat kantor atau telepon kantor yang akan diubah",
        ));
    }
    let address = office_address.and_then(|r| {
        let v = text(r, ADDRESS_MAX, false);
        if v.is_none() {
            errors.push(field(
                "office_address",
                "invalid",
                "Alamat kantor wajib, maksimal 500 karakter",
            ));
        }
        v
    });
    let phone = office_phone.and_then(|r| {
        let v = text(r, PHONE_MAX, false);
        if v.is_none() {
            errors.push(field(
                "office_phone",
                "invalid",
                "Telepon kantor wajib, maksimal 32 karakter",
            ));
        }
        v
    });
    if errors.is_empty() {
        Ok(ContactInput {
            office_address: address,
            office_phone: phone,
        })
    } else {
        Err(CorporateError::Validation(errors))
    }
}

/// Field yang benar-benar berubah terhadap nilai sekarang: (alamat lama, telepon lama), `None` = tidak berubah.
pub(super) fn changes(
    input: &ContactInput,
    current_address: &str,
    current_phone: &str,
) -> (Option<String>, Option<String>) {
    let address = input
        .office_address
        .as_deref()
        .filter(|v| *v != current_address)
        .map(|_| current_address.to_string());
    let phone = input
        .office_phone
        .as_deref()
        .filter(|v| *v != current_phone)
        .map(|_| current_phone.to_string());
    (address, phone)
}

enum Rule {
    NotSuperAdmin,
    NotActive,
    NoChange,
}

enum Work {
    Rule(Rule),
    Corporate(CorporateError),
}

impl From<sqlx::Error> for Work {
    fn from(_: sqlx::Error) -> Self {
        // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
        Self::Corporate(CorporateError::Database)
    }
}

impl Rule {
    fn reason(&self) -> &'static str {
        match self {
            Self::NotSuperAdmin => "actor_not_super_admin",
            Self::NotActive => "company_not_active",
            Self::NoChange => "no_change",
        }
    }

    fn error(self) -> CorporateError {
        match self {
            Self::NotSuperAdmin | Self::NotActive => CorporateError::Forbidden,
            Self::NoChange => CorporateError::Validation(vec![field(
                "$",
                "no_change",
                "Alamat dan telepon kantor sama dengan data tersimpan",
            )]),
        }
    }
}

fn client_ip(scope: &CorporateScope) -> Result<IpAddr, CorporateError> {
    scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(
            route = "/v1/corporate/company-profile/contact",
            "client_ip_missing"
        );
        CorporateError::Internal("client_ip_missing")
    })
}

fn audit_code(v: &str) -> Result<Code, CorporateError> {
    Code::new(v).map_err(|_| CorporateError::Internal("audit_code"))
}

fn base_event(
    scope: &CorporateScope,
    ctx: &AuditContext,
    outcome: Outcome,
) -> Result<AuditEvent, CorporateError> {
    let principal = scope.principal();
    Ok(AuditEvent::new(
        EventCode::E10,
        audit_code(CONTACT_CHANGED_ACTION)?,
        Actor::account(
            principal.account_id(),
            audit_code(principal.account_type().as_str())?,
            Vec::new(),
        ),
        ObjectRef::with_uuid(&CONTACT_POLICY, scope.corporate_client_id()),
    )
    .tenant(scope.corporate_client_id())
    .outcome(outcome)
    .context(ctx))
}

/// Mengubah alamat dan/atau telepon kantor perusahaan pemanggil (lihat dokumentasi modul).
pub(super) async fn change_contact(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    input: ContactInput,
) -> Result<ContactView, CorporateError> {
    if scope.client_status() != CorporateClientStatus::Active
        || scope.member_role() != CorporateMemberRole::SuperAdmin
    {
        // Middleware kebijakan `corporate_super_admin` sudah menolak; pertahanan berlapis.
        return Err(CorporateError::Forbidden);
    }
    let ip = client_ip(scope)?;
    let ctx = AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let now = clock.now();
    let client = scope.corporate_client_id();
    let actor = scope.account_id();
    let tx_scope = scope.clone();
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let current = repo::lock_contact(conn, client)
                .await?
                .ok_or(Work::Corporate(CorporateError::NotFound))?;
            if current.status != CorporateClientStatus::Active.as_str() {
                return Err(Work::Rule(Rule::NotActive));
            }
            let role = repo::actor_member_role(conn, client, actor).await?;
            if role.as_deref() != Some(CorporateMemberRole::SuperAdmin.as_str()) {
                return Err(Work::Rule(Rule::NotSuperAdmin));
            }
            let (prev_address, prev_phone) =
                changes(&input, &current.office_address, &current.office_phone);
            if prev_address.is_none() && prev_phone.is_none() {
                return Err(Work::Rule(Rule::NoChange));
            }
            let new_address = input
                .office_address
                .clone()
                .unwrap_or_else(|| current.office_address.clone());
            let new_phone = input
                .office_phone
                .clone()
                .unwrap_or_else(|| current.office_phone.clone());
            let updated = repo::update_contact(
                conn,
                client,
                prev_address.as_ref().map(|_| new_address.as_str()),
                prev_phone.as_ref().map(|_| new_phone.as_str()),
                actor,
                now,
            )
            .await?;
            if !updated {
                // Tidak mungkin di bawah kunci baris (status sudah diperiksa); batalkan seluruhnya.
                return Err(Work::Corporate(CorporateError::Database));
            }
            let change_id = new_id();
            repo::insert_contact_change(
                conn,
                &repo::NewContactChange {
                    id: change_id,
                    created_by: actor,
                    corporate_client_id: client,
                    previous_office_address: prev_address.as_deref(),
                    previous_office_phone: prev_phone.as_deref(),
                    now,
                },
            )
            .await?;
            // KEPUTUSAN-1618: semua HR aktif, termasuk pengubah; subjek dedupe = baris perubahan (per kejadian).
            let job_clock = foundation::FixedClock::new(now);
            enqueue_corporate(
                &mut *conn,
                CorporateNotificationEvent::OfficeContactChanged,
                client,
                change_id,
                &job_clock,
            )
            .await
            .map_err(|_| {
                Work::Corporate(CorporateError::Internal("contact_change_notification"))
            })?;
            let mut event =
                base_event(&tx_scope, &tx_ctx, Outcome::success()).map_err(Work::Corporate)?;
            if let Some(old) = &prev_address {
                event = event.change(FieldChange::new(
                    "office_address",
                    Some(Value::text(old)),
                    Some(Value::text(&new_address)),
                ));
            }
            if let Some(old) = &prev_phone {
                event = event.change(FieldChange::new(
                    "office_phone",
                    Some(Value::text(old)),
                    Some(Value::text(&new_phone)),
                ));
            }
            Ok((
                ContactView {
                    office_address: new_address,
                    office_phone: new_phone,
                },
                vec![event],
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(AuditedTxError::Work(Work::Rule(rule))) => {
            record_failed(pool, clock, scope, &ctx, rule.reason()).await;
            Err(rule.error())
        }
        Err(AuditedTxError::Work(Work::Corporate(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

/// E-10 hasil gagal di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah jawaban (coding-standards §4.4
/// butir 3).
async fn record_failed(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    ctx: &AuditContext,
    reason: &str,
) {
    let Ok(ev) = audit_code(reason).and_then(|r| base_event(scope, ctx, Outcome::failure(r)))
    else {
        tracing::error!("failed_outcome_audit_not_built");
        return;
    };
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let e = ev.clone();
        let r = in_audited_tx(pool, clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![e])) })
        })
        .await;
        match r {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("failed_outcome_audit_not_written"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: CR-054 P2 (Q4: alamat/telepon kantor; validasi sama dengan pendaftaran)
    #[test]
    fn validation_requires_a_field_and_reuses_registration_limits() {
        assert!(matches!(
            validate(None, None),
            Err(CorporateError::Validation(e)) if e.len() == 1
        ));
        let v = validate(Some("  Jl. Baru No. 2  "), None).unwrap();
        assert_eq!(v.office_address.as_deref(), Some("Jl. Baru No. 2"));
        assert_eq!(v.office_phone, None);
        for bad in ["", "   ", "Jl.\u{202E}Palsu"] {
            assert!(validate(Some(bad), None).is_err(), "{bad:?}");
        }
        assert!(validate(None, Some(&"1".repeat(33))).is_err());
        assert!(validate(None, Some(&"1".repeat(32))).is_ok());
        assert!(validate(Some(&"a".repeat(501)), None).is_err());
    }

    // trace: CR-054 P2 (hanya field yang benar-benar berubah dicatat)
    #[test]
    fn changes_report_previous_values_only_for_changed_fields() {
        let input = ContactInput {
            office_address: Some("Jl. Baru".into()),
            office_phone: Some("0210000000".into()),
        };
        assert_eq!(
            changes(&input, "Jl. Lama", "0210000000"),
            (Some("Jl. Lama".into()), None)
        );
        assert_eq!(changes(&input, "Jl. Baru", "0210000000"), (None, None));
        let phone_only = ContactInput {
            office_address: None,
            office_phone: Some("0219999999".into()),
        };
        assert_eq!(
            changes(&phone_only, "Jl. Baru", "0210000000"),
            (None, Some("0210000000".into()))
        );
    }

    // trace: CR-054 P2 (audit kontak: tanpa NPWP/NIB/nama badan usaha)
    #[test]
    fn contact_policy_admits_only_address_and_phone_text() {
        assert!(CONTACT_POLICY.validate().is_ok());
        let names: Vec<_> = CONTACT_POLICY.fields().iter().map(|r| r.name()).collect();
        assert_eq!(names, ["office_address", "office_phone"]);
    }
}
