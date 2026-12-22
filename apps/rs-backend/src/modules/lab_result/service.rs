//! Use case hasil lab sisi pasien (US-902; `/patient/v1/lab-results`). Modul kritis T1 (berkas klinis ADR-018, isolasi
//! data ADR-012).
//!
//! - Daftar: hasil semua pendaftaran lab milik pasien akun pemanggil untuk penerima layanan yang masih aktif, termasuk
//!   anggota keluarganya (US-902 "hasil lab saya dan anggota keluarga"), beserta semua versinya (versi lama ditandai sudah dikoreksi, US-901 AC3). Hanya
//!   metadata (nomor pesanan, penerima layanan, waktu terima, versi), tanpa isi hasil, sehingga tanpa event audit
//!   (pola riwayat pesanan US-406).
//! - URL unduh PDF satu versi: kepemilikan lewat pesanan (pasien pemanggil) dan penerima layanan (`authz`); versi yang
//!   tidak ada dan milik pasien lain dijawab `404` yang sama, dan percobaan atas hasil yang ada dicatat E-05 hasil gagal
//!   (KU-03, US-902 AC2). Sebelum URL terbit, E-12 (unduh hasil lab) dan, bila penerima layanan anggota keluarga, E-05
//!   (pemilik akun membuka data klinis anggota keluarga, PRD §7.1) ditulis dan di-commit; gagal mencatat = tanpa URL
//!   (coding-standards §4.4 butir 2). URL berumur pendek bertanda tangan, header lampiran, `no-store` (ADR-018 butir 3).

use super::domain::LAB_RESULT_POLICY;
use super::error::LabResultError;
use super::repo::{self, RepoError, VersionRow};
use crate::modules::ordering::api::{self as ordering, LabLinkError};
use crate::modules::platform::api::{
    self as platform, DownloadRequest, FileAccess, FileError, FileStorage, UploadPurpose,
};
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectRef, Outcome, Source,
    SourceComponent, Subject, in_audited_tx,
};
use authz::{
    AccountType, Principal, SensitiveTarget, Sensitivity, care_recipient_access,
    visible_sensitive_object,
};
use foundation::{Clock, Uuid};
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

/// Pola rute unduh (security log, tanpa ID).
pub(super) const ROUTE_DOWNLOAD: &str = "/patient/v1/lab-result-versions/{version_id}/download-url";

/// Dependensi use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) storage: &'a FileStorage,
}

/// Satu versi hasil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VersionView {
    pub(super) id: Uuid,
    pub(super) version: i32,
    pub(super) received_at: OffsetDateTime,
    /// Ada versi lebih tinggi (US-901 AC3 "ditandai sudah dikoreksi").
    pub(super) corrected: bool,
    pub(super) has_pdf: bool,
}

/// Satu hasil lab untuk daftar pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResultView {
    pub(super) id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) order_number: String,
    pub(super) care_recipient_id: Uuid,
    /// Nama penerima layanan (termasuk anggota keluarga yang sudah dihapus, US-109 AC3).
    pub(super) care_recipient_name: Option<String>,
    /// Versi terbaru lebih dulu.
    pub(super) versions: Vec<VersionView>,
}

/// URL unduh.
pub(super) struct DownloadView {
    pub(super) url: String,
    pub(super) expires_at: OffsetDateTime,
    pub(super) mime_type: String,
    pub(super) size_bytes: i32,
}

