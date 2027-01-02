//! Ringkasan hasil peserta pesanan korporat untuk HR dengan persetujuan peserta (US-1914; BR-144, AB-84, AB-87;
//! ADR-028 butir 3-4; KEPUTUSAN-1789, KEPUTUSAN-1790). Modul kritis T1 (isolasi tenant ADR-028, persetujuan dan hak
//! subjek data EP-16, enkripsi ADR-013, audit ADR-009).
//!
//! **Isi ringkasan `[USER]` KEPUTUSAN-1789 (jawaban A, PT-65):** satu KESIMPULAN kelaikan per peserta (Fit, Fit dengan
//! catatan, Tidak fit sementara) yang ditetapkan dokter pemeriksa klinik pelaksana, tanpa diagnosis dan tanpa nilai lab.
//! Statistik agregat per kategori yang disebut KEPUTUSAN-1789 TIDAK dibangun: US-1914 AC7 dan invarian kanal turunan
//! (M-42) melarang jumlah atau persentase dari hasil, sehingga AC dan keputusan bertentangan dan menunggu jawaban owner
//! (pertanyaan di laporan task). Konfirmasi konsultan medis (PT-65) dan dasar hukum persetujuan (L-18) tetap terbuka.
//!
//! **Pencatat (AC6, TD-740(b)):** jalur Partner Integration API belum ada. Layanan Pelanggan mencatat dari laporan
//! klinik pelaksana di Back Office (pola kehadiran KEPUTUSAN-1788); Back Office TIDAK PERNAH membaca ringkasan
//! (AC4): hanya menulis, tanpa daftar nilai dan tanpa nilai di respons.
//!
//! **Penyimpanan** `corporate_result_summary` (T, ADR-004): tanpa UPDATE/DELETE; koreksi = baris baru yang menggantikan
//! baris berlaku (`previous_id`). Kode kesimpulan hanya ada di `summary_enc` (satu DEK per baris, wadah
//! `corporate_result_summary`, KEPUTUSAN-258). Tidak mencatat ke log atau audit: audit hanya jumlah dan subjek.
//!
//! **Pembacaan HR (AC1, AC2, AC5, AC8; ADR-028 butir 3):** setiap pembacaan menjalankan SATU kueri yang menggabungkan
//! ringkasan berlaku dengan persetujuan terkini peserta (bukti terakhir pada undangan yang diterima = `granted`);
//! hanya baris yang lolos yang didekripsi. Tanpa persetujuan, ditarik, atau ringkasan belum ada = jawaban yang sama
//! (`conclusion: null`, teks seragam "Ringkasan tidak tersedia"); HR tidak dapat membedakan ketiganya. Penarikan
//! berlaku pada permintaan berikutnya karena tidak ada cache: semua respons `no-store` dan ekspor tidak disimpan.
//! Persetujuan hanya dihormati bila akun yang memberikannya lolos gerbang identitas rilis hasil (identitas "Disetujui"
//! dengan nama dan tanggal lahir sama dengan snapshot peserta, dihitung ulang setiap pembacaan; lihat [`shared_rows`]).
//! E-05 (daftar, detail) dan E-12 (ekspor) di-commit sebelum data dikembalikan; detail yang ditolak (tanpa persetujuan
//! atau ringkasan) tercatat E-05 hasil gagal. Hanya peserta pesanan perusahaan pemanggil; pesanan perusahaan lain `404`.
//! Tidak ada jumlah, persentase, atau statistik hasil di layar maupun endpoint HR (AC7), dan tidak ada hasil lengkap
//! (AC3: tidak ada endpoint itu untuk HR).
//!
//! **Hanya peserta Hadir `[USER]` KEPUTUSAN-2813 (TD-1522):** kesimpulan hanya boleh dicatat untuk peserta yang
//! kehadiran berlakunya `attended` (`corporate_order_attendance`). Peserta Tidak hadir atau belum dicatat menolak SELURUH
//! permintaan `422` `1001` dengan galat per catatan (`records[i].participant_ref`, kode `not_attended`), pola yang sama
//! dengan peserta di luar pesanan; tanpa kode respons baru. Diperiksa sebelum DEK dibuat dan diulang di transaksi
//! sesudah kunci proyeksi status pesanan, kunci yang juga diambil setiap penulisan kehadiran, jadi koreksi kehadiran
//! bersamaan tidak dapat menyelip di antaranya.
//!
//! **Jadwal diundur sesudah sebagian peserta hadir (KEPUTUSAN-4032, KEPUTUSAN-4006):** sebelum
//! hari pelaksanaan jadwal berlaku, ringkasan diterima bila SETIAP peserta di permintaan sudah tercatat Hadir; bila ada
//! peserta lain, seluruh permintaan `409` `3293` (hari layanan belum tiba, didahulukan dari `422` `not_attended`).
//! Pesanan tanpa jadwal tetap `3293`. Penjaga database `fn_co_result_summary_guard` mengulang syarat yang sama per baris
//! (migrasi `20261231500000`).
//!
//! **Peserta tidak lagi terdaftar KEPUTUSAN-3106 (TD-1908):** baris snapshot pesanan yang `deleted_at` atau
//! `anonymized_at`-nya terisi (penanda yang sama yang menutup kesimpulan di [`shared_rows`]; diisi pekerja privasi,
//! TD-1840) dikirim ke HR tanpa nama dan tanpa nomor induk (`registered: false`) di daftar, detail, dan ekspor; layar
//! menulis "Peserta tidak lagi terdaftar" tanpa tautan detail. ID peserta tetap dikirim (kunci baris dan subjek audit).
//!
//! Belum dibangun (menunggu keputusan, tidak dikarang): nasib ringkasan lama bila versi teks persetujuan berganti
//! (TD-746(f)) atau bila kehadiran peserta dikoreksi menjadi Tidak hadir sesudah ringkasan dicatat, dan retensi (PT-24).

