//! Persetujuan ulang pasien atas versi teks persetujuan pemrosesan data yang berlaku (US-104 AC4 bagian
//! "pasien diminta menyetujui versi baru", TD-689; T1 persetujuan EP-16).
//!
//! - Hanya akun pasien yang punya data pasien (akun tanpa pasien = `404`). Tidak ada ID di path: pasien hanya
//!   dapat memberi persetujuan untuk dirinya sendiri (bukti tingkat pasien, DD A3.3).
//! - Versi dan butir diperiksa terhadap versi yang berlaku menurut jam server aplikasi di dalam transaksi
//!   ([`check_selection`], aturan sama dengan pendaftaran): versi lain atau butir asing = `409` `3104` (klien
//!   memuat ulang teks); butir wajib tidak dipilih = `422`. Teks draf di production = `503` (KEPUTUSAN-289).
//! - Idempoten per butir per versi: butir yang aksi terakhirnya `granted` tidak ditulis ulang. Bila semua butir
//!   terpilih sudah disetujui, tidak ada tulisan dan tidak ada event. Dua permintaan paralel pasien yang sama
//!   berjalan berurutan lewat kunci advisory transaksi per pasien ([`super::grant_repo::lock_patient_consent`]).
//! - Bukti baru (hanya INSERT, ADR-004) dan event E-13 per butir ditulis bersama di satu `audit::in_audited_tx`
//!   lewat [`record_granted_consent`] (pola pendaftaran, US-104 AC2), kanal `patient_app`.
//! - Persetujuan kembali (US-1601 AC2): bila butir utama baru disetujui dan akun berstatus `consent_withdrawn`, status
//!   kembali `normal` lewat `profile::api` di transaksi yang sama, dengan event E-13 perubahan status; `restricted`
//!   tidak diubah. Penarikan sendiri: `withdraw_service` (US-1601 AC2, AC4).
//! - Di luar cakupan (menunggu): pemberitahuan perubahan teks
//!   sebelum tanggal berlaku (perlu US-1001), dan gerbang pemesanan "setujui versi baru dulu" (belum ada modul
//!   pesanan). Teks persetujuan tidak dibuat di sini (L-08).

use super::domain::{ConsentType, SelectionCheck, check_selection};
use super::error::ConsentGrantError;
use super::grant_repo;
use super::service::{ConsentSubject, DraftPolicy, active_text, record_granted_consent};
use super::withdraw_service::processing_status_event;
use crate::modules::profile::api as profile;
use audit::{AuditContext, AuditedTxError, Source, SourceComponent, in_audited_tx};
use authz::{AccountType, Principal};
use envelope::FieldError;
use foundation::{Clock, Uuid};
use std::collections::BTreeSet;

/// Jumlah butir maksimum per permintaan (sama dengan pendaftaran, `identity::api::CONSENT_ITEMS_MAX`).
pub(super) const CONSENT_ITEMS_MAX: usize = 20;

/// Rute untuk catatan log (pola rute, tanpa ID).
const ROUTE: &str = "/patient/v1/consents";

/// Ketergantungan satu pemanggilan.
pub(super) struct GrantCtx<'a> {
    pub(super) pool: &'a sqlx::PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) drafts: DraftPolicy,
}

/// Hasil persetujuan ulang.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Granted {
    /// Versi teks yang berlaku dan disetujui.
    pub(super) version_id: Uuid,
    /// Semua butir versi itu yang kini disetujui pasien, urut tampilan.
    pub(super) granted_item_ids: Vec<Uuid>,
    /// Jumlah bukti baru yang ditulis permintaan ini (0 = semua butir sudah disetujui sebelumnya).
    pub(super) recorded: usize,
}

/// Galat kerja transaksi: tidak ada yang perlu ditulis (tanpa event) atau galat sebenarnya.
enum Work {
    Unchanged(Granted),
    Failed(ConsentGrantError),
}

impl From<ConsentGrantError> for Work {
    fn from(e: ConsentGrantError) -> Self {
        Self::Failed(e)
    }
}

fn consent_required() -> FieldError {
    FieldError::new(
        "accepted_consent_item_ids",
        "consent_required",
        "Persetujuan pemrosesan data wajib untuk melanjutkan",
    )
}

fn db(_: sqlx::Error) -> ConsentGrantError {
    ConsentGrantError::Unavailable
}

