//! DTO endpoint Audit Log (`/backoffice/v1`, US-1502). Field JSON snake_case bahasa Inggris (coding-standards
//! §2.5); waktu RFC 3339 UTC (tampilan WIB oleh klien, PRD §7.2); permintaan menolak parameter yang tidak
//! dikenal. Semua nilai teks dan JSON sudah melewati masking PRD §7.3 (`domain.rs`) sebelum menjadi DTO.
//! Hash rantai tidak ditampilkan (bukan field §7.2).

use super::domain::{mask_field_names, mask_values, rfc3339, scrub};
use crate::openapi::MetaSchema;
use audit_store::ChainEvent;
use audit_store::query::EventListItem;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use utoipa::{IntoParams, ToSchema};

/// Nilai tersimpan tidak dapat dibentuk menjadi DTO (data rusak); dipetakan ke 500.
#[derive(Debug)]
pub(super) struct DtoError;

fn ts(t: time::OffsetDateTime) -> Result<String, DtoError> {
    rfc3339(t).ok_or(DtoError)
}

/// Parameter daftar event (US-1502 AC1). Semua filter opsional dan digabung dengan AND.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct AuditListParams {
    /// Awal rentang waktu aksi (RFC 3339 dengan offset; `+` ditulis `%2B`).
    #[param(example = "2027-03-01T00:00:00Z")]
    pub(super) occurred_from: Option<String>,
    /// Akhir rentang waktu aksi (RFC 3339 dengan offset), inklusif.
    #[param(example = "2027-03-31T16:59:59Z")]
    pub(super) occurred_to: Option<String>,
    /// ID akun aktor (UUID).
    pub(super) actor_account_id: Option<String>,
    /// Peran aktor (kode, misalnya `verifier`).
    #[param(pattern = "^[a-z][a-z0-9_]{0,63}$")]
    pub(super) actor_role: Option<String>,
    /// Jenis event PRD §7.1 (`e_01` sampai `e_18`).
    #[param(pattern = "^e_(0[1-9]|1[0-8])$")]
    pub(super) event_code: Option<String>,
    /// Jenis objek (kode).
    #[param(pattern = "^[a-z][a-z0-9_]{0,63}$")]
    pub(super) object_type: Option<String>,
    /// ID objek (sama persis).
    #[param(pattern = "^[A-Za-z0-9._:-]{1,128}$")]
    pub(super) object_id: Option<String>,
    /// ID subjek data (UUID): pasien atau anggota keluarga yang datanya terkena.
    pub(super) subject_id: Option<String>,
    /// Hasil aksi.
    #[param(inline)]
    pub(super) outcome: Option<AuditOutcomeParam>,
    /// Alamat IP sumber (IPv4 atau IPv6, sama persis).
    #[param(example = "203.0.113.7")]
    pub(super) source_ip: Option<String>,
    /// Cursor dari `meta.next_cursor` halaman sebelumnya, dikirim apa adanya (opaque).
    #[param(
        pattern = "^[0-9]{1,19}\\.[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Parameter ekspor CSV (US-1503 AC1): filter yang sama dengan daftar event (US-1502), tanpa `cursor` dan `limit`
/// (berkas memuat seluruh hasil filter, paling banyak batas baris ekspor).
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct AuditExportParams {
    /// Awal rentang waktu aksi (RFC 3339 dengan offset; `+` ditulis `%2B`).
    #[param(example = "2027-03-01T00:00:00Z")]
    pub(super) occurred_from: Option<String>,
    /// Akhir rentang waktu aksi (RFC 3339 dengan offset), inklusif.
    #[param(example = "2027-03-31T16:59:59Z")]
    pub(super) occurred_to: Option<String>,
    /// ID akun aktor (UUID).
    pub(super) actor_account_id: Option<String>,
    /// Peran aktor (kode, misalnya `verifier`).
    #[param(pattern = "^[a-z][a-z0-9_]{0,63}$")]
    pub(super) actor_role: Option<String>,
    /// Jenis event PRD §7.1 (`e_01` sampai `e_18`).
    #[param(pattern = "^e_(0[1-9]|1[0-8])$")]
    pub(super) event_code: Option<String>,
    /// Jenis objek (kode).
    #[param(pattern = "^[a-z][a-z0-9_]{0,63}$")]
    pub(super) object_type: Option<String>,
    /// ID objek (sama persis).
    #[param(pattern = "^[A-Za-z0-9._:-]{1,128}$")]
    pub(super) object_id: Option<String>,
    /// ID subjek data (UUID): pasien atau anggota keluarga yang datanya terkena.
    pub(super) subject_id: Option<String>,
    /// Hasil aksi.
    #[param(inline)]
    pub(super) outcome: Option<AuditOutcomeParam>,
    /// Alamat IP sumber (IPv4 atau IPv6, sama persis).
    #[param(example = "203.0.113.7")]
    pub(super) source_ip: Option<String>,
}