use super::attendance::{
    self as att, OrderGate, PageParams, SnapshotRow, audited, client_ip, code, hr_actor,
};
use super::domain::ParticipantIdentity as Identity;
use super::participant_repo::SnapshotOrder;
use super::participant_result::{ParticipantResultError, identity_matched_owners};
use super::service::{corrupt, db_error};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use audit::{
    Actor, AuditContext, AuditEvent, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef,
    Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{CorporateScope, Principal};
use crypto::{
    Container, ContainerType, DataKey, DataKeyRecord, DataKeyring, EncryptionContext,
    insert_data_key, load_data_keys,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{PgConnection, PgPool};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Pola rute daftar HR (security log; bukan URL berisi ID).
pub(super) const LIST_ROUTE: &str = "/v1/corporate/orders/{corporate_order_id}/result-summaries";
/// Pola rute detail HR.
pub(super) const DETAIL_ROUTE: &str =
    "/v1/corporate/orders/{corporate_order_id}/result-summaries/{corporate_participant_id}";
/// Pola rute ekspor CSV HR.
pub(super) const EXPORT_ROUTE: &str =
    "/v1/corporate/orders/{corporate_order_id}/result-summary-export";
/// Pola rute pencatatan Back Office.
pub(super) const BACKOFFICE_ROUTE: &str =
    "/backoffice/v1/corporate-orders/{corporate_order_id}/result-summaries";

const VIEWED_ACTION: &str = "corporate_result_summary_viewed";
const EXPORTED_ACTION: &str = "corporate_result_summary_exported";
const RECORDED_ACTION: &str = "corporate_result_summary_recorded";
/// Alasan hasil gagal pada detail yang ditolak: satu kode untuk "tanpa persetujuan aktif" dan "ringkasan belum ada".
const DENIED_REASON: &str = "no_active_consent_or_summary";

/// Batas catatan per permintaan Back Office. Setiap catatan membuka satu DEK (OpenBao Transit) sebelum transaksi.
pub(super) const MAX_BACKOFFICE_RECORDS: usize = 50;

/// Objek audit ringkasan: ID objek = ID pesanan; field hanya jumlah (tanpa nilai kesimpulan, ADR-005).
static SUMMARY_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_result_summary",
    &[FieldRule::value("recorded_count")],
);

/// Kesimpulan kelaikan yang ditetapkan dokter pemeriksa (KEPUTUSAN-1789). Daftar final menunggu konfirmasi konsultan
/// medis (PT-65).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Conclusion {
    Fit,
    FitWithNotes,
    TemporarilyUnfit,
}

impl Conclusion {
    /// Nilai yang dienkripsi dan nilai di API.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::FitWithNotes => "fit_with_notes",
            Self::TemporarilyUnfit => "temporarily_unfit",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "fit" => Some(Self::Fit),
            "fit_with_notes" => Some(Self::FitWithNotes),
            "temporarily_unfit" => Some(Self::TemporarilyUnfit),
            _ => None,
        }
    }

    /// Label di berkas ekspor (sama dengan label di web korporat).
    const fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::FitWithNotes => "Fit dengan catatan",
            Self::TemporarilyUnfit => "Tidak fit sementara",
        }
    }
}

/// Teks seragam bila ringkasan tidak dibuka (AC2): sama untuk "tanpa persetujuan", "ditarik", dan "belum ada".
const UNAVAILABLE_LABEL: &str = "Ringkasan tidak tersedia";
/// Kode galat per catatan Back Office untuk peserta yang tidak tercatat Hadir (KEPUTUSAN-2813).
pub(super) const NOT_ATTENDED: &str = "not_attended";

fn keyring_of(
    keyring: Option<Arc<dyn DataKeyring>>,
) -> Result<Arc<dyn DataKeyring>, CorporateError> {
    keyring.ok_or_else(|| {
        tracing::error!("corporate_result_summary_keyring_missing");
        CorporateError::Database
    })
}

// ---------------------------------------------------------------- gerbang pesanan

/// Baca dan catat hanya untuk pesanan Terjadwal atau Selesai.
fn check_viewable(gate: &OrderGate) -> Result<(), CorporateError> {
    match gate.status.as_str() {
        "scheduled" | "completed" => Ok(()),
        _ => Err(CorporateError::ResultSummaryUnavailable),
    }
}

/// Pencatatan: [`check_viewable`] lalu hari layanan sudah tiba. Hari layanan menurut jadwal berlaku (revisi terakhir
/// `corporate_order_schedule_change`, atau jadwal awal; KEPUTUSAN-1791) yang dibaca `att::order_gate`/`lock_order_gate`,
/// lewat fungsi SQL bersama `app.fn_co_effective_schedule` yang juga dipakai penjaga database
/// `fn_co_result_summary_guard` (migrasi `20261229300000`, TD-2817; sebelumnya `20261228500000`, TD-2760).
///
/// Pengecualian (KEPUTUSAN-4032, jadwal diundur sesudah sebagian peserta hadir): bila SETIAP peserta
/// yang dicatat sudah tercatat Hadir (`all_attended`, kehadiran berlaku `attended` di pesanan ini) dan pesanan punya
/// jadwal, ringkasan boleh dicatat sebelum hari jadwal berlaku. Sesudah hari layanan tiba, peserta yang tidak Hadir
/// tetap ditolak `422` `not_attended` oleh pemanggil (KEPUTUSAN-2813); sebelum itu `409` `3293` (sama dengan
/// sebelumnya). Tanpa jadwal tetap ditolak (gagal-tertutup). Penjaga database mengulang syarat yang sama per baris.
fn check_recordable(gate: &OrderGate, all_attended: bool) -> Result<(), CorporateError> {
    check_viewable(gate)?;
    match gate.service_day_reached {
        Some(true) => Ok(()),
        Some(false) if all_attended => Ok(()),
        _ => Err(CorporateError::ResultSummaryBeforeServiceDay),
    }
}

// ---------------------------------------------------------------- repo

/// Ringkasan berlaku yang persetujuan pesertanya aktif saat dibaca.
struct SharedRow {
    id: Uuid,
    corporate_participant_id: Uuid,
    summary_enc: Vec<u8>,
    data_key_id: Uuid,
}

/// Calon baris [`SharedRow`] beserta penerima layanan pada penautan yang memberi persetujuan terkini (gerbang identitas;
/// tidak keluar fungsi ini).
struct SharedCandidate {
    id: Uuid,
    corporate_participant_id: Uuid,
    summary_enc: Vec<u8>,
    data_key_id: Uuid,
    care_recipient_id: Uuid,
}