/// US-104 AC4: pasien akun pemanggil menyetujui versi teks pemrosesan data yang berlaku (`version_id`) untuk
/// butir `item_ids` (butir wajib harus termasuk). Mengembalikan butir yang kini disetujui pada versi itu.
pub(super) async fn grant_current(
    ctx: &GrantCtx<'_>,
    principal: &Principal,
    version_id: Uuid,
    item_ids: Vec<Uuid>,
) -> Result<Granted, ConsentGrantError> {
    if item_ids.len() > CONSENT_ITEMS_MAX {
        return Err(ConsentGrantError::Validation(vec![FieldError::new(
            "accepted_consent_item_ids",
            "invalid",
            "Terlalu banyak butir persetujuan",
        )]));
    }
    if principal.account_type() != AccountType::Patient {
        return Err(ConsentGrantError::NotFound);
    }
    let profile_err = |e: profile::ProfileError| match e {
        profile::ProfileError::Database => ConsentGrantError::Unavailable,
        _ => ConsentGrantError::Internal("profile_lookup"),
    };
    let patient_id = profile::patient_id_of_account(ctx.pool, principal.account_id())
        .await
        .map_err(profile_err)?
        .ok_or(ConsentGrantError::NotFound)?;
    // Subjek data event E-13: penerima layanan pemilik akun (PRD §7.2).
    let owner = profile::owner_care_recipient_of_patient(ctx.pool, patient_id)
        .await
        .map_err(profile_err)?
        .ok_or(ConsentGrantError::NotFound)?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE, "client_ip_missing");
        ConsentGrantError::Internal("client_ip_missing")
    })?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let audit_ctx = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let now = ctx.clock.now();
    let drafts = ctx.drafts;

    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            grant_repo::lock_patient_consent(&mut *conn, patient_id)
                .await
                .map_err(db)?;
            let text = active_text(&mut *conn, ConsentType::PatientDataProcessing, now, drafts)
                .await
                .map_err(ConsentGrantError::from)?
                .ok_or_else(|| {
                    tracing::error!("consent_text_missing");
                    ConsentGrantError::Unavailable
                })?;
            let chosen = match check_selection(text.version_id, &text.items, version_id, &item_ids)
            {
                SelectionCheck::Accepted(ids) => ids,
                SelectionCheck::Outdated => return Err(ConsentGrantError::Outdated.into()),
                SelectionCheck::MissingRequired => {
                    return Err(ConsentGrantError::Validation(vec![consent_required()]).into());
                }
            };
            let already: BTreeSet<Uuid> =
                grant_repo::granted_items(&mut *conn, patient_id, text.version_id)
                    .await
                    .map_err(db)?
                    .into_iter()
                    .collect();
            let fresh: Vec<_> = text
                .items
                .iter()
                .filter(|i| chosen.contains(&i.id) && !already.contains(&i.id))
                .cloned()
                .collect();
            let granted = Granted {
                version_id: text.version_id,
                granted_item_ids: text
                    .items
                    .iter()
                    .filter(|i| chosen.contains(&i.id) || already.contains(&i.id))
                    .map(|i| i.id)
                    .collect(),
                recorded: fresh.len(),
            };
            if fresh.is_empty() {
                return Err(Work::Unchanged(granted));
            }
            let regrants_primary = fresh.iter().any(|i| i.is_primary);
            let mut events = record_granted_consent(
                &mut *conn,
                ConsentSubject::Patient {
                    patient_id,
                    account_id,
                    owner_care_recipient_id: owner,
                },
                text.version_id,
                &fresh,
                &audit_ctx,
                correlation_id.as_uuid(),
            )
            .await
            .map_err(ConsentGrantError::from)?;
            // US-1601 AC2: butir utama disetujui kembali mengakhiri "Persetujuan ditarik" (status `restricted` tetap).
            if regrants_primary {
                let change = profile::mark_primary_consent_regranted(
                    &mut *conn, patient_id, account_id, now,
                )
                .await
                .map_err(|e| match e {
                    profile::ProcessingStatusError::Database => ConsentGrantError::Unavailable,
                    profile::ProcessingStatusError::NotFound => ConsentGrantError::NotFound,
                    profile::ProcessingStatusError::Corrupt => {
                        ConsentGrantError::Internal("processing_status_corrupt")
                    }
                })?;
                if change.changed() {
                    events.push(
                        processing_status_event(account_id, patient_id, owner, change, &audit_ctx)
                            .map_err(|_| ConsentGrantError::Internal("audit_event"))?,
                    );
                }
            }
            Ok((granted, events))
        })
    })
    .await;
    match result {
        Ok(g) | Err(AuditedTxError::Work(Work::Unchanged(g))) => Ok(g),
        Err(AuditedTxError::Work(Work::Failed(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(ConsentGrantError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(ConsentGrantError::Unavailable),
    }
}
