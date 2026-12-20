//! Penarikan persetujuan pasien (US-1601 AC2, AC4; T1 persetujuan EP-16, audit E-13).
//!
//! - Hanya akun pasien yang punya data pasien (akun tanpa pasien = `404`). Tanpa ID pasien di path: pasien hanya
//!   menarik persetujuan dirinya sendiri, atas teks berjenis `patient_data_processing` (bukti tanpa
//!   `care_recipient_id`). Pernyataan anggota keluarga dewasa dan persetujuan wali (US-108) tidak ditarik di sini:
//!   akibat penarikannya belum ditetapkan (L-08).
//! - Pasien wajib mengonfirmasi setelah membaca akibatnya (`confirmed = true`, US-1601 AC2, TC-US-1601-6); tanpa
//!   konfirmasi = `422` tanpa efek.
//! - Butir yang dikirim harus butir yang pernah disetujui atau ditarik pasien itu (dari `GET /patient/v1/consents`);
//!   butir lain (milik pasien lain, tidak dikenal, atau jenis teks lain) = `422` tanpa efek, jawaban sama untuk semua
//!   sebab (KU-03).
//! - Penarikan berlaku untuk tujuan butir, bukan hanya baris versinya: setiap butir pemrosesan data milik pasien
//!   dengan `item_code` yang sama dan masih `granted` (versi lama maupun baru) ikut ditarik, sehingga tidak tersisa
//!   persetujuan aktif untuk tujuan itu (AC4 "pemrosesan untuk tujuan butir itu berhenti").
//! - Butir utama (`is_primary`) ditarik: status pemrosesan pasien `normal` menjadi `consent_withdrawn` ("Persetujuan
//!   ditarik", AC2) lewat `profile::api`, seketika (batas UP-54 paling lambat 3 x 24 jam terpenuhi). Status
//!   `restricted` (US-1603 AC6) tidak ditimpa. Butir tambahan hanya menarik butir itu (AC4); status tidak berubah.
//! - Idempoten: butir yang sudah ditarik tidak ditulis ulang; permintaan tanpa perubahan tidak menulis apa pun dan
//!   tidak mencatat event. Persetujuan ulang dan penarikan paralel pasien yang sama berjalan berurutan lewat kunci
//!   advisory transaksi per pasien.
//! - Bukti baru (hanya INSERT, ADR-004), perubahan status, dan event E-13 (per bukti, ditambah satu untuk perubahan
//!   status) ditulis bersama di satu `audit::in_audited_tx` (ADR-009 butir 2), kanal `patient_app`.
//! - Pesanan terdampak sebelum konfirmasi (AC3) dibaca lewat `GET /patient/v1/consents/withdrawal-impact`
//!   (`impact_service`); pemesanan baru ditolak lewat `privacy::api::booking_consent_gate` (`gate_service`).
//! - Di luar cakupan (menunggu): pembatalan pesanan terjadwal saat penarikan dikonfirmasi (AC3; RF-01/RF-02 menunggu
//!   L-08/L-14 dan modul pembayaran), gerbang akses lain selain pemesanan, dan penghentian kiriman ke rekanan/kanal
//!   notifikasi (AC2; status tersedia lewat `profile::api::processing_status` untuk gerbang modul pemakai).

use super::error::RequestError;
use super::grant_repo;
use super::repo::{self, NewConsentRecord};
use super::service::CONSENT_RECORD_OBJECT;
use super::withdraw_repo::{self, OwnItemRow};
use crate::modules::profile::api::{
    self as profile, ProcessingStatus, ProcessingStatusChange, ProcessingStatusError,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{AccountType, Principal};
use envelope::FieldError;
use foundation::{Clock, Uuid, new_id};
use std::collections::BTreeSet;

/// Jumlah butir maksimum per permintaan (sama dengan persetujuan).
pub(super) const WITHDRAW_ITEMS_MAX: usize = 20;

/// Rute untuk catatan log (pola rute, tanpa ID).
const ROUTE: &str = "/patient/v1/consents/withdrawals";

/// Jenis teks yang butirnya dapat ditarik pasien lewat aplikasi.
pub(super) const WITHDRAWABLE_TYPE: &str = "patient_data_processing";

/// Objek E-13 perubahan status pemrosesan pasien (DD A2.1); nilai yang boleh dicatat hanya kode status.
pub(super) static PATIENT_PROCESSING_OBJECT: ObjectPolicy =
    ObjectPolicy::non_clinical("patient", &[FieldRule::value("processing_status")]);

/// Ketergantungan satu pemanggilan.
pub(super) struct WithdrawCtx<'a> {
    pub(super) pool: &'a sqlx::PgPool,
    pub(super) clock: &'a dyn Clock,
}