/// Ringkasan berlaku peserta `participants` pesanan `order_id` milik `client_id`, hanya untuk peserta yang persetujuan
/// terkininya `granted` (bukti terakhir pada undangan yang diterima, ADR-028 butir 3). Pemeriksaan persetujuan dan
/// pembacaan ringkasan satu pernyataan, jadi tidak ada celah antara "boleh" dan "baca". Peserta yang dihapus atau
/// dianonimkan tidak pernah dibuka. Satu-satunya jalur baca daftar, detail, dan ekspor CSV (lewat [`disclose`]).
///
/// **Gerbang identitas pemberi persetujuan (temuan keamanan B-1, AB-87):** sesudah itu, dan SEBELUM dekripsi, setiap
/// peserta harus punya tepat satu akun tertaut yang identitas terverifikasinya cocok dengan snapshot peserta
/// (`participant_result::identity_matched_owners`, gerbang yang sama dengan rilis hasil lengkap, dibaca sekaligus untuk
/// semua calon dalam jumlah kueri tetap, TD-2871), dan persetujuan
/// terkini harus berasal dari penautan akun itu. Persetujuan lama dari akun yang belum terverifikasi, tidak cocok
/// (misalnya akun yang dikuasai HR lewat email snapshot), atau yang identitasnya kembali "Menunggu verifikasi" tidak
/// dihormati. Dihitung ulang setiap pembacaan (pola KEPUTUSAN-3823); jawaban ke HR tetap seragam "Ringkasan tidak
/// tersedia".
async fn shared_rows(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participants: &[Uuid],
) -> Result<Vec<SharedRow>, CorporateError> {
    let candidates = sqlx::query_as!(
        SharedCandidate,
        r#"SELECT s.id, s.corporate_participant_id, s.summary_enc, s.data_key_id,
                  lc.care_recipient_id AS "care_recipient_id!"
           FROM app.corporate_result_summary s
           JOIN LATERAL (
                  SELECT c.action, r.care_recipient_id
                  FROM app.corporate_invitation i
                  JOIN app.corporate_invitation_response r
                    ON r.corporate_invitation_id = i.id AND r.decision = 'accepted'
                  JOIN app.corporate_share_consent_record c ON c.corporate_invitation_id = i.id
                  WHERE i.corporate_order_id = s.corporate_order_id
                    AND i.corporate_client_id = s.corporate_client_id
                    AND i.corporate_participant_id = s.corporate_participant_id
                  ORDER BY c.created_at DESC, c.id DESC
                  LIMIT 1) lc ON lc.action = 'granted' AND lc.care_recipient_id IS NOT NULL
           WHERE s.corporate_order_id = $1 AND s.corporate_client_id = $2
             AND s.corporate_participant_id = ANY($3)
             AND NOT EXISTS (SELECT 1 FROM app.corporate_result_summary n
                              WHERE n.previous_id = s.id AND n.corporate_order_id = s.corporate_order_id
                                AND n.corporate_participant_id = s.corporate_participant_id)
             AND EXISTS (SELECT 1 FROM app.corporate_order_participant p
                          WHERE p.corporate_order_id = s.corporate_order_id
                            AND p.corporate_participant_id = s.corporate_participant_id
                            AND p.corporate_client_id = s.corporate_client_id
                            AND p.deleted_at IS NULL AND p.anonymized_at IS NULL)"#,
        order_id,
        client_id,
        participants,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error)?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    // Gerbang identitas dalam jumlah kueri tetap untuk semua calon (TD-2871), sebelum dekripsi apa pun.
    let mut ids: Vec<Uuid> = candidates
        .iter()
        .map(|c| c.corporate_participant_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let owners = identity_matched_owners(&mut *conn, client_id, order_id, &ids)
        .await
        .map_err(|e| match e {
            ParticipantResultError::Unavailable => CorporateError::Database,
            ParticipantResultError::Internal(w) => CorporateError::Internal(w),
        })?;
    let rows = candidates
        .into_iter()
        .filter(|c| {
            owners
                .get(&c.corporate_participant_id)
                .is_some_and(|o| o.care_recipient_id == c.care_recipient_id)
        })
        .map(|c| SharedRow {
            id: c.id,
            corporate_participant_id: c.corporate_participant_id,
            summary_enc: c.summary_enc,
            data_key_id: c.data_key_id,
        })
        .collect();
    Ok(rows)
}

/// Satu peserta snapshot pesanan untuk detail: nama, nomor induk, dan apakah baris itu sudah dihapus atau dianonimkan.
/// Baris seperti itu tetap ditemukan (bukan `404`, KEPUTUSAN-2922), tetapi pemanggil tidak mengirim nama dan nomor
/// induknya ke HR (KEPUTUSAN-3106); kesimpulannya juga tidak pernah terbuka ([`shared_rows`]).
async fn snapshot_of(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Option<Identity>, CorporateError> {
    let row = sqlx::query!(
        r#"SELECT full_name, employee_number, (deleted_at IS NOT NULL OR anonymized_at IS NOT NULL) AS "removed!"
           FROM app.corporate_order_participant
           WHERE corporate_order_id = $1 AND corporate_client_id = $2 AND corporate_participant_id = $3"#,
        order_id,
        client_id,
        participant_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(db_error)?;
    Ok(row.map(|r| Identity::of(r.full_name, r.employee_number, r.removed)))
}

/// ID peserta perusahaan di antara `participants` yang kehadiran berlakunya (baris tanpa pengganti) `attended`
/// (KEPUTUSAN-2813). Tidak hadir dan belum dicatat tidak ada di himpunan.
async fn attended_ids(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participants: &[Uuid],
) -> Result<HashSet<Uuid>, CorporateError> {
    let rows = sqlx::query_scalar!(
        r#"SELECT a.corporate_participant_id
           FROM app.corporate_order_attendance a
           WHERE a.corporate_order_id = $1 AND a.corporate_client_id = $2 AND a.corporate_participant_id = ANY($3)
             AND a.status = 'attended'
             AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance n
                              WHERE n.previous_id = a.id AND n.corporate_order_id = a.corporate_order_id
                                AND n.corporate_participant_id = a.corporate_participant_id)"#,
        order_id,
        client_id,
        participants,
    )
    .fetch_all(conn)
    .await
    .map_err(db_error)?;
    Ok(rows.into_iter().collect())
}

/// Galat per catatan untuk peserta yang tidak tercatat Hadir (KEPUTUSAN-2813). `ids` urut sesuai catatan permintaan.
fn not_attended_errors(ids: &[Uuid], attended: &HashSet<Uuid>) -> Vec<FieldError> {
    ids.iter()
        .enumerate()
        .filter(|(_, p)| !attended.contains(p))
        .map(|(i, _)| {
            FieldError::new(
                format!("records[{i}].participant_ref"),
                NOT_ATTENDED,
                "Peserta tidak tercatat Hadir",
            )
        })
        .collect()
}

/// Baris wadah DEK semua `rows` dibaca dengan satu query (TD-1523), bukan satu koneksi dan satu query per baris.
async fn key_records(
    pool: &PgPool,
    rows: &[SharedRow],
) -> Result<HashMap<Uuid, DataKeyRecord>, CorporateError> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.data_key_id).collect();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let records = load_data_keys(&mut conn, &ids)
        .await
        .map_err(|_| CorporateError::Database)?;
    Ok(records.into_iter().map(|r| (r.id, r)).collect())
}

