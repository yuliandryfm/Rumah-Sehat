//! Query sqlx untuk persetujuan ulang pasien atas versi teks yang berlaku (US-104 AC4, TD-689): kunci transaksi
//! per pasien dan butir yang sedang disetujui pasien pada satu versi. Hanya `consent_record` (DD A3.3, L) yang
//! dibaca; tulisan tetap lewat [`super::repo::insert_record`] (hanya INSERT, ADR-004).

use foundation::Uuid;
use sqlx::PgConnection;

/// Namespace kunci advisory tingkat transaksi `<kode modul 15><nomor kunci 01>` (docs/05-physical-schema.md §6.4).
pub(super) const CONSENT_GRANT_LOCK_NAMESPACE: i32 = 1501;

/// Kunci kedua: 4 byte terakhir ID pasien (bagian acak UUIDv7, bukan cap waktu). Tabrakan hanya membuat dua
/// pasien berbeda berjalan berurutan.
pub(super) fn patient_lock_key(patient_id: Uuid) -> i32 {
    let [.., b12, b13, b14, b15] = *patient_id.as_bytes();
    i32::from_be_bytes([b12, b13, b14, b15])
}

/// Kunci advisory transaksi per pasien: dua persetujuan ulang paralel pasien yang sama berjalan berurutan,
/// sehingga pemeriksaan "sudah disetujui" lalu INSERT tidak menulis bukti ganda. Dilepas saat transaksi selesai.
pub(super) async fn lock_patient_consent(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT 1::int4 AS "locked!" FROM pg_advisory_xact_lock($1::int4, $2::int4)"#,
        CONSENT_GRANT_LOCK_NAMESPACE,
        patient_lock_key(patient_id),
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(())
}

/// Butir versi `version_id` yang aksi terakhirnya oleh pasien `patient_id` adalah `granted` (belum ditarik).
/// Urutan bukti: `created_at` (jam server, trigger) lalu `id` (UUIDv7) untuk bukti satu transaksi.
pub(super) async fn granted_items(
    conn: &mut PgConnection,
    patient_id: Uuid,
    version_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT consent_item_id AS "consent_item_id!" FROM (
             SELECT DISTINCT ON (consent_item_id) consent_item_id, action
             FROM app.consent_record
             WHERE patient_id = $1 AND consent_text_version_id = $2
             ORDER BY consent_item_id, created_at DESC, id DESC
           ) latest
           WHERE action = 'granted'"#,
        patient_id,
        version_id,
    )
    .fetch_all(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_key_uses_random_tail_of_uuid() {
        let a = Uuid::parse_str("01a2008d-7400-7000-8000-0000000000e2").unwrap_or_default();
        let b = Uuid::parse_str("01a2008d-7400-7000-8000-0000000000e3").unwrap_or_default();
        assert_eq!(patient_lock_key(a), 0xe2);
        assert_ne!(patient_lock_key(a), patient_lock_key(b));
    }
}
