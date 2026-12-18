//! Isi email penetapan jadwal pertama pesanan korporat (US-1911 AC1; `[USER]` KEPUTUSAN-1809), dibaca pekerja email
//! modul `notification` saat kirim lewat `corporate::api`. Payload job hanya membawa ID; nilai jadwal tidak pernah
//! disimpan di baris job.
//!
//! Penerima diperiksa ulang saat kirim (gagal-tertutup, `None` = email tidak dikirim):
//! - HR: pesanan milik perusahaan pada payload (penerima HR aktif perusahaan itu diperiksa direktori penerima);
//! - peserta: akun penerima masih menautkan undangan pesanan ini (jawaban `accepted`, sama dengan
//!   `GET /patient/v1/corporate-services`).
//!
//! Pesanan wajib masih Terjadwal; jadwal yang dikirim = jadwal berlaku (perubahan terakhir bila sudah diubah sebelum
//! email terkirim). Isi: waktu mulai dan zona waktu lokasi (AB-40); nama layanan dari salinan saat konfirmasi hanya untuk
//! HR (email peserta tanpa nama layanan, preseden US-1908; tidak dibaca sama sekali untuk peserta). Tanpa nominal,
//! alamat, sebab perubahan, atau data peserta lain.

use super::service::db_error;
use crate::modules::corporate::error::CorporateError;
use foundation::Uuid;
use sqlx::PgPool;
use std::fmt;
use time::OffsetDateTime;

/// Isi blok jadwal email. Debug tidak menampilkan isi.
#[derive(Clone, PartialEq, Eq)]
pub struct CorporateScheduleNotice {
    /// Nama layanan (salinan harga terkunci saat konfirmasi); hanya untuk HR, selalu `None` untuk peserta.
    pub service_name: Option<String>,
    /// Waktu mulai berlaku.
    pub starts_at: OffsetDateTime,
    /// Nama IANA zona waktu lokasi rekanan pelaksana (`Asia/Jakarta`, `Asia/Makassar`, `Asia/Jayapura`).
    pub time_zone: String,
}

impl fmt::Debug for CorporateScheduleNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CorporateScheduleNotice(..)")
    }
}

/// Isi email untuk HR perusahaan `client_id` atas pesanan Terjadwal `order_id`; `None` bila pesanan bukan milik
/// perusahaan itu, tidak ada, atau tidak lagi Terjadwal.
pub async fn for_company(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<CorporateScheduleNotice>, CorporateError> {
    sqlx::query_as!(
        CorporateScheduleNotice,
        r#"SELECT l.service_name AS "service_name?", COALESCE(ch.starts_at, s.starts_at) AS "starts_at!",
                  COALESCE(ch.time_zone, s.time_zone) AS "time_zone!"
           FROM app.corporate_order_schedule s
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = s.corporate_order_id AND st.corporate_client_id = s.corporate_client_id
           JOIN app.corporate_order_price_lock l ON l.corporate_order_id = s.corporate_order_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = s.corporate_order_id AND c.corporate_client_id = s.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE s.corporate_order_id = $1 AND s.corporate_client_id = $2 AND st.status = 'scheduled'"#,
        order_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(db_error)
}

/// Isi email untuk peserta akun `account_id` atas pesanan Terjadwal `order_id`; `None` bila akun itu tidak menautkan
/// undangan pesanan ini, pesanan tidak ada, atau tidak lagi Terjadwal.
pub async fn for_participant(
    pool: &PgPool,
    account_id: Uuid,
    order_id: Uuid,
) -> Result<Option<CorporateScheduleNotice>, CorporateError> {
    sqlx::query_as!(
        CorporateScheduleNotice,
        r#"SELECT NULL::text AS "service_name?", COALESCE(ch.starts_at, s.starts_at) AS "starts_at!",
                  COALESCE(ch.time_zone, s.time_zone) AS "time_zone!"
           FROM app.corporate_order_schedule s
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = s.corporate_order_id AND st.corporate_client_id = s.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = s.corporate_order_id AND c.corporate_client_id = s.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE s.corporate_order_id = $1 AND st.status = 'scheduled'
             AND EXISTS (
               SELECT 1 FROM app.corporate_invitation_response r
               JOIN app.corporate_invitation i
                 ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
               WHERE i.corporate_order_id = s.corporate_order_id AND i.corporate_client_id = s.corporate_client_id
                 AND r.decision = 'accepted' AND r.account_id = $2)"#,
        order_id,
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(db_error)
}