/// DEK baris dibuka (sebelum transaksi, KEPUTUSAN-125). `None` bila DEK sudah dimusnahkan. Setiap baris punya wadah
/// DEK sendiri (`Container` = ID baris ringkasan), jadi pembukaan tetap per baris supaya keyring memeriksa wadahnya;
/// cache DEK keyring tetap berlaku.
async fn open_key(
    keyring: &dyn DataKeyring,
    records: &HashMap<Uuid, DataKeyRecord>,
    row: &SharedRow,
) -> Result<Option<DataKey>, CorporateError> {
    let record = records
        .get(&row.data_key_id)
        .ok_or(CorporateError::Internal("data_key_missing"))?;
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(None);
    }
    keyring
        .open_data_key(
            record,
            Container::new(ContainerType::CorporateResultSummary, row.id),
        )
        .await
        .map(Some)
        .map_err(|_| CorporateError::Database)
}

/// Kesimpulan peserta yang boleh dibuka HR pada saat ini (kunci: ID peserta perusahaan). Peserta tanpa persetujuan
/// aktif atau tanpa ringkasan tidak ada di peta.
async fn disclose(
    pool: &PgPool,
    keyring: Option<Arc<dyn DataKeyring>>,
    client_id: Uuid,
    order_id: Uuid,
    participants: &[Uuid],
) -> Result<HashMap<Uuid, Conclusion>, CorporateError> {
    if participants.is_empty() {
        return Ok(HashMap::new());
    }
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let rows = shared_rows(&mut conn, client_id, order_id, participants).await?;
    drop(conn);
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let keyring = keyring_of(keyring)?;
    let records = key_records(pool, &rows).await?;
    let mut out = HashMap::with_capacity(rows.len());
    for row in &rows {
        let Some(key) = open_key(keyring.as_ref(), &records, row).await? else {
            // DEK dimusnahkan: ringkasan tidak dapat dibuka, sama dengan belum ada.
            continue;
        };
        let plain = key
            .open(
                EncryptionContext::CORPORATE_RESULT_SUMMARY,
                row.id,
                &row.summary_enc,
            )
            .map_err(|_| CorporateError::Internal("open_summary"))?;
        let text =
            std::str::from_utf8(plain.expose()).map_err(|_| corrupt("result_summary_utf8"))?;
        let conclusion = Conclusion::parse(text).ok_or_else(|| corrupt("result_summary_value"))?;
        out.insert(row.corporate_participant_id, conclusion);
    }
    Ok(out)
}

// ---------------------------------------------------------------- audit HR

fn hr_event(
    event_code: EventCode,
    action: &'static str,
    outcome: Outcome,
    principal: &Principal,
    route: &'static str,
    (client_id, order_id): (Uuid, Uuid),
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
        ObjectRef::with_uuid(&SUMMARY_POLICY, order_id),
    )
    .tenant(client_id)
    .outcome(outcome)
    .context(&context);
    for s in subjects {
        e = e.subject(Subject::corporate_participant(s));
    }
    Ok(e)
}

// ---------------------------------------------------------------- daftar HR (AC1, AC2, AC7)

/// Satu peserta di daftar ringkasan HR.
pub(super) struct ListItem {
    pub(super) participant_id: Uuid,
    pub(super) identity: Identity,
    /// `None` = "Ringkasan tidak tersedia" (tanpa persetujuan, ditarik, atau belum ada).
    pub(super) conclusion: Option<Conclusion>,
}

/// Daftar ringkasan satu halaman. Tanpa jumlah atau agregat (AC7).
pub(super) struct ListView {
    pub(super) items: Vec<ListItem>,
    pub(super) meta: Meta,
}

/// Daftar ringkasan peserta pesanan `order_id` perusahaan pemanggil, urutan [`SnapshotOrder::Hr`] (TD-2122). Pesanan
/// perusahaan lain `404` lebih dulu.
pub(super) async fn list(
    pool: &PgPool,
    clock: &dyn Clock,
    keyring: Option<Arc<dyn DataKeyring>>,
    scope: &CorporateScope,
    order_id: Uuid,
    params: PageParams<'_>,
) -> Result<ListView, CorporateError> {
    let client_id = att::owned_order(pool, scope, LIST_ROUTE, order_id).await?;
    let now = clock.now();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = att::order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    check_viewable(&gate)?;
    drop(conn);
    let (rows, meta) = att::page(pool, client_id, order_id, SnapshotOrder::Hr, params).await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.corporate_participant_id).collect();
    let shared = disclose(pool, keyring, client_id, order_id, &ids).await?;
    if !shared.is_empty() {
        // E-05 sebelum data dikembalikan; subjek = peserta yang ringkasannya dibuka (bukan seluruh halaman).
        let event = hr_event(
            EventCode::E05,
            VIEWED_ACTION,
            Outcome::success(),
            scope.principal(),
            LIST_ROUTE,
            (client_id, order_id),
            ids.iter().copied().filter(|p| shared.contains_key(p)),
        )?;
        att::commit_event(pool, clock, event).await?;
    }
    let items = rows
        .into_iter()
        .map(|r| ListItem {
            conclusion: shared.get(&r.corporate_participant_id).copied(),
            identity: r.hr_identity(),
            participant_id: r.corporate_participant_id,
        })
        .collect();
    Ok(ListView { items, meta })
}

// ---------------------------------------------------------------- detail HR (AC1, AC2)

