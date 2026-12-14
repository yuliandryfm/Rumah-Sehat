//! Query sqlx penarikan persetujuan pasien (US-1601 AC2, AC4): status terkini setiap butir persetujuan pemrosesan data
//! milik pasien sendiri. Hanya `consent_record` (DD A3.3, L), `consent_item` (A3.2), dan `consent_text_version`
//! (A3.1) yang dibaca; tulisan tetap lewat [`super::repo::insert_record`] (hanya INSERT, ADR-004). Butir dan versi
//! terhapus tidak ikut (ADR-003).

use foundation::Uuid;
use sqlx::PgConnection;

/// Status terkini satu butir persetujuan pemrosesan data milik pasien sendiri.
pub(super) struct OwnItemRow {
    pub(super) consent_item_id: Uuid,
    pub(super) consent_text_version_id: Uuid,
    pub(super) item_code: String,
    pub(super) is_primary: bool,
    /// Aksi bukti terakhir: `granted` atau `withdrawn`.
    pub(super) action: String,
}

/// Bukti terakhir pasien `patient_id` per butir, hanya untuk persetujuan dirinya sendiri (`care_recipient_id` kosong)
/// atas teks berjenis `consent_type`. Urutan bukti: `created_at` (jam server, trigger) lalu `id` (UUIDv7). Indeks
/// `ix_consent_record_patient_id_consent_item_id_created_at`.
pub(super) async fn own_items(
    conn: &mut PgConnection,
    patient_id: Uuid,
    consent_type: &str,
) -> Result<Vec<OwnItemRow>, sqlx::Error> {
    sqlx::query_as!(
        OwnItemRow,
        r#"SELECT l.consent_item_id AS "consent_item_id!", l.consent_text_version_id AS "consent_text_version_id!",
                  i.item_code, i.is_primary, l.action AS "action!"
           FROM (SELECT DISTINCT ON (r.consent_item_id)
                        r.consent_item_id, r.consent_text_version_id, r.action
                   FROM app.consent_record r
                  WHERE r.patient_id = $1 AND r.care_recipient_id IS NULL
                  ORDER BY r.consent_item_id, r.created_at DESC, r.id DESC) l
           JOIN app.consent_item i ON i.id = l.consent_item_id AND i.deleted_at IS NULL
           JOIN app.consent_text_version v
             ON v.id = l.consent_text_version_id AND v.id = i.consent_text_version_id AND v.deleted_at IS NULL
          WHERE v.consent_type = $2
          ORDER BY v.effective_from DESC, v.id, i.sort_order, i.item_code"#,
        patient_id,
        consent_type,
    )
    .fetch_all(conn)
    .await
}
