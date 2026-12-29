//! Penautan dan rilis hasil lab lengkap peserta pesanan korporat (US-1915; BR-143, ADR-028 butir 2-3, UP-87
//! `[USER] C21-P4`). Modul kritis T1 (isolasi tenant ADR-028, berkas klinis ADR-018). Modul ini hanya MEMBACA tabel
//! korporat; hasil lab sendiri milik modul `lab_result` (US-901/US-902), yang memanggil fungsi di sini lewat
//! `corporate::api`.
//!
//! **Pemilik hasil (AC1, AC2):** hanya akun pasien yang menerima undangan peserta itu (`corporate_invitation_response`
//! `accepted`, ADR-028 butir 2: penautan hanya oleh peserta yang sudah masuk, tanpa pencocokan email otomatis). Bila
//! lebih dari satu akun (atau satu akun dengan dua penerima layanan) tertaut ke peserta yang sama (TD-618), pemilik
//! dianggap TIDAK ADA (gagal-tertutup): hasil tidak diterima dan tidak dirilis ke siapa pun. HR, akun perusahaan, dan
//! admin Ruang Sehat tidak pernah menjadi pemilik (ADR-028 butir 3: hasil lengkap tanpa jalur baca HR/admin).
//!
//! **Rilis (AC4, UP-87):** hasil dirilis ke akun pemilik hanya bila kehadiran BERLAKU peserta (baris tanpa pengganti,
//! KEPUTUSAN-1792) berstatus `attended` DAN `identity_confirmed` (klinik pelaksana atau Layanan Pelanggan menyatakan
//! identitas peserta sudah dicocokkan di lokasi layanan). Diperiksa setiap kali dibaca: koreksi kehadiran menjadi Tidak
//! hadir atau tanpa konfirmasi identitas menahan kembali hasil pada permintaan berikutnya. Cara pencocokan = centang
//! eksplisit `identity_confirmed` oleh klinik atau CS (`[USER]` PT-66, 2026-12-28).
//!
//! **Peserta dihapus atau dianonimkan dari pesanan (KEPUTUSAN-3106; `[USER]` jawaban B Telegram 2026-12-29, TD-2704):**
//! hasil yang sudah dirilis TETAP tampil di akun pasien tertaut; yang dicabut hanya kaitan perusahaan dan akses HR
//! (ringkasan HR menutup peserta itu di `result_summary.rs`; HR tidak pernah punya jalur baca hasil lengkap). Karena itu
//! pembacaan pasien ([`participant_result_access`], [`released_participants_of_account`]) TIDAK memeriksa penanda
//! `deleted_at`/`anonymized_at` baris snapshot, dan tidak ada yang memusnahkan DEK wadah `lab_result` karena
//! penghapusan peserta. Penerimaan dari rekanan ([`partner_result_target`], [`lock_partner_result_target`]) tetap
//! menolak peserta itu (hasil baru maupun koreksi), dan kehadirannya tidak dapat dicatat lagi (`attendance.rs`), jadi
//! hasil yang masih DITAHAN saat peserta dihapus tetap ditahan (KEPUTUSAN-3964).
//!
//! **Peserta belum tertaut (AC3, `[USER]` PT-71, 2026-12-28):** hasil dari rekanan DITOLAK (`409` `3225`, tanpa efek;
//! data tetap di sistem klinik), tidak disimpan untuk orang tanpa akun.

use super::service::db_error;
use crate::modules::corporate::error::CorporateError;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Galat pembacaan penautan dan rilis hasil peserta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticipantResultError {
    /// Database tidak tersedia (dicoba ulang).
    Unavailable,
    /// Data rusak (galat program); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl From<CorporateError> for ParticipantResultError {
    fn from(e: CorporateError) -> Self {
        match e {
            CorporateError::Internal(w) => Self::Internal(w),
            _ => Self::Unavailable,
        }
    }
}

/// Akun pasien yang tertaut ke peserta dan penerima layanan pemilik akun itu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkedParticipantAccount {
    /// Akun pasien penerima undangan.
    pub account_id: Uuid,
    /// Penerima layanan pemilik akun yang dirujuk penautan.
    pub care_recipient_id: Uuid,
}

/// Peserta pesanan yang dirujuk rekanan dengan `participant_ref` untuk penerimaan hasil (US-1915 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartnerResultTarget {
    /// Pesanan korporat.
    pub corporate_order_id: Uuid,
    /// Peserta perusahaan.
    pub corporate_participant_id: Uuid,
    /// Perusahaan pemilik pesanan (tenant).
    pub corporate_client_id: Uuid,
    /// Pesanan Terjadwal atau Selesai (hanya itu yang menerima hasil).
    pub accepting: bool,
    /// Tepat satu akun pasien tertaut; `None` = belum tertaut atau tertaut ganda (PT-71, TD-618).
    pub linked: Option<LinkedParticipantAccount>,
    /// Hasil langsung terlihat oleh akun tertaut (kehadiran berlaku Hadir dengan konfirmasi identitas).
    pub released: bool,
}