/// Ringkasan satu peserta (endpoint langsung).
pub(super) struct DetailView {
    pub(super) participant_id: Uuid,
    pub(super) identity: Identity,
    pub(super) conclusion: Option<Conclusion>,
}

/// Ringkasan satu peserta pesanan perusahaan pemanggil. Peserta di luar pesanan = `404`. Ringkasan yang tidak boleh
/// dibuka dijawab seragam (`conclusion` kosong) dan percobaannya tercatat E-05 hasil gagal (AC2).
pub(super) async fn detail(
    pool: &PgPool,
    clock: &dyn Clock,
    keyring: Option<Arc<dyn DataKeyring>>,
    scope: &CorporateScope,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<DetailView, CorporateError> {
    let client_id = att::owned_order(pool, scope, DETAIL_ROUTE, order_id).await?;
    let now = clock.now();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = att::order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    check_viewable(&gate)?;
    let identity = snapshot_of(&mut conn, client_id, order_id, participant_id)
        .await?
        .ok_or(CorporateError::NotFound)?;
    drop(conn);
    let shared = disclose(pool, keyring, client_id, order_id, &[participant_id]).await?;
    let conclusion = shared.get(&participant_id).copied();
    let outcome = if conclusion.is_some() {
        Outcome::success()
    } else {
        Outcome::failure(code(DENIED_REASON)?)
    };
    let event = hr_event(
        EventCode::E05,
        VIEWED_ACTION,
        outcome,
        scope.principal(),
        DETAIL_ROUTE,
        (client_id, order_id),
        std::iter::once(participant_id),
    )?;
    att::commit_event(pool, clock, event).await?;
    Ok(DetailView {
        participant_id,
        identity,
        conclusion,
    })
}

// ---------------------------------------------------------------- ekspor HR (AC5)

/// Berkas ekspor ringkasan (tidak disimpan di server).
pub(super) struct ExportFile {
    pub(super) filename: String,
    pub(super) body: String,
}

fn csv_body(rows: &[(Identity, Option<Conclusion>)]) -> String {
    let mut out = String::from("\u{FEFF}");
    let header = ["Nama", "Nomor induk karyawan", "Ringkasan"];
    out.push_str(&csv_safe::line(
        &header.iter().map(|h| csv_safe::cell(h)).collect::<Vec<_>>(),
    ));
    for (identity, conclusion) in rows {
        out.push_str(&csv_safe::line(&[
            csv_safe::cell(identity.export_name()),
            csv_safe::cell(identity.employee_number.as_deref().unwrap_or("")),
            csv_safe::cell(conclusion.map_or(UNAVAILABLE_LABEL, Conclusion::label)),
        ]));
    }
    out
}

/// Ekspor CSV ringkasan pesanan `order_id` perusahaan pemanggil: seluruh peserta pesanan, kesimpulan hanya untuk peserta
/// yang persetujuannya aktif saat ekspor (AC5); lainnya "Ringkasan tidak tersedia". E-12 di-commit sebelum berkas
/// dikirim; berkas dibangun di memori dan tidak disimpan.
pub(super) async fn export(
    pool: &PgPool,
    clock: &dyn Clock,
    keyring: Option<Arc<dyn DataKeyring>>,
    scope: &CorporateScope,
    order_id: Uuid,
) -> Result<ExportFile, CorporateError> {
    let client_id = att::owned_order(pool, scope, EXPORT_ROUTE, order_id).await?;
    let now = clock.now();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = att::order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    check_viewable(&gate)?;
    let rows: Vec<SnapshotRow> = att::snapshot_page(
        &mut conn,
        client_id,
        order_id,
        SnapshotOrder::Hr,
        None,
        i64::MAX,
    )
    .await?;
    if rows.len() > audit::MAX_SUBJECTS {
        return Err(CorporateError::Internal("result_summary_export_too_many"));
    }
    drop(conn);
    let ids: Vec<Uuid> = rows.iter().map(|r| r.corporate_participant_id).collect();
    let shared = disclose(pool, keyring, client_id, order_id, &ids).await?;
    let lines: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.hr_identity(),
                shared.get(&r.corporate_participant_id).copied(),
            )
        })
        .collect();
    let body = csv_body(&lines);
    // Pesanan lama tanpa daftar peserta: berkas hanya berisi judul kolom, tidak ada data yang diekspor dan pustaka audit
    // menolak E-12 tanpa subjek.
    if !ids.is_empty() {
        let event = hr_event(
            EventCode::E12,
            EXPORTED_ACTION,
            Outcome::success(),
            scope.principal(),
            EXPORT_ROUTE,
            (client_id, order_id),
            ids.iter().copied(),
        )?;
        att::commit_event(pool, clock, event).await?;
    }
    let short = order_id.simple().to_string();
    let short = short
        .get(short.len().saturating_sub(8)..)
        .unwrap_or("pesanan");
    Ok(ExportFile {
        filename: format!("ringkasan-{short}.csv"),
        body,
    })
}

// ---------------------------------------------------------------- Back Office (menulis saja)

/// Satu catatan dari Back Office.
pub(super) struct BackofficeRecord {
    pub(super) participant_ref: Uuid,
    pub(super) conclusion: Conclusion,
}

/// Validasi bentuk permintaan: 1-[`MAX_BACKOFFICE_RECORDS`] catatan, `participant_ref` tidak berulang.
pub(super) fn validate_backoffice_records(
    records: &[BackofficeRecord],
) -> Result<(), CorporateError> {
    if records.is_empty() || records.len() > MAX_BACKOFFICE_RECORDS {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "records",
            "out_of_range",
            "Jumlah catatan harus 1 sampai 50",
        )]));
    }
    att::duplicate_refs(records.iter().map(|r| r.participant_ref), "participant_ref")
        .map_err(CorporateError::Validation)
}

