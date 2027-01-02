//! Kehadiran peserta pesanan korporat (US-1912 Rekap kehadiran untuk HR; US-1917 AC4 bagian kehadiran; KEPUTUSAN-1788).
//! Modul kritis T1 (isolasi tenant ADR-028; gateway integrasi ADR-014; audit ADR-009).
//!
//! **Pencatat dan definisi (PT-64) `[USER]` KEPUTUSAN-1788 (jawaban A):** klinik pelaksana yang terintegrasi mengirim
//! kehadiran lewat Partner Integration API dengan `participant_ref` (ID baris snapshot yang dikirim di
//! `order_scheduled`, US-1917); untuk klinik tanpa integrasi, Layanan Pelanggan mencatatnya di Back Office dari laporan
//! klinik. "Hadir" = peserta datang dan pemeriksaan dimulai pada hari layanan.
//!
//! Penyimpanan `corporate_order_attendance` (T, ADR-004): tanpa UPDATE/DELETE; koreksi = baris baru yang menggantikan
//! baris berlaku (`previous_id`), status berlaku = baris tanpa pengganti, "belum dicatat" = tanpa baris. Setiap
//! penulisan mengunci proyeksi status pesanan (`FOR UPDATE`) lebih dulu, jadi pencatat bersamaan berurutan; UQ rantai
//! di database menjadi lapis kedua.
//!
//! Aturan bersama Back Office dan rekanan:
//! - pesanan Terjadwal atau Selesai (selain itu `409` `3290`), dan hari layanan sudah tiba: tanggal "sekarang" di zona
//!   jadwal tidak sebelum tanggal jadwal (selain itu `409` `3291`); penjaga database `tg_co_attendance_guard` mengulang
//!   keduanya. Jadwal boleh diubah sesudah sebagian peserta tercatat (`[USER]` KEPUTUSAN-4006): kehadiran yang sudah
//!   tercatat tetap berlaku. Sesudah jadwal diundur, peserta yang SUDAH tercatat Hadir (baris berlaku `attended` di
//!   pesanan ini) langsung diproses: kehadirannya boleh dikoreksi sebelum hari jadwal baru (`[USER]` keputusan owner
//!   2027-01-01). Satu permintaan yang memuat peserta lain (tanpa kehadiran atau Tidak hadir) ditolak seluruhnya
//!   `409` `3291`; penjaga database mengulang syarat per baris (migrasi `20261231500000`);
//! - status dan konfirmasi identitas sama dengan baris berlaku = tidak ditulis (dihitung `unchanged_count`);
//! - konfirmasi identitas di lokasi (`identity_confirmed`, US-1915 AC4, UP-87 `[USER] C21-P4`): pencatat menyatakan
//!   identitas peserta sudah dicocokkan di lokasi layanan; hanya untuk status Hadir (selain itu `422` per field), bawaan
//!   `false`. Baris berlaku Hadir + dikonfirmasi = syarat rilis hasil lab lengkap ke akun tertaut
//!   (`participant_result.rs`); hasil yang ditahan sebelumnya diberitahukan ke akun tertaut di transaksi pencatatan yang
//!   sama, tepat satu kali per hasil (`lab_result::api::notify_released_corporate_results_in_tx`, TD-2701). Cara
//!   pencocokan = centang eksplisit `identity_confirmed` (`[USER]` PT-66, 2026-12-28);
//! - E-09 `corporate_attendance_recorded` per pesanan dan status, subjek = peserta yang berubah, tanpa nama.
//!
//! HR (US-1912): rekap per pesanan berisi jumlah hadir, tidak hadir, belum dicatat, dan daftar peserta (nama, nomor
//! induk karyawan, status undangan, status kehadiran) tanpa nilai hasil, PDF, catatan pemeriksa, atau penanda turunan
//! hasil (AC2, AC5). Membuka rekap mencatat E-05 (klasifikasi kehadiran menunggu L-18), ekspor CSV mencatat E-12 dengan
//! sel rumus dinetralkan (AC3); keduanya hanya untuk peserta perusahaan pemanggil, pesanan perusahaan lain `404` (AC4),
//! respons `no-store` dan berkas tidak disimpan di server (AC6). Ringkasan hasil (US-1914, PT-65) tidak ditampilkan di
//! rekap. Peserta yang baris snapshot-nya dihapus atau dianonimkan dikirim ke HR tanpa nama dan nomor induk
//! (`registered: false`) di rekap dan ekspor, ditulis "Peserta tidak lagi terdaftar" (KEPUTUSAN-3106, TD-2081), dan
//! diurutkan sesudah peserta terdaftar menurut ID peserta, bukan nama, supaya posisinya tidak membocorkan huruf awal nama
//! (TD-2122, `SnapshotOrder::Hr`). Daftar Back Office tidak berubah (DTO terpisah, data pencocokan laporan klinik, urut
//! nama untuk semua baris; KEPUTUSAN-3202).
//!
//! Belum dibangun (menunggu keputusan, tidak dikarang): batas akhir pencatatan atau koreksi setelah pesanan Selesai,
//! cara pencocokan identitas di lokasi (PT-66), dan penutupan pesanan menjadi Selesai.

use super::domain::ParticipantIdentity;
use super::participant_repo::{self as snapshot_repo, SnapshotCursor, SnapshotOrder};
use super::repo as order_repo;
use super::service::{corrupt, db_error, page_size, require_active};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::invitation::domain::{HrInvitationStatus, InvitationSettings};
use crate::modules::corporate::invitation::service::{
    self as invitation_service, HrInvitationView,
};
use crate::modules::corporate::policy;
use crate::modules::lab_result::api as lab_result_api;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{CorporateScope, Principal, corporate_object};
use envelope::{FieldError, Meta};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use time::OffsetDateTime;

/// Pola rute rekap HR (security log; bukan URL berisi ID).
pub(super) const RECAP_ROUTE: &str = "/v1/corporate/orders/{corporate_order_id}/attendance";
/// Pola rute ekspor CSV HR.
pub(super) const EXPORT_ROUTE: &str = "/v1/corporate/orders/{corporate_order_id}/attendance-export";
/// Pola rute kehadiran Back Office.
pub(super) const BACKOFFICE_ROUTE: &str =
    "/backoffice/v1/corporate-orders/{corporate_order_id}/attendance";

const VIEWED_ACTION: &str = "corporate_attendance_viewed";
const EXPORTED_ACTION: &str = "corporate_attendance_exported";
const RECORDED_ACTION: &str = "corporate_attendance_recorded";

/// Batas catatan per permintaan Back Office (satu halaman daftar, paling banyak 100).
pub(super) const MAX_BACKOFFICE_RECORDS: usize = 100;
/// Batas catatan per pesan rekanan (sama dengan batas butir pesan slot, ADR-014 butir 7).
pub const MAX_PARTNER_RECORDS: usize = 500;

/// Objek audit kehadiran: ID objek = ID pesanan; field hanya status dan jumlah (tanpa nama peserta).
static ATTENDANCE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_order_attendance",
    &[
        FieldRule::value("attendance_status"),
        FieldRule::value("recorded_count"),
        FieldRule::value("identity_confirmed"),
    ],
);

/// Status kehadiran yang dapat dicatat (KEPUTUSAN-1788).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AttendanceStatus {
    /// Peserta datang dan pemeriksaan dimulai pada hari layanan.
    Attended,
    /// Peserta tidak hadir.
    Absent,
}

impl AttendanceStatus {
    /// Nilai tersimpan.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Attended => "attended",
            Self::Absent => "absent",
        }
    }

    /// Dari nilai tersimpan atau masukan; selain dua nilai itu `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "attended" => Some(Self::Attended),
            "absent" => Some(Self::Absent),
            _ => None,
        }
    }
}

/// Status kehadiran untuk tampilan: dua status tersimpan atau belum dicatat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttendanceState {
    Attended,
    Absent,
    NotRecorded,
}

