//! Use case modul `privacy`.
//!
//! F1-T49: versi teks persetujuan yang berlaku beserta butirnya (US-104 AC1, AC3). Versi dipilih menurut jam
//! server aplikasi (`Clock`, KEPUTUSAN-131), bukan jam database, sehingga versi baru tampil tepat mulai
//! `effective_from` dan perilaku itu dapat diuji dengan jam tetap.

use super::domain::{ConsentContent, ConsentItem, PATIENT_DATA_PROCESSING, parse_content};
use super::error::PrivacyError;
use super::repo;
use foundation::{Clock, Uuid};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Versi teks persetujuan yang berlaku beserta butirnya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveConsentText {
    /// `consent_text_version.id`.
    pub version_id: Uuid,
    /// Jenis persetujuan.
    pub consent_type: String,
    /// Label versi.
    pub version_label: String,
    /// Mulai berlaku.
    pub effective_from: OffsetDateTime,
    /// Isi tervalidasi (tujuh bagian + kontak).
    pub content: ConsentContent,
    /// Butir, urut tampilan.
    pub items: Vec<ConsentItem>,
}

/// Versi teks persetujuan pemrosesan data pasien yang berlaku pada `now`, di koneksi `conn` (koneksi pool atau
/// transaksi pemanggil). `None` bila belum ada versi berlaku.
pub(super) async fn active_text(
    conn: &mut PgConnection,
    now: OffsetDateTime,
) -> Result<Option<ActiveConsentText>, PrivacyError> {
    let Some(v) = repo::active_version(&mut *conn, PATIENT_DATA_PROCESSING, now)
        .await
        .map_err(|_| PrivacyError::Unavailable)?
    else {
        return Ok(None);
    };
    let content = parse_content(&v.content).map_err(|p| {
        tracing::error!(error = p.code(), "consent_text_invalid");
        PrivacyError::Internal("consent_content")
    })?;
    let items = repo::items(&mut *conn, v.id)
        .await
        .map_err(|_| PrivacyError::Unavailable)?;
    if !items.iter().any(|i| i.is_required) {
        // Versi tanpa butir wajib akan meloloskan pendaftaran tanpa persetujuan (US-101 AC4): tidak disajikan.
        tracing::error!("consent_text_without_required_item");
        return Err(PrivacyError::Internal("consent_items"));
    }
    Ok(Some(ActiveConsentText {
        version_id: v.id,
        consent_type: v.consent_type,
        version_label: v.version_label,
        effective_from: v.effective_from,
        content,
        items: items
            .into_iter()
            .map(|i| ConsentItem {
                id: i.id,
                item_code: i.item_code,
                label: i.label,
                is_primary: i.is_primary,
                is_required: i.is_required,
                sort_order: i.sort_order,
            })
            .collect(),
    }))
}

/// Teks persetujuan yang berlaku untuk layar pendaftaran (US-104 AC1). Tanpa versi berlaku = 503.
pub(super) async fn current_text(
    pool: &PgPool,
    clock: &dyn Clock,
) -> Result<ActiveConsentText, PrivacyError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| PrivacyError::Unavailable)?;
    match active_text(&mut conn, clock.now()).await? {
        Some(t) => Ok(t),
        None => {
            tracing::error!("consent_text_missing");
            Err(PrivacyError::Unavailable)
        }
    }
}