/// Akses satu peserta untuk pembacaan hasil oleh akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParticipantResultAccess {
    /// Tepat satu akun pasien tertaut; `None` = belum tertaut atau tertaut ganda.
    pub owner: Option<LinkedParticipantAccount>,
    /// Kehadiran berlaku Hadir dengan konfirmasi identitas. Penanda hapus/anonim baris snapshot tidak menahan hasil yang
    /// sudah dirilis (`[USER]` jawaban B, 2026-12-29).
    pub released: bool,
}

/// Peserta yang hasilnya dirilis ke satu akun pasien, beserta label tampilan pesanannya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasedParticipant {
    pub corporate_order_id: Uuid,
    pub corporate_participant_id: Uuid,
    /// Penerima layanan pemilik akun yang dirujuk penautan.
    pub care_recipient_id: Uuid,
    /// Nomor pesanan korporat (`PK-...`); `None` untuk pesanan lama tanpa nomor.
    pub order_number: Option<String>,
    /// Nama perusahaan pemesan.
    pub company_name: String,
    /// Nama layanan/paket terkunci saat konfirmasi.
    pub service_name: Option<String>,
}

struct TargetRow {
    corporate_order_id: Uuid,
    corporate_participant_id: Uuid,
    corporate_client_id: Uuid,
    status: String,
}

struct LinkRow {
    account_id: Uuid,
    care_recipient_id: Option<Uuid>,
}

/// Penautan `accepted` peserta `participant_id` pesanan `order_id`: tepat satu pasangan (akun, penerima layanan) atau
/// `None` (tidak ada / ganda).
async fn unique_link(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Option<LinkedParticipantAccount>, ParticipantResultError> {
    let rows = sqlx::query_as!(
        LinkRow,
        r#"SELECT DISTINCT r.account_id, r.care_recipient_id
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_participant_id = $2 AND i.corporate_client_id = $3
             AND r.decision = 'accepted'"#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    match rows.as_slice() {
        [only] => Ok(only
            .care_recipient_id
            .map(|care_recipient_id| LinkedParticipantAccount {
                account_id: only.account_id,
                care_recipient_id,
            })),
        _ => Ok(None),
    }
}

/// Kehadiran berlaku peserta = Hadir dengan konfirmasi identitas (UP-87).
async fn identity_confirmed_attendance(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<bool, ParticipantResultError> {
    let confirmed = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.corporate_order_attendance a
              WHERE a.corporate_order_id = $1 AND a.corporate_participant_id = $2 AND a.corporate_client_id = $3
                AND a.status = 'attended' AND a.identity_confirmed
                AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance n
                                 WHERE n.previous_id = a.id AND n.corporate_order_id = a.corporate_order_id
                                   AND n.corporate_participant_id = a.corporate_participant_id)
           ) AS "confirmed!""#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(confirmed)
}

async fn target_of(
    conn: &mut PgConnection,
    row: TargetRow,
) -> Result<PartnerResultTarget, ParticipantResultError> {
    let linked = unique_link(
        &mut *conn,
        row.corporate_client_id,
        row.corporate_order_id,
        row.corporate_participant_id,
    )
    .await?;
    let released = identity_confirmed_attendance(
        &mut *conn,
        row.corporate_client_id,
        row.corporate_order_id,
        row.corporate_participant_id,
    )
    .await?;
    Ok(PartnerResultTarget {
        corporate_order_id: row.corporate_order_id,
        corporate_participant_id: row.corporate_participant_id,
        corporate_client_id: row.corporate_client_id,
        accepting: matches!(row.status.as_str(), "scheduled" | "completed"),
        linked,
        released,
    })
}

/// Peserta `participant_ref` (ID baris snapshot yang dikirim di `order_scheduled`, US-1917) pada pesanan yang rekanan
/// pelaksananya `partner_id`, tanpa kunci (langkah rencana di luar transaksi). Tidak ada, pesanan rekanan lain, atau
/// baris snapshot dihapus/dianonimkan = `None` (jawaban sama, ADR-014 butir 3).
pub async fn partner_result_target(
    pool: &PgPool,
    partner_id: Uuid,
    participant_ref: Uuid,
) -> Result<Option<PartnerResultTarget>, ParticipantResultError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    let row = sqlx::query_as!(
        TargetRow,
        r#"SELECT p.corporate_order_id, p.corporate_participant_id, p.corporate_client_id, st.status
           FROM app.corporate_order_participant p
           JOIN app.corporate_order o ON o.id = p.corporate_order_id AND o.corporate_client_id = p.corporate_client_id
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = o.id AND st.corporate_client_id = o.corporate_client_id
           WHERE p.id = $1 AND o.partner_id = $2 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL"#,
        participant_ref,
        partner_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    match row {
        None => Ok(None),
        Some(row) => target_of(&mut conn, row).await.map(Some),
    }
}