fn require_recorder(principal: &Principal) -> Result<(), CorporateError> {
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

/// Satu baris yang siap ditulis: ID, DEK, dan isi terenkripsi dibuat sebelum transaksi.
struct Prepared {
    id: Uuid,
    participant_id: Uuid,
    key_row: crypto::NewDataKey,
    data_key_id: Uuid,
    summary_enc: Vec<u8>,
}

/// Mencatat ringkasan dari laporan klinik oleh Layanan Pelanggan untuk pesanan `order_id`. Mengembalikan jumlah baris
/// baru. Tidak membaca ringkasan yang ada (AC4): koreksi selalu baris baru yang menggantikan baris berlaku. Peserta di
/// luar snapshot pesanan ini, lalu peserta yang tidak tercatat Hadir (KEPUTUSAN-2813), = `422` per field untuk seluruh
/// permintaan. Satu transaksi beraudit E-09 tanpa nilai kesimpulan.
pub(super) async fn backoffice_record(
    pool: &PgPool,
    clock: &dyn Clock,
    keyring: Option<Arc<dyn DataKeyring>>,
    principal: &Principal,
    order_id: Uuid,
    records: Vec<BackofficeRecord>,
) -> Result<u64, CorporateError> {
    require_recorder(principal)?;
    validate_backoffice_records(&records)?;
    let client_id = att::order_owner(pool, order_id)
        .await?
        .ok_or(CorporateError::NotFound)?;
    let now = clock.now();
    // Gerbang lebih dulu (tanpa kunci) supaya DEK tidak dibuat untuk permintaan yang pasti ditolak.
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let gate = att::order_gate(&mut conn, client_id, order_id, now)
        .await?
        .ok_or(CorporateError::NotFound)?;
    // Hari layanan dinilai sesudah kehadiran peserta diketahui (pengecualian peserta Hadir); pesanan tanpa jadwal
    // langsung ditolak seperti sebelumnya.
    check_viewable(&gate)?;
    if gate.service_day_reached.is_none() {
        return Err(CorporateError::ResultSummaryBeforeServiceDay);
    }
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
    // KEPUTUSAN-2813: hanya peserta yang tercatat Hadir; sebelum DEK dibuat supaya penolakan tanpa efek apa pun.
    let participant_ids: Vec<Uuid> = records
        .iter()
        .filter_map(|r| by_ref.get(&r.participant_ref).copied())
        .collect();
    let attended = attended_ids(&mut conn, client_id, order_id, &participant_ids).await?;
    drop(conn);
    let absent = not_attended_errors(&participant_ids, &attended);
    check_recordable(&gate, absent.is_empty())?;
    if !absent.is_empty() {
        return Err(CorporateError::Validation(absent));
    }

    let keyring = keyring_of(keyring)?;
    let mut prepared = Vec::with_capacity(records.len());
    for r in &records {
        let participant_id = by_ref
            .get(&r.participant_ref)
            .copied()
            .ok_or(CorporateError::Internal("participant_ref_missing"))?;
        let id = new_id();
        let (key_row, key) = keyring
            .create_data_key(Container::new(ContainerType::CorporateResultSummary, id))
            .await
            .map_err(|_| CorporateError::Database)?;
        let summary_enc = key
            .seal(
                EncryptionContext::CORPORATE_RESULT_SUMMARY,
                id,
                r.conclusion.as_str().as_bytes(),
            )
            .map_err(|_| CorporateError::Internal("seal_summary"))?;
        prepared.push(Prepared {
            id,
            participant_id,
            key_row,
            data_key_id: key.id(),
            summary_enc,
        });
    }
    drop(records);

    let actor: Actor = hr_actor(principal)?;
    let ip = client_ip(principal, BACKOFFICE_ROUTE)?;
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    );
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let gate = att::lock_order_gate(&mut *conn, client_id, order_id, now)
                .await?
                .ok_or(CorporateError::NotFound)?;
            // Ulang di bawah kunci proyeksi status: penulisan kehadiran dan perubahan jadwal mengambil kunci yang sama
            // lebih dulu, jadi koreksi menjadi Tidak hadir yang lolos sesudah pemeriksaan awal ditolak di sini
            // (KEPUTUSAN-2813), begitu pula jadwal yang diundur selagi permintaan ini berjalan.
            let ids: Vec<Uuid> = prepared.iter().map(|p| p.participant_id).collect();
            let attended = attended_ids(&mut *conn, client_id, order_id, &ids).await?;
            let absent = not_attended_errors(&ids, &attended);
            check_recordable(&gate, absent.is_empty())?;
            if !absent.is_empty() {
                return Err(CorporateError::Validation(absent));
            }
            let current = current_ids(&mut *conn, client_id, order_id).await?;
            let mut participants = Vec::with_capacity(prepared.len());
            for p in &prepared {
                insert_data_key(&mut *conn, &p.key_row)
                    .await
                    .map_err(|_| CorporateError::Database)?;
                insert_row(
                    &mut *conn,
                    p,
                    client_id,
                    order_id,
                    account_id,
                    current.get(&p.participant_id).copied(),
                    correlation_id,
                )
                .await?;
                participants.push(p.participant_id);
            }
            let event = recorded_event(actor, &context, client_id, order_id, &participants)?;
            let n = u64::try_from(participants.len()).unwrap_or(u64::MAX);
            Ok::<_, CorporateError>((n, vec![event]))
        })
    })
    .await;
    audited(result)
}

