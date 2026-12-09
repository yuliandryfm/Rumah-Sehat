//! Use case Profil perusahaan (CR-054 paket 1, `GET /v1/corporate/company-profile`, hanya baca).
//!
//! Isi: data perusahaan yang sudah tersimpan saat pendaftaran/verifikasi (nama badan usaha, NIB, NPWP tersamar, alamat
//! dan telepon kantor), status, asal pendaftaran, waktu pengajuan terakhir, sejak kapan Aktif, dokumen verifikasi aktif
//! (jenis dan waktu unggah, tanpa berkas atau URL unduh), dan jumlah HR aktif. Tidak ada kolom yang dikarang: field yang
//! tidak ada di skema `corporate_client` (mis. email perusahaan, bidang usaha) tidak dikirim.
//!
//! - **Isolasi tenant** (ADR-028 butir 1): perusahaan selalu `CorporateScope::corporate_client_id()` dari keanggotaan
//!   sesi; tidak ada parameter permintaan yang memilih perusahaan.
//! - **NPWP** (Terbatas, DD A20) disamarkan `************` + 4 karakter terakhir (aturan samaran yang sudah ada,
//!   `correction::masked_last4`, KEPUTUSAN-443). NPWP penuh tetap hanya di halaman Status verifikasi perusahaan belum
//!   Aktif (KEPUTUSAN-361), tempat HR memeriksa isian pengajuannya.
//! - **Sejak kapan Aktif**: waktu keputusan "disetujui" Verifikator atas putaran pengajuan berjalan; perusahaan yang
//!   dibuat Verifikator (US-1903, langsung Aktif tanpa baris keputusan) memakai waktu pembuatannya. Perusahaan Aktif
//!   tanpa keduanya (data lama/fixture) = kosong, bukan ditebak. Perusahaan belum Aktif = kosong.
//! - **Audit**: tidak dicatat, sama dengan `GET /v1/corporate/me` dan ringkasan Beranda: tidak mengubah data, tidak
//!   membuka data pribadi orang lain, dan bukan data sensitif E-05 (PRD §2 "Data sensitif"; NPWP badan tersamar,
//!   berkas dokumen tidak dibuka).

