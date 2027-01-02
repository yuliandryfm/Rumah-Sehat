//! Query sqlx atas tabel milik modul `profile` (DD A2): `patient` (A2.1, M), `care_recipient` (A2.2, M),
//! `identity_document` (A2.4, M), `identity_verification_request` (A2.5, T) beserta salinan data diri yang diajukan (A2.5a, MS), riwayat (A2.6, R), dan
//! proyeksinya (A2.7, P), dan `account_owner_nik_registry` (A2.8, M). Query Master memfilter baris
//! terhapus (ADR-003). Tabel T/R hanya `INSERT` (ADR-004, ADR-008); status lewat [`IvrStatusStore`] yang
//! dijalankan pustaka `status-flow` (ADR-008 butir 2-3).

use super::domain::{DocumentType, TriggerType, VerificationStatus};
use foundation::{CorrelationId, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat repository. Pesan galat database tidak dibawa (dapat memuat isi baris di DETAIL, TD-03);
/// pelanggaran constraint unik yang bermakna bisnis dipisahkan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RepoError {
    /// NIK sama dengan NIK penerima layanan lain di akun yang sama (`uqp_care_recipient_patient_id_nik_bidx`,
    /// US-108 AC4-AC5).
    DuplicateNikInAccount,
    /// NIK sudah tercatat di registri NIK pemilik akun (`uqp_account_owner_nik_registry_nik_bidx`, UP-40).
    RegistryConflict,
    /// Data tersimpan tidak sesuai kode yang dikenal (CHECK seharusnya mencegah).
    Corrupt,
    /// Galat database lain.
    Database,
}

fn map_db(e: sqlx::Error) -> RepoError {
    match e
        .as_database_error()
        .and_then(|d| d.constraint().map(str::to_owned))
        .as_deref()
    {
        Some("uqp_care_recipient_patient_id_nik_bidx") => RepoError::DuplicateNikInAccount,
        Some("uqp_account_owner_nik_registry_nik_bidx") => RepoError::RegistryConflict,
        _ => RepoError::Database,
    }
}

/// Menyisipkan profil pasien dan penerima layanan pemilik akun di transaksi milik pemanggil (pendaftaran,
/// F1-T50, KEPUTUSAN-496). Keduanya menunjuk akun `account_id` yang disisipkan transaksi yang sama.
pub(super) struct NewPatientWithOwner<'a> {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) full_name: &'a str,
    pub(super) birth_date: time::Date,
    pub(super) sex: &'a str,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_patient_with_owner(
    conn: &mut PgConnection,
    p: &NewPatientWithOwner<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.patient (id, created_at, created_by, updated_at, updated_by, account_id, processing_status) \
         VALUES ($1, $2, $3, $2, $3, $3, 'normal')",
        p.patient_id,
        p.now,
        p.account_id,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO app.care_recipient (id, created_at, created_by, updated_at, updated_by, patient_id, \
                                         is_account_owner, full_name, birth_date, sex) \
         VALUES ($1, $2, $3, $2, $3, $4, true, $5, $6, $7)",
        p.care_recipient_id,
        p.now,
        p.account_id,
        p.patient_id,
        p.full_name,
        p.birth_date,
        p.sex,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Pasien dan penerima layanan pemilik yang dihapus lunak.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Abandoned {
    pub(super) patient_id: Option<Uuid>,
    /// Semua penerima layanan yang dihapus lunak (bukan hanya yang pertama; tiap ID diaudit, ADR-005).
    pub(super) care_recipient_ids: Vec<Uuid>,
}

/// Hapus lunak pasien dan penerima layanannya milik akun `account_id` yang gagal disediakan (ADR-030 butir 5,
/// ADR-003): akun tidak pernah aktif, sehingga tidak ada data layanan yang bergantung padanya. Aktor penghapusan =
/// sistem (worker): `deleted_by` dan `updated_by` dibiarkan NULL (DD §0, review DBA D4). Bukti persetujuan (T,
/// tidak dapat diubah) tidak disentuh. Mengembalikan ID yang dihapus untuk dicatat di audit (review D5).
pub(super) async fn soft_delete_patient_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
    reason: &str,
) -> Result<Abandoned, sqlx::Error> {
    let care_recipient_ids = sqlx::query_scalar!(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = $2, updated_at = now(), updated_by = NULL \
          WHERE deleted_at IS NULL AND patient_id IN (SELECT id FROM app.patient WHERE account_id = $1) \
          RETURNING id",
        account_id,
        reason,
    )
    .fetch_all(&mut *conn)
    .await?;
    let patient_id = sqlx::query_scalar!(
        "UPDATE app.patient SET deleted_at = now(), delete_reason = $2, updated_at = now(), updated_by = NULL \
          WHERE account_id = $1 AND deleted_at IS NULL RETURNING id",
        account_id,
        reason,
    )
    .fetch_optional(conn)
    .await?;
    Ok(Abandoned {
        patient_id,
        care_recipient_ids,
    })
}

/// Nama satu penerima layanan untuk riwayat pesanan.
pub(super) struct RecipientNameRow {
    pub(super) care_recipient_id: Uuid,
    pub(super) full_name: String,
}

