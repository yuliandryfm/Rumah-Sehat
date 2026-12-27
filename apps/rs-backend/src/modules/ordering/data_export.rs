//! Pesanan pasien untuk salinan data pribadi (US-1604 AC1, TD-1420; T1 EP-16). Dipanggil modul `privacy` lewat
//! `ordering::api`; pemanggil sudah memastikan `patient_id` milik akun pemohon dan, untuk salinan anggota keluarga,
//! `care_recipient_id` milik pasien itu.
//!
//! - Hanya pesanan `patient_order.patient_id` = pasien pemohon: pesanan akun lain tidak pernah ikut (KU-03).
//! - Pendaftaran klinik/lab dan konsultasi, semua status termasuk yang tidak jadi dibayar (salinan = semua data
//!   tersimpan, bukan tampilan riwayat yang menyembunyikan pesanan tak dibayar, KEPUTUSAN-2810).
//! - Isi minimal (KEPUTUSAN-3440): nomor dan jenis pesanan, penerima layanan, rekanan (nama tampilan), status terakhir,
//!   jadwal, nama layanan, harga saat memesan; konsultasi juga mode, durasi, nama dan profesi tenaga kesehatan (yang
//!   melayani, sudah tampil di riwayat pasien), dan penanda ada/tidaknya keluhan awal. Tidak ikut: kode check-in (kode
//!   pakai di lokasi rekanan, setara kredensial), ID eksternal dan referensi rekanan, harga rekanan dan margin
//!   (AB-13), isi keluhan awal yang terenkripsi (belum ada jalur baca pasien, KEPUTUSAN-2290), dan riwayat status
//!   beserta catatannya (dinyatakan di `omitted_categories` salinan).
//! - Detail yang tidak ditemukan (sesi atau pendaftaran) dikembalikan `None`, bukan galat, agar salinan tetap memuat
//!   pesanannya.

use super::data_export_repo as repo;
use super::error::OrderingError;
use super::service::{catalog_err, repo_err};
use crate::modules::catalog::api as catalog;
use crate::modules::consultation::api as consultation;
use crate::modules::practitioner::api as practitioner;
use foundation::Uuid;
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

const CONSULTATION_KIND: &str = "consultation";

/// Detail pendaftaran klinik/lab di salinan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedRegistration {
    /// Nama layanan (salinan saat memesan).
    pub service_name: String,
    /// Jadwal mulai.
    pub scheduled_start_at: OffsetDateTime,
    /// Jadwal selesai.
    pub scheduled_end_at: OffsetDateTime,
    /// Zona waktu rekanan (IANA).
    pub time_zone: String,
}

/// Detail sesi konsultasi di salinan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedConsultation {
    /// `chat` | `video`.
    pub consultation_mode: String,
    /// Mulai sesi.
    pub scheduled_start_at: OffsetDateTime,
    /// Akhir sesi.
    pub scheduled_end_at: OffsetDateTime,
    /// Durasi (menit).
    pub duration_minutes: i32,
    /// Nama tenaga kesehatan; `None` bila profil tidak lagi tersedia.
    pub health_worker_name: Option<String>,
    /// Kode profesi tenaga kesehatan; `None` bila tidak dikenal.
    pub health_worker_profession: Option<&'static str>,
    /// Pasien menulis keluhan awal (isinya tidak ikut).
    pub has_chief_complaint: bool,
}

/// Satu pesanan pasien di salinan data pribadi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedOrder {
    /// ID pesanan.
    pub order_id: Uuid,
    /// Nomor pesanan yang dibaca manusia.
    pub order_number: String,
    /// `clinic_registration` | `lab_registration` | `consultation`.
    pub order_kind: String,
    /// Penerima layanan.
    pub care_recipient_id: Option<Uuid>,
    /// Rekanan (klinik penaung untuk konsultasi).
    pub partner_id: Uuid,
    /// Nama tampilan rekanan; `None` bila tidak lagi tersedia.
    pub partner_name: Option<String>,
    /// Kode status terakhir.
    pub status: String,
    /// Status terakhir berubah.
    pub status_updated_at: OffsetDateTime,
    /// Pesanan dibuat.
    pub created_at: OffsetDateTime,
    /// Harga satu orang saat memesan.
    pub quoted_price_idr: Option<i64>,
    /// Detail pendaftaran (pesanan klinik/lab).
    pub registration: Option<ExportedRegistration>,
    /// Detail sesi (pesanan konsultasi).
    pub consultation: Option<ExportedConsultation>,
}