impl From<Option<AttendanceStatus>> for AttendanceState {
    fn from(s: Option<AttendanceStatus>) -> Self {
        match s {
            Some(AttendanceStatus::Attended) => Self::Attended,
            Some(AttendanceStatus::Absent) => Self::Absent,
            None => Self::NotRecorded,
        }
    }
}

/// Pencatat baris kehadiran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttendanceSource {
    /// Klinik pelaksana lewat Partner Integration API.
    Partner,
    /// Layanan Pelanggan di Back Office.
    Backoffice,
}

impl AttendanceSource {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "partner" => Some(Self::Partner),
            "backoffice" => Some(Self::Backoffice),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------- repo

/// Baris kehadiran berlaku (tanpa pengganti) satu peserta.
struct CurrentRow {
    id: Uuid,
    corporate_participant_id: Uuid,
    status: String,
    source: String,
    identity_confirmed: bool,
    created_at: OffsetDateTime,
}

/// Kehadiran berlaku satu peserta.
#[derive(Debug, Clone, Copy)]
pub(super) struct Current {
    id: Uuid,
    pub(super) status: AttendanceStatus,
    pub(super) source: AttendanceSource,
    /// Identitas peserta dicocokkan di lokasi (US-1915 AC4).
    pub(super) identity_confirmed: bool,
    pub(super) recorded_at: OffsetDateTime,
}

/// Kehadiran berlaku semua peserta pesanan `order_id` milik `client_id`, per ID peserta perusahaan.
async fn current_rows(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<HashMap<Uuid, Current>, CorporateError> {
    let rows = sqlx::query_as!(
        CurrentRow,
        r#"SELECT a.id, a.corporate_participant_id, a.status, a.source, a.identity_confirmed, a.created_at
           FROM app.corporate_order_attendance a
           WHERE a.corporate_order_id = $1 AND a.corporate_client_id = $2
             AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance n
                              WHERE n.previous_id = a.id AND n.corporate_order_id = a.corporate_order_id
                                AND n.corporate_participant_id = a.corporate_participant_id)"#,
        order_id,
        client_id,
    )
    .fetch_all(conn)
    .await
    .map_err(db_error)?;
    let mut out = HashMap::with_capacity(rows.len());
    for r in rows {
        let current = Current {
            id: r.id,
            status: AttendanceStatus::parse(&r.status)
                .ok_or_else(|| corrupt("attendance_status"))?,
            source: AttendanceSource::parse(&r.source)
                .ok_or_else(|| corrupt("attendance_source"))?,
            identity_confirmed: r.identity_confirmed,
            recorded_at: r.created_at,
        };
        // Rantai lurus (uq_co_attendance_previous): satu baris berlaku per peserta.
        if out.insert(r.corporate_participant_id, current).is_some() {
            return Err(corrupt("attendance_chain"));
        }
    }
    Ok(out)
}

/// Status pesanan dan apakah hari layanan sudah tiba menurut `now` (tanggal di zona jadwal; `None` = belum berjadwal).
/// Jadwal = jadwal berlaku (revisi terakhir `corporate_order_schedule_change`, atau jadwal awal; KEPUTUSAN-1791) dari
/// fungsi SQL bersama `app.fn_co_effective_schedule` (migrasi `20261229300000`, TD-2817), fungsi yang sama dengan
/// penjaga database `fn_co_attendance_guard`, `fn_co_result_summary_guard`, dan `fn_co_schedule_change_guard`.
pub(super) struct OrderGate {
    pub(super) status: String,
    pub(super) service_day_reached: Option<bool>,
}

/// Gerbang pesanan tanpa kunci (baca HR dan Back Office).
pub(super) async fn order_gate(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<Option<OrderGate>, CorporateError> {
    sqlx::query_as!(
        OrderGate,
        r#"SELECT st.status,
                  ($3::timestamptz AT TIME ZONE es.time_zone)::date >= (es.starts_at AT TIME ZONE es.time_zone)::date
                    AS "service_day_reached?"
           FROM app.corporate_order_state st
           LEFT JOIN LATERAL app.fn_co_effective_schedule(st.corporate_order_id, st.corporate_client_id) es ON true
           WHERE st.corporate_order_id = $1 AND st.corporate_client_id = $2"#,
        order_id,
        client_id,
        now,
    )
    .fetch_optional(conn)
    .await
    .map_err(db_error)
}

/// Gerbang pesanan dengan kunci proyeksi status (`FOR UPDATE`) di transaksi penulisan.
pub(super) async fn lock_order_gate(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<Option<OrderGate>, CorporateError> {
    sqlx::query_as!(
        OrderGate,
        r#"SELECT st.status,
                  ($3::timestamptz AT TIME ZONE es.time_zone)::date >= (es.starts_at AT TIME ZONE es.time_zone)::date
                    AS "service_day_reached?"
           FROM app.corporate_order_state st
           LEFT JOIN LATERAL app.fn_co_effective_schedule(st.corporate_order_id, st.corporate_client_id) es ON true
           WHERE st.corporate_order_id = $1 AND st.corporate_client_id = $2
           FOR UPDATE OF st"#,
        order_id,
        client_id,
        now,
    )
    .fetch_optional(conn)
    .await
    .map_err(db_error)
}

/// Rekap dan pencatatan hanya untuk pesanan Terjadwal atau Selesai (US-1912 AC1).
fn check_viewable(gate: &OrderGate) -> Result<(), CorporateError> {
    match gate.status.as_str() {
        "scheduled" | "completed" => Ok(()),
        _ => Err(CorporateError::AttendanceUnavailable),
    }
}

/// Pencatatan: [`check_viewable`] lalu hari layanan jadwal berlaku sudah tiba (KEPUTUSAN-1788), KECUALI setiap peserta
/// yang dicatat sudah tercatat Hadir (`all_attended`: baris berlaku tanpa pengganti berstatus `attended` untuk peserta
/// itu di pesanan ini) dan pesanan punya jadwal: kehadirannya boleh dikoreksi sebelum hari jadwal yang diundur
/// (KEPUTUSAN-4032, jadwal diundur sesudah sebagian peserta hadir). Tanpa jadwal tetap ditolak
/// (gagal-tertutup). Penjaga database `fn_co_attendance_guard` mengulang syarat yang sama per baris.
fn check_recordable(gate: &OrderGate, all_attended: bool) -> Result<(), CorporateError> {
    check_viewable(gate)?;
    match gate.service_day_reached {
        Some(true) => Ok(()),
        Some(false) if all_attended => Ok(()),
        _ => Err(CorporateError::AttendanceBeforeServiceDay),
    }
}

/// Satu baris snapshot peserta pesanan untuk rekap dan Back Office.
pub(super) struct SnapshotRow {
    pub(super) id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    pub(super) full_name: String,
    pub(super) email: Option<String>,
    pub(super) birth_date: time::Date,
    pub(super) employee_number: Option<String>,
    /// Baris sudah dihapus atau dianonimkan (`deleted_at` atau `anonymized_at` terisi; KEPUTUSAN-3106).
    pub(super) removed: bool,
    /// Bagian urutan baris ini menurut urutan query: `removed` untuk [`SnapshotOrder::Hr`], selalu `false` untuk
    /// [`SnapshotOrder::Backoffice`].
    pub(super) sort_removed: bool,
    /// Kunci nama urutan query (`''` bila `sort_removed`, selain itu `lower(full_name)`) untuk kursor (TD-2240).
    pub(super) name_key: String,
}

impl SnapshotRow {
    /// Kursor sesudah baris ini, dalam urutan query yang membacanya.
    pub(super) fn cursor(&self) -> SnapshotCursor {
        SnapshotCursor {
            removed: self.sort_removed,
            name_key: self.name_key.clone(),
            participant_id: self.corporate_participant_id,
        }
    }

    /// Identitas yang boleh dikirim ke HR: tanpa nama dan nomor induk bila baris sudah dihapus atau dianonimkan
    /// (KEPUTUSAN-3106, TD-2081). Daftar Back Office membaca `full_name` langsung (data pencocokan laporan klinik).
    pub(super) fn hr_identity(&self) -> ParticipantIdentity {
        ParticipantIdentity::of(
            self.full_name.clone(),
            self.employee_number.clone(),
            self.removed,
        )
    }
}

/// Satu halaman snapshot peserta pesanan menurut urutan `order` sesudah kursor (TD-2122): HR = peserta terdaftar urut
/// nama lalu ID peserta, lalu yang tidak lagi terdaftar urut ID peserta; Back Office = urut nama lalu ID peserta.
pub(super) async fn snapshot_page(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    order: SnapshotOrder,
    after: Option<&SnapshotCursor>,
    limit: i64,
) -> Result<Vec<SnapshotRow>, CorporateError> {
    let (after_removed, after_key, after_id) = SnapshotCursor::binds(after);
    sqlx::query_as!(
        SnapshotRow,
        r#"SELECT p.id, p.corporate_participant_id, p.full_name, p.email, p.birth_date, p.employee_number,
                  (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL) AS "removed!",
                  g.gone AS "sort_removed!", CASE WHEN g.gone THEN '' ELSE lower(p.full_name) END AS "name_key!"
           FROM app.corporate_order_participant p
           CROSS JOIN LATERAL (
             SELECT ($3::bool AND (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL)) AS gone
           ) g
           WHERE p.corporate_order_id = $1 AND p.corporate_client_id = $2
             AND ($4::bool IS NULL OR $5::text IS NULL OR $6::uuid IS NULL
                  OR (g.gone, CASE WHEN g.gone THEN '' ELSE lower(p.full_name) END, p.corporate_participant_id)
                     > ($4, $5, $6))
           ORDER BY g.gone, CASE WHEN g.gone THEN '' ELSE lower(p.full_name) END, p.corporate_participant_id
           LIMIT $7"#,
        order_id,
        client_id,
        order.removed_last(),
        after_removed,
        after_key,
        after_id,
        limit,
    )
    .fetch_all(conn)
    .await
    .map_err(db_error)
}

/// Pemilik pesanan `order_id` (tanpa filter tenant; untuk `authz::corporate_object` dan rute Back Office).
pub(super) async fn order_owner(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<Uuid>, CorporateError> {
    order_repo::order_owner(pool, order_id)
        .await
        .map_err(db_error)
}

/// Satu peserta yang akan dicatat (sudah diterjemahkan ke pesanan dan perusahaannya).
#[derive(Debug, Clone, Copy)]
struct Target {
    order_id: Uuid,
    client_id: Uuid,
    participant_id: Uuid,
    status: AttendanceStatus,
    identity_confirmed: bool,
}

/// Pelaku pencatatan.
#[derive(Debug, Clone, Copy)]
enum Recorder {
    Partner(Uuid),
    Account(Uuid),
}

async fn insert_row(
    conn: &mut PgConnection,
    recorder: Recorder,
    t: &Target,
    previous_id: Option<Uuid>,
    correlation_id: CorrelationId,
) -> Result<(), CorporateError> {
    let (source, recorded_by, partner_id) = match recorder {
        Recorder::Partner(p) => ("partner", None, Some(p)),
        Recorder::Account(a) => ("backoffice", Some(a), None),
    };
    sqlx::query!(
        "INSERT INTO app.corporate_order_attendance \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, \
              partner_id, previous_id, correlation_id, identity_confirmed) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        new_id(),
        t.order_id,
        t.participant_id,
        t.client_id,
        t.status.as_str(),
        source,
        recorded_by,
        partner_id,
        previous_id,
        correlation_id.as_uuid(),
        t.identity_confirmed,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(|e| insert_error(e.as_database_error().map(|d| (d.kind(), d.constraint()))))
}

/// Galat sisipan kehadiran. Penjaga database `tg_co_attendance_guard` membaca status dan jadwal berlaku dengan snapshot
/// pernyataan INSERT, jadi ia dapat menolak walau gerbang aplikasi lolos: perubahan status atau jadwal yang di-commit
/// selama pencatat menunggu kunci proyeksi pesanan tidak terlihat oleh snapshot gerbang (TD-2781). Penolakan itu
/// dijawab dengan kode yang sama dengan gerbang aplikasi (`409` `3290`/`3291`), bukan "coba lagi": mengulang permintaan
/// akan ditolak gerbang dengan sebab yang sama. Rantai bercabang (UQ, pencatat lain menang lebih dulu) dan CHECK lain
/// tetap `409` `3005` (transaksi batal, coba lagi).
fn insert_error(db: Option<(sqlx::error::ErrorKind, Option<&str>)>) -> CorporateError {
    guard_insert_error(db, |constraint| match constraint {
        "ck_co_attendance_service_day" => Some(CorporateError::AttendanceBeforeServiceDay),
        "ck_co_attendance_order_status" => Some(CorporateError::AttendanceUnavailable),
        _ => None,
    })
}

/// Pemetaan bersama galat sisipan baris yang dijaga gerbang pesanan (kehadiran dan ringkasan hasil, pola TD-2781):
/// CHECK yang dikenali `gate` (penjaga status/hari layanan) = kode gerbang aplikasi; UQ dan CHECK lain = `409` `3005`
/// (transaksi batal, coba lagi); galat lain = `503` `9003`.
pub(super) fn guard_insert_error(
    db: Option<(sqlx::error::ErrorKind, Option<&str>)>,
    gate: impl FnOnce(&str) -> Option<CorporateError>,
) -> CorporateError {
    use sqlx::error::ErrorKind;
    match db {
        Some((ErrorKind::CheckViolation, constraint)) => constraint
            .and_then(gate)
            .unwrap_or(CorporateError::StatusConflict),
        Some((ErrorKind::UniqueViolation, _)) => CorporateError::StatusConflict,
        _ => CorporateError::Database,
    }
}

/// Hasil pencatatan satu permintaan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttendanceCounts {
    /// Baris baru (status atau konfirmasi identitas berubah, atau baru dicatat).
    pub recorded: u64,
    /// Status dan konfirmasi identitas sama dengan baris berlaku (tidak ditulis).
    pub unchanged: u64,
}

/// Menulis `targets` (satu pesanan per kelompok, urut ID pesanan) di transaksi `conn`. Gerbang tiap pesanan diperiksa
/// dengan kunci lebih dulu; satu pesanan gagal = seluruh permintaan batal. Mengembalikan jumlah dan event E-09.
async fn write(
    conn: &mut PgConnection,
    recorder: Recorder,
    actor: &Actor,
    context: &AuditContext,
    correlation_id: CorrelationId,
    targets: &[Target],
    now: OffsetDateTime,
) -> Result<(AttendanceCounts, Vec<AuditEvent>), CorporateError> {
    let mut by_order: BTreeMap<(Uuid, Uuid), Vec<&Target>> = BTreeMap::new();
    for t in targets {
        by_order
            .entry((t.order_id, t.client_id))
            .or_default()
            .push(t);
    }
    let mut counts = AttendanceCounts::default();
    let mut events = Vec::new();
    for ((order_id, client_id), group) in by_order {
        let gate = lock_order_gate(&mut *conn, client_id, order_id, now)
            .await?
            .ok_or(CorporateError::NotFound)?;
        check_viewable(&gate)?;
        let current = current_rows(&mut *conn, client_id, order_id).await?;
        // Dibaca di bawah kunci proyeksi pesanan yang sama dengan perubahan jadwal dan pencatat lain.
        let all_attended = group.iter().all(|t| {
            current
                .get(&t.participant_id)
                .is_some_and(|c| c.status == AttendanceStatus::Attended)
        });
        check_recordable(&gate, all_attended)?;
        let mut changed: BTreeMap<(AttendanceStatus, bool), Vec<Uuid>> = BTreeMap::new();
        for t in group {
            let now_current = current.get(&t.participant_id);
            if now_current.map(|c| (c.status, c.identity_confirmed))
                == Some((t.status, t.identity_confirmed))
            {
                counts.unchanged = counts.unchanged.saturating_add(1);
                continue;
            }
            insert_row(
                &mut *conn,
                recorder,
                t,
                now_current.map(|c| c.id),
                correlation_id,
            )
            .await?;
            // TD-2701: baris berlaku baru Hadir + identitas dikonfirmasi dapat merilis hasil lab yang ditahan; akun
            // tertaut diberi tahu di transaksi yang sama, tepat satu kali per hasil (penanda di modul lab_result).
            if t.status == AttendanceStatus::Attended && t.identity_confirmed {
                lab_result_api::notify_released_corporate_results_in_tx(
                    &mut *conn,
                    client_id,
                    order_id,
                    t.participant_id,
                    now,
                )
                .await
                .map_err(|e| match e {
                    lab_result_api::ReleaseNoticeError::Unavailable => CorporateError::Database,
                    lab_result_api::ReleaseNoticeError::Internal(w) => CorporateError::Internal(w),
                })?;
            }
            counts.recorded = counts.recorded.saturating_add(1);
            changed
                .entry((t.status, t.identity_confirmed))
                .or_default()
                .push(t.participant_id);
        }
        for (recorded, participants) in changed {
            events.push(recorded_event(
                actor.clone(),
                context,
                client_id,
                order_id,
                recorded,
                &participants,
            )?);
        }
    }
    Ok((counts, events))
}

pub(super) fn code(v: &str) -> Result<Code, CorporateError> {
    Code::new(v).map_err(|_| CorporateError::Internal("audit_code"))
}

fn recorded_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    order_id: Uuid,
    (status, identity_confirmed): (AttendanceStatus, bool),
    participants: &[Uuid],
) -> Result<AuditEvent, CorporateError> {
    let n = i64::try_from(participants.len()).map_err(|_| CorporateError::Internal("count"))?;
    let mut e = AuditEvent::new(
        EventCode::E09,
        code(RECORDED_ACTION)?,
        actor,
        ObjectRef::with_uuid(&ATTENDANCE_POLICY, order_id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "attendance_status",
        None,
        Some(Value::code(status.as_str()).map_err(|_| CorporateError::Internal("audit_value"))?),
    ))
    .change(FieldChange::new(
        "recorded_count",
        None,
        Some(Value::Int(n)),
    ))
    .change(FieldChange::new(
        "identity_confirmed",
        None,
        Some(Value::Bool(identity_confirmed)),
    ));
    for p in participants {
        e = e.subject(Subject::corporate_participant(*p));
    }
    Ok(e)
}

pub(super) fn audited<T>(
    r: Result<T, AuditedTxError<CorporateError>>,
) -> Result<T, CorporateError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    })
}