/// Hasil aksi (PRD §7.2 "Hasil").
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AuditOutcomeParam {
    /// Sukses.
    Success,
    /// Gagal.
    Failure,
}

impl AuditOutcomeParam {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
        }
    }
}

/// Satu baris daftar event.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AuditEventSummaryDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) event_id: String,
    /// Waktu aksi (waktu server aplikasi).
    #[schema(format = DateTime)]
    pub(super) occurred_at: String,
    /// Kode event PRD §7.1.
    #[schema(example = "e_07")]
    pub(super) event_code: String,
    /// Nama aksi.
    #[schema(example = "identity_verification_approved")]
    pub(super) action_name: String,
    /// Jenis aktor: akun, sistem, sistem rekanan, atau sistem Ruang Sehat.
    #[schema(example = "account")]
    pub(super) actor_type: String,
    pub(super) actor_account_id: Option<String>,
    pub(super) actor_account_type: Option<String>,
    pub(super) actor_roles: Vec<String>,
    #[schema(example = "identity_verification_request")]
    pub(super) object_type: String,
    pub(super) object_id: Option<String>,
    /// Subjek data pertama, bila ada.
    pub(super) subject_id: Option<String>,
    #[schema(minimum = 0)]
    pub(super) subject_count: i32,
    #[schema(example = "backoffice")]
    pub(super) source_component: String,
    pub(super) source_ip: Option<String>,
    #[schema(example = "success")]
    pub(super) outcome: String,
    pub(super) outcome_reason_code: Option<String>,
    pub(super) correlation_id: String,
}

impl AuditEventSummaryDto {
    pub(super) fn from_item(i: EventListItem) -> Result<Self, DtoError> {
        Ok(Self {
            event_id: i.event_id.hyphenated().to_string(),
            occurred_at: ts(i.occurred_at)?,
            event_code: scrub(&i.event_code),
            action_name: scrub(&i.action_name),
            actor_type: scrub(&i.actor_type),
            actor_account_id: i.actor_account_id.map(|u| u.hyphenated().to_string()),
            actor_account_type: i.actor_account_type.as_deref().map(scrub),
            actor_roles: i
                .actor_roles
                .unwrap_or_default()
                .iter()
                .map(|r| scrub(r))
                .collect(),
            object_type: scrub(&i.object_type),
            object_id: i.object_id.as_deref().map(scrub),
            subject_id: i.subject_id.map(|u| u.hyphenated().to_string()),
            subject_count: i.subject_count,
            source_component: scrub(&i.source_component),
            source_ip: i.source_ip,
            outcome: scrub(&i.outcome),
            outcome_reason_code: i.outcome_reason_code.as_deref().map(scrub),
            correlation_id: i.correlation_id.hyphenated().to_string(),
        })
    }
}

/// Bentuk dokumentasi respons daftar.
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct AuditEventListEnvelope {
    #[schema(example = "2000000")]
    response_code: String,
    #[schema(example = "Berhasil")]
    response_description: String,
    data: Vec<AuditEventSummaryDto>,
    meta: MetaSchema,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}

/// Detail satu event: semua field PRD §7.2 dengan nilai termasking sesuai §7.3 (US-1502 AC2).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AuditEventDetailDto {
    /// ID event.
    pub(super) event_id: String,
    /// Nomor urut rantai (`seq`).
    #[schema(minimum = 1)]
    pub(super) seq: i64,
    /// Waktu aksi (waktu server aplikasi).
    #[schema(format = DateTime)]
    pub(super) occurred_at: String,
    /// Waktu tersimpan di database audit.
    #[schema(format = DateTime)]
    pub(super) recorded_at: String,
    pub(super) event_code: String,
    pub(super) action_name: String,
    pub(super) actor_type: String,
    pub(super) actor_account_id: Option<String>,
    pub(super) actor_account_type: Option<String>,
    pub(super) actor_roles: Vec<String>,
    /// Rekanan aktor, untuk aksi dari sistem rekanan.
    pub(super) actor_partner_id: Option<String>,
    pub(super) object_type: String,
    pub(super) object_id: Option<String>,
    pub(super) object_version: Option<i32>,
    /// Seluruh subjek data yang terkena (kosong bila tanpa data pribadi).
    pub(super) subject_ids: Vec<String>,
    #[schema(minimum = 0)]
    pub(super) subject_count: i32,
    /// Perusahaan (tenant) atau fasyankes, bila ada.
    pub(super) tenant_id: Option<String>,
    pub(super) source_component: String,
    pub(super) source_ip: Option<String>,
    pub(super) user_agent: Option<String>,
    pub(super) app_version: Option<String>,
    /// Nama field yang berubah (tanpa nilai).
    pub(super) changed_fields: Vec<String>,
    /// Nilai sebelum, termasking sesuai PRD §7.3.
    #[schema(value_type = Option<Value>)]
    pub(super) before_values: Option<Json>,
    /// Nilai sesudah, termasking sesuai PRD §7.3.
    #[schema(value_type = Option<Value>)]
    pub(super) after_values: Option<Json>,
    /// Penerima data pada pengiriman ke pihak luar (E-17), bila ada.
    pub(super) disclosure_recipient: Option<String>,
    /// Kategori data yang dikirim (E-17), tanpa isi.
    pub(super) disclosure_data_categories: Vec<String>,
    pub(super) outcome: String,
    pub(super) outcome_reason_code: Option<String>,
    pub(super) correlation_id: String,
}