/// Seperti [`partner_result_target`] di transaksi pemanggil, dengan proyeksi status pesanan dikunci `FOR SHARE`:
/// pencatat kehadiran mengunci baris yang sama `FOR UPDATE` (`attendance::lock_order_gate`), jadi koreksi kehadiran
/// bersamaan tidak menyelip di antara pemeriksaan rilis dan penulisan hasil.
pub async fn lock_partner_result_target(
    conn: &mut PgConnection,
    partner_id: Uuid,
    participant_ref: Uuid,
) -> Result<Option<PartnerResultTarget>, ParticipantResultError> {
    let row = sqlx::query_as!(
        TargetRow,
        r#"SELECT p.corporate_order_id, p.corporate_participant_id, p.corporate_client_id, st.status
           FROM app.corporate_order_participant p
           JOIN app.corporate_order o ON o.id = p.corporate_order_id AND o.corporate_client_id = p.corporate_client_id
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = o.id AND st.corporate_client_id = o.corporate_client_id
           WHERE p.id = $1 AND o.partner_id = $2 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL
           FOR SHARE OF st"#,
        participant_ref,
        partner_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    match row {
        None => Ok(None),
        Some(row) => target_of(conn, row).await.map(Some),
    }
}

/// Pemilik dan status rilis hasil peserta `participant_id` pesanan `order_id` milik `client_id` (pembacaan pasien,
/// US-1915 AC1-AC2, AC4). Baris snapshot yang dihapus atau dianonimkan tetap mengikuti syarat kehadiran yang sama:
/// hasil yang sudah dirilis tetap milik akun tertaut (`[USER]` jawaban B, 2026-12-29).
pub async fn participant_result_access(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<ParticipantResultAccess, ParticipantResultError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    participant_result_access_in_tx(&mut conn, client_id, order_id, participant_id).await
}

/// Seperti [`participant_result_access`] di koneksi/transaksi pemanggil, sehingga kehadiran yang baru ditulis di
/// transaksi itu ikut terlihat (TD-2701: pemberitahuan saat hasil yang ditahan dirilis). Tanpa kunci; pemanggil
/// pencatat kehadiran sudah mengunci proyeksi status pesanan `FOR UPDATE`.
pub async fn participant_result_access_in_tx(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<ParticipantResultAccess, ParticipantResultError> {
    let owner = unique_link(&mut *conn, client_id, order_id, participant_id).await?;
    let confirmed =
        identity_confirmed_attendance(&mut *conn, client_id, order_id, participant_id).await?;
    Ok(ParticipantResultAccess {
        owner,
        released: confirmed,
    })
}

/// Semua peserta yang hasilnya dirilis ke akun pasien `account_id` (US-1915 AC1, AC4): tertaut hanya ke akun ini
/// (penautan ganda dikecualikan), kehadiran berlaku Hadir dengan konfirmasi identitas, termasuk peserta yang baris
/// snapshotnya sudah dihapus atau dianonimkan (`[USER]` jawaban B, 2026-12-29). Urutan stabil (pesanan, peserta).
pub async fn released_participants_of_account(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<ReleasedParticipant>, ParticipantResultError> {
    let rows = sqlx::query_as!(
        ReleasedParticipant,
        r#"SELECT DISTINCT p.corporate_order_id, p.corporate_participant_id,
                  r.care_recipient_id AS "care_recipient_id!", n.order_number AS "order_number?",
                  c.legal_name AS company_name, l.service_name AS "service_name?"
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           JOIN app.corporate_order_participant p
             ON p.corporate_order_id = i.corporate_order_id AND p.corporate_participant_id = i.corporate_participant_id
            AND p.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_client c ON c.id = p.corporate_client_id
           JOIN app.corporate_order_attendance a
             ON a.corporate_order_id = p.corporate_order_id AND a.corporate_participant_id = p.corporate_participant_id
            AND a.corporate_client_id = p.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = p.corporate_order_id
           LEFT JOIN app.corporate_order_number n ON n.corporate_order_id = p.corporate_order_id
           WHERE r.account_id = $1 AND r.decision = 'accepted' AND r.care_recipient_id IS NOT NULL
             AND a.status = 'attended' AND a.identity_confirmed
             AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance x
                              WHERE x.previous_id = a.id AND x.corporate_order_id = a.corporate_order_id
                                AND x.corporate_participant_id = a.corporate_participant_id)
             AND NOT EXISTS (SELECT 1 FROM app.corporate_invitation_response r2
                               JOIN app.corporate_invitation i2
                                 ON i2.id = r2.corporate_invitation_id AND i2.corporate_client_id = r2.corporate_client_id
                              WHERE i2.corporate_order_id = p.corporate_order_id
                                AND i2.corporate_participant_id = p.corporate_participant_id
                                AND r2.decision = 'accepted'
                                AND (r2.account_id <> r.account_id
                                     OR r2.care_recipient_id IS DISTINCT FROM r.care_recipient_id))
           ORDER BY p.corporate_order_id, p.corporate_participant_id"#,
        account_id,
    )
    .fetch_all(pool)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(rows)
}