// ---------------------------------------------------------------- rekanan (Partner Integration API)

/// Satu catatan dari rekanan: `participant_ref` (ID baris snapshot di `order_scheduled`), status, dan konfirmasi
/// identitas di lokasi.
#[derive(Debug, Clone, Copy)]
pub struct PartnerAttendanceRecord {
    /// ID peserta dalam pesanan yang dikirim di `order_scheduled` (US-1917).
    pub participant_ref: Uuid,
    /// Status yang dicatat klinik.
    pub status: AttendanceStatus,
    /// Klinik menyatakan identitas peserta sudah dicocokkan di lokasi (US-1915 AC4); hanya untuk Hadir.
    pub identity_confirmed: bool,
}

/// Galat pencatatan oleh rekanan.
#[derive(Debug)]
pub enum PartnerAttendanceError {
    /// Indeks catatan yang `participant_ref`-nya tidak dikenal untuk rekanan ini (tidak ada, peserta pesanan rekanan lain,
    /// atau sudah dihapus/dianonimkan): seluruh pesan ditolak `422`, jawaban sama untuk semua sebab (ADR-014 butir 3).
    UnknownReferences(Vec<usize>),
    /// Pesanan tidak Terjadwal atau Selesai (`409` `3290`).
    OrderNotRecordable,
    /// Hari layanan belum tiba (`409` `3291`).
    BeforeServiceDay,
    /// Penulisan bersaing atau database tidak tersedia: rekanan mengirim ulang dengan kunci yang sama.
    Unavailable,
    /// Galat tak terduga.
    Internal(&'static str),
}

impl From<CorporateError> for PartnerAttendanceError {
    fn from(e: CorporateError) -> Self {
        match e {
            CorporateError::AttendanceUnavailable => Self::OrderNotRecordable,
            CorporateError::AttendanceBeforeServiceDay => Self::BeforeServiceDay,
            CorporateError::Database | CorporateError::StatusConflict => Self::Unavailable,
            CorporateError::Internal(w) => Self::Internal(w),
            _ => Self::Internal("partner_attendance"),
        }
    }
}

/// Peserta snapshot yang dikenali untuk rekanan pemanggil.
struct KnownRef {
    id: Uuid,
    corporate_order_id: Uuid,
    corporate_participant_id: Uuid,
    corporate_client_id: Uuid,
}

/// Mencatat kehadiran dari rekanan `partner_id` di transaksi beraudit pemanggil (gateway integrasi, setelah baris
/// rekanan dikunci dan kunci idempotensi diperiksa). `participant_ref` dicari hanya di pesanan yang rekanan
/// pelaksananya `partner_id` (ADR-014 butir 3, US-1917 AC3). Mengembalikan jumlah dan event E-09 (kosong = tidak ada
/// perubahan; pemanggil tidak boleh menulis transaksi beraudit tanpa event).
pub async fn record_partner_attendance(
    conn: &mut PgConnection,
    partner_id: Uuid,
    records: &[PartnerAttendanceRecord],
    correlation_id: CorrelationId,
    client_ip: Option<IpAddr>,
    now: OffsetDateTime,
) -> Result<(AttendanceCounts, Vec<AuditEvent>), PartnerAttendanceError> {
    let refs: Vec<Uuid> = records.iter().map(|r| r.participant_ref).collect();
    let known = sqlx::query_as!(
        KnownRef,
        r#"SELECT p.id, p.corporate_order_id, p.corporate_participant_id, p.corporate_client_id
           FROM app.corporate_order_participant p
           JOIN app.corporate_order o ON o.id = p.corporate_order_id AND o.corporate_client_id = p.corporate_client_id
           WHERE p.id = ANY($1) AND o.partner_id = $2 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL"#,
        &refs,
        partner_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|_| PartnerAttendanceError::Unavailable)?;
    let by_ref: HashMap<Uuid, &KnownRef> = known.iter().map(|k| (k.id, k)).collect();
    let unknown: Vec<usize> = records
        .iter()
        .enumerate()
        .filter(|(_, r)| !by_ref.contains_key(&r.participant_ref))
        .map(|(i, _)| i)
        .collect();
    if !unknown.is_empty() {
        return Err(PartnerAttendanceError::UnknownReferences(unknown));
    }
    let targets: Vec<Target> = records
        .iter()
        .filter_map(|r| {
            by_ref.get(&r.participant_ref).map(|k| Target {
                order_id: k.corporate_order_id,
                client_id: k.corporate_client_id,
                participant_id: k.corporate_participant_id,
                status: r.status,
                identity_confirmed: r.identity_confirmed,
            })
        })
        .collect();
    let actor = Actor::partner_system(partner_id);
    let source = Source::component(SourceComponent::Integration);
    let context = AuditContext::new(
        correlation_id,
        match client_ip {
            Some(ip) => source.ip(ip),
            None => source,
        },
    );
    Ok(write(
        conn,
        Recorder::Partner(partner_id),
        &actor,
        &context,
        correlation_id,
        &targets,
        now,
    )
    .await?)
}

/// Validasi bentuk pesan rekanan yang tidak bergantung data: 1-[`MAX_PARTNER_RECORDS`] catatan, `participant_ref` tidak
/// berulang, konfirmasi identitas hanya untuk Hadir. Galat per field `records[i].<isian>`.
pub fn validate_partner_records(
    records: &[PartnerAttendanceRecord],
) -> Result<(), Vec<FieldError>> {
    if records.is_empty() || records.len() > MAX_PARTNER_RECORDS {
        return Err(vec![FieldError::new(
            "records",
            "out_of_range",
            "Jumlah catatan harus 1 sampai 500",
        )]);
    }
    let mut errors =
        identity_without_attendance(records.iter().map(|r| (r.status, r.identity_confirmed)));
    if let Err(dup) = duplicate_refs(records.iter().map(|r| r.participant_ref), "participant_ref") {
        errors.extend(dup);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Konfirmasi identitas untuk peserta yang tidak Hadir (US-1915 AC4: konfirmasi hanya bagian dari catatan Hadir).
pub(super) fn identity_without_attendance(
    records: impl Iterator<Item = (AttendanceStatus, bool)>,
) -> Vec<FieldError> {
    records
        .enumerate()
        .filter(|(_, (status, confirmed))| *confirmed && *status != AttendanceStatus::Attended)
        .map(|(i, _)| {
            FieldError::new(
                format!("records[{i}].identity_confirmed"),
                "requires_attended",
                "Konfirmasi identitas hanya untuk peserta yang hadir",
            )
        })
        .collect()
}

pub(super) fn duplicate_refs(
    refs: impl Iterator<Item = Uuid>,
    field: &str,
) -> Result<(), Vec<FieldError>> {
    let mut seen = HashSet::new();
    let errors: Vec<FieldError> = refs
        .enumerate()
        .filter(|(_, r)| !seen.insert(*r))
        .map(|(i, _)| {
            FieldError::new(
                format!("records[{i}].{field}"),
                "duplicate",
                "Peserta yang sama dikirim lebih dari sekali",
            )
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

// ---------------------------------------------------------------- HR (US-1912)

/// Jumlah per status kehadiran untuk seluruh peserta pesanan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct RecapCounts {
    pub(super) total: i64,
    pub(super) attended: i64,
    pub(super) absent: i64,
    pub(super) not_recorded: i64,
}

fn counts_of(total: i64, current: &HashMap<Uuid, Current>) -> RecapCounts {
    let attended = current
        .values()
        .filter(|c| c.status == AttendanceStatus::Attended)
        .count();
    let absent = current.len().saturating_sub(attended);
    let attended = i64::try_from(attended).unwrap_or(i64::MAX);
    let absent = i64::try_from(absent).unwrap_or(i64::MAX);
    RecapCounts {
        total,
        attended,
        absent,
        not_recorded: total.saturating_sub(attended).saturating_sub(absent).max(0),
    }
}

/// Satu peserta di rekap HR: tanpa kontak, tanpa data akun pasien, tanpa data hasil (AC2).
pub(super) struct RecapItem {
    pub(super) participant_id: Uuid,
    /// Tanpa nama dan nomor induk bila peserta tidak lagi terdaftar (KEPUTUSAN-3106).
    pub(super) identity: ParticipantIdentity,
    pub(super) invitation: HrInvitationView,
    pub(super) attendance: AttendanceState,
    pub(super) recorded_at: Option<OffsetDateTime>,
}

/// Rekap kehadiran satu halaman.
pub(super) struct RecapView {
    pub(super) counts: RecapCounts,
    pub(super) items: Vec<RecapItem>,
    pub(super) meta: Meta,
}

pub(super) fn cursor_error() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "cursor",
        "invalid_format",
        "Cursor tidak valid",
    )])
}

pub(super) fn hr_actor(principal: &Principal) -> Result<Actor, CorporateError> {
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

pub(super) fn client_ip(
    principal: &Principal,
    route: &'static str,
) -> Result<IpAddr, CorporateError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

/// Pesanan `order_id` milik perusahaan pemanggil (perusahaan lain = `404`, percobaannya tercatat).
pub(super) async fn owned_order(
    pool: &PgPool,
    scope: &CorporateScope,
    route: &'static str,
    order_id: Uuid,
) -> Result<Uuid, CorporateError> {
    require_active(scope)?;
    let owner = order_owner(pool, order_id).await?;
    corporate_object(scope, route, owner, |c| *c).map_err(|_| CorporateError::NotFound)
}

/// Kursor klien untuk daftar urutan `order` pesanan `order_id` (TD-2240): bentuknya sah untuk urutan dan pesanan ini
/// ([`SnapshotCursor::decode`]) dan pesertanya ada di snapshot pesanan; selain itu `422` `cursor`.
async fn read_cursor(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    order: SnapshotOrder,
    raw: Option<&str>,
) -> Result<Option<SnapshotCursor>, CorporateError> {
    let Some(text) = raw else {
        return Ok(None);
    };
    let c = SnapshotCursor::decode(text, order, order_id).ok_or_else(cursor_error)?;
    if snapshot_repo::snapshot_contains(pool, client_id, order_id, c.participant_id)
        .await
        .map_err(db_error)?
    {
        Ok(Some(c))
    } else {
        Err(cursor_error())
    }
}

/// Parameter halaman yang sudah dibaca handler: `(cursor, limit)` atau galat query.
pub(super) type PageParams<'a> = Result<(Option<&'a str>, Option<i64>), CorporateError>;

/// Halaman snapshot berikutnya menurut urutan `order` beserta penanda halaman. Kursor = posisi utuh baris terakhir
/// halaman sebelumnya (bagian, kunci nama, ID peserta; TD-2240), tidak dibaca ulang dari baris yang bisa berubah.
pub(super) async fn page(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    order: SnapshotOrder,
    params: PageParams<'_>,
) -> Result<(Vec<SnapshotRow>, Meta), CorporateError> {
    let (cursor, limit) = params?;
    let limit = page_size(limit)?;
    let after = read_cursor(pool, client_id, order_id, order, cursor).await?;
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let mut rows = snapshot_page(
        &mut conn,
        client_id,
        order_id,
        order,
        after.as_ref(),
        limit.saturating_add(1),
    )
    .await?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| r.cursor().encode(order, order_id))
    } else {
        None
    };
    Ok((
        rows,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Rekap kehadiran pesanan `order_id` perusahaan pemanggil (US-1912 AC1, AC2, AC4, AC5). E-05 (subjek = peserta di
/// halaman) di-commit sebelum data dikembalikan. Pesanan perusahaan lain `404` lebih dulu, apa pun query-nya.
pub(super) async fn recap(
    pool: &PgPool,
    clock: &dyn Clock,
    invitations: &InvitationSettings,
    scope: &CorporateScope,
    order_id: Uuid,
    params: PageParams<'_>,
) -> Result<RecapView, CorporateError> {
    let client_id = owned_order(pool, scope, RECAP_ROUTE, order_id).await?;
    let now = clock.now();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    check_viewable(&gate)?;
    let total = snapshot_repo::order_participant_count(pool, client_id, order_id)
        .await
        .map_err(db_error)?;
    let current = current_rows(&mut conn, client_id, order_id).await?;
    drop(conn);
    let (rows, meta) = page(pool, client_id, order_id, SnapshotOrder::Hr, params).await?;
    let keys: Vec<(Uuid, bool)> = rows
        .iter()
        .map(|r| (r.corporate_participant_id, r.email.is_some()))
        .collect();
    let mut views =
        invitation_service::hr_views(pool, now, invitations, client_id, order_id, &keys).await?;
    if !rows.is_empty() {
        let principal = scope.principal();
        let event = hr_event(
            EventCode::E05,
            VIEWED_ACTION,
            principal,
            RECAP_ROUTE,
            client_id,
            order_id,
            rows.iter().map(|r| r.corporate_participant_id),
        )?;
        commit_event(pool, clock, event).await?;
    }
    let items = rows
        .into_iter()
        .map(|r| {
            let invitation = views
                .remove(&r.corporate_participant_id)
                .ok_or(CorporateError::Internal("participant_invitation_missing"))?;
            let c = current.get(&r.corporate_participant_id);
            Ok(RecapItem {
                identity: r.hr_identity(),
                participant_id: r.corporate_participant_id,
                invitation,
                attendance: c.map(|c| c.status).into(),
                recorded_at: c.map(|c| c.recorded_at),
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    Ok(RecapView {
        counts: counts_of(total, &current),
        items,
        meta,
    })
}

fn hr_event(
    event_code: EventCode,
    action: &'static str,
    principal: &Principal,
    route: &'static str,
    client_id: Uuid,
    order_id: Uuid,
    subjects: impl Iterator<Item = Uuid>,
) -> Result<AuditEvent, CorporateError> {
    let ip = client_ip(principal, route)?;
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let mut e = AuditEvent::new(
        event_code,
        code(action)?,
        hr_actor(principal)?,
        ObjectRef::with_uuid(&ATTENDANCE_POLICY, order_id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(&context);
    for s in subjects {
        e = e.subject(Subject::corporate_participant(s));
    }
    Ok(e)
}

pub(super) async fn commit_event(
    pool: &PgPool,
    clock: &dyn Clock,
    event: AuditEvent,
) -> Result<(), CorporateError> {
    audited(
        in_audited_tx(pool, clock, move |_conn| {
            Box::pin(async move { Ok::<_, CorporateError>(((), vec![event])) })
        })
        .await,
    )
}

/// Berkas ekspor rekap (tidak disimpan di server, AC6).
pub(super) struct ExportFile {
    pub(super) filename: String,
    pub(super) body: String,
}

/// Label status undangan di berkas (sama dengan `web/korporat` `LABEL_STATUS_UNDANGAN`).
fn invitation_label(s: HrInvitationStatus) -> &'static str {
    match s {
        HrInvitationStatus::NotSent => "Belum dikirim",
        HrInvitationStatus::NoEmail => "Tanpa email",
        HrInvitationStatus::Queued => "Menunggu dikirim",
        HrInvitationStatus::Sent => "Terkirim",
        HrInvitationStatus::Expired => "Kedaluwarsa",
        HrInvitationStatus::SendFailed => "Gagal kirim",
        HrInvitationStatus::Accepted => "Diterima",
        HrInvitationStatus::Declined => "Ditolak",
        HrInvitationStatus::Cancelled => "Dibatalkan",
    }
}

fn attendance_label(s: AttendanceState) -> &'static str {
    match s {
        AttendanceState::Attended => "Hadir",
        AttendanceState::Absent => "Tidak hadir",
        AttendanceState::NotRecorded => "Belum dicatat",
    }
}

/// Isi CSV rekap: BOM UTF-8 (Excel), judul kolom, satu baris per peserta; setiap sel lewat `csv_safe::cell`
/// (penetralan rumus dan kutip RFC 4180, AC3).
fn csv_body(rows: &[(ParticipantIdentity, HrInvitationStatus, AttendanceState)]) -> String {
    let mut out = String::from("\u{FEFF}");
    let header = [
        "Nama",
        "Nomor induk karyawan",
        "Status undangan",
        "Status kehadiran",
    ];
    out.push_str(&csv_safe::line(
        &header.iter().map(|h| csv_safe::cell(h)).collect::<Vec<_>>(),
    ));
    for (identity, invitation, attendance) in rows {
        out.push_str(&csv_safe::line(&[
            csv_safe::cell(identity.export_name()),
            csv_safe::cell(identity.employee_number.as_deref().unwrap_or("")),
            csv_safe::cell(invitation_label(*invitation)),
            csv_safe::cell(attendance_label(*attendance)),
        ]));
    }
    out
}

/// Ekspor CSV rekap kehadiran pesanan `order_id` perusahaan pemanggil (US-1912 AC3, AC4, AC6): seluruh peserta
/// pesanan, E-12 (subjek = peserta di berkas) di-commit sebelum berkas dikirim.
pub(super) async fn export(
    pool: &PgPool,
    clock: &dyn Clock,
    invitations: &InvitationSettings,
    scope: &CorporateScope,
    order_id: Uuid,
) -> Result<ExportFile, CorporateError> {
    let client_id = owned_order(pool, scope, EXPORT_ROUTE, order_id).await?;
    let now = clock.now();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    check_viewable(&gate)?;
    let current = current_rows(&mut conn, client_id, order_id).await?;
    // Seluruh snapshot (jumlah peserta pesanan dibatasi maksimal paket, jauh di bawah batas subjek audit).
    let rows = snapshot_page(
        &mut conn,
        client_id,
        order_id,
        SnapshotOrder::Hr,
        None,
        i64::MAX,
    )
    .await?;
    drop(conn);
    if rows.len() > audit::MAX_SUBJECTS {
        return Err(CorporateError::Internal("attendance_export_too_many"));
    }
    let keys: Vec<(Uuid, bool)> = rows
        .iter()
        .map(|r| (r.corporate_participant_id, r.email.is_some()))
        .collect();
    let views =
        invitation_service::hr_views(pool, now, invitations, client_id, order_id, &keys).await?;
    let lines = rows
        .iter()
        .map(|r| {
            let invitation = views
                .get(&r.corporate_participant_id)
                .map(|v| v.status)
                .ok_or(CorporateError::Internal("participant_invitation_missing"))?;
            let attendance = current
                .get(&r.corporate_participant_id)
                .map(|c| c.status)
                .into();
            Ok((r.hr_identity(), invitation, attendance))
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    let body = csv_body(&lines);
    let event = hr_event(
        EventCode::E12,
        EXPORTED_ACTION,
        scope.principal(),
        EXPORT_ROUTE,
        client_id,
        order_id,
        rows.iter().map(|r| r.corporate_participant_id),
    )?;
    commit_event(pool, clock, event).await?;
    let short = order_id.simple().to_string();
    let short = short
        .get(short.len().saturating_sub(8)..)
        .unwrap_or("pesanan");
    Ok(ExportFile {
        filename: format!("kehadiran-{short}.csv"),
        body,
    })
}

// ---------------------------------------------------------------- Back Office (KEPUTUSAN-1788)

/// Satu peserta di daftar kehadiran Back Office: data minimal yang sama dengan yang diteruskan ke klinik (nama, tanggal
/// lahir) ditambah nomor induk karyawan untuk mencocokkan laporan klinik.
pub(super) struct BackofficeItem {
    pub(super) participant_ref: Uuid,
    pub(super) full_name: String,
    pub(super) birth_date: time::Date,
    pub(super) employee_number: Option<String>,
    pub(super) attendance: AttendanceState,
    pub(super) source: Option<AttendanceSource>,
    /// Identitas dicocokkan di lokasi menurut baris berlaku (US-1915 AC4); `false` bila belum dicatat.
    pub(super) identity_confirmed: bool,
    pub(super) recorded_at: Option<OffsetDateTime>,
}

/// Daftar kehadiran Back Office satu halaman.
pub(super) struct BackofficeView {
    pub(super) counts: RecapCounts,
    /// Hari layanan sudah tiba (tombol simpan aktif).
    pub(super) recordable: bool,
    pub(super) items: Vec<BackofficeItem>,
    pub(super) meta: Meta,
}

pub(super) fn require_recorder(principal: &Principal) -> Result<(), CorporateError> {
    // Pertahanan berlapis: middleware kebijakan rute sudah menolak sub-peran lain.
    if policy::holds_any(principal, policy::ATTENDANCE_RECORDER_ROLES) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            BACKOFFICE_ROUTE,
            AccessDenial::RoleNotAllowed,
        );
        Err(CorporateError::Forbidden)
    }
}

pub(super) fn admin_context(principal: &Principal) -> Result<AuditContext, CorporateError> {
    let ip = client_ip(principal, BACKOFFICE_ROUTE)?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

/// Daftar kehadiran pesanan `order_id` untuk Layanan Pelanggan (lintas perusahaan). E-05 (subjek = peserta di halaman)
/// di-commit sebelum data dikirim.
pub(super) async fn backoffice_list(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    order_id: Uuid,
    params: PageParams<'_>,
) -> Result<BackofficeView, CorporateError> {
    require_recorder(principal)?;
    let client_id = order_owner(pool, order_id)
        .await?
        .ok_or(CorporateError::NotFound)?;
    let now = clock.now();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    check_viewable(&gate)?;
    let total = snapshot_repo::order_participant_count(pool, client_id, order_id)
        .await
        .map_err(db_error)?;
    let current = current_rows(&mut conn, client_id, order_id).await?;
    drop(conn);
    let (rows, meta) = page(pool, client_id, order_id, SnapshotOrder::Backoffice, params).await?;
    if !rows.is_empty() {
        let context = admin_context(principal)?;
        let mut e = AuditEvent::new(
            EventCode::E05,
            code(VIEWED_ACTION)?,
            hr_actor(principal)?,
            ObjectRef::with_uuid(&ATTENDANCE_POLICY, order_id),
        )
        .tenant(client_id)
        .outcome(Outcome::success())
        .context(&context);
        for r in &rows {
            e = e.subject(Subject::corporate_participant(r.corporate_participant_id));
        }
        commit_event(pool, clock, e).await?;
    }
    let items = rows
        .into_iter()
        .map(|r| {
            let c = current.get(&r.corporate_participant_id);
            BackofficeItem {
                participant_ref: r.id,
                full_name: r.full_name,
                birth_date: r.birth_date,
                employee_number: r.employee_number,
                attendance: c.map(|c| c.status).into(),
                source: c.map(|c| c.source),
                identity_confirmed: c.is_some_and(|c| c.identity_confirmed),
                recorded_at: c.map(|c| c.recorded_at),
            }
        })
        .collect();
    Ok(BackofficeView {
        counts: counts_of(total, &current),
        recordable: gate.service_day_reached == Some(true),
        items,
        meta,
    })
}

/// Satu catatan dari Back Office.
pub(super) struct BackofficeRecord {
    pub(super) participant_ref: Uuid,
    pub(super) status: AttendanceStatus,
    /// Layanan Pelanggan menyatakan identitas dicocokkan di lokasi menurut laporan klinik (US-1915 AC4).
    pub(super) identity_confirmed: bool,
}

/// Validasi bentuk permintaan Back Office: 1-[`MAX_BACKOFFICE_RECORDS`] catatan, `participant_ref` tidak berulang.
pub(super) fn validate_backoffice_records(
    records: &[BackofficeRecord],
) -> Result<(), CorporateError> {
    if records.is_empty() || records.len() > MAX_BACKOFFICE_RECORDS {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "records",
            "out_of_range",
            "Jumlah catatan harus 1 sampai 100",
        )]));
    }
    let mut errors =
        identity_without_attendance(records.iter().map(|r| (r.status, r.identity_confirmed)));
    if let Err(dup) = duplicate_refs(records.iter().map(|r| r.participant_ref), "participant_ref") {
        errors.extend(dup);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(CorporateError::Validation(errors))
    }
}

/// Mencatat kehadiran dari laporan klinik oleh Layanan Pelanggan (KEPUTUSAN-1788) untuk pesanan `order_id`. Peserta di
/// luar snapshot pesanan ini = `422` per field. Satu transaksi beraudit E-09; tanpa perubahan = tanpa penulisan.
pub(super) async fn backoffice_record(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    order_id: Uuid,
    records: Vec<BackofficeRecord>,
) -> Result<AttendanceCounts, CorporateError> {
    require_recorder(principal)?;
    validate_backoffice_records(&records)?;
    let client_id = order_owner(pool, order_id)
        .await?
        .ok_or(CorporateError::NotFound)?;
    let now = clock.now();
    let actor = hr_actor(principal)?;
    let context = admin_context(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let submitted = u64::try_from(records.len()).unwrap_or(u64::MAX);
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let refs: Vec<Uuid> = records.iter().map(|r| r.participant_ref).collect();
            let known = sqlx::query!(
                "SELECT id, corporate_participant_id FROM app.corporate_order_participant \
                 WHERE id = ANY($1) AND corporate_order_id = $2 AND corporate_client_id = $3 \
                   AND deleted_at IS NULL AND anonymized_at IS NULL",
                &refs,
                order_id,
                client_id,
            )
            .fetch_all(&mut *conn)
            .await
            .map_err(db_error)?;
            let by_ref: HashMap<Uuid, Uuid> = known
                .into_iter()
                .map(|r| (r.id, r.corporate_participant_id))
                .collect();
            let unknown: Vec<FieldError> = records
                .iter()
                .enumerate()
                .filter(|(_, r)| !by_ref.contains_key(&r.participant_ref))
                .map(|(i, _)| {
                    FieldError::new(
                        format!("records[{i}].participant_ref"),
                        "unknown_participant",
                        "Peserta tidak ada di pesanan ini",
                    )
                })
                .collect();
            if !unknown.is_empty() {
                return Err(CorporateError::Validation(unknown));
            }
            let targets: Vec<Target> = records
                .iter()
                .filter_map(|r| {
                    by_ref.get(&r.participant_ref).map(|p| Target {
                        order_id,
                        client_id,
                        participant_id: *p,
                        status: r.status,
                        identity_confirmed: r.identity_confirmed,
                    })
                })
                .collect();
            let (counts, events) = write(
                &mut *conn,
                Recorder::Account(account_id),
                &actor,
                &context,
                correlation_id,
                &targets,
                now,
            )
            .await?;
            if events.is_empty() {
                // Tidak ada perubahan: tanpa penulisan dan tanpa event (pustaka audit menolak transaksi tanpa event).
                return Err(CorporateError::Internal(UNCHANGED));
            }
            Ok((counts, events))
        })
    })
    .await;
    match result {
        // Semua catatan sama dengan status berlaku: jawaban sukses tanpa penulisan.
        Err(AuditedTxError::Work(CorporateError::Internal(UNCHANGED))) => Ok(AttendanceCounts {
            recorded: 0,
            unchanged: submitted,
        }),
        other => audited(other),
    }
}

/// Penanda internal "tanpa perubahan" (bukan galat bagi pemanggil).
const UNCHANGED: &str = "attendance_unchanged";

#[cfg(test)]
mod tests {
    use super::*;
    use authz::AdminSubRole;

    fn gate(status: &str, reached: Option<bool>) -> OrderGate {
        OrderGate {
            status: status.into(),
            service_day_reached: reached,
        }
    }

    // trace: US-1912 AC1 (hanya Terjadwal atau Selesai), KEPUTUSAN-1788 (sejak hari layanan), KEPUTUSAN-4032
    #[test]
    fn attendance_is_open_for_scheduled_or_completed_orders_from_the_service_day() {
        for s in ["scheduled", "completed"] {
            assert!(check_viewable(&gate(s, Some(false))).is_ok());
            for all_attended in [false, true] {
                assert!(check_recordable(&gate(s, Some(true)), all_attended).is_ok());
            }
            let e = check_recordable(&gate(s, Some(false)), false).unwrap_err();
            assert!(matches!(e, CorporateError::AttendanceBeforeServiceDay));
            // Jadwal diundur: peserta yang sudah tercatat Hadir boleh dikoreksi sebelum hari baru.
            assert!(check_recordable(&gate(s, Some(false)), true).is_ok());
        }
        for s in [
            "awaiting_payment",
            "paid_awaiting_schedule",
            "cancelled",
            "closed_manually",
        ] {
            assert!(matches!(
                check_viewable(&gate(s, Some(true))).unwrap_err(),
                CorporateError::AttendanceUnavailable
            ));
            for all_attended in [false, true] {
                assert!(matches!(
                    check_recordable(&gate(s, Some(true)), all_attended).unwrap_err(),
                    CorporateError::AttendanceUnavailable
                ));
            }
        }
        // Tanpa jadwal: gagal-tertutup, juga untuk peserta yang sudah Hadir.
        for all_attended in [false, true] {
            assert!(matches!(
                check_recordable(&gate("scheduled", None), all_attended).unwrap_err(),
                CorporateError::AttendanceBeforeServiceDay
            ));
        }
    }

    // trace: TD-2781 (penjaga database menolak sesudah gerbang aplikasi basi = kode gerbang yang sama, bukan 3005)
    #[test]
    fn guard_rejections_keep_the_gate_codes_and_other_conflicts_stay_retryable() {
        use sqlx::error::ErrorKind;
        let cases = [
            (
                Some((
                    ErrorKind::CheckViolation,
                    Some("ck_co_attendance_service_day"),
                )),
                "3291",
            ),
            (
                Some((
                    ErrorKind::CheckViolation,
                    Some("ck_co_attendance_order_status"),
                )),
                "3290",
            ),
            (
                Some((
                    ErrorKind::CheckViolation,
                    Some("ck_co_attendance_executing_partner"),
                )),
                "3005",
            ),
            (
                Some((
                    ErrorKind::UniqueViolation,
                    Some("ck_co_attendance_service_day"),
                )),
                "3005",
            ),
            (Some((ErrorKind::UniqueViolation, None)), "3005"),
            (Some((ErrorKind::ForeignKeyViolation, None)), "9003"),
            (None, "9003"),
        ];
        for (db, want) in cases {
            let label = format!("{db:?}");
            let got = envelope::ApiError::response_code(&insert_error(db)).as_str();
            assert_eq!(got, want, "{label}");
        }
    }

    // trace: US-1912 AC1 (hadir, tidak hadir, belum dicatat)
    #[test]
    fn counts_split_the_order_into_attended_absent_and_not_recorded() {
        let mut current = HashMap::new();
        for (i, s) in [
            AttendanceStatus::Attended,
            AttendanceStatus::Attended,
            AttendanceStatus::Absent,
        ]
        .into_iter()
        .enumerate()
        {
            current.insert(
                new_id(),
                Current {
                    id: new_id(),
                    status: s,
                    source: if i == 0 {
                        AttendanceSource::Partner
                    } else {
                        AttendanceSource::Backoffice
                    },
                    identity_confirmed: false,
                    recorded_at: OffsetDateTime::UNIX_EPOCH,
                },
            );
        }
        assert_eq!(
            counts_of(10, &current),
            RecapCounts {
                total: 10,
                attended: 2,
                absent: 1,
                not_recorded: 7
            }
        );
        assert_eq!(counts_of(0, &HashMap::new()).not_recorded, 0);
    }

    // trace: US-1912 AC3 (sel rumus dinetralkan), AC2 (tanpa data hasil), KEPUTUSAN-3106 (peserta tidak lagi terdaftar)
    #[test]
    fn the_csv_neutralises_formulas_and_has_no_result_columns() {
        let body = csv_body(&[
            (
                ParticipantIdentity::of("=HYPERLINK(\"x\")".into(), Some("+62".into()), false),
                HrInvitationStatus::Accepted,
                AttendanceState::Attended,
            ),
            (
                ParticipantIdentity::of("Rahasia".into(), Some("EMP-9".into()), true),
                HrInvitationStatus::Sent,
                AttendanceState::Absent,
            ),
        ]);
        let text = body;
        assert!(text.starts_with('\u{FEFF}'));
        let mut lines = text.trim_start_matches('\u{FEFF}').split("\r\n");
        assert_eq!(
            lines.next(),
            Some("\"Nama\",\"Nomor induk karyawan\",\"Status undangan\",\"Status kehadiran\"")
        );
        assert_eq!(
            lines.next(),
            Some("\"'=HYPERLINK(\"\"x\"\")\",\"'+62\",\"Diterima\",\"Hadir\"")
        );
        // KEPUTUSAN-3106: tanpa nama dan nomor induk; status undangan dan kehadiran tetap.
        assert_eq!(
            lines.next(),
            Some("\"Peserta tidak lagi terdaftar\",\"\",\"Terkirim\",\"Tidak hadir\"")
        );
        assert!(!text.contains("Rahasia") && !text.contains("EMP-9"));
        let lower = text.to_lowercase();
        for banned in ["hasil", "result", "ringkasan", "tindak lanjut", "pdf"] {
            assert!(!lower.contains(banned), "{banned}");
        }
    }

    // trace: KEPUTUSAN-1788 (status yang dapat dicatat), ADR-014 butir 4 (validasi seluruh pesan)
    #[test]
    fn records_must_be_non_empty_bounded_and_unique() {
        assert_eq!(
            AttendanceStatus::parse("attended"),
            Some(AttendanceStatus::Attended)
        );
        assert_eq!(
            AttendanceStatus::parse("absent"),
            Some(AttendanceStatus::Absent)
        );
        assert_eq!(AttendanceStatus::parse("result_available"), None);
        assert!(validate_partner_records(&[]).is_err());
        let a = new_id();
        let rec = |r| PartnerAttendanceRecord {
            participant_ref: r,
            status: AttendanceStatus::Attended,
            identity_confirmed: false,
        };
        assert!(validate_partner_records(&[rec(a), rec(new_id())]).is_ok());
        let e = validate_partner_records(&[rec(a), rec(new_id()), rec(a)]).unwrap_err();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].field, "records[2].participant_ref");
        let many: Vec<_> = (0..=MAX_PARTNER_RECORDS).map(|_| rec(new_id())).collect();
        assert!(validate_partner_records(&many).is_err());
        let bo = |r| BackofficeRecord {
            participant_ref: r,
            status: AttendanceStatus::Absent,
            identity_confirmed: false,
        };
        let many: Vec<_> = (0..=MAX_BACKOFFICE_RECORDS).map(|_| bo(new_id())).collect();
        assert!(validate_backoffice_records(&many).is_err());
    }

    // trace: US-1915 AC4 (UP-87): konfirmasi identitas hanya bagian dari catatan Hadir; negatif untuk Tidak hadir di
    // pesan rekanan maupun Back Office, galat per indeks bersama galat rujukan berulang.
    #[test]
    fn identity_confirmation_is_only_for_attended_participants() {
        let rec = |r, status, identity_confirmed| PartnerAttendanceRecord {
            participant_ref: r,
            status,
            identity_confirmed,
        };
        let a = new_id();
        assert!(
            validate_partner_records(&[
                rec(a, AttendanceStatus::Attended, true),
                rec(new_id(), AttendanceStatus::Absent, false),
            ])
            .is_ok()
        );
        let e = validate_partner_records(&[
            rec(a, AttendanceStatus::Attended, true),
            rec(new_id(), AttendanceStatus::Absent, true),
            rec(a, AttendanceStatus::Attended, false),
        ])
        .unwrap_err();
        let fields: Vec<&str> = e.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "records[1].identity_confirmed",
                "records[2].participant_ref"
            ]
        );
        let bo = BackofficeRecord {
            participant_ref: new_id(),
            status: AttendanceStatus::Absent,
            identity_confirmed: true,
        };
        let Err(CorporateError::Validation(e)) = validate_backoffice_records(&[bo]) else {
            panic!("harus 422");
        };
        assert_eq!(e[0].field, "records[0].identity_confirmed");
        assert_eq!(e[0].code, "requires_attended");
    }

    // trace: ADR-009 butir 7 (kode aksi sah), KEPUTUSAN-1781 (Layanan Pelanggan)
    #[test]
    fn audit_actions_are_valid_codes_and_only_customer_service_records() {
        for a in [VIEWED_ACTION, EXPORTED_ACTION, RECORDED_ACTION] {
            assert!(Code::new(a).is_ok(), "{a}");
        }
        assert_eq!(
            policy::ATTENDANCE_RECORDER_ROLES,
            &[AdminSubRole::CustomerService]
        );
    }
}