/// ID ringkasan berlaku (tanpa pengganti) per ID peserta perusahaan. Hanya ID, tanpa isi (Back Office tidak membaca).
async fn current_ids(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<HashMap<Uuid, Uuid>, CorporateError> {
    let rows = sqlx::query!(
        r#"SELECT s.id, s.corporate_participant_id
           FROM app.corporate_result_summary s
           WHERE s.corporate_order_id = $1 AND s.corporate_client_id = $2
             AND NOT EXISTS (SELECT 1 FROM app.corporate_result_summary n
                              WHERE n.previous_id = s.id AND n.corporate_order_id = s.corporate_order_id
                                AND n.corporate_participant_id = s.corporate_participant_id)"#,
        order_id,
        client_id,
    )
    .fetch_all(conn)
    .await
    .map_err(db_error)?;
    Ok(rows
        .into_iter()
        .map(|r| (r.corporate_participant_id, r.id))
        .collect())
}

async fn insert_row(
    conn: &mut PgConnection,
    p: &Prepared,
    client_id: Uuid,
    order_id: Uuid,
    recorded_by: Uuid,
    previous_id: Option<Uuid>,
    correlation_id: CorrelationId,
) -> Result<(), CorporateError> {
    sqlx::query!(
        "INSERT INTO app.corporate_result_summary \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, \
              recorded_by, previous_id, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        p.id,
        order_id,
        p.participant_id,
        client_id,
        &p.summary_enc,
        p.data_key_id,
        recorded_by,
        previous_id,
        correlation_id.as_uuid(),
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(|e| insert_error(e.as_database_error().map(|d| (d.kind(), d.constraint()))))
}

/// Galat sisipan ringkasan hasil. Penjaga database `fn_co_result_summary_guard` membaca status dan jadwal berlaku dengan
/// snapshot pernyataan INSERT, jadi ia dapat menolak walau gerbang aplikasi lolos: perubahan status atau jadwal yang
/// di-commit selama pencatat menunggu kunci proyeksi pesanan tidak terlihat oleh snapshot gerbang (pola TD-2781).
/// Penolakan itu dijawab dengan kode yang sama dengan gerbang aplikasi (`409` `3292`/`3293`), bukan "coba lagi":
/// mengulang permintaan akan ditolak gerbang dengan sebab yang sama. Rantai bercabang (UQ, pencatat lain menang lebih
/// dulu) dan CHECK lain tetap `409` `3005` (transaksi batal, coba lagi).
fn insert_error(db: Option<(sqlx::error::ErrorKind, Option<&str>)>) -> CorporateError {
    att::guard_insert_error(db, |constraint| match constraint {
        "ck_co_result_summary_service_day" => Some(CorporateError::ResultSummaryBeforeServiceDay),
        "ck_co_result_summary_order_status" => Some(CorporateError::ResultSummaryUnavailable),
        _ => None,
    })
}

fn recorded_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    order_id: Uuid,
    participants: &[Uuid],
) -> Result<AuditEvent, CorporateError> {
    let n = i64::try_from(participants.len()).map_err(|_| CorporateError::Internal("count"))?;
    let mut e = AuditEvent::new(
        EventCode::E09,
        code(RECORDED_ACTION)?,
        actor,
        ObjectRef::with_uuid(&SUMMARY_POLICY, order_id),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "recorded_count",
        None,
        Some(Value::Int(n)),
    ));
    for p in participants {
        e = e.subject(Subject::corporate_participant(*p));
    }
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(status: &str, reached: Option<bool>) -> OrderGate {
        OrderGate {
            status: status.into(),
            service_day_reached: reached,
        }
    }

    // trace: US-1914 (hanya pesanan Terjadwal atau Selesai; pencatatan sejak hari layanan), KEPUTUSAN-4032
    // (peserta yang sudah Hadir diproses sebelum hari jadwal yang diundur)
    #[test]
    fn summaries_are_open_for_scheduled_or_completed_orders_from_the_service_day() {
        for s in ["scheduled", "completed"] {
            assert!(check_viewable(&gate(s, Some(false))).is_ok());
            for all_attended in [false, true] {
                assert!(check_recordable(&gate(s, Some(true)), all_attended).is_ok());
            }
            assert!(matches!(
                check_recordable(&gate(s, Some(false)), false).unwrap_err(),
                CorporateError::ResultSummaryBeforeServiceDay
            ));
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
                CorporateError::ResultSummaryUnavailable
            ));
            assert!(matches!(
                check_recordable(&gate(s, Some(false)), true).unwrap_err(),
                CorporateError::ResultSummaryUnavailable
            ));
        }
        for all_attended in [false, true] {
            assert!(matches!(
                check_recordable(&gate("scheduled", None), all_attended).unwrap_err(),
                CorporateError::ResultSummaryBeforeServiceDay
            ));
        }
    }

    // trace: US-1914 (penjaga database menolak sesudah gerbang aplikasi basi = kode gerbang yang sama, bukan 3005)
    #[test]
    fn guard_rejections_keep_the_gate_codes_and_other_conflicts_stay_retryable() {
        use sqlx::error::ErrorKind;
        let cases = [
            (
                Some((
                    ErrorKind::CheckViolation,
                    Some("ck_co_result_summary_service_day"),
                )),
                "3293",
            ),
            (
                Some((
                    ErrorKind::CheckViolation,
                    Some("ck_co_result_summary_order_status"),
                )),
                "3292",
            ),
            (
                Some((
                    ErrorKind::CheckViolation,
                    Some("ck_co_result_summary_enc_format"),
                )),
                "3005",
            ),
            (
                Some((
                    ErrorKind::UniqueViolation,
                    Some("ck_co_result_summary_service_day"),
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

    // trace: KEPUTUSAN-1789 (tiga kesimpulan), US-1914 AC3 (tanpa hasil lengkap)
    #[test]
    fn conclusions_are_exactly_the_three_decided_codes() {
        for c in [
            Conclusion::Fit,
            Conclusion::FitWithNotes,
            Conclusion::TemporarilyUnfit,
        ] {
            assert_eq!(Conclusion::parse(c.as_str()), Some(c));
        }
        for bad in ["", "unfit", "Fit", "diagnosis", "result_available"] {
            assert_eq!(Conclusion::parse(bad), None, "{bad}");
        }
    }

    // trace: US-1914 AC5 (ekspor), AC2 (teks seragam), AC7 (tanpa agregat), M-54 (rumus dinetralkan)
    #[test]
    fn the_csv_uses_the_uniform_text_neutralises_formulas_and_has_no_totals() {
        let body = csv_body(&[
            (
                Identity::of("=HYPERLINK(\"x\")".into(), Some("+62".into()), false),
                Some(Conclusion::Fit),
            ),
            (Identity::of("Budi".into(), None, false), None),
            (
                Identity::of("Rahasia".into(), Some("EMP-9".into()), true),
                None,
            ),
        ]);
        assert!(body.starts_with('\u{FEFF}'));
        let mut lines = body.trim_start_matches('\u{FEFF}').split("\r\n");
        assert_eq!(
            lines.next(),
            Some("\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\"")
        );
        assert_eq!(
            lines.next(),
            Some("\"'=HYPERLINK(\"\"x\"\")\",\"'+62\",\"Fit\"")
        );
        assert_eq!(
            lines.next(),
            Some("\"Budi\",\"\",\"Ringkasan tidak tersedia\"")
        );
        // KEPUTUSAN-3106: peserta tidak lagi terdaftar tanpa nama dan nomor induk.
        assert_eq!(
            lines.next(),
            Some("\"Peserta tidak lagi terdaftar\",\"\",\"Ringkasan tidak tersedia\"")
        );
        assert!(!body.contains("Rahasia") && !body.contains("EMP-9"));
        let lower = body.to_lowercase();
        for banned in ["jumlah", "total", "persen", "%", "diagnosis", "pdf"] {
            assert!(!lower.contains(banned), "{banned}");
        }
    }

    // trace: ADR-009 butir 7 (kode aksi sah)
    #[test]
    fn audit_actions_and_denial_reason_are_valid_codes() {
        for a in [
            VIEWED_ACTION,
            EXPORTED_ACTION,
            RECORDED_ACTION,
            DENIED_REASON,
        ] {
            assert!(audit::Code::new(a).is_ok(), "{a}");
        }
    }

    // trace: KEPUTUSAN-2813 (hanya peserta Hadir), KEPUTUSAN-3106 (tanpa nama peserta tidak lagi terdaftar)
    #[test]
    fn only_attended_participants_pass_and_removed_identities_carry_no_name() {
        let (a, b, c) = (new_id(), new_id(), new_id());
        let attended: HashSet<Uuid> = [b].into_iter().collect();
        let errors = not_attended_errors(&[a, b, c], &attended);
        let fields: Vec<_> = errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(
            fields,
            ["records[0].participant_ref", "records[2].participant_ref"]
        );
        assert!(errors.iter().all(|e| e.code == NOT_ATTENDED));
        assert!(not_attended_errors(&[b], &attended).is_empty());

        let gone = Identity::of("Rahasia".into(), Some("EMP-9".into()), true);
        assert_eq!(
            (gone.full_name.as_deref(), gone.employee_number.as_deref()),
            (None, None)
        );
        assert!(!gone.registered());
        let kept = Identity::of("Ani".into(), Some("EMP-1".into()), false);
        assert!(kept.registered());
        assert_eq!(kept.employee_number.as_deref(), Some("EMP-1"));
    }

    // trace: ADR-014 butir 4 (validasi seluruh permintaan)
    #[test]
    fn backoffice_records_must_be_non_empty_bounded_and_unique() {
        assert!(validate_backoffice_records(&[]).is_err());
        let rec = |r| BackofficeRecord {
            participant_ref: r,
            conclusion: Conclusion::Fit,
        };
        let a = new_id();
        assert!(validate_backoffice_records(&[rec(a), rec(new_id())]).is_ok());
        assert!(validate_backoffice_records(&[rec(a), rec(a)]).is_err());
        let many: Vec<_> = (0..=MAX_BACKOFFICE_RECORDS)
            .map(|_| rec(new_id()))
            .collect();
        assert!(validate_backoffice_records(&many).is_err());
    }

    /// Keyring tiruan: mencatat permintaan buka (ID baris `data_key`, wadah) lalu menolak, supaya test melihat DEK
    /// mana yang dibuka tanpa bahan kunci.
    #[derive(Default)]
    struct RecordingKeyring {
        opened: std::sync::Mutex<Vec<(Uuid, Container)>>,
    }

    impl DataKeyring for RecordingKeyring {
        fn create_data_key(
            &self,
            _container: Container,
        ) -> crypto::DataKeyFuture<'_, (crypto::NewDataKey, DataKey)> {
            Box::pin(async { Err(crypto::CryptoError::InvalidConfig) })
        }

        fn open_data_key<'a>(
            &'a self,
            record: &'a DataKeyRecord,
            expected: Container,
        ) -> crypto::DataKeyFuture<'a, DataKey> {
            self.opened
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((record.id, expected));
            Box::pin(async { Err(crypto::CryptoError::KmsUnavailable) })
        }
    }

    fn shared(data_key_id: Uuid) -> SharedRow {
        SharedRow {
            id: new_id(),
            corporate_participant_id: new_id(),
            summary_enc: vec![1],
            data_key_id,
        }
    }

    fn key_record(row: &SharedRow, wrapped: bool, shredded: bool) -> DataKeyRecord {
        DataKeyRecord {
            id: row.data_key_id,
            container_type: ContainerType::CorporateResultSummary.as_str().to_string(),
            container_id: row.id,
            wrapped_dek: wrapped.then(|| foundation::Sensitive::new(b"vault:v1:uji".to_vec())),
            kek_ref: "openbao-transit:transit:uji:v1".to_string(),
            shredded_at: shredded.then_some(time::OffsetDateTime::UNIX_EPOCH),
        }
    }

    fn opened(k: &RecordingKeyring) -> Vec<(Uuid, Container)> {
        k.opened.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    // trace: TD-1523 (DEK dibaca sekaligus, dibuka per baris dengan wadah baris itu); ADR-013 (DEK dimusnahkan =
    // ringkasan tidak dapat dibuka, sama dengan belum ada; keyring tidak dipanggil); perilaku sama dengan sebelum TD-1523
    #[tokio::test]
    async fn batched_key_records_open_each_row_in_its_own_container_and_skip_shredded_keys() {
        let live_a = shared(new_id());
        let live_b = shared(new_id());
        let shredded = shared(new_id());
        let unwrapped = shared(new_id());
        let records: HashMap<Uuid, DataKeyRecord> = [
            key_record(&live_a, true, false),
            key_record(&live_b, true, false),
            key_record(&shredded, false, true),
            key_record(&unwrapped, false, false),
        ]
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
        let keyring = RecordingKeyring::default();

        // DEK dimusnahkan atau tanpa bentuk terbungkus: `None`, keyring tidak dipanggil.
        for row in [&shredded, &unwrapped] {
            assert!(matches!(open_key(&keyring, &records, row).await, Ok(None)));
        }
        assert!(opened(&keyring).is_empty());

        // DEK hidup: dibuka dengan baris `data_key` miliknya dan wadah = ID baris ringkasan; galat keyring = Database.
        for row in [&live_a, &live_b] {
            assert!(matches!(
                open_key(&keyring, &records, row).await,
                Err(CorporateError::Database)
            ));
        }
        let expect = |r: &SharedRow| {
            (
                r.data_key_id,
                Container::new(ContainerType::CorporateResultSummary, r.id),
            )
        };
        assert_eq!(opened(&keyring), vec![expect(&live_a), expect(&live_b)]);

        // NEG: baris `data_key` yang tidak terbaca = galat internal (sama dengan sebelum TD-1523), tanpa membuka apa pun.
        let missing = shared(new_id());
        assert!(matches!(
            open_key(&keyring, &records, &missing).await,
            Err(CorporateError::Internal("data_key_missing"))
        ));
        assert_eq!(opened(&keyring).len(), 2);
    }
}
