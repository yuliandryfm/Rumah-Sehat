//! Query sqlx atas tabel milik modul `privacy` (DD A3; `apps/rs-backend/module-tables.toml`):
//! `consent_text_version` (A3.1, M), `consent_item` (A3.2, M), `consent_record` (A3.3, L). Query default
//! memfilter baris terhapus (ADR-003). Hak `rs_app`: versi dan butir S/I/U tanpa DELETE; bukti persetujuan
//! S/I saja (ADR-004).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Versi teks yang sedang berlaku.
pub(super) struct VersionRow {
    pub(super) id: Uuid,
    pub(super) consent_type: String,
    pub(super) version_label: String,
    pub(super) content: String,
    pub(super) effective_from: OffsetDateTime,
}

/// Versi teks jenis `consent_type` yang berlaku pada `now`: sudah terbit (`published_at` terisi), belum
/// terhapus, dan `effective_from <= now`; bila lebih dari satu, yang mulai berlakunya paling akhir
/// (US-104 AC3: teks baru tampil mulai `effective_from`).
pub(super) async fn active_version(
    conn: &mut PgConnection,
    consent_type: &str,
    now: OffsetDateTime,
) -> Result<Option<VersionRow>, sqlx::Error> {
    sqlx::query_as!(
        VersionRow,
        "SELECT id, consent_type, version_label, content, effective_from \
         FROM app.consent_text_version \
         WHERE consent_type = $1 AND deleted_at IS NULL AND published_at IS NOT NULL \
           AND effective_from <= $2 \
         ORDER BY effective_from DESC, id DESC \
         LIMIT 1",
        consent_type,
        now,
    )
    .fetch_optional(conn)
    .await
}

/// Versi teks jenis `consent_type` yang sudah terbit dan belum terhapus dengan `effective_from > now` paling awal:
/// versi terjadwal berikutnya yang wajib diberitahukan sebelum tanggal berlakunya (US-104 AC4, Pasal 21 ayat (2)
/// UU PDP). Tabel kecil (beberapa versi per jenis), tanpa indeks khusus.
pub(super) async fn upcoming_version(
    conn: &mut PgConnection,
    consent_type: &str,
    now: OffsetDateTime,
) -> Result<Option<VersionRow>, sqlx::Error> {
    sqlx::query_as!(
        VersionRow,
        "SELECT id, consent_type, version_label, content, effective_from \
         FROM app.consent_text_version \
         WHERE consent_type = $1 AND deleted_at IS NULL AND published_at IS NOT NULL \
           AND effective_from > $2 \
         ORDER BY effective_from ASC, id ASC \
         LIMIT 1",
        consent_type,
        now,
    )
    .fetch_optional(conn)
    .await
}

/// Jumlah butir wajib aktif versi `version_id` yang bukti terakhirnya untuk pasien `patient_id` (tingkat pasien,
/// `care_recipient_id` kosong) bukan `granted`: belum pernah disetujui atau sudah ditarik. `0` = versi itu sudah
/// disetujui pasien (US-104 AC4, AC5). Urutan bukti sama dengan [`latest_patient_records`] (jam server lalu `id`).
pub(super) async fn missing_required_grants(
    conn: &mut PgConnection,
    version_id: Uuid,
    patient_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.consent_item i
            WHERE i.consent_text_version_id = $1 AND i.deleted_at IS NULL AND i.is_required
              AND (SELECT r.action FROM app.consent_record r
                    WHERE r.patient_id = $2 AND r.consent_item_id = i.id AND r.care_recipient_id IS NULL
                    ORDER BY r.created_at DESC, r.id DESC
                    LIMIT 1) IS DISTINCT FROM 'granted'"#,
        version_id,
        patient_id,
    )
    .fetch_one(conn)
    .await
}

/// Butir aktif satu versi, urut tampilan.
pub(super) struct ItemRow {
    pub(super) id: Uuid,
    pub(super) item_code: String,
    pub(super) label: String,
    pub(super) is_primary: bool,
    pub(super) is_required: bool,
    pub(super) sort_order: i16,
}

pub(super) async fn items(
    conn: &mut PgConnection,
    consent_text_version_id: Uuid,
) -> Result<Vec<ItemRow>, sqlx::Error> {
    sqlx::query_as!(
        ItemRow,
        "SELECT id, item_code, label, is_primary, is_required, sort_order \
         FROM app.consent_item \
         WHERE consent_text_version_id = $1 AND deleted_at IS NULL \
         ORDER BY sort_order, item_code",
        consent_text_version_id,
    )
    .fetch_all(conn)
    .await
}

/// Jumlah butir aktif milik versi `version_id` di antara `ids` (butir asing tidak dihitung), hanya bila versi itu
/// belum terhapus dan berjenis salah satu `allowed_types` (kesesuaian jenis teks dengan subjek, KEPUTUSAN-321).
pub(super) async fn count_items_of_version(
    conn: &mut PgConnection,
    version_id: Uuid,
    ids: &[Uuid],
    allowed_types: &[String],
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT count(*) FROM app.consent_item i \
         JOIN app.consent_text_version v ON v.id = i.consent_text_version_id \
         WHERE i.consent_text_version_id = $1 AND i.deleted_at IS NULL AND i.id = ANY($2) \
           AND v.deleted_at IS NULL AND v.consent_type = ANY($3)",
        version_id,
        ids,
        allowed_types,
    )
    .fetch_one(conn)
    .await
    .map(|n| n.unwrap_or(0))
}

