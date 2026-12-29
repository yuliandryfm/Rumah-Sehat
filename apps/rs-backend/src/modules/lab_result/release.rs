//! Pemberitahuan rilis hasil lab peserta pesanan korporat (TD-2701; US-1915 AC4, UP-87 `[USER] C21-P4`). Modul kritis
//! T1 (berkas klinis ADR-018, isolasi tenant ADR-028).
//!
//! Hasil peserta yang DITAHAN saat diterima (kehadiran berlaku belum Hadir dengan konfirmasi identitas) tidak memberi
//! tahu siapa pun (`receive.rs`). Saat pencatat kehadiran (klinik pelaksana lewat Partner Integration API atau Layanan
//! Pelanggan di Back Office) kemudian menulis baris Hadir + `identity_confirmed`, modul `corporate` memanggil
//! [`notify_released_corporate_results_in_tx`] di transaksi pencatatan yang sama. Pemberitahuannya sama persis dengan
//! rilis saat diterima: "hasil lab tersedia" (`NotificationEvent::LabResultAvailable`, tanpa nilai hasil, AB-73) ke akun
//! tertaut, tujuan ketuk = ID hasil.
//!
//! **Tepat satu kali per hasil:** penanda `lab_result_release_notice` (UQ `lab_result_id`) disisipkan `ON CONFLICT DO
//! NOTHING` dan pemberitahuan hanya dikirim bila baris benar-benar tersisip. Penerimaan yang langsung dirilis juga
//! menyisipkan penanda (versi 1), jadi koreksi kehadiran bolak-balik, permintaan kehadiran yang dikirim ulang, dan dua
//! pencatat bersamaan tidak menggandakan pemberitahuan. Pencatat kehadiran mengunci proyeksi status pesanan `FOR
//! UPDATE` dan penerimaan hasil menguncinya `FOR SHARE`, jadi penerimaan dan rilis atas pesanan yang sama berurutan; UQ
//! penanda adalah lapis kedua.
//!
//! **Syarat rilis dihitung ulang di transaksi** lewat `corporate::api::participant_result_access_in_tx` (tepat satu akun
//! tertaut, kehadiran berlaku Hadir + identitas dikonfirmasi; kehadiran peserta yang dihapus/dianonimkan tidak dapat
//! dicatat lagi, jadi tidak ada rilis baru untuknya; identitas terverifikasi akun tertaut cocok dengan snapshot peserta,
//! temuan P-1). Tidak dirilis = tanpa penanda dan tanpa pemberitahuan (rilis berikutnya masih dapat memberi tahu).
//! Wadah yang sudah dimusnahkan dilewati tanpa penanda. Belum ada pemicu pemberitahuan saat identitas akun baru
//! disetujui SESUDAH kehadiran dicatat: hasil tampil pada pembacaan berikutnya tanpa pemberitahuan DAN tanpa penanda,
//! sehingga ditahan lagi bila baris snapshot peserta kemudian dianonimkan (penanda menggantikan pencocokan identitas untuk
//! baris anonim, review DBA k33 BLOKIR-2; TD-2874). Baris anonim tidak pernah mendapat penanda baru.

use super::repo::{self, RepoError};
use crate::modules::corporate::api::{self as corporate, ParticipantResultError};
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crypto::load_data_key;
use foundation::{FixedClock, Uuid, new_id};
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Galat pemberitahuan rilis (tanpa isi). Pemanggil membatalkan transaksinya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseNoticeError {
    /// Database tidak tersedia atau pemberitahuan tidak dapat ditulis (dicoba ulang).
    Unavailable,
    /// Data rusak (galat program); sumbernya hanya untuk log.
    Internal(&'static str),
}

fn repo_error(e: RepoError) -> ReleaseNoticeError {
    match e {
        RepoError::Unavailable => ReleaseNoticeError::Unavailable,
        RepoError::Other => ReleaseNoticeError::Internal("lab_result_repo"),
    }
}

fn corporate_error(e: ParticipantResultError) -> ReleaseNoticeError {
    match e {
        ParticipantResultError::Unavailable => ReleaseNoticeError::Unavailable,
        ParticipantResultError::Internal(w) => ReleaseNoticeError::Internal(w),
    }
}

/// Mencatat penanda rilis hasil `lab_result_id`; `true` = penanda baru (pemanggil memberi tahu), `false` = sudah
/// diberitahukan sebelumnya.
pub(super) async fn mark_released(
    conn: &mut PgConnection,
    lab_result_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, RepoError> {
    repo::insert_release_notice(&mut *conn, new_id(), now, lab_result_id).await
}

/// Memberi tahu akun tertaut atas setiap hasil peserta `participant_id` pesanan `order_id` milik `client_id` yang
/// sekarang dirilis dan belum pernah diberitahukan (TD-2701), di transaksi pemanggil (pencatat kehadiran, sesudah baris
/// kehadiran ditulis). Mengembalikan jumlah pemberitahuan baru. Peserta tanpa hasil, hasil yang masih ditahan, atau
/// semuanya sudah diberitahukan = `0` tanpa penulisan.
pub async fn notify_released_corporate_results_in_tx(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
    now: OffsetDateTime,
) -> Result<u32, ReleaseNoticeError> {
    let pending =
        repo::unnoticed_corporate_results(&mut *conn, order_id, participant_id, client_id)
            .await
            .map_err(repo_error)?;
    if pending.is_empty() {
        return Ok(0);
    }
    let access =
        corporate::participant_result_access_in_tx(&mut *conn, client_id, order_id, participant_id)
            .await
            .map_err(corporate_error)?;
    // Baris snapshot dianonimkan: pencocokan identitas tidak lagi mungkin, jadi tidak ada penanda baru (BLOKIR-2).
    let Some(owner) = access
        .owner
        .filter(|_| access.released && !access.release_marker_required)
    else {
        return Ok(0);
    };
    let clock = FixedClock::new(now);
    let mut sent: u32 = 0;
    for result in pending {
        let key = load_data_key(&mut *conn, result.data_key_id)
            .await
            .map_err(|_| ReleaseNoticeError::Unavailable)?
            .ok_or(ReleaseNoticeError::Internal("data_key_missing"))?;
        // Wadah yang sudah dimusnahkan: isinya sudah tidak ada, tidak ada yang perlu diberitahukan.
        if key.shredded_at.is_some() || key.wrapped_dek.is_none() {
            continue;
        }
        if !mark_released(&mut *conn, result.id, now)
            .await
            .map_err(repo_error)?
        {
            continue;
        }
        notify_patient(
            &mut *conn,
            NotificationEvent::LabResultAvailable,
            owner.account_id,
            result.id,
            &clock,
        )
        .await
        .map_err(|_| ReleaseNoticeError::Unavailable)?;
        sent = sent.saturating_add(1);
    }
    Ok(sent)
}
