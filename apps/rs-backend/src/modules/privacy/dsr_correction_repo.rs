//! Query perbaikan data atas permintaan perbaikan (US-1603 AC5): status permintaan dibaca dengan kunci `FOR SHARE` di
//! transaksi perbaikan, sehingga keputusan Selesai/Tolak (yang memperbarui baris status yang sama lewat `status-flow`)
//! menunggu perbaikan yang sedang berjalan, dan perbaikan tidak pernah tertulis sesudah permintaan diputuskan. Pesan
//! galat database tidak dibawa (TD-03).

use super::dsr_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::PgConnection;

/// Jenis dan status permintaan `request_id` sambil menahan baris statusnya (`FOR SHARE`) sampai transaksi selesai.
/// `None` bila permintaan tidak ada.
pub(super) async fn hold_request(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<(String, String)>, RepoError> {
    let row = sqlx::query!(
        "SELECT r.request_type, s.status \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE r.id = $1 \
         FOR SHARE OF s",
        request_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)?;
    Ok(row.map(|r| (r.request_type, r.status)))
}