/// Nama penerima layanan `ids` yang milik pasien `patient_id`, **termasuk yang sudah dihapus lunak**: riwayat pesanan
/// anggota keluarga yang dihapus tetap dapat dilihat (US-109 AC3, AC4). Pengecualian sadar atas filter bawaan ADR-003,
/// dibatasi ke pasien pemilik sehingga ID milik pasien lain tidak pernah menghasilkan nama.
pub(super) async fn recipient_names_of_patient(
    pool: &PgPool,
    patient_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<RecipientNameRow>, sqlx::Error> {
    sqlx::query_as!(
        RecipientNameRow,
        "SELECT cr.id AS care_recipient_id, cr.full_name \
         FROM app.care_recipient cr \
         WHERE cr.patient_id = $1 AND cr.id = ANY($2::uuid[])",
        patient_id,
        ids,
    )
    .fetch_all(pool)
    .await
}

/// Pemilik satu penerima layanan.
pub(super) struct OwnerRow {
    pub(super) account_id: Uuid,
    pub(super) is_account_owner: bool,
}

pub(super) async fn care_recipient_owner(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<OwnerRow>, sqlx::Error> {
    sqlx::query_as!(
        OwnerRow,
        "SELECT p.account_id, cr.is_account_owner \
         FROM app.care_recipient cr \
         JOIN app.patient p ON p.id = cr.patient_id \
         WHERE cr.id = $1 AND cr.deleted_at IS NULL AND p.deleted_at IS NULL",
        care_recipient_id,
    )
    .fetch_optional(pool)
    .await
}

/// Pemilik satu penerima layanan untuk membuka **riwayat** (US-310 AC3): sama dengan [`care_recipient_owner`], tetapi
/// penerima layanan yang sudah dihapus lunak tetap ikut (riwayat anggota keluarga yang dihapus tetap dapat dilihat
/// selama datanya disimpan; KEPUTUSAN-2801). Pasien pemiliknya tetap wajib belum terhapus.
pub(super) async fn care_recipient_owner_for_history(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<OwnerRow>, sqlx::Error> {
    sqlx::query_as!(
        OwnerRow,
        "SELECT p.account_id, cr.is_account_owner \
         FROM app.care_recipient cr \
         JOIN app.patient p ON p.id = cr.patient_id \
         WHERE cr.id = $1 AND p.deleted_at IS NULL",
        care_recipient_id,
    )
    .fetch_optional(pool)
    .await
}

/// ID pasien milik akun (`patient.account_id`); `None` bila belum ada atau terhapus (ADR-003). Dipakai modul
/// lain lewat `api::patient_id_of_account` (tiket keluhan, US-1103).
pub(super) async fn patient_id_of_account(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.patient WHERE account_id = $1 AND deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(pool)
    .await
}

/// Akun milik pasien `patient_id` (penerima notifikasi atas data per pasien, US-1001). `None` bila pasien tidak ada
/// atau terhapus (ADR-003). Di transaksi pemanggil.
pub(super) async fn account_id_of_patient(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT account_id FROM app.patient WHERE id = $1 AND deleted_at IS NULL",
        patient_id,
    )
    .fetch_optional(conn)
    .await
}

/// Penerima layanan pemilik akun (`is_account_owner`) milik pasien `patient_id`: subjek data pada event audit
/// atas data per pasien (tiket keluhan, KEPUTUSAN-580). `None` bila tidak ada atau terhapus (ADR-003).
pub(super) async fn owner_care_recipient_of_patient(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.care_recipient \
         WHERE patient_id = $1 AND is_account_owner AND deleted_at IS NULL",
        patient_id,
    )
    .fetch_optional(pool)
    .await
}

/// Penerima layanan yang dikunci untuk satu use case identitas (`FOR UPDATE`): pengajuan, pembatalan, dan
/// keputusan atas penerima layanan yang sama berjalan berurutan.
pub(super) struct LockedRecipient {
    pub(super) latest_verification_request_id: Option<Uuid>,
}

pub(super) async fn lock_care_recipient(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
) -> Result<Option<LockedRecipient>, RepoError> {
    sqlx::query_as!(
        LockedRecipient,
        "SELECT latest_verification_request_id \
         FROM app.care_recipient WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        care_recipient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Permintaan verifikasi beserta status proyeksinya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RequestState {
    pub(super) id: Uuid,
    pub(super) trigger: TriggerType,
    pub(super) status: VerificationStatus,
}

struct RequestStateRaw {
    id: Uuid,
    trigger_type: String,
    status: String,
}

impl TryFrom<RequestStateRaw> for RequestState {
    type Error = RepoError;
    fn try_from(r: RequestStateRaw) -> Result<Self, RepoError> {
        Ok(Self {
            id: r.id,
            trigger: TriggerType::parse(&r.trigger_type).ok_or(RepoError::Corrupt)?,
            status: VerificationStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
        })
    }
}

pub(super) async fn request_state(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<RequestState>, RepoError> {
    let raw = sqlx::query_as!(
        RequestStateRaw,
        "SELECT r.id, r.trigger_type, s.status \
         FROM app.identity_verification_request r \
         JOIN app.identity_verification_request_state s ON s.identity_verification_request_id = r.id \
         WHERE r.id = $1",
        request_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)?;
    raw.map(RequestState::try_from).transpose()
}

/// NIK (blind index) yang tercatat di dokumen permintaan efektif, untuk mengembalikan
/// `care_recipient.nik_*` saat pengajuan dibatalkan.
pub(super) struct PreviousEffective {
    pub(super) request_id: Uuid,
    pub(super) nik_bidx: Vec<u8>,
    pub(super) nik_bidx_key_version: i16,
    pub(super) nik_last4: String,
}

/// Permintaan efektif sebelumnya: permintaan terbaru penerima layanan selain `excluding` yang tidak
/// dibatalkan (US-106 AC5, AB-05a b; temuan S-04).
pub(super) async fn previous_effective_request(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    excluding: Uuid,
) -> Result<Option<PreviousEffective>, RepoError> {
    sqlx::query_as!(
        PreviousEffective,
        "SELECT r.id AS request_id, d.nik_bidx, d.nik_bidx_key_version, d.nik_last4 \
         FROM app.identity_verification_request r \
         JOIN app.identity_verification_request_state s ON s.identity_verification_request_id = r.id \
         JOIN app.identity_document d ON d.id = r.identity_document_id \
         WHERE r.care_recipient_id = $1 AND r.id <> $2 AND s.status <> 'cancelled' \
         ORDER BY r.created_at DESC, r.id DESC LIMIT 1",
        care_recipient_id,
        excluding,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Penerima layanan pemegang baris registri NIK pemilik akun yang aktif dan cocok dengan salah satu
/// pasangan (`nik_bidx`, `nik_bidx_key_version`) kandidat (semua versi kunci aktif, TD-10).
pub(super) async fn registry_holder(
    conn: &mut PgConnection,
    candidates: &[(Vec<u8>, i16)],
) -> Result<Option<Uuid>, RepoError> {
    let (values, versions): (Vec<Vec<u8>>, Vec<i16>) = candidates.iter().cloned().unzip();
    sqlx::query_scalar!(
        "SELECT care_recipient_id FROM app.account_owner_nik_registry \
         WHERE deleted_at IS NULL \
           AND (nik_bidx, nik_bidx_key_version) IN \
               (SELECT v, k FROM UNNEST($1::bytea[], $2::smallint[]) AS c(v, k)) \
         ORDER BY created_at LIMIT 1",
        &values,
        &versions,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Baris `identity_document` baru.
pub(super) struct NewIdentityDocument<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) document_type: DocumentType,
    pub(super) nik_enc: &'a [u8],
    pub(super) nik_bidx: &'a [u8],
    pub(super) nik_bidx_key_version: i16,
    pub(super) nik_last4: &'a str,
    pub(super) data_key_id: Uuid,
    pub(super) file_id: Uuid,
    /// Swafoto pemilik akun memegang KTP (KEPUTUSAN-4007); hanya dokumen KTP (CHECK
    /// `ck_identity_document_selfie_ktp_only`). `None` = pengajuan tanpa swafoto.
    pub(super) selfie_file_id: Option<Uuid>,
}

pub(super) async fn insert_identity_document(
    conn: &mut PgConnection,
    d: &NewIdentityDocument<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.identity_document (id, created_by, updated_by, care_recipient_id, document_type, \
                                            nik_enc, nik_bidx, nik_bidx_key_version, nik_last4, \
                                            data_key_id, file_id, selfie_file_id) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        d.id,
        d.created_by,
        d.care_recipient_id,
        d.document_type.as_str(),
        d.nik_enc,
        d.nik_bidx,
        d.nik_bidx_key_version,
        d.nik_last4,
        d.data_key_id,
        d.file_id,
        d.selfie_file_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

pub(super) async fn insert_request(
    conn: &mut PgConnection,
    id: Uuid,
    created_by: Uuid,
    care_recipient_id: Uuid,
    identity_document_id: Uuid,
    trigger: TriggerType,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.identity_verification_request \
             (id, created_by, care_recipient_id, identity_document_id, trigger_type) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        created_by,
        care_recipient_id,
        identity_document_id,
        trigger.as_str(),
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    // Nama lengkap dan tanggal lahir yang diajukan dipaku di transaksi yang sama, dari baris penerima layanan yang sama
    // (temuan P-1, review DBA k33 BLOKIR-1, review keamanan B-2): yang disetujui Verifikator adalah nilai ini, bukan
    // nilai care_recipient sesudahnya. Semua jalur pembuat permintaan (pengajuan pemilik akun dan anggota keluarga,
    // verifikasi ulang karena ubah profil, koreksi Petugas PDP) lewat fungsi ini, sesudah data diri ditulis.
    let pinned = sqlx::query!(
        "INSERT INTO app.identity_verification_request_identity \
             (id, created_by, updated_by, identity_verification_request_id, care_recipient_id, full_name, birth_date) \
         SELECT $1, $2, $2, $3, cr.id, cr.full_name, cr.birth_date \
           FROM app.care_recipient cr WHERE cr.id = $4",
        new_id(),
        created_by,
        id,
        care_recipient_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if pinned != 1 {
        return Err(RepoError::Corrupt);
    }
    Ok(())
}

/// NIK yang terakhir diajukan di `care_recipient` (DD A2.2): blind index versi kunci terbaru + 4 digit.
pub(super) struct RecipientNik<'a> {
    pub(super) bidx: &'a [u8],
    pub(super) key_version: i16,
    pub(super) last4: &'a str,
}

/// Memindahkan penunjuk permintaan efektif dan NIK terakhir penerima layanan (`None` = "Belum diunggah").
pub(super) async fn set_effective_request(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    request_id: Option<Uuid>,
    nik: Option<RecipientNik<'_>>,
    updated_by: Uuid,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.care_recipient \
         SET latest_verification_request_id = $2, nik_bidx = $3, nik_bidx_key_version = $4, \
             nik_last4 = $5, updated_at = now(), updated_by = $6 \
         WHERE id = $1 AND deleted_at IS NULL",
        care_recipient_id,
        request_id,
        nik.as_ref().map(|n| n.bidx),
        nik.as_ref().map(|n| n.key_version),
        nik.as_ref().map(|n| n.last4),
        updated_by,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Isi event riwayat status selain status (DD STD-R).
#[derive(Debug, Clone)]
pub(super) struct EventDetails {
    /// ID baris event (dipakai juga sebagai AAD keterangan terenkripsi, F1-T62).
    pub(super) event_id: Uuid,
    pub(super) actor_type: &'static str,
    pub(super) actor_account_id: Uuid,
    pub(super) reason_code: Option<&'static str>,
    pub(super) note_enc: Option<Vec<u8>>,
    pub(super) note_data_key_id: Option<Uuid>,
    pub(super) correlation_id: CorrelationId,
}

/// [`StatusStore`] satu permintaan verifikasi di transaksi pemanggil (jalur tulis ADR-008 butir 2).
pub(super) struct IvrStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) request_id: Uuid,
    pub(super) details: EventDetails,
}

impl StatusStore<VerificationStatus> for IvrStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<VerificationStatus>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.identity_verification_request_state \
             WHERE identity_verification_request_id = $1",
            self.request_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: VerificationStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<VerificationStatus>) -> Result<Appended, RepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan (tanpa galat yang membatalkan
        // transaksi); pustaka status-flow lalu mengevaluasi ulang dari status baru.
        let n = sqlx::query!(
            "INSERT INTO app.identity_verification_request_status_event \
                 (id, identity_verification_request_id, version, from_status, to_status, reason_code, \
                  note_enc, note_data_key_id, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             ON CONFLICT ON CONSTRAINT uq_ivr_status_event_identity_verification_request_id_version \
             DO NOTHING",
            self.details.event_id,
            self.request_id,
            step.version,
            step.from.map(VerificationStatus::as_str),
            step.to.as_str(),
            self.details.reason_code,
            self.details.note_enc.as_deref(),
            self.details.note_data_key_id,
            self.details.actor_type,
            self.details.actor_account_id,
            self.details.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<VerificationStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.identity_verification_request_state \
                     (identity_verification_request_id, status, version) \
                 VALUES ($1, $2, 1)",
                self.request_id,
                step.to.as_str(),
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.identity_verification_request_state \
                 SET status = $2, version = $3, updated_at = now() \
                 WHERE identity_verification_request_id = $1 AND version = $3 - 1",
                self.request_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Status identitas yang tampil ke pemilik (AB-05): permintaan efektif dan alasan keputusan terakhirnya.
pub(super) struct StatusRow {
    pub(super) request_id: Option<Uuid>,
    pub(super) trigger_type: Option<String>,
    pub(super) status: Option<String>,
    pub(super) reason_code: Option<String>,
    pub(super) submitted_at: Option<OffsetDateTime>,
    pub(super) nik_last4: Option<String>,
    /// Event status terakhir beserta keterangan terenkripsinya (US-201 AC3a).
    pub(super) event_id: Option<Uuid>,
    pub(super) note_enc: Option<Vec<u8>>,
    pub(super) note_data_key_id: Option<Uuid>,
    /// Dokumen permintaan efektif memuat swafoto memegang KTP (KEPUTUSAN-4007); `false` bila belum diunggah.
    pub(super) selfie_included: bool,
}

pub(super) async fn identity_status(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<StatusRow>, RepoError> {
    sqlx::query_as!(
        StatusRow,
        r#"SELECT r.id AS "request_id?", r.trigger_type AS "trigger_type?", s.status AS "status?",
                  e.reason_code AS "reason_code?", r.created_at AS "submitted_at?",
                  cr.nik_last4 AS "nik_last4?", e.id AS "event_id?", e.note_enc AS "note_enc?",
                  e.note_data_key_id AS "note_data_key_id?",
                  (d.selfie_file_id IS NOT NULL) AS "selfie_included!"
           FROM app.care_recipient cr
           LEFT JOIN app.identity_verification_request r ON r.id = cr.latest_verification_request_id
           LEFT JOIN app.identity_document d ON d.id = r.identity_document_id
           LEFT JOIN app.identity_verification_request_state s ON s.identity_verification_request_id = r.id
           LEFT JOIN app.identity_verification_request_status_event e
                  ON e.identity_verification_request_id = r.id AND e.version = s.version
           WHERE cr.id = $1 AND cr.deleted_at IS NULL"#,
        care_recipient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Data diri terverifikasi satu penerima layanan (status permintaan efektif `approved`, US-201).
pub(super) struct VerifiedIdentityRow {
    pub(super) care_recipient_id: Uuid,
    pub(super) full_name: String,
    pub(super) birth_date: time::Date,
    /// Dokumen permintaan efektif memuat swafoto memegang KTP (KEPUTUSAN-4007).
    pub(super) selfie_verified: bool,
}

/// Nama dan tanggal lahir YANG DIAJUKAN dan disetujui (salinan beku `identity_verification_request_identity` milik
/// permintaan efektif berstatus `approved`, US-201 AC2) untuk penerima layanan `ids`, dengan penerima layanan dan
/// pasiennya aktif (ADR-003). Sengaja TIDAK membaca `care_recipient.full_name/birth_date`: nilai itu dapat berubah selagi
/// permintaan Menunggu lalu kembali ke permintaan Disetujui lama lewat pembatalan, atau diubah sebelum Verifikator
/// memutuskan (temuan P-1, review DBA k33 BLOKIR-1, review keamanan B-2). Permintaan lama tanpa salinan, salinan yang
/// dianonimkan atau dihapus, dan ID lain (belum diunggah, menunggu, ditolak, terhapus, tidak ada) tidak ada di hasil
/// (gagal-tertutup).
pub(super) async fn verified_identities(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<VerifiedIdentityRow>, RepoError> {
    sqlx::query_as!(
        VerifiedIdentityRow,
        r#"SELECT cr.id AS care_recipient_id, v.full_name, v.birth_date,
                  (d.selfie_file_id IS NOT NULL) AS "selfie_verified!"
           FROM app.care_recipient cr
           JOIN app.patient p ON p.id = cr.patient_id AND p.deleted_at IS NULL
           JOIN app.identity_verification_request_state s
             ON s.identity_verification_request_id = cr.latest_verification_request_id
           LEFT JOIN app.identity_verification_request r ON r.id = s.identity_verification_request_id
           LEFT JOIN app.identity_document d
                  ON d.id = r.identity_document_id AND d.care_recipient_id = cr.id AND d.deleted_at IS NULL
           JOIN app.identity_verification_request_identity v
             ON v.identity_verification_request_id = s.identity_verification_request_id AND v.care_recipient_id = cr.id
            AND v.deleted_at IS NULL AND v.anonymized_at IS NULL
           WHERE cr.id = ANY($1::uuid[]) AND cr.deleted_at IS NULL AND s.status = 'approved'"#,
        ids,
    )
    .fetch_all(conn)
    .await
    .map_err(map_db)
}

/// Bahan gerbang layanan berverifikasi (US-107): status permintaan efektif dan konfirmasi data diri akun.
pub(super) struct EligibilityRow {
    pub(super) status: Option<String>,
    pub(super) profile_confirmed: bool,
}

/// Status permintaan efektif penerima layanan `care_recipient_id` beserta konfirmasi data diri pasiennya (US-107).
/// `None` bila penerima layanan atau pasiennya tidak ada atau terhapus (ADR-003).
pub(super) async fn service_eligibility(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<EligibilityRow>, RepoError> {
    sqlx::query_as!(
        EligibilityRow,
        r#"SELECT s.status AS "status?", p.profile_confirmed_at IS NOT NULL AS "profile_confirmed!"
           FROM app.care_recipient cr
           JOIN app.patient p ON p.id = cr.patient_id AND p.deleted_at IS NULL
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE cr.id = $1 AND cr.deleted_at IS NULL"#,
        care_recipient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Seperti [`service_eligibility`] di transaksi pemanggil, dengan baris penerima layanan dikunci `FOR SHARE` sampai
/// transaksi selesai: pengajuan dan perubahan data diri yang mengganti permintaan efektif (`UPDATE care_recipient`)
/// menunggu transaksi pemesanan (US-107).
pub(super) async fn service_eligibility_locked(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
) -> Result<Option<EligibilityRow>, RepoError> {
    sqlx::query_as!(
        EligibilityRow,
        r#"SELECT s.status AS "status?", p.profile_confirmed_at IS NOT NULL AS "profile_confirmed!"
           FROM app.care_recipient cr
           JOIN app.patient p ON p.id = cr.patient_id AND p.deleted_at IS NULL
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE cr.id = $1 AND cr.deleted_at IS NULL
           FOR SHARE OF cr"#,
        care_recipient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

// ----------------------------------------------------------------------------------------------------
// Verifikator (F1-T62, US-201).

/// Satu baris antrean pengajuan menunggu (US-201 AC1).
pub(super) struct QueueRow {
    pub(super) request_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) trigger_type: String,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) document_type: String,
    pub(super) nik_last4: String,
    pub(super) full_name: String,
    pub(super) birth_date: time::Date,
    pub(super) sex: String,
    pub(super) is_account_owner: bool,
}

/// Pengajuan berstatus `pending` urut dari yang terlama (`created_at`, lalu `id`), setelah `after`
/// (ID permintaan terakhir halaman sebelumnya). Cursor yang tidak dikenal menghasilkan halaman kosong.
pub(super) async fn pending_queue(
    pool: &PgPool,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<QueueRow>, RepoError> {
    sqlx::query_as!(
        QueueRow,
        r#"SELECT r.id AS request_id, r.care_recipient_id, r.trigger_type, r.created_at AS submitted_at,
                  d.document_type, d.nik_last4 AS "nik_last4!", COALESCE(v.full_name, cr.full_name) AS "full_name!",
                  COALESCE(v.birth_date, cr.birth_date) AS "birth_date!", cr.sex,
                  cr.is_account_owner
           FROM app.identity_verification_request_state s
           JOIN app.identity_verification_request r ON r.id = s.identity_verification_request_id
           JOIN app.identity_document d ON d.id = r.identity_document_id
           JOIN app.care_recipient cr ON cr.id = r.care_recipient_id
           LEFT JOIN app.identity_verification_request_identity v
                  ON v.identity_verification_request_id = r.id AND v.care_recipient_id = r.care_recipient_id
           WHERE s.status = 'pending' AND cr.deleted_at IS NULL AND d.deleted_at IS NULL
             AND ($1::uuid IS NULL OR (r.created_at, r.id) >
                  (SELECT c.created_at, c.id FROM app.identity_verification_request c WHERE c.id = $1))
           ORDER BY r.created_at, r.id
           LIMIT $2"#,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Jumlah pengajuan menunggu dan waktu pengajuan terlama (Beranda staf, CR-055): saringan sama persis dengan
/// [`pending_queue`], sehingga angka sama dengan isi antrean seluruh halaman.
pub(super) struct PendingStatsRow {
    pub(super) waiting: i64,
    pub(super) oldest: Option<OffsetDateTime>,
}

pub(super) async fn pending_stats(pool: &PgPool) -> Result<PendingStatsRow, RepoError> {
    sqlx::query_as!(
        PendingStatsRow,
        r#"SELECT count(*)::bigint AS "waiting!", min(r.created_at) AS oldest
           FROM app.identity_verification_request_state s
           JOIN app.identity_verification_request r ON r.id = s.identity_verification_request_id
           JOIN app.identity_document d ON d.id = r.identity_document_id
           JOIN app.care_recipient cr ON cr.id = r.care_recipient_id
           WHERE s.status = 'pending' AND cr.deleted_at IS NULL AND d.deleted_at IS NULL"#,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Satu hari dalam jendela hitungan keputusan: `day` = indeks hari sejak `from` (0 = hari pertama).
pub(super) struct DecisionDayRow {
    pub(super) day: i32,
    pub(super) n: i64,
}

/// Keputusan Verifikator `actor` (setujui/tolak, US-201) pada `[from, to)`, dikelompokkan per 24 jam sejak `from`.
/// `from` selalu tengah malam WIB; WIB tanpa musim panas, jadi setiap hari tepat 86.400 detik. Belum ada index pada
/// `actor_account_id` tabel ini (pindai riwayat status; volume awal kecil): index parsial diusulkan sebagai TD bila
/// volume riwayat membesar (CR-055).
pub(super) async fn verifier_decisions_per_day(
    pool: &PgPool,
    actor: Uuid,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Vec<DecisionDayRow>, RepoError> {
    sqlx::query_as!(
        DecisionDayRow,
        r#"SELECT floor(extract(epoch FROM (e.created_at - $2)) / 86400)::int AS "day!",
                  count(*)::bigint AS "n!"
           FROM app.identity_verification_request_status_event e
           WHERE e.actor_account_id = $1 AND e.actor_type = 'rs_admin'
             AND e.to_status IN ('approved', 'rejected')
             AND e.created_at >= $2 AND e.created_at < $3
           GROUP BY 1"#,
        actor,
        from,
        to,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pengajuan yang akan diputuskan atau fotonya dibuka: penerima layanan, pemilik, dan dokumen.
pub(super) struct DecisionTarget {
    pub(super) care_recipient_id: Uuid,
    pub(super) is_account_owner: bool,
    pub(super) owner_account_id: Uuid,
    /// Akun pembuat pengajuan (pasien, atau Petugas PDP untuk verifikasi ulang karena perbaikan data, US-1603 AC5).
    pub(super) requested_by: Option<Uuid>,
    pub(super) document_id: Uuid,
    /// `ktp` | `kk` (menentukan tujuan berkas saat URL foto diterbitkan, US-108 AC2).
    pub(super) document_type: String,
    pub(super) nik_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
    pub(super) file_id: Uuid,
    /// Swafoto memegang KTP (KEPUTUSAN-4007); `None` = pengajuan tanpa swafoto.
    pub(super) selfie_file_id: Option<Uuid>,
}

pub(super) async fn decision_target(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<DecisionTarget>, RepoError> {
    sqlx::query_as!(
        DecisionTarget,
        "SELECT r.care_recipient_id, cr.is_account_owner, p.account_id AS owner_account_id, r.created_by AS requested_by, \
                d.id AS document_id, d.document_type, d.nik_enc, d.data_key_id, d.file_id, d.selfie_file_id \
         FROM app.identity_verification_request r \
         JOIN app.identity_document d ON d.id = r.identity_document_id \
         JOIN app.care_recipient cr ON cr.id = r.care_recipient_id \
         JOIN app.patient p ON p.id = cr.patient_id \
         WHERE r.id = $1 AND cr.deleted_at IS NULL AND p.deleted_at IS NULL AND d.deleted_at IS NULL",
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Detail pengajuan untuk Verifikator (US-201 AC1): data diri, dokumen, status, dan keputusan terakhir.
pub(super) struct DetailRow {
    pub(super) request_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) trigger_type: String,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) document_id: Uuid,
    pub(super) document_type: String,
    pub(super) nik_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
    /// Pengajuan memuat swafoto memegang KTP (KEPUTUSAN-4007).
    pub(super) has_selfie: bool,
    pub(super) full_name: String,
    pub(super) birth_date: time::Date,
    pub(super) sex: String,
    pub(super) is_account_owner: bool,
    pub(super) owner_account_id: Uuid,
    /// Akun pembuat pengajuan (lihat [`DecisionTarget::requested_by`]).
    pub(super) requested_by: Option<Uuid>,
    pub(super) status: String,
    pub(super) reason_code: Option<String>,
    pub(super) status_changed_at: OffsetDateTime,
    /// Hubungan dengan pemilik akun (`None` untuk pemilik akun).
    pub(super) relationship: Option<String>,
    /// Data pemilik akun, hanya untuk pengajuan anggota keluarga (US-201 AC4: Verifikator memastikan pemilik akun
    /// tercantum sebagai orang tua/wali di KK). `None` untuk pengajuan pemilik akun.
    pub(super) owner_full_name: Option<String>,
    pub(super) owner_birth_date: Option<time::Date>,
    /// Status permintaan verifikasi terakhir pemilik akun (`None` = belum pernah mengajukan).
    pub(super) owner_identity_status: Option<String>,
}

/// Detail pengajuan untuk Verifikator. Nama dan tanggal lahir = nilai YANG DIAJUKAN (salinan beku
/// `identity_verification_request_identity`), sehingga yang disetujui sama dengan yang dibaca gerbang identitas
/// terverifikasi walau profil diubah selagi Menunggu (review keamanan B-2); permintaan lama tanpa salinan menampilkan
/// nilai `care_recipient`. Antrean ([`pending_queue`]) memakai aturan yang sama.
pub(super) async fn verification_detail(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<DetailRow>, RepoError> {
    sqlx::query_as!(
        DetailRow,
        r#"SELECT r.id AS request_id, r.care_recipient_id, r.trigger_type, r.created_at AS submitted_at,
                  d.id AS document_id, d.document_type, d.nik_enc, d.data_key_id,
                  (d.selfie_file_id IS NOT NULL) AS "has_selfie!",
                  COALESCE(v.full_name, cr.full_name) AS "full_name!",
                  COALESCE(v.birth_date, cr.birth_date) AS "birth_date!", cr.sex,
                  cr.is_account_owner, p.account_id AS owner_account_id,
                  r.created_by AS requested_by, s.status, e.reason_code, e.created_at AS status_changed_at,
                  cr.relationship, o.full_name AS "owner_full_name?", o.birth_date AS "owner_birth_date?",
                  os.status AS "owner_identity_status?"
           FROM app.identity_verification_request r
           JOIN app.identity_verification_request_state s ON s.identity_verification_request_id = r.id
           JOIN app.identity_verification_request_status_event e
                ON e.identity_verification_request_id = r.id AND e.version = s.version
           JOIN app.identity_document d ON d.id = r.identity_document_id
           JOIN app.care_recipient cr ON cr.id = r.care_recipient_id
           LEFT JOIN app.identity_verification_request_identity v
                  ON v.identity_verification_request_id = r.id AND v.care_recipient_id = r.care_recipient_id
           JOIN app.patient p ON p.id = cr.patient_id
           LEFT JOIN app.care_recipient o
                  ON NOT cr.is_account_owner AND o.patient_id = p.id AND o.is_account_owner
                     AND o.deleted_at IS NULL
           LEFT JOIN app.identity_verification_request_state os
                  ON os.identity_verification_request_id = o.latest_verification_request_id
           WHERE r.id = $1 AND cr.deleted_at IS NULL AND p.deleted_at IS NULL AND d.deleted_at IS NULL"#,
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Penerima layanan **lain** pemegang baris registri NIK pemilik akun aktif yang cocok dengan salah satu
/// kandidat blind index (semua versi kunci aktif, TD-10; UP-40, US-201 AC7).
pub(super) async fn other_registry_holder(
    conn: &mut PgConnection,
    candidates: &[(Vec<u8>, i16)],
    care_recipient_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    let (values, versions): (Vec<Vec<u8>>, Vec<i16>) = candidates.iter().cloned().unzip();
    sqlx::query_scalar!(
        "SELECT care_recipient_id FROM app.account_owner_nik_registry \
         WHERE deleted_at IS NULL AND care_recipient_id <> $3 \
           AND (nik_bidx, nik_bidx_key_version) IN \
               (SELECT v, k FROM UNNEST($1::bytea[], $2::smallint[]) AS c(v, k)) \
         ORDER BY created_at LIMIT 1",
        &values,
        &versions,
        care_recipient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Soft delete baris registri aktif penerima layanan (NIK lama) sebelum NIK baru disetujui (ADR-003).
pub(super) async fn retire_registry(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    actor_account_id: Uuid,
    reason: &str,
) -> Result<(), RepoError> {
    sqlx::query!(
        "UPDATE app.account_owner_nik_registry \
         SET deleted_at = now(), deleted_by = $2, delete_reason = $3, updated_at = now(), updated_by = $2 \
         WHERE care_recipient_id = $1 AND deleted_at IS NULL",
        care_recipient_id,
        actor_account_id,
        reason,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Baris registri NIK pemilik akun baru (A2.8).
pub(super) struct NewRegistry<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) nik_bidx: &'a [u8],
    pub(super) nik_bidx_key_version: i16,
    pub(super) care_recipient_id: Uuid,
    pub(super) identity_verification_request_id: Uuid,
}

/// Menyisipkan registri; NIK yang sudah tercatat aktif = [`RepoError::RegistryConflict`].
pub(super) async fn insert_registry(
    conn: &mut PgConnection,
    r: &NewRegistry<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.account_owner_nik_registry \
             (id, created_by, updated_by, nik_bidx, nik_bidx_key_version, care_recipient_id, \
              identity_verification_request_id) \
         VALUES ($1, $2, $2, $3, $4, $5, $6)",
        r.id,
        r.created_by,
        r.nik_bidx,
        r.nik_bidx_key_version,
        r.care_recipient_id,
        r.identity_verification_request_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Dokumen NIK pemilik akun yang sudah disetujui untuk akun pasien `owner_account_id` (baris registri aktif
/// penerima layanan pemilik akun; US-201 AC8, KEPUTUSAN-294).
pub(super) struct OwnerDocument {
    pub(super) document_id: Uuid,
    pub(super) data_key_id: Uuid,
    pub(super) nik_enc: Vec<u8>,
}

pub(super) async fn approved_owner_document(
    pool: &PgPool,
    owner_account_id: Uuid,
) -> Result<Option<OwnerDocument>, RepoError> {
    sqlx::query_as!(
        OwnerDocument,
        "SELECT d.id AS document_id, d.data_key_id, d.nik_enc \
         FROM app.account_owner_nik_registry g \
         JOIN app.care_recipient cr ON cr.id = g.care_recipient_id \
         JOIN app.patient p ON p.id = cr.patient_id \
         JOIN app.identity_verification_request r ON r.id = g.identity_verification_request_id \
         JOIN app.identity_document d ON d.id = r.identity_document_id \
         WHERE p.account_id = $1 AND cr.is_account_owner \
           AND g.deleted_at IS NULL AND cr.deleted_at IS NULL AND p.deleted_at IS NULL \
         ORDER BY g.created_at DESC LIMIT 1",
        owner_account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Dokumen NIK pengajuan pemilik akun yang masih `pending` di akun pasien `owner_account_id` (paling banyak
/// satu per penerima layanan, US-106 AC5; US-201 AC8, KEPUTUSAN-294). Dipakai saat Verifikator memutuskan
/// pengajuan anggota keluarga di akun yang pemiliknya baru mengajukan NIK.
pub(super) async fn pending_owner_document(
    pool: &PgPool,
    owner_account_id: Uuid,
) -> Result<Option<OwnerDocument>, RepoError> {
    sqlx::query_as!(
        OwnerDocument,
        "SELECT d.id AS document_id, d.data_key_id, d.nik_enc \
         FROM app.identity_verification_request_state s \
         JOIN app.identity_verification_request r ON r.id = s.identity_verification_request_id \
         JOIN app.identity_document d ON d.id = r.identity_document_id \
         JOIN app.care_recipient cr ON cr.id = r.care_recipient_id \
         JOIN app.patient p ON p.id = cr.patient_id \
         WHERE p.account_id = $1 AND cr.is_account_owner AND s.status = 'pending' \
           AND cr.deleted_at IS NULL AND p.deleted_at IS NULL AND d.deleted_at IS NULL \
         ORDER BY r.created_at DESC LIMIT 1",
        owner_account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

// ----------------------------------------------------------------------------------------------------
// Profil dan alamat pasien (F1-T56, US-105). Semua query dibatasi ke akun pemanggil lewat
// `patient.account_id`, sehingga ID alamat yang tidak ada dan milik akun lain memberi hasil yang sama.

/// Profil pemilik akun: baris `patient` + `care_recipient` pemilik akun + status identitas efektif.
pub(super) struct OwnProfile {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) full_name: String,
    pub(super) birth_date: time::Date,
    pub(super) sex: String,
    pub(super) phone: Option<String>,
    pub(super) latest_verification_request_id: Option<Uuid>,
    /// Waktu pasien mengonfirmasi data pendaftaran (`None` = belum terkonfirmasi, KEPUTUSAN-524).
    pub(super) profile_confirmed_at: Option<OffsetDateTime>,
    /// Status permintaan efektif (`None` = "Belum diunggah").
    pub(super) identity_status: Option<String>,
}

/// Membaca profil akun `account_id` tanpa mengunci.
pub(super) async fn own_profile(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Option<OwnProfile>, RepoError> {
    sqlx::query_as!(
        OwnProfile,
        r#"SELECT p.id AS patient_id, cr.id AS care_recipient_id, cr.full_name, cr.birth_date, cr.sex,
                  p.phone, cr.latest_verification_request_id, p.profile_confirmed_at,
                  s.status AS "identity_status?"
           FROM app.patient p
           JOIN app.care_recipient cr ON cr.patient_id = p.id AND cr.is_account_owner
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE p.account_id = $1 AND p.deleted_at IS NULL AND cr.deleted_at IS NULL"#,
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Apakah data diri pendaftaran akun `account_id` sudah dikonfirmasi (US-101 AC1d). `None` bila akun belum
/// punya `patient` aktif.
pub(super) async fn profile_confirmed(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Option<bool>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT profile_confirmed_at IS NOT NULL AS "confirmed!" FROM app.patient
            WHERE account_id = $1 AND deleted_at IS NULL"#,
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Membaca dan mengunci (`FOR UPDATE`) profil akun `account_id`: dua simpan paralel berjalan berurutan.
pub(super) async fn lock_own_profile(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<OwnProfile>, RepoError> {
    sqlx::query_as!(
        OwnProfile,
        r#"SELECT p.id AS patient_id, cr.id AS care_recipient_id, cr.full_name, cr.birth_date, cr.sex,
                  p.phone, cr.latest_verification_request_id, p.profile_confirmed_at,
                  s.status AS "identity_status?"
           FROM app.patient p
           JOIN app.care_recipient cr ON cr.patient_id = p.id AND cr.is_account_owner
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE p.account_id = $1 AND p.deleted_at IS NULL AND cr.deleted_at IS NULL
           FOR UPDATE OF p, cr"#,
        account_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Menandai data diri pasien terkonfirmasi (sekali; trigger menolak perubahan berikutnya, KEPUTUSAN-525).
pub(super) async fn confirm_patient_profile(
    conn: &mut PgConnection,
    patient_id: Uuid,
    updated_by: Uuid,
    now: OffsetDateTime,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.patient SET profile_confirmed_at = $3, updated_at = $3, updated_by = $2 \
          WHERE id = $1 AND profile_confirmed_at IS NULL AND deleted_at IS NULL",
        patient_id,
        updated_by,
        now,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Mengubah nama, tanggal lahir, dan jenis kelamin penerima layanan pemilik akun.
pub(super) async fn update_owner_profile(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    full_name: &str,
    birth_date: time::Date,
    sex: &str,
    updated_by: Uuid,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.care_recipient \
         SET full_name = $2, birth_date = $3, sex = $4, updated_at = now(), updated_by = $5 \
         WHERE id = $1 AND is_account_owner AND deleted_at IS NULL",
        care_recipient_id,
        full_name,
        birth_date,
        sex,
        updated_by,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Mengubah nomor HP profil (`None` = dikosongkan).
/// Hasil salin nomor WhatsApp terverifikasi ke `patient.phone` (KEPUTUSAN-752).
pub(super) struct SyncedPhone {
    pub(super) care_recipient_id: Uuid,
}

/// Menyalin nomor WhatsApp terverifikasi ke `patient.phone` pasien milik `account_id` (KEPUTUSAN-752, TD-460), di
/// transaksi pemanggil (worker IdP). Hanya bila nomornya berbeda (`IS DISTINCT FROM`): nomor sama = `None` tanpa
/// tulisan. Aktor sistem (`updated_by` NULL, pola `soft_delete_patient_of_account`). Pasien atau penerima layanan
/// pemilik yang terhapus = `None`.
pub(super) async fn sync_owner_phone(
    conn: &mut PgConnection,
    account_id: Uuid,
    phone: &str,
) -> Result<Option<SyncedPhone>, RepoError> {
    // Baris pasien dikunci dulu (urutan sama dengan simpan profil, `lock_own_profile`), lalu ditulis hanya bila
    // berbeda; pasien tanpa penerima layanan pemilik yang aktif, atau yang sudah dianonimkan, tidak ditulis (tidak ada
    // objek audit; profil anonim tidak boleh menerima nomor asli lagi, review DBA p28).
    let Some(row) = sqlx::query!(
        r#"SELECT p.id AS patient_id, p.phone, cr.id AS care_recipient_id
             FROM app.patient p
             JOIN app.care_recipient cr
               ON cr.patient_id = p.id AND cr.is_account_owner AND cr.deleted_at IS NULL
            WHERE p.account_id = $1 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL
            FOR UPDATE OF p"#,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?
    else {
        return Ok(None);
    };
    if row.phone.as_deref() == Some(phone) {
        return Ok(None);
    }
    let n = sqlx::query!(
        "UPDATE app.patient SET phone = $2, updated_at = now(), updated_by = NULL \
          WHERE id = $1 AND deleted_at IS NULL AND anonymized_at IS NULL",
        row.patient_id,
        phone,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(Some(SyncedPhone {
            care_recipient_id: row.care_recipient_id,
        }))
    } else {
        Err(RepoError::Database)
    }
}

/// Dokumen dan NIK terakhir dari permintaan efektif yang sudah disetujui: dasar permintaan
/// `profile_changed` (US-105 AC3), yang memakai dokumen yang sama dan tidak meminta NIK atau foto baru.
pub(super) struct EffectiveDocument {
    pub(super) document_id: Uuid,
    pub(super) nik_bidx: Vec<u8>,
    pub(super) nik_bidx_key_version: i16,
    pub(super) nik_last4: String,
}

pub(super) async fn effective_document(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<EffectiveDocument>, RepoError> {
    sqlx::query_as!(
        EffectiveDocument,
        "SELECT d.id AS document_id, d.nik_bidx, d.nik_bidx_key_version, d.nik_last4 \
         FROM app.identity_verification_request r \
         JOIN app.identity_document d ON d.id = r.identity_document_id \
         WHERE r.id = $1",
        request_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Satu alamat aktif milik pasien.
pub(super) struct AddressRow {
    pub(super) id: Uuid,
    pub(super) label: Option<String>,
    pub(super) recipient_name: String,
    pub(super) recipient_phone: String,
    pub(super) address_line: String,
    pub(super) province_name: String,
    pub(super) city_name: String,
    pub(super) postal_code: Option<String>,
    pub(super) notes: Option<String>,
    pub(super) time_zone: String,
    pub(super) is_default: bool,
}

/// Alamat aktif pasien: alamat utama lebih dulu, lalu urutan dibuat (KU-04: baris terhapus tidak tampil).
pub(super) async fn list_addresses(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Vec<AddressRow>, RepoError> {
    sqlx::query_as!(
        AddressRow,
        "SELECT id, label, recipient_name, recipient_phone, address_line, province_name, city_name, \
                postal_code, notes, time_zone, is_default \
         FROM app.address WHERE patient_id = $1 AND deleted_at IS NULL \
         ORDER BY is_default DESC, created_at, id",
        patient_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pasien milik akun `account_id` beserta penerima layanan pemilik akunnya, dengan `patient` dikunci:
/// semua perubahan alamat satu pasien berjalan berurutan.
pub(super) struct LockedPatient {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
}

pub(super) async fn lock_patient(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<LockedPatient>, RepoError> {
    sqlx::query_as!(
        LockedPatient,
        "SELECT p.id AS patient_id, cr.id AS care_recipient_id \
         FROM app.patient p \
         JOIN app.care_recipient cr ON cr.patient_id = p.id AND cr.is_account_owner \
         WHERE p.account_id = $1 AND p.deleted_at IS NULL AND cr.deleted_at IS NULL \
         FOR UPDATE OF p",
        account_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

pub(super) async fn count_addresses(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.address WHERE patient_id = $1 AND deleted_at IS NULL"#,
        patient_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Alamat aktif `address_id` **milik pasien `patient_id`**; selain itu `None` (ID tidak ada dan milik
/// pasien lain tidak dapat dibedakan, KU-03).
pub(super) async fn find_address(
    conn: &mut PgConnection,
    patient_id: Uuid,
    address_id: Uuid,
) -> Result<Option<AddressRow>, RepoError> {
    sqlx::query_as!(
        AddressRow,
        "SELECT id, label, recipient_name, recipient_phone, address_line, province_name, city_name, \
                postal_code, notes, time_zone, is_default \
         FROM app.address WHERE id = $1 AND patient_id = $2 AND deleted_at IS NULL",
        address_id,
        patient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Baris alamat baru atau nilai baru alamat yang diubah.
pub(super) struct AddressWrite<'a> {
    pub(super) id: Uuid,
    pub(super) patient_id: Uuid,
    pub(super) actor_account_id: Uuid,
    pub(super) label: Option<&'a str>,
    pub(super) recipient_name: &'a str,
    pub(super) recipient_phone: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) notes: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) is_default: bool,
}

pub(super) async fn insert_address(
    conn: &mut PgConnection,
    a: &AddressWrite<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.address (id, created_by, updated_by, patient_id, label, recipient_name, \
                                  recipient_phone, address_line, province_name, city_name, postal_code, \
                                  notes, time_zone, is_default) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        a.id,
        a.actor_account_id,
        a.patient_id,
        a.label,
        a.recipient_name,
        a.recipient_phone,
        a.address_line,
        a.province_name,
        a.city_name,
        a.postal_code,
        a.notes,
        a.time_zone,
        a.is_default,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

pub(super) async fn update_address(
    conn: &mut PgConnection,
    a: &AddressWrite<'_>,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.address \
         SET label = $3, recipient_name = $4, recipient_phone = $5, address_line = $6, \
             province_name = $7, city_name = $8, postal_code = $9, notes = $10, time_zone = $11, \
             is_default = $12, updated_at = now(), updated_by = $13 \
         WHERE id = $1 AND patient_id = $2 AND deleted_at IS NULL",
        a.id,
        a.patient_id,
        a.label,
        a.recipient_name,
        a.recipient_phone,
        a.address_line,
        a.province_name,
        a.city_name,
        a.postal_code,
        a.notes,
        a.time_zone,
        a.is_default,
        a.actor_account_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Melepas penanda alamat utama pasien (sebelum alamat lain ditandai utama); mengembalikan ID alamat
/// yang tadinya utama.
pub(super) async fn clear_default(
    conn: &mut PgConnection,
    patient_id: Uuid,
    updated_by: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "UPDATE app.address SET is_default = false, updated_at = now(), updated_by = $2 \
         WHERE patient_id = $1 AND is_default AND deleted_at IS NULL RETURNING id",
        patient_id,
        updated_by,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Soft delete alamat (ADR-003); baris tidak pernah dihapus fisik.
pub(super) async fn soft_delete_address(
    conn: &mut PgConnection,
    patient_id: Uuid,
    address_id: Uuid,
    deleted_by: Uuid,
    reason: &str,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.address \
         SET deleted_at = now(), deleted_by = $3, delete_reason = $4, is_default = false, \
             updated_at = now(), updated_by = $3 \
         WHERE id = $1 AND patient_id = $2 AND deleted_at IS NULL",
        address_id,
        patient_id,
        deleted_by,
        reason,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Menandai alamat aktif tertua pasien sebagai utama (setelah alamat utama dihapus); `None` bila tidak
/// ada alamat tersisa.
pub(super) async fn promote_oldest_address(
    conn: &mut PgConnection,
    patient_id: Uuid,
    updated_by: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "UPDATE app.address SET is_default = true, updated_at = now(), updated_by = $2 \
         WHERE id = (SELECT id FROM app.address WHERE patient_id = $1 AND deleted_at IS NULL \
                     ORDER BY created_at, id LIMIT 1) \
         RETURNING id",
        patient_id,
        updated_by,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}