impl ExportedOrder {
    /// Pesanan konsultasi.
    pub fn is_consultation(&self) -> bool {
        self.order_kind == CONSULTATION_KIND
    }
}

fn db<E>(_: E) -> OrderingError {
    OrderingError::Database
}

fn sorted_unique(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// US-1604 AC1: pesanan pendaftaran klinik/lab dan konsultasi pasien `patient_id`, terbaru dulu; `care_recipient_id`
/// `Some` = hanya pesanan untuk penerima layanan itu (salinan anggota keluarga). Hanya membaca, tanpa audit
/// (pemanggil mencatat E-12 unduhan salinan).
pub async fn orders_for_data_export(
    pool: &PgPool,
    patient_id: Uuid,
    care_recipient_id: Option<Uuid>,
) -> Result<Vec<ExportedOrder>, OrderingError> {
    let rows = repo::orders_of_patient(pool, patient_id, care_recipient_id)
        .await
        .map_err(repo_err)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let consultation_ids: Vec<Uuid> = rows
        .iter()
        .filter(|r| r.order_kind == CONSULTATION_KIND)
        .map(|r| r.order_id)
        .collect();
    let (sessions, labels) = {
        let mut conn = pool.acquire().await.map_err(db)?;
        let sessions: HashMap<Uuid, consultation::Session> =
            consultation::sessions_of_orders(&mut conn, &consultation_ids)
                .await
                .map_err(db)?
                .into_iter()
                .map(|s| (s.order_id, s))
                .collect();
        let worker_ids = sorted_unique(sessions.values().map(|s| s.health_worker_id).collect());
        let labels: HashMap<Uuid, practitioner::HealthWorkerLabel> =
            practitioner::health_worker_labels(&mut conn, &worker_ids)
                .await
                .map_err(db)?
                .into_iter()
                .map(|l| (l.id, l))
                .collect();
        (sessions, labels)
    };
    let partner_ids = sorted_unique(rows.iter().map(|r| r.partner_id).collect());
    let partners: HashMap<Uuid, String> = catalog::partner_cards(pool, &partner_ids)
        .await
        .map_err(catalog_err)?
        .into_iter()
        .map(|c| (c.id, c.display_name))
        .collect();
    Ok(rows
        .into_iter()
        .map(|r| {
            let registration = match (
                r.service_name,
                r.scheduled_start_at,
                r.scheduled_end_at,
                r.time_zone,
            ) {
                (Some(service_name), Some(start), Some(end), Some(time_zone)) => {
                    Some(ExportedRegistration {
                        service_name,
                        scheduled_start_at: start,
                        scheduled_end_at: end,
                        time_zone,
                    })
                }
                _ => None,
            };
            let consultation = sessions.get(&r.order_id).map(|s| {
                let label = labels.get(&s.health_worker_id);
                ExportedConsultation {
                    consultation_mode: s.consultation_mode.clone(),
                    scheduled_start_at: s.scheduled_start_at,
                    scheduled_end_at: s.scheduled_end_at,
                    duration_minutes: s.duration_minutes,
                    health_worker_name: label.map(|l| l.full_name.clone()),
                    health_worker_profession: label.and_then(|l| l.profession).map(|p| p.as_str()),
                    has_chief_complaint: s.has_chief_complaint,
                }
            });
            ExportedOrder {
                order_id: r.order_id,
                order_number: r.order_number,
                order_kind: r.order_kind,
                care_recipient_id: r.care_recipient_id,
                partner_id: r.partner_id,
                partner_name: partners.get(&r.partner_id).cloned(),
                status: r.status,
                status_updated_at: r.status_updated_at,
                created_at: r.created_at,
                quoted_price_idr: r.quoted_price_idr,
                registration,
                consultation,
            }
        })
        .collect())
}