impl AuditEventDetailDto {
    pub(super) fn from_stored(e: ChainEvent) -> Result<Self, DtoError> {
        let b = e.body;
        let uuid = |u: foundation::Uuid| u.hyphenated().to_string();
        let mut subject_ids: Vec<String> = b.subjects.iter().map(|x| uuid(x.subject_id)).collect();
        if subject_ids.is_empty()
            && let Some(id) = b.subject_id
        {
            subject_ids.push(uuid(id));
        }
        Ok(Self {
            event_id: uuid(b.event_id),
            seq: e.seq,
            occurred_at: ts(b.occurred_at)?,
            recorded_at: ts(e.recorded_at)?,
            event_code: scrub(&b.event_code),
            action_name: scrub(&b.action_name),
            actor_type: scrub(&b.actor_type),
            actor_account_id: b.actor_account_id.map(uuid),
            actor_account_type: b.actor_account_type.as_deref().map(scrub),
            actor_roles: b
                .actor_roles
                .unwrap_or_default()
                .iter()
                .map(|r| scrub(r))
                .collect(),
            actor_partner_id: b.actor_partner_id.map(uuid),
            object_type: scrub(&b.object_type),
            object_id: b.object_id.as_deref().map(scrub),
            object_version: b.object_version,
            subject_ids,
            subject_count: b.subject_count,
            tenant_id: b.tenant_id.map(uuid),
            source_component: scrub(&b.source_component),
            source_ip: b.source_ip.map(|ip| ip.to_string()),
            user_agent: b.user_agent.as_deref().map(scrub),
            app_version: b.app_version.as_deref().map(scrub),
            changed_fields: mask_field_names(&b.changed_fields.unwrap_or_default()),
            before_values: b.before_values.as_ref().map(mask_values),
            after_values: b.after_values.as_ref().map(mask_values),
            disclosure_recipient: b.disclosure_recipient.as_deref().map(scrub),
            disclosure_data_categories: b
                .disclosure_data_categories
                .unwrap_or_default()
                .iter()
                .map(|c| scrub(c))
                .collect(),
            outcome: scrub(&b.outcome),
            outcome_reason_code: b.outcome_reason_code.as_deref().map(scrub),
            correlation_id: uuid(b.correlation_id),
        })
    }
}

/// Bentuk dokumentasi respons detail.
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct AuditEventDetailEnvelope {
    #[schema(example = "2000000")]
    response_code: String,
    #[schema(example = "Berhasil")]
    response_description: String,
    data: AuditEventDetailDto,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}

/// Waktu event terakhir yang sudah tersinkron ke database audit (ADR-009, Konsekuensi): event dari aksi yang baru
/// terjadi dapat belum muncul sampai relay memindahkannya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AuditSyncStatusDto {
    /// `recorded_at` event terakhir; `null` bila belum ada event.
    #[schema(format = DateTime)]
    pub(super) last_recorded_at: Option<String>,
}

impl AuditSyncStatusDto {
    pub(super) fn new(t: Option<time::OffsetDateTime>) -> Result<Self, DtoError> {
        Ok(Self {
            last_recorded_at: t.map(ts).transpose()?,
        })
    }
}

/// Bentuk dokumentasi respons status sinkronisasi.
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct AuditSyncStatusEnvelope {
    #[schema(example = "2000000")]
    response_code: String,
    #[schema(example = "Berhasil")]
    response_description: String,
    data: AuditSyncStatusDto,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}

/// Hak ekspor akun pemanggil: hanya Auditor yang mendapat jawaban ini (sub-peran lain `403`). Dipakai UI untuk
/// menampilkan tombol ekspor; bukan kontrol akses (rute ekspor menegakkan sendiri).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AuditExportAccessDto {
    /// Selalu `true`.
    pub(super) allowed: bool,
}

/// Bentuk dokumentasi respons hak ekspor.
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct AuditExportAccessEnvelope {
    #[schema(example = "2000000")]
    response_code: String,
    #[schema(example = "Berhasil")]
    response_description: String,
    data: AuditExportAccessDto,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}
