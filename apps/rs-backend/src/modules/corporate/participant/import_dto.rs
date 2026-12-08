//! DTO impor peserta untuk HR (`/v1/corporate/participant-import-previews`, `/v1/corporate/participant-imports`,
//! `openapi/korporat.json`; CR-051 P5, US-1907). Badan permintaan = berkas CSV apa adanya (`text/csv`); parameter di
//! query. Baris galat hanya memuat nomor baris, field, dan kode alasan (AC12); baris sah memuat nama dan kontak
//! tersamar (KEPUTUSAN-1422). Semua respons `no-store`.

use super::dto::ts;
use super::import_domain::{ImportCounts, RowIssue, RowPlan, masked};
use super::import_service::{Confirmed, Preview};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// Parameter pratinjau impor.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantImportPreviewParams {
    /// Grup tujuan (opsional, UUID grup milik perusahaan Anda). Tidak ada, sudah dihapus, atau milik perusahaan lain =
    /// `404` sebelum berkas diproses.
    pub(super) participant_group_id: Option<String>,
}

/// Parameter konfirmasi impor.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantImportConfirmParams {
    /// ID impor (UUIDv7) yang dibuat klien. Kiriman ulang dengan ID, grup, dan berkas sama mengembalikan hasil yang sama
    /// (`200`, KU-05); ID yang sudah dipakai dengan isi berbeda = `3006`.
    #[param(example = "01890a5d-ac96-774b-bcce-b302099a8060")]
    pub(super) participant_import_id: String,
    /// `preview_version` dari pratinjau berkas yang sama. Hasil per baris berubah sejak pratinjau = `3132`.
    #[param(min_length = 64, max_length = 64)]
    pub(super) preview_version: String,
    /// Grup tujuan yang sama dengan pratinjau (opsional).
    pub(super) participant_group_id: Option<String>,
}

/// Jumlah per hasil baris.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantImportCountsDto {
    /// Baris data yang tidak kosong.
    #[schema(example = 120)]
    row_count: usize,
    /// Peserta baru yang akan dibuat (pratinjau) atau sudah dibuat (hasil).
    #[schema(example = 100)]
    new_count: usize,
    /// Baris yang cocok dengan peserta tersimpan; data tersimpan tidak diubah.
    #[schema(example = 15)]
    matched_count: usize,
    /// Peserta (baru dan tersimpan) yang menjadi anggota baru grup tujuan; 0 tanpa grup tujuan.
    #[schema(example = 110)]
    added_to_group_count: usize,
    /// Baris galat yang tidak diimpor.
    #[schema(example = 3)]
    invalid_count: usize,
    /// Baris ganda yang tidak diimpor.
    #[schema(example = 2)]
    duplicate_count: usize,
}

impl CorporateParticipantImportCountsDto {
    fn from_counts(c: &ImportCounts) -> Self {
        Self {
            row_count: c.rows,
            new_count: c.new,
            matched_count: c.matched,
            added_to_group_count: c.added_to_group,
            invalid_count: c.invalid,
            duplicate_count: c.duplicate,
        }
    }
}

/// Satu galat baris tanpa isi sel.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantImportIssueDto {
    /// `full_name`, `email`, `phone`, `contact` (email dan nomor HP kosong), `birth_date`, `employee_number`, atau `row`.
    #[schema(example = "email")]
    field: &'static str,
    /// `required`, `invalid_format`, `too_long`, `control_character`, `in_future`, `too_old`, `column_count`,
    /// `duplicate`, atau `matches_multiple` (pengenal baris menunjuk dua peserta tersimpan berbeda).
    #[schema(example = "invalid_format")]
    code: &'static str,
    /// Untuk `duplicate`: nomor baris pertama yang memakai data yang sama.
    #[schema(example = 4)]
    first_row: Option<usize>,
}

impl CorporateParticipantImportIssueDto {
    fn from_issue(i: &RowIssue) -> Self {
        Self {
            field: i.field,
            code: i.code,
            first_row: i.first_row,
        }
    }
}

/// Satu baris pratinjau.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantImportRowDto {
    /// Nomor baris di berkas (header = 1).
    #[schema(example = 2)]
    row_number: usize,
    /// `new`, `matched`, `invalid`, atau `duplicate`.
    #[schema(example = "new")]
    status: &'static str,
    /// Nama dari berkas (hanya baris `new`/`matched`).
    #[schema(example = "Budi Santoso")]
    full_name: Option<String>,
    #[schema(example = "b***@contoh.co.id")]
    email_masked: Option<String>,
    #[schema(example = "****7788")]
    phone_masked: Option<String>,
    #[schema(example = "KRY-001")]
    employee_number: Option<String>,
    /// Baris `matched`: peserta tersimpan yang cocok.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_id: Option<String>,
    /// Baris `matched`: sudah anggota grup tujuan.
    already_in_group: Option<bool>,
    /// Baris `matched`: field berkas yang berbeda dari data tersimpan (data tersimpan tidak diubah).
    differing_fields: Vec<&'static str>,
    /// Baris `invalid`/`duplicate`: galat per field.
    issues: Vec<CorporateParticipantImportIssueDto>,
}