/// Hasil penarikan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Withdrawn {
    /// Semua butir pemrosesan data pasien untuk tujuan yang diminta yang kini berstatus ditarik.
    pub(super) withdrawn_item_ids: Vec<Uuid>,
    /// Jumlah bukti baru yang ditulis permintaan ini (0 = semua sudah ditarik sebelumnya).
    pub(super) recorded: usize,
    /// Status pemrosesan pasien sesudah permintaan.
    pub(super) processing_status: ProcessingStatus,
}

/// Satu butir milik pasien (status terkini).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OwnItem {
    pub(super) item_id: Uuid,
    pub(super) version_id: Uuid,
    pub(super) item_code: String,
    pub(super) is_primary: bool,
    pub(super) granted: bool,
}

/// Rencana penarikan atas status terkini butir milik pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plan {
    /// Butir yang masih `granted` dan akan ditarik.
    pub(super) to_withdraw: Vec<OwnItem>,
    /// Semua butir untuk tujuan yang diminta (yang sudah maupun akan ditarik).
    pub(super) affected: Vec<Uuid>,
    /// Ada butir utama di antara tujuan yang diminta.
    pub(super) touches_primary: bool,
}

/// Menyusun rencana: setiap ID yang diminta harus ada di `own`; tujuannya = `item_code` butir itu. `Err` bila ada
/// ID yang bukan butir milik pasien.
pub(super) fn plan(own: &[OwnItem], requested: &[Uuid]) -> Result<Plan, ()> {
    let mut codes = BTreeSet::new();
    for id in requested {
        let item = own.iter().find(|i| i.item_id == *id).ok_or(())?;
        codes.insert(item.item_code.as_str());
    }
    let matching: Vec<&OwnItem> = own
        .iter()
        .filter(|i| codes.contains(i.item_code.as_str()))
        .collect();
    Ok(Plan {
        to_withdraw: matching
            .iter()
            .filter(|i| i.granted)
            .map(|i| (*i).clone())
            .collect(),
        affected: matching.iter().map(|i| i.item_id).collect(),
        touches_primary: matching.iter().any(|i| i.is_primary),
    })
}

fn own_item(r: OwnItemRow) -> Result<OwnItem, RequestError> {
    let granted = match r.action.as_str() {
        "granted" => true,
        "withdrawn" => false,
        _ => return Err(RequestError::Internal("corrupt_row")),
    };
    Ok(OwnItem {
        item_id: r.consent_item_id,
        version_id: r.consent_text_version_id,
        item_code: r.item_code,
        is_primary: r.is_primary,
        granted,
    })
}

/// Galat kerja transaksi: tidak ada yang perlu ditulis (tanpa event) atau galat sebenarnya.
enum Work {
    Unchanged(Withdrawn),
    Failed(RequestError),
}

impl From<RequestError> for Work {
    fn from(e: RequestError) -> Self {
        Self::Failed(e)
    }
}

fn db(_: sqlx::Error) -> Work {
    Work::Failed(RequestError::Unavailable)
}

fn status_error(e: ProcessingStatusError) -> Work {
    Work::Failed(match e {
        ProcessingStatusError::Database => RequestError::Unavailable,
        ProcessingStatusError::NotFound => RequestError::NotFound,
        ProcessingStatusError::Corrupt => RequestError::Internal("processing_status_corrupt"),
    })
}

fn audit_err(_: audit::AuditError) -> Work {
    Work::Failed(RequestError::Internal("audit_event"))
}

