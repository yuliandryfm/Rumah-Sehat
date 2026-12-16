//! SQL persetujuan berbagi ringkasan (US-1913). Satu-satunya tempat SQL submodul ini; tabel bukti
//! `corporate_share_consent_record` (L) hanya `INSERT` (ADR-004, ADR-008).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Penautan peserta pesanan korporat ke akun pasien pemanggil (jawaban undangan `accepted`, US-1908 AC3).
pub(super) struct LinkRow {
    pub(super) invitation_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) company_name: String,
}

/// Bukti terakhir per penautan.
pub(super) struct RecordRow {
    pub(super) action: String,
    pub(super) consent_text_version_id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

/// Bukti baru.
pub(super) struct NewRecord {
    pub(super) id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    pub(super) invitation_id: Uuid,
    pub(super) consent_text_version_id: Uuid,
    pub(super) action: &'static str,
    pub(super) correlation_id: Uuid,
}

/// Penautan akun `account_id` ke pesanan `corporate_order_id`. Akun yang tidak menautkan peserta pesanan itu (termasuk
/// pesanan yang tidak ada, pesanan perusahaan lain, undangan yang ditolak) = `None`, satu jawaban untuk semua (KU-03).
/// Satu akun hanya menerima undangan beremail akunnya, dan email peserta unik per perusahaan (US-1918 AC5), sehingga
/// paling banyak satu penautan per pesanan; urutan tetap bila data lama menyimpang.
pub(super) async fn link_of(
    conn: &mut PgConnection,
    account_id: Uuid,
    corporate_order_id: Uuid,
) -> Result<Option<LinkRow>, sqlx::Error> {
    sqlx::query_as!(
        LinkRow,
        r#"SELECT i.id AS invitation_id, i.corporate_client_id, i.corporate_order_id, i.corporate_participant_id,
                  r.care_recipient_id AS "care_recipient_id!", c.legal_name AS company_name
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           JOIN app.corporate_client c ON c.id = i.corporate_client_id
           WHERE r.account_id = $1 AND r.decision = 'accepted' AND r.care_recipient_id IS NOT NULL
             AND i.corporate_order_id = $2
           ORDER BY r.created_at, r.id
           LIMIT 1"#,
        account_id,
        corporate_order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Mengunci proyeksi undangan penautan (`FOR UPDATE`) sampai transaksi selesai, sehingga dua keputusan serentak atas
/// penautan yang sama berurutan dan "status terkini" dibaca sesudah keputusan sebelumnya. Mengembalikan statusnya.
pub(super) async fn lock_link(
    conn: &mut PgConnection,
    invitation_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT status FROM app.corporate_invitation_state WHERE corporate_invitation_id = $1 FOR UPDATE",
        invitation_id,
    )
    .fetch_optional(conn)
    .await
}

/// Bukti terakhir penautan `invitation_id`; `None` = belum pernah memutuskan (bawaan tidak berbagi, AC1).
pub(super) async fn latest(
    conn: &mut PgConnection,
    invitation_id: Uuid,
) -> Result<Option<RecordRow>, sqlx::Error> {
    sqlx::query_as!(
        RecordRow,
        "SELECT action, consent_text_version_id, created_at FROM app.corporate_share_consent_record \
         WHERE corporate_invitation_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1",
        invitation_id,
    )
    .fetch_optional(conn)
    .await
}

/// Menulis bukti baru (kanal aplikasi pasien). `created_at` = jam server (trigger), dikembalikan.
pub(super) async fn insert(
    conn: &mut PgConnection,
    r: &NewRecord,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.corporate_share_consent_record \
           (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, \
            consent_text_version_id, action, channel, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'patient_app', $8) \
         RETURNING created_at",
        r.id,
        r.corporate_client_id,
        r.corporate_order_id,
        r.corporate_participant_id,
        r.invitation_id,
        r.consent_text_version_id,
        r.action,
        r.correlation_id,
    )
    .fetch_one(conn)
    .await
}