impl CorporateParticipantImportRowDto {
    fn from_row(number: usize, plan: &RowPlan) -> Self {
        let empty = |status, issues: &[RowIssue]| Self {
            row_number: number,
            status,
            full_name: None,
            email_masked: None,
            phone_masked: None,
            employee_number: None,
            corporate_participant_id: None,
            already_in_group: None,
            differing_fields: Vec::new(),
            issues: issues
                .iter()
                .map(CorporateParticipantImportIssueDto::from_issue)
                .collect(),
        };
        match plan {
            RowPlan::New(d) => {
                let (email_masked, phone_masked) = masked(d);
                Self {
                    full_name: Some(d.full_name.clone()),
                    email_masked,
                    phone_masked,
                    employee_number: d.employee_number.clone(),
                    ..empty("new", &[])
                }
            }
            RowPlan::Matched {
                row,
                id,
                differing,
                already_in_group,
                ..
            } => {
                let (email_masked, phone_masked) = masked(row);
                Self {
                    full_name: Some(row.full_name.clone()),
                    email_masked,
                    phone_masked,
                    employee_number: row.employee_number.clone(),
                    corporate_participant_id: Some(id.hyphenated().to_string()),
                    already_in_group: Some(*already_in_group),
                    differing_fields: differing.clone(),
                    ..empty("matched", &[])
                }
            }
            RowPlan::Invalid(i) => empty("invalid", i),
            RowPlan::Duplicate(i) => empty("duplicate", i),
        }
    }
}

/// Pratinjau impor: tidak ada yang tersimpan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantImportPreviewDto {
    /// Dikirim kembali saat konfirmasi bersama berkas yang sama.
    #[schema(example = "9f2c0a6b2d3e4f5061728394a5b6c7d8e9f00112233445566778899aabbccdd")]
    preview_version: String,
    participant_group_id: Option<String>,
    counts: CorporateParticipantImportCountsDto,
    /// Nomor kolom (mulai 1) di luar skema yang dibuang dan tidak pernah disimpan (AC10).
    discarded_columns: Vec<usize>,
    /// Kolom NIK ada dan dibuang (NIK belum dapat diisi, PT-66).
    nik_column_discarded: bool,
    /// Semua baris data, urut nomor baris.
    rows: Vec<CorporateParticipantImportRowDto>,
}

impl CorporateParticipantImportPreviewDto {
    pub(super) fn from_preview(p: &Preview) -> Self {
        Self {
            preview_version: p.version.clone(),
            participant_group_id: p.group_id.map(|g| g.hyphenated().to_string()),
            counts: CorporateParticipantImportCountsDto::from_counts(&p.plan.counts),
            discarded_columns: p.plan.discarded_columns.clone(),
            nik_column_discarded: p.plan.nik_discarded,
            rows: p
                .plan
                .rows
                .iter()
                .map(|r| CorporateParticipantImportRowDto::from_row(r.number, &r.plan))
                .collect(),
        }
    }
}

/// Hasil impor yang dikonfirmasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantImportDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8060")]
    participant_import_id: String,
    participant_group_id: Option<String>,
    counts: CorporateParticipantImportCountsDto,
    #[schema(format = DateTime)]
    created_at: String,
}

impl CorporateParticipantImportDto {
    pub(super) fn from_confirmed(c: &Confirmed) -> Result<Self, CorporateError> {
        Ok(Self {
            participant_import_id: c.id.hyphenated().to_string(),
            participant_group_id: c.group_id.map(|g| g.hyphenated().to_string()),
            counts: CorporateParticipantImportCountsDto::from_counts(&c.counts),
            created_at: ts(c.created_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pratinjau impor peserta.
    CorporateParticipantImportPreviewEnvelope {
        data: CorporateParticipantImportPreviewDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons impor peserta (kiriman ulang).
    CorporateParticipantImportEnvelope {
        data: CorporateParticipantImportDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons impor peserta (dibuat).
    CorporateParticipantImportCreatedEnvelope {
        data: CorporateParticipantImportDto,
        created
    }
);