impl std::fmt::Debug for DownloadView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadView")
            .field("url", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

fn repo_error(e: RepoError) -> LabResultError {
    match e {
        RepoError::Unavailable => LabResultError::Unavailable,
        RepoError::Other => LabResultError::Internal("lab_result_repo"),
    }
}

fn link_error(e: LabLinkError) -> LabResultError {
    match e {
        LabLinkError::Unavailable => LabResultError::Unavailable,
        LabLinkError::Internal => LabResultError::Internal("lab_registration"),
    }
}

fn profile_error(_e: profile::ProfileError) -> LabResultError {
    LabResultError::Unavailable
}

/// Pasien akun pemanggil; bukan akun pasien atau tanpa data pasien = `None`.
async fn patient_of(ctx: &Ctx<'_>, p: &Principal) -> Result<Option<Uuid>, LabResultError> {
    if p.account_type() != AccountType::Patient {
        return Ok(None);
    }
    profile::patient_id_of_account(ctx.pool, p.account_id())
        .await
        .map_err(profile_error)
}

/// Mengelompokkan baris versi (hasil terbaru lebih dulu, versi menurun) per hasil, urutan dipertahankan.
fn group(
    rows: Vec<VersionRow>,
    orders: &HashMap<Uuid, (String, Uuid)>,
    names: &HashMap<Uuid, String>,
) -> Result<Vec<ResultView>, LabResultError> {
    let mut out: Vec<ResultView> = Vec::new();
    for r in rows {
        let next = VersionView {
            id: r.version_id,
            version: r.version,
            received_at: r.received_at,
            corrected: false,
            has_pdf: r.has_pdf,
        };
        match out.last_mut() {
            Some(last) if last.id == r.lab_result_id => {
                // Baris berikutnya hasil yang sama berversi lebih rendah: sudah dikoreksi versi sebelumnya.
                last.versions.push(VersionView {
                    corrected: true,
                    ..next
                });
            }
            _ => {
                let (order_number, care_recipient_id) = orders
                    .get(&r.patient_order_id)
                    .cloned()
                    .ok_or(LabResultError::Internal("lab_result_order"))?;
                out.push(ResultView {
                    id: r.lab_result_id,
                    patient_order_id: r.patient_order_id,
                    order_number,
                    care_recipient_id,
                    care_recipient_name: names.get(&care_recipient_id).cloned(),
                    versions: vec![next],
                });
            }
        }
    }
    Ok(out)
}

/// US-902 AC1: daftar hasil lab pasien akun pemanggil dan anggota keluarganya.
pub(super) async fn list(
    ctx: &Ctx<'_>,
    principal: &Principal,
) -> Result<Vec<ResultView>, LabResultError> {
    let Some(patient_id) = patient_of(ctx, principal).await? else {
        return Ok(Vec::new());
    };
    let regs = ordering::lab_registrations_of_patient(ctx.pool, patient_id)
        .await
        .map_err(link_error)?;
    // Hanya penerima layanan yang masih aktif milik akun ini (sama dengan syarat unduh): hasil anggota keluarga yang
    // sudah dihapus tidak ditampilkan (usulan; pertanyaan owner di laporan task).
    let mut active: HashMap<Uuid, bool> = HashMap::new();
    for r in &regs {
        if active.contains_key(&r.care_recipient_id) {
            continue;
        }
        let owner = profile::care_recipient_owner(ctx.pool, r.care_recipient_id)
            .await
            .map_err(profile_error)?;
        let ok = owner.is_some_and(|o| o.account_id() == principal.account_id());
        active.insert(r.care_recipient_id, ok);
    }
    let regs: Vec<_> = regs
        .into_iter()
        .filter(|r| active.get(&r.care_recipient_id).copied().unwrap_or(false))
        .collect();
    if regs.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = regs.iter().map(|r| r.order_id).collect();
    let recipients: Vec<Uuid> = regs.iter().map(|r| r.care_recipient_id).collect();
    let orders: HashMap<Uuid, (String, Uuid)> = regs
        .into_iter()
        .map(|r| (r.order_id, (r.order_number, r.care_recipient_id)))
        .collect();
    let rows = repo::versions_of_orders(ctx.pool, &ids)
        .await
        .map_err(repo_error)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let names = profile::care_recipient_names(ctx.pool, patient_id, &recipients)
        .await
        .map_err(profile_error)?;
    group(rows, &orders, &names)
}

fn code(v: &str) -> Result<Code, LabResultError> {
    Code::new(v).map_err(|_| LabResultError::Internal("audit_code"))
}

/// US-902 AC1: URL unduh PDF satu versi hasil milik pasien akun pemanggil (lihat dokumentasi modul).
pub(super) async fn download_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    version_id: Uuid,
) -> Result<DownloadView, LabResultError> {
    let Some(patient_id) = patient_of(ctx, principal).await? else {
        return Err(LabResultError::NotFound);
    };
    let row = repo::version_for_download(ctx.pool, version_id)
        .await
        .map_err(repo_error)?
        .ok_or(LabResultError::NotFound)?;
    let owner = ordering::lab_registration_owner(ctx.pool, row.patient_order_id)
        .await
        .map_err(link_error)?;
    let owner = visible_sensitive_object(
        principal,
        ROUTE_DOWNLOAD,
        owner,
        |o| o.patient_id == patient_id,
        |o| SensitiveTarget {
            object_type: "lab_result",
            object_id: row.lab_result_id,
            subject_care_recipient_id: o.care_recipient_id,
        },
    )
    .map_err(|_| LabResultError::NotFound)?;
    // Relasi penerima layanan lewat modul profil (pertahanan berlapis) dan penanda anggota keluarga untuk E-05.
    let recipient = profile::care_recipient_owner(ctx.pool, owner.care_recipient_id)
        .await
        .map_err(profile_error)?;
    let recipient = care_recipient_access(
        principal,
        ROUTE_DOWNLOAD,
        owner.care_recipient_id,
        recipient,
        Sensitivity::Sensitive,
    )
    .map_err(|_| LabResultError::NotFound)?;
    let pdf_file_id = row.pdf_file_id.ok_or(LabResultError::NotFound)?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_DOWNLOAD, "client_ip_missing");
        LabResultError::Internal("client_ip_missing")
    })?;
    let audit_ctx = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let actor = Actor::account(principal.account_id(), code("patient")?, Vec::new());
    let object = ObjectRef::with_uuid(&LAB_RESULT_POLICY, row.lab_result_id).version(row.version);
    let subject = Subject::care_recipient(owner.care_recipient_id);
    let mut events = vec![
        AuditEvent::new(
            EventCode::E12,
            code("lab_result_downloaded")?,
            actor.clone(),
            object.clone(),
        )
        .subject(subject)
        .outcome(Outcome::success())
        .context(&audit_ctx),
    ];
    if !recipient.is_account_owner() {
        events.push(
            AuditEvent::new(EventCode::E05, code("access")?, actor, object)
                .subject(subject)
                .outcome(Outcome::success())
                .context(&audit_ctx),
        );
    }
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, LabResultError>(((), events)) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Database { .. } => LabResultError::Unavailable,
        AuditedTxError::Audit(_) => LabResultError::Internal("lab_result_download_audit"),
    })?;
    let ticket = platform::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.storage,
        principal,
        &audit_ctx,
        DownloadRequest {
            stored_file_id: pdf_file_id,
            purpose: UploadPurpose::LabResultPdf,
            route: ROUTE_DOWNLOAD,
            access: FileAccess::Owner,
        },
    )
    .await
    .map_err(|e| match e {
        // Berkas hasil milik pemilik pesanan selalu ada (kecuali sudah dimusnahkan): selain itu kesalahan data.
        FileError::NotFound => LabResultError::NotFound,
        FileError::StorageUnavailable | FileError::Busy => LabResultError::Unavailable,
        _ => LabResultError::Internal("lab_result_download_url"),
    })?;
    Ok(DownloadView {
        url: ticket.url,
        expires_at: ticket.expires_at,
        mime_type: ticket.mime_type,
        size_bytes: ticket.size_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn row(result: u128, order: u128, version: i32) -> VersionRow {
        VersionRow {
            lab_result_id: Uuid::from_u128(result),
            patient_order_id: Uuid::from_u128(order),
            version_id: Uuid::from_u128(result * 100 + version as u128),
            version,
            received_at: datetime!(2027-03-01 02:00 UTC),
            has_pdf: true,
        }
    }

    // trace: US-901 AC3 (versi lama ditandai sudah dikoreksi), US-902 AC1
    #[test]
    fn versions_are_grouped_and_older_ones_marked_corrected() {
        let orders = HashMap::from([
            (
                Uuid::from_u128(10),
                ("RS-270301-AAAAAA".to_owned(), Uuid::from_u128(7)),
            ),
            (
                Uuid::from_u128(11),
                ("RS-270301-BBBBBB".to_owned(), Uuid::from_u128(8)),
            ),
        ]);
        let names = HashMap::from([(Uuid::from_u128(7), "Anak Sintetis".to_owned())]);
        let out = group(
            vec![row(2, 11, 1), row(1, 10, 3), row(1, 10, 2), row(1, 10, 1)],
            &orders,
            &names,
        )
        .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].versions.len(), 1);
        assert!(!out[0].versions[0].corrected);
        assert_eq!(out[0].care_recipient_name, None);
        assert_eq!(out[1].order_number, "RS-270301-AAAAAA");
        assert_eq!(out[1].care_recipient_name.as_deref(), Some("Anak Sintetis"));
        let flags: Vec<(i32, bool)> = out[1]
            .versions
            .iter()
            .map(|v| (v.version, v.corrected))
            .collect();
        assert_eq!(flags, vec![(3, false), (2, true), (1, true)]);
    }

    #[test]
    fn unknown_order_is_an_internal_error() {
        assert!(group(vec![row(1, 99, 1)], &HashMap::new(), &HashMap::new()).is_err());
    }
}