/// Satu bukti persetujuan (A3.3). `created_at` diisi jam server oleh trigger
/// (`tg_consent_record_server_time`).
pub(super) struct NewConsentRecord {
    pub(super) id: Uuid,
    /// Subjek pasien; tepat salah satu dari `patient_id` dan `account_id` terisi (CHECK `ck_consent_record_subject`).
    pub(super) patient_id: Option<Uuid>,
    /// Subjek akun HR perusahaan (F1-T101; kanal `corporate_portal`).
    pub(super) account_id: Option<Uuid>,
    /// Anggota keluarga yang dinyatakan atau disetujui pemilik akun (US-108 AC1, AC2); `None` = bukti tingkat pasien.
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) consent_text_version_id: Uuid,
    pub(super) consent_item_id: Uuid,
    pub(super) action: &'static str,
    pub(super) channel: &'static str,
    pub(super) correlation_id: Uuid,
}

/// Menulis bukti persetujuan di transaksi milik pemanggil (KEPUTUSAN-114). Hanya INSERT (ADR-004).
pub(super) async fn insert_record(
    conn: &mut PgConnection,
    r: &NewConsentRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.consent_record \
           (id, patient_id, account_id, care_recipient_id, consent_text_version_id, consent_item_id, action, \
            channel, correlation_id) \
         VALUES ($1, $2, $8, $9, $3, $4, $5, $6, $7)",
        r.id,
        r.patient_id,
        r.consent_text_version_id,
        r.consent_item_id,
        r.action,
        r.channel,
        r.correlation_id,
        r.account_id,
        r.care_recipient_id,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Bukti persetujuan terakhir pasien per butir dan per penerima layanan, beserta butir dan versinya
/// (US-1601 AC1, US-104 AC2).
pub(super) struct PatientConsentRow {
    pub(super) consent_item_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) item_code: String,
    pub(super) label: String,
    pub(super) is_primary: bool,
    pub(super) is_required: bool,
    pub(super) consent_text_version_id: Uuid,
    pub(super) consent_type: String,
    pub(super) version_label: String,
    pub(super) effective_from: OffsetDateTime,
    pub(super) action: String,
    pub(super) channel: String,
    pub(super) recorded_at: OffsetDateTime,
}

/// Status terkini setiap butir yang pernah disetujui atau ditarik pasien `patient_id`: baris `consent_record`
/// terakhir per (butir, penerima layanan), menurut jam server lalu `id` (UUIDv7). Butir dan versi terhapus tidak
/// ikut (ADR-003). Hanya baris milik pasien itu (`patient_id`), tidak pernah baris akun HR (`account_id`); baris
/// yang menunjuk penerima layanan milik pasien lain disaring pemanggil lewat `profile::care_recipient_owner`
/// (pertahanan berlapis, KU-03; tabel `care_recipient` milik modul profile, coding-standards §1.3). Indeks
/// `ix_consent_record_patient_id_consent_item_id_created_at`. Paling banyak `limit` baris; urut versi terbaru lebih
/// dulu, lalu urutan tampilan butir.
pub(super) async fn latest_patient_records(
    conn: &mut PgConnection,
    patient_id: Uuid,
    limit: i64,
) -> Result<Vec<PatientConsentRow>, sqlx::Error> {
    sqlx::query_as!(
        PatientConsentRow,
        r#"SELECT l.consent_item_id AS "consent_item_id!", l.care_recipient_id AS "care_recipient_id?",
                  i.item_code, i.label, i.is_primary, i.is_required,
                  v.id AS consent_text_version_id, v.consent_type, v.version_label, v.effective_from,
                  l.action AS "action!", l.channel AS "channel!", l.created_at AS "recorded_at!"
           FROM (SELECT DISTINCT ON (r.consent_item_id, r.care_recipient_id)
                        r.consent_item_id, r.care_recipient_id, r.consent_text_version_id, r.action, r.channel,
                        r.created_at
                   FROM app.consent_record r
                  WHERE r.patient_id = $1
                  ORDER BY r.consent_item_id, r.care_recipient_id, r.created_at DESC, r.id DESC) l
           JOIN app.consent_item i ON i.id = l.consent_item_id AND i.deleted_at IS NULL
           JOIN app.consent_text_version v
             ON v.id = l.consent_text_version_id AND v.id = i.consent_text_version_id AND v.deleted_at IS NULL
          ORDER BY v.effective_from DESC, v.id, l.care_recipient_id NULLS FIRST, i.sort_order, i.item_code
          LIMIT $2"#,
        patient_id,
        limit,
    )
    .fetch_all(conn)
    .await
}