fn items_error(code: &str, message: &str) -> RequestError {
    RequestError::Validation(vec![FieldError::new("consent_item_ids", code, message)])
}

/// Event E-13 perubahan status pemrosesan pasien `patient_id` oleh akun pasien `account_id` (penarikan atau persetujuan
/// kembali butir utama); subjek = penerima layanan pemilik akun `owner`.
pub(super) fn processing_status_event(
    account_id: Uuid,
    patient_id: Uuid,
    owner: Uuid,
    change: ProcessingStatusChange,
    ctx: &AuditContext,
) -> Result<AuditEvent, audit::AuditError> {
    Ok(AuditEvent::new(
        EventCode::E13,
        Code::new("processing_status_changed")?,
        Actor::account(account_id, Code::new("patient")?, Vec::new()),
        ObjectRef::with_uuid(&PATIENT_PROCESSING_OBJECT, patient_id),
    )
    .change(FieldChange::new(
        "processing_status",
        Some(Value::code(change.before.as_str())?),
        Some(Value::code(change.after.as_str())?),
    ))
    .outcome(Outcome::success())
    .context(ctx)
    .subject(Subject::care_recipient(owner)))
}

/// US-1601 AC2, AC4: pasien akun pemanggil menarik butir `item_ids` (beserta butir lain dengan tujuan yang sama)
/// setelah mengonfirmasi akibatnya (`confirmed`).
pub(super) async fn withdraw(
    ctx: &WithdrawCtx<'_>,
    principal: &Principal,
    item_ids: Vec<Uuid>,
    confirmed: bool,
) -> Result<Withdrawn, RequestError> {
    let mut errors = Vec::new();
    if !confirmed {
        errors.push(FieldError::new(
            "confirmed",
            "confirmation_required",
            "Konfirmasi penarikan setelah membaca akibatnya",
        ));
    }
    if item_ids.is_empty() || item_ids.len() > WITHDRAW_ITEMS_MAX {
        errors.push(FieldError::new(
            "consent_item_ids",
            "invalid",
            "Pilih 1 sampai 20 butir persetujuan",
        ));
    }
    if !errors.is_empty() {
        return Err(RequestError::Validation(errors));
    }
    if principal.account_type() != AccountType::Patient {
        return Err(RequestError::NotFound);
    }
    let profile_err = |e: profile::ProfileError| match e {
        profile::ProfileError::Database => RequestError::Unavailable,
        _ => RequestError::Internal("profile_lookup"),
    };
    let patient_id = profile::patient_id_of_account(ctx.pool, principal.account_id())
        .await
        .map_err(profile_err)?
        .ok_or(RequestError::NotFound)?;
    // Subjek data event E-13: penerima layanan pemilik akun (PRD §7.2).
    let owner = profile::owner_care_recipient_of_patient(ctx.pool, patient_id)
        .await
        .map_err(profile_err)?
        .ok_or(RequestError::NotFound)?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE, "client_ip_missing");
        RequestError::Internal("client_ip_missing")
    })?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let audit_ctx = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let now = ctx.clock.now();

    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            grant_repo::lock_patient_consent(&mut *conn, patient_id)
                .await
                .map_err(db)?;
            let own = withdraw_repo::own_items(&mut *conn, patient_id, WITHDRAWABLE_TYPE)
                .await
                .map_err(db)?
                .into_iter()
                .map(own_item)
                .collect::<Result<Vec<_>, _>>()?;
            let plan = plan(&own, &item_ids).map_err(|()| {
                items_error("not_withdrawable", "Butir persetujuan tidak ditemukan")
            })?;
            let mut events = Vec::with_capacity(plan.to_withdraw.len() + 1);
            let actor = || -> Result<Actor, Work> {
                Ok(Actor::account(
                    account_id,
                    Code::new("patient").map_err(audit_err)?,
                    Vec::new(),
                ))
            };
            for item in &plan.to_withdraw {
                let id = new_id();
                repo::insert_record(
                    &mut *conn,
                    &NewConsentRecord {
                        id,
                        patient_id: Some(patient_id),
                        account_id: None,
                        care_recipient_id: None,
                        consent_text_version_id: item.version_id,
                        consent_item_id: item.item_id,
                        action: "withdrawn",
                        channel: "patient_app",
                        correlation_id: correlation_id.as_uuid(),
                    },
                )
                .await
                .map_err(db)?;
                events.push(
                    AuditEvent::new(
                        EventCode::E13,
                        Code::new("consent_withdrawn").map_err(audit_err)?,
                        actor()?,
                        ObjectRef::with_uuid(&CONSENT_RECORD_OBJECT, id),
                    )
                    .change(FieldChange::new(
                        "item_code",
                        None,
                        Some(Value::code(&item.item_code).map_err(audit_err)?),
                    ))
                    .change(FieldChange::new(
                        "action",
                        Some(Value::code("granted").map_err(audit_err)?),
                        Some(Value::code("withdrawn").map_err(audit_err)?),
                    ))
                    .outcome(Outcome::success())
                    .context(&audit_ctx)
                    .subject(Subject::care_recipient(owner)),
                );
            }
            let status = if plan.touches_primary {
                let change = profile::mark_primary_consent_withdrawn(
                    &mut *conn, patient_id, account_id, now,
                )
                .await
                .map_err(status_error)?;
                if change.changed() {
                    events.push(
                        processing_status_event(account_id, patient_id, owner, change, &audit_ctx)
                            .map_err(audit_err)?,
                    );
                }
                change.after
            } else {
                profile::processing_status(&mut *conn, patient_id)
                    .await
                    .map_err(status_error)?
                    .ok_or(Work::Failed(RequestError::NotFound))?
            };
            let done = Withdrawn {
                withdrawn_item_ids: plan.affected.clone(),
                recorded: plan.to_withdraw.len(),
                processing_status: status,
            };
            if events.is_empty() {
                return Err(Work::Unchanged(done));
            }
            Ok((done, events))
        })
    })
    .await;
    match result {
        Ok(w) | Err(AuditedTxError::Work(Work::Unchanged(w))) => Ok(w),
        Err(AuditedTxError::Work(Work::Failed(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(RequestError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(RequestError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(n: u128, code: &str, primary: bool, granted: bool) -> OwnItem {
        OwnItem {
            item_id: Uuid::from_u128(n),
            version_id: Uuid::from_u128(1000 + n),
            item_code: code.to_string(),
            is_primary: primary,
            granted,
        }
    }

    // trace: US-1601 AC4 (hanya tujuan butir itu), AC2 (butir utama)
    #[test]
    fn plan_withdraws_every_granted_row_of_the_same_purpose_only() {
        let own = [
            item(1, "data_processing", true, true),
            item(2, "data_processing", true, true),
            item(3, "marketing", false, true),
            item(4, "research", false, false),
        ];
        let p = plan(&own, &[Uuid::from_u128(3)]).unwrap();
        assert_eq!(p.to_withdraw, vec![own[2].clone()]);
        assert!(!p.touches_primary);
        let p = plan(&own, &[Uuid::from_u128(1)]).unwrap();
        assert_eq!(p.to_withdraw, vec![own[0].clone(), own[1].clone()]);
        assert_eq!(p.affected, vec![Uuid::from_u128(1), Uuid::from_u128(2)]);
        assert!(p.touches_primary);
    }

    // trace: US-1601 AC2 (idempoten), TC-US-1601-6 (butir pasien lain ditolak)
    #[test]
    fn plan_is_idempotent_and_rejects_foreign_items() {
        let own = [item(4, "research", false, false)];
        let p = plan(&own, &[Uuid::from_u128(4)]).unwrap();
        assert!(p.to_withdraw.is_empty());
        assert_eq!(p.affected, vec![Uuid::from_u128(4)]);
        assert!(plan(&own, &[Uuid::from_u128(4), Uuid::from_u128(9)]).is_err());
    }

    #[test]
    fn processing_audit_policy_is_valid() {
        assert!(PATIENT_PROCESSING_OBJECT.validate().is_ok());
    }
}