use super::repo;
use crate::modules::corporate::api::active_members;
use crate::modules::corporate::correction::masked_last4;
use crate::modules::corporate::domain::DocumentKind;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::repo::active_documents;
use crate::modules::identity::api::active_corporate_hr_accounts;
use authz::{CorporateClientStatus, CorporateScope};
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Asal pendaftaran perusahaan (`corporate_client.origin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    /// Didaftarkan sendiri oleh HR (US-1901).
    SelfRegistered,
    /// Dibuatkan Verifikator Ruang Sehat (US-1903).
    CreatedByAdmin,
}

impl Origin {
    fn parse(code: &str) -> Option<Self> {
        match code {
            "self_registered" => Some(Self::SelfRegistered),
            "created_by_admin" => Some(Self::CreatedByAdmin),
            _ => None,
        }
    }
}

/// Satu jenis dokumen verifikasi beserta waktu dokumen aktifnya dicatat (kosong = tidak ada dokumen aktif).
#[derive(Debug)]
pub(super) struct DocumentView {
    pub(super) kind: DocumentKind,
    pub(super) uploaded_at: Option<OffsetDateTime>,
}

/// Isi halaman Profil perusahaan. NPWP sudah tersamar.
#[derive(Debug)]
pub(super) struct ProfileView {
    pub(super) legal_name: String,
    pub(super) nib: String,
    pub(super) npwp_masked: String,
    pub(super) office_address: String,
    pub(super) office_phone: String,
    pub(super) status: CorporateClientStatus,
    pub(super) origin: Origin,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) active_since: Option<OffsetDateTime>,
    pub(super) documents: Vec<DocumentView>,
    pub(super) hr_active_count: i64,
    /// Pengajuan perubahan data legal terakhir (CR-054 P2 Bagian B); `None` bila belum pernah.
    pub(super) legal_change: Option<crate::modules::corporate::legal_change::HrRequestView>,
}

fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    CorporateError::Database
}

/// Sejak kapan perusahaan Aktif (aturan di komentar modul). Fungsi murni supaya dapat diuji tanpa DB.
pub(super) fn active_since(
    status: CorporateClientStatus,
    origin: Origin,
    approved_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
) -> Option<OffsetDateTime> {
    if status != CorporateClientStatus::Active {
        return None;
    }
    match (approved_at, origin) {
        (Some(t), _) => Some(t),
        (None, Origin::CreatedByAdmin) => Some(created_at),
        (None, Origin::SelfRegistered) => None,
    }
}

/// Ketiga jenis dokumen wajib urut tampilan; kode jenis tersimpan yang tidak dikenal = data rusak (galat, bukan
/// dilewati diam-diam).
fn documents(rows: &[(String, OffsetDateTime)]) -> Result<Vec<DocumentView>, CorporateError> {
    if rows.iter().any(|(k, _)| DocumentKind::parse(k).is_none()) {
        tracing::error!(
            error = "document_kind",
            "corporate_company_profile_row_invalid"
        );
        return Err(CorporateError::Internal(
            "corporate_company_profile_row_invalid",
        ));
    }
    Ok(DocumentKind::ALL
        .into_iter()
        .map(|kind| DocumentView {
            kind,
            uploaded_at: rows
                .iter()
                .find(|(k, _)| k == kind.as_str())
                .map(|(_, t)| *t),
        })
        .collect())
}

/// Profil perusahaan pemanggil (Aktif, Menunggu verifikasi, atau Ditolak).
pub(super) async fn profile(
    pool: &PgPool,
    scope: &CorporateScope,
) -> Result<ProfileView, CorporateError> {
    let status = scope.client_status();
    if status == CorporateClientStatus::Inactive {
        // Middleware kebijakan menolak perusahaan Nonaktif (`401` `2004`) sebelum handler; tidak pernah dijawab di sini.
        return Err(CorporateError::Internal("inactive_company_reached_profile"));
    }
    let client = scope.corporate_client_id();
    let row = repo::company_profile(pool, client)
        .await
        .map_err(db)?
        // Perusahaan terhapus lunak di antara middleware dan bacaan ini.
        .ok_or(CorporateError::NotFound)?;
    let origin = Origin::parse(&row.origin).ok_or_else(|| {
        tracing::error!(error = "origin", "corporate_company_profile_row_invalid");
        CorporateError::Internal("corporate_company_profile_row_invalid")
    })?;
    let docs: Vec<(String, OffsetDateTime)> = active_documents(pool, client)
        .await
        .map_err(db)?
        .into_iter()
        .map(|d| (d.document_kind, d.created_at))
        .collect();

    let mut conn = pool.acquire().await.map_err(db)?;
    let members: Vec<Uuid> = active_members(&mut conn, client)
        .await
        .map_err(db)?
        .into_iter()
        .map(|m| m.account_id)
        .collect();
    let hr_active = active_corporate_hr_accounts(&mut conn, &members)
        .await
        .map_err(|_| CorporateError::Database)?;
    let legal_change =
        crate::modules::corporate::legal_change::latest_for_profile(&mut conn, client).await?;

    Ok(ProfileView {
        active_since: active_since(status, origin, row.approved_at, row.created_at),
        npwp_masked: masked_last4(&row.npwp),
        legal_name: row.legal_name,
        nib: row.nib,
        office_address: row.office_address,
        office_phone: row.office_phone,
        status,
        origin,
        submitted_at: row.submitted_at,
        documents: documents(&docs)?,
        hr_active_count: i64::try_from(hr_active.len())
            .map_err(|_| CorporateError::Internal("hr_count"))?,
        legal_change,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const APPROVED: OffsetDateTime = datetime!(2026-11-20 03:00 UTC);
    const CREATED: OffsetDateTime = datetime!(2026-11-01 02:00 UTC);

    // trace: CR-054 paket 1 (sejak kapan Aktif tidak ditebak)
    #[test]
    fn active_since_uses_approval_then_admin_creation_and_never_guesses() {
        use CorporateClientStatus as S;
        assert_eq!(
            active_since(S::Active, Origin::SelfRegistered, Some(APPROVED), CREATED),
            Some(APPROVED)
        );
        assert_eq!(
            active_since(S::Active, Origin::CreatedByAdmin, Some(APPROVED), CREATED),
            Some(APPROVED)
        );
        assert_eq!(
            active_since(S::Active, Origin::CreatedByAdmin, None, CREATED),
            Some(CREATED)
        );
        // Perusahaan mandiri Aktif tanpa keputusan tersimpan: kosong, bukan waktu pendaftaran.
        assert_eq!(
            active_since(S::Active, Origin::SelfRegistered, None, CREATED),
            None
        );
        for s in [S::PendingVerification, S::Rejected, S::Inactive] {
            assert_eq!(
                active_since(s, Origin::CreatedByAdmin, Some(APPROVED), CREATED),
                None,
                "{s:?}"
            );
        }
    }

    // trace: CR-054 paket 1 (dokumen jenis + tanggal), DD A20 (tiga jenis dokumen)
    #[test]
    fn documents_list_every_kind_in_order_and_reject_unknown_codes() {
        let v = documents(&[
            ("authority_proof".into(), APPROVED),
            ("nib".into(), CREATED),
        ])
        .unwrap();
        let kinds: Vec<_> = v.iter().map(|d| d.kind.as_str()).collect();
        assert_eq!(kinds, ["nib", "npwp", "authority_proof"]);
        assert_eq!(v[0].uploaded_at, Some(CREATED));
        assert_eq!(v[1].uploaded_at, None);
        assert_eq!(v[2].uploaded_at, Some(APPROVED));
        assert!(documents(&[("akta".into(), CREATED)]).is_err());
    }

    #[test]
    fn origin_codes_are_closed() {
        assert_eq!(
            Origin::parse("self_registered"),
            Some(Origin::SelfRegistered)
        );
        assert_eq!(
            Origin::parse("created_by_admin"),
            Some(Origin::CreatedByAdmin)
        );
        assert_eq!(Origin::parse("imported"), None);
    }
}
