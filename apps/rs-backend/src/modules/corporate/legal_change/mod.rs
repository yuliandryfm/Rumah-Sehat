//! Submodul perubahan data legal perusahaan dan penetapan Super Admin HR oleh Verifikator (CR-054 paket 2 Bagian B;
//! adendum ADR-028 2026-12-09; jawaban pemilik Q3 KEPUTUSAN-1599, Q4 KEPUTUSAN-1600, Q5 KEPUTUSAN-1601).
//!
//! - `hr.rs`: Super Admin HR mengajukan perubahan nama badan usaha, NIB, dan/atau NPWP beserta dokumen pendukung baru
//!   (`/v1/corporate/company-profile/legal-change-*`); status pengajuan terakhir tampil di Profil perusahaan untuk semua
//!   HR perusahaan itu.
//! - `staff.rs`: antrean, detail, dokumen, dan keputusan Verifikator (`/backoffice/v1/corporate-legal-change-requests*`);
//!   data master berubah hanya saat disetujui; email ke semua HR aktif tanpa NPWP.
//! - `assign.rs`: Verifikator menetapkan Super Admin HR baru dari Back Office (`/backoffice/v1/corporate-super-admin-*`)
//!   dengan kode alasan dan berkas bukti kewenangan; riwayat peran, audit, dan email ke semua HR aktif.
//!
//! Tabel (migrasi `20261209100000`): `corporate_legal_change_request`, `corporate_legal_change_document`,
//! `corporate_legal_change_decision`, `corporate_super_admin_assignment` (semuanya Transaksi). Hanya router yang
//! terlihat di luar submodul, ditambah [`latest_for_profile`] untuk Profil perusahaan.

mod assign;
mod domain;
pub(super) mod dto;
mod hr;
mod http;
mod repo;
mod staff;

use crate::app::AppState;
use crate::modules::corporate::error::CorporateError;
use audit::{AuditEvent, Code, FieldRule, ObjectPolicy, Value, in_audited_tx};
use authz::PolicyRouter;
use foundation::{Clock, Sensitive, Uuid};
use sqlx::{PgConnection, PgPool};
use std::convert::Infallible;

pub(super) use hr::HrRequestView;

/// Rute HR (Super Admin HR perusahaan Aktif).
pub(super) fn corporate_router() -> PolicyRouter<AppState> {
    http::corporate_router()
}

/// Rute backoffice (Verifikator).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    http::backoffice_router()
}

/// Pengajuan terakhir perusahaan `client_id` untuk Profil perusahaan (semua HR perusahaan itu).
pub(super) async fn latest_for_profile(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<HrRequestView>, CorporateError> {
    hr::latest(conn, client_id).await
}

/// Kebijakan audit objek pengajuan (ADR-005 before/after): nama baru sebagai teks pendek yang disaring pustaka, NIB dan
/// NPWP baru hanya 4 digit terakhir (`last4`, pola KEPUTUSAN-416), jumlah dokumen, keputusan, dan kode alasan. NIB/NPWP
/// penuh, nama berkas, kunci objek, dan email tidak terdaftar sehingga pustaka menolak event yang mencoba mencatatnya.
pub(super) static LEGAL_REQUEST_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_legal_change_request",
    &[
        FieldRule::text("new_legal_name"),
        FieldRule::last4("new_nib"),
        FieldRule::last4("new_npwp"),
        FieldRule::value("documents_count"),
        FieldRule::value("decision"),
        FieldRule::value("reason_code"),
    ],
);

/// Kebijakan audit perubahan data legal perusahaan saat disetujui (pola `correction::CORRECTION_POLICY`): nama sebagai
/// teks pendek yang disaring pustaka, NIB dan NPWP hanya 4 digit terakhir.
pub(super) static LEGAL_DATA_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_client",
    &[
        FieldRule::text("legal_name"),
        FieldRule::last4("nib"),
        FieldRule::last4("npwp"),
    ],
);

/// Kebijakan audit objek perusahaan tanpa field (event hasil gagal).
pub(super) static CLIENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical("corporate_client", &[]);

/// Kebijakan audit E-05 pembukaan data perusahaan oleh Verifikator (detail pengajuan berisi NPWP lengkap, daftar HR):
/// jenis objek `corporate_client_detail` dengan ID objek = tenant = ID perusahaan, satu-satunya bentuk E-05 tanpa
/// subjek yang diterima pustaka audit untuk data perusahaan (CR-037, `audit::CORPORATE_DETAIL_OBJECT_TYPE`). Aksi
/// membedakan apa yang dibuka.
pub(super) static DETAIL_POLICY: ObjectPolicy =
    ObjectPolicy::non_clinical(audit::CORPORATE_DETAIL_OBJECT_TYPE, &[]);

/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: usize = 3;

/// Galat kerja di dalam transaksi beraudit: pelanggaran aturan (dicatat hasil gagal di transaksi tersendiri) atau galat
/// lain.
pub(super) enum AuditWork<R> {
    Rule(R),
    Corporate(CorporateError),
}

impl<R> From<sqlx::Error> for AuditWork<R> {
    fn from(_: sqlx::Error) -> Self {
        // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
        Self::Corporate(CorporateError::Database)
    }
}

pub(super) fn audit_code(v: &str) -> Result<Code, CorporateError> {
    Code::new(v).map_err(|_| CorporateError::Internal("audit_code"))
}

pub(super) fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

/// Nilai nomor untuk field `last4`; nilai yang bukan deret angka ASCII minimal 4 digit dicatat `Null` (pola
/// `correction::digits_value`).
pub(super) fn digits_value(v: &str) -> Value {
    if v.len() >= 4 && v.bytes().all(|b| b.is_ascii_digit()) {
        Value::digits(Sensitive::new(v.to_string()))
    } else {
        Value::Null
    }
}

/// Menulis event hasil gagal di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah jawaban.
pub(super) async fn record_failed(pool: &PgPool, clock: &dyn Clock, event: AuditEvent) {
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let ev = event.clone();
        let result = in_audited_tx(pool, clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
        })
        .await;
        match result {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("failed_outcome_audit_not_written"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: CR-054 P2 Bagian B (audit tanpa NIB/NPWP penuh, ADR-005)
    #[test]
    fn audit_policies_admit_only_masked_company_numbers() {
        for p in [
            &LEGAL_REQUEST_POLICY,
            &LEGAL_DATA_POLICY,
            &CLIENT_POLICY,
            &DETAIL_POLICY,
        ] {
            assert!(p.validate().is_ok());
            for f in p.fields() {
                if f.name().contains("nib") || f.name().contains("npwp") {
                    assert_eq!(f.kind(), audit::FieldKind::Last4, "{}", f.name());
                }
                assert!(!f.name().contains("email"));
            }
        }
    }
}
