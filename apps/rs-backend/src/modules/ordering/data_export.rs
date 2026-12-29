//! Pesanan pasien untuk salinan data pribadi (US-1604 AC1, TD-1420; T1 EP-16). Dipanggil modul `privacy` lewat
//! `ordering::api`; pemanggil sudah memastikan `patient_id` milik akun pemohon dan, untuk salinan anggota keluarga,
//! `care_recipient_id` milik pasien itu.
//!
//! - Hanya pesanan `patient_order.patient_id` = pasien pemohon: pesanan akun lain tidak pernah ikut (KU-03).
//! - Pendaftaran klinik/lab dan konsultasi, semua status termasuk yang tidak jadi dibayar (salinan = semua data
//!   tersimpan, bukan tampilan riwayat yang menyembunyikan pesanan tak dibayar, KEPUTUSAN-2810).
//! - Isi minimal (KEPUTUSAN-3440): nomor dan jenis pesanan, penerima layanan, rekanan (nama tampilan), status terakhir,
//!   jadwal, nama layanan, harga saat memesan; konsultasi juga mode, durasi, nama dan profesi tenaga kesehatan (yang
//!   melayani, sudah tampil di riwayat pasien), penanda ada/tidaknya keluhan awal, dan isi keluhan awal (TD-2360). Tidak
//!   ikut: kode check-in (kode pakai di lokasi rekanan, setara kredensial), ID eksternal dan referensi rekanan, harga
//!   rekanan dan margin (AB-13).
//! - Kehadiran sesi konsultasi (US-305/US-306): hanya kejadian peran pasien (jenis kejadian dan jam server), dibaca
//!   modul `consultation` lewat [`consultation::patient_attendance_for_data_subject`] untuk pesanan yang sudah disaring di
//!   sini. Kejadian tenaga kesehatan dan ID akun peserta tidak pernah ikut.
//! - Isi keluhan awal (TD-2360) dibuka modul `consultation` lewat
//!   [`consultation::chief_complaints_for_data_subject`] hanya untuk pesanan yang sudah disaring di sini (pesanan
//!   pasien pemohon, atau anggota keluarga subjek salinan): DEK wadah `consultation_chat` sesi itu, AAD = ID sesi.
//!   Wadah dimusnahkan = `has_chief_complaint` tetap `true`, isi kosong; wadah atau amplop tidak cocok = galat internal
//!   tanpa salinan sebagian; keyring belum terpasang sementara ada keluhan = [`OrderingError::Unavailable`]. Isinya
//!   tidak pernah ke log, audit, atau galat.
//! - Riwayat status setiap pesanan (TD-2361): versi, status asal dan tujuan, kode alasan, jenis pelaku (tanpa ID akun
//!   atau rekanan pelaku), waktu, dan keterangan teks bebas `note_enc` yang dibuka dengan DEK wadah `status_note`
//!   pesanan itu (AAD = ID baris event, [`EncryptionContext::ORDER_STATUS_EVENT_NOTE`]). Keterangan hanya dibuka untuk
//!   salinan milik pasien pemesan dan tidak pernah ke log, audit, atau galat. Wadah yang sudah dimusnahkan
//!   (crypto-shredding) = keterangan tidak lagi ada (`has_note` tetap `true`, `note` kosong), pola ringkasan hasil
//!   korporat; amplop atau wadah yang tidak cocok = galat internal tanpa salinan sebagian (pola nama metode TD-2362).
//!   Keyring belum terpasang sementara ada keterangan = [`OrderingError::Unavailable`] (bukan disalin tanpa isi).
//! - Detail yang tidak ditemukan (sesi atau pendaftaran) dikembalikan `None`, bukan galat, agar salinan tetap memuat
//!   pesanannya.
//! - Halaman (TD-2365): pesanan dibaca per [`EXPORT_ORDER_BATCH`] baris dengan keyset `(created_at, id)` menurun, dan
//!   sesi, tenaga kesehatan, keluhan, riwayat status, serta rekanan dimuat per halaman itu, sehingga setiap query dan
//!   larik `ANY(...)` berukuran terbatas walau riwayat pasien sangat panjang. Urutan dan isi hasil sama dengan membaca
//!   semuanya sekaligus; hasil akhir tetap satu `Vec` karena dokumen salinan disusun utuh di memori (modul `privacy`).

use super::data_export_repo as repo;
use super::error::OrderingError;
use super::service::{catalog_err, repo_err};
use crate::modules::catalog::api as catalog;
use crate::modules::consultation::api as consultation;
use crate::modules::practitioner::api as practitioner;
use crypto::{Container, ContainerType, CryptoError, DataKey, DataKeyring, EncryptionContext};
use foundation::{Sensitive, Uuid};
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

const CONSULTATION_KIND: &str = "consultation";

/// Jumlah pesanan per halaman baca salinan (TD-2365). Angka teknis keputusan implementasi (sama dengan halaman job
/// pesanan KEPUTUSAN-2460), bukan angka PRD.
pub const EXPORT_ORDER_BATCH: usize = 200;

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
#[derive(Debug, Clone)]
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
    /// Pasien menulis keluhan awal (walau isinya sudah dimusnahkan).
    pub has_chief_complaint: bool,
    /// Isi keluhan awal (TD-2360); `None` bila tidak diisi atau wadahnya sudah dimusnahkan. Tidak pernah ke log.
    pub chief_complaint: Option<Sensitive<String>>,
    /// Kehadiran pihak pasien di sesi, urut waktu (US-305/US-306); kosong bila pasien belum pernah masuk ruang sesi.
    pub patient_attendance: Vec<ExportedAttendanceEvent>,
}

/// Satu kejadian kehadiran pihak pasien di sesi konsultasi (tanpa ID akun).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedAttendanceEvent {
    /// `joined` | `left`.
    pub event_type: String,
    /// Jam server kejadian.
    pub occurred_at: OffsetDateTime,
}

/// Satu baris riwayat status pesanan di salinan (TD-2361). `Debug` tidak pernah memuat isi keterangan.
#[derive(Debug, Clone)]
pub struct ExportedStatusEvent {
    /// Nomor urut riwayat (mulai 1).
    pub version: i32,
    /// Status asal; `None` untuk event pertama.
    pub from_status: Option<String>,
    /// Status tujuan.
    pub to_status: String,
    /// Kode alasan atau pemicu; `None` bila tanpa kode.
    pub reason_code: Option<String>,
    /// Jenis pelaku (`patient`, `system`, `partner_admin`, ...); ID pelaku tidak ikut.
    pub actor_type: String,
    /// Waktu perubahan.
    pub created_at: OffsetDateTime,
    /// Baris ini menyimpan keterangan teks bebas (walau isinya sudah dimusnahkan).
    pub has_note: bool,
    /// Isi keterangan; `None` bila tanpa keterangan atau wadahnya sudah dimusnahkan.
    pub note: Option<Sensitive<String>>,
}

/// Satu pesanan pasien di salinan data pribadi.
#[derive(Debug, Clone)]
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
    /// Riwayat status, versi naik (TD-2361).
    pub status_history: Vec<ExportedStatusEvent>,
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

/// US-1604 AC1: pesanan pendaftaran klinik/lab dan konsultasi pasien `patient_id`, terbaru dulu, beserta riwayat
/// statusnya (TD-2361); `care_recipient_id` `Some` = hanya pesanan untuk penerima layanan itu (salinan anggota
/// keluarga). `keyring` membuka keterangan riwayat status; hanya wajib bila ada keterangan. Hanya membaca, tanpa audit
/// (pemanggil mencatat E-12 unduhan salinan).
pub async fn orders_for_data_export(
    pool: &PgPool,
    keyring: Option<&dyn DataKeyring>,
    patient_id: Uuid,
    care_recipient_id: Option<Uuid>,
) -> Result<Vec<ExportedOrder>, OrderingError> {
    let limit = i64::try_from(EXPORT_ORDER_BATCH).map_err(|_| OrderingError::Internal("batch"))?;
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let rows = repo::orders_of_patient_page(pool, patient_id, care_recipient_id, after, limit)
            .await
            .map_err(repo_err)?;
        let full = rows.len() >= EXPORT_ORDER_BATCH;
        after = rows.last().map(|r| (r.created_at, r.order_id));
        out.extend(export_page(pool, keyring, patient_id, rows).await?);
        if !full {
            return Ok(out);
        }
    }
}

/// Satu halaman pesanan (urutan dipertahankan) beserta detail, keluhan, riwayat status, dan nama rekanannya.
async fn export_page(
    pool: &PgPool,
    keyring: Option<&dyn DataKeyring>,
    patient_id: Uuid,
    rows: Vec<repo::ExportOrderRow>,
) -> Result<Vec<ExportedOrder>, OrderingError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let consultation_ids: Vec<Uuid> = rows
        .iter()
        .filter(|r| r.order_kind == CONSULTATION_KIND)
        .map(|r| r.order_id)
        .collect();
    let (sessions, labels, mut attendance) = {
        let mut conn = pool.acquire().await.map_err(db)?;
        let mut attendance: HashMap<Uuid, Vec<ExportedAttendanceEvent>> = HashMap::new();
        for e in consultation::patient_attendance_for_data_subject(&mut conn, &consultation_ids)
            .await
            .map_err(db)?
        {
            attendance
                .entry(e.order_id)
                .or_default()
                .push(ExportedAttendanceEvent {
                    event_type: e.event_type,
                    occurred_at: e.occurred_at,
                });
        }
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
        (sessions, labels, attendance)
    };
    let mut complaints = chief_complaints(pool, keyring, &sessions).await?;
    let order_ids: Vec<Uuid> = rows.iter().map(|r| r.order_id).collect();
    let mut history = status_history(pool, keyring, patient_id, &order_ids).await?;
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
                    chief_complaint: match complaints.remove(&r.order_id) {
                        Some(consultation::SubjectChiefComplaint::Text(t)) => Some(t),
                        Some(consultation::SubjectChiefComplaint::Destroyed) | None => None,
                    },
                    patient_attendance: attendance.remove(&r.order_id).unwrap_or_default(),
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
                status_history: history.remove(&r.order_id).unwrap_or_default(),
            }
        })
        .collect())
}

/// Isi keluhan awal sesi yang menyimpannya, per pesanan (TD-2360). `sessions` hanya memuat sesi pesanan yang sudah
/// disaring milik pasien pemohon. Tanpa keluhan = tanpa keyring dan tanpa panggilan ke OpenBao.
async fn chief_complaints(
    pool: &PgPool,
    keyring: Option<&dyn DataKeyring>,
    sessions: &HashMap<Uuid, consultation::Session>,
) -> Result<HashMap<Uuid, consultation::SubjectChiefComplaint>, OrderingError> {
    let with_complaint = sorted_unique(
        sessions
            .values()
            .filter(|s| s.has_chief_complaint)
            .map(|s| s.order_id)
            .collect(),
    );
    if with_complaint.is_empty() {
        return Ok(HashMap::new());
    }
    let Some(keyring) = keyring else {
        tracing::error!("patient_data_export_chief_complaint_keyring_missing");
        return Err(OrderingError::Unavailable);
    };
    let out = consultation::chief_complaints_for_data_subject(pool, keyring, &with_complaint)
        .await
        .map_err(|e| match e {
            consultation::ConsultationError::Database => OrderingError::Unavailable,
            consultation::ConsultationError::Internal(_) => {
                OrderingError::Internal("chief_complaint")
            }
        })?;
    // Sesi yang menandai keluhan tetapi tidak ada di hasil = data tidak konsisten; tidak disalin sebagian.
    if with_complaint.iter().any(|id| !out.contains_key(id)) {
        tracing::error!("patient_data_export_chief_complaint_missing");
        return Err(OrderingError::Internal("chief_complaint"));
    }
    Ok(out)
}

/// Riwayat status pesanan `order_ids` milik pasien `patient_id` per pesanan, versi naik, dengan keterangan dibuka.
async fn status_history(
    pool: &PgPool,
    keyring: Option<&dyn DataKeyring>,
    patient_id: Uuid,
    order_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<ExportedStatusEvent>>, OrderingError> {
    let rows = repo::status_events_of_orders(pool, patient_id, order_ids)
        .await
        .map_err(repo_err)?;
    let mut keys: HashMap<Uuid, Option<DataKey>> = HashMap::new();
    let mut out: HashMap<Uuid, Vec<ExportedStatusEvent>> = HashMap::new();
    for r in rows {
        let (has_note, note) = match (r.note_enc.as_deref(), r.note_data_key_id) {
            (Some(enc), Some(key_id)) => {
                let note = open_note(
                    pool,
                    keyring,
                    &mut keys,
                    (r.patient_order_id, r.id),
                    key_id,
                    enc,
                )
                .await?;
                (true, note)
            }
            // CHECK `ck_order_status_event_note` menjamin keduanya ada atau keduanya kosong.
            (None, None) => (false, None),
            _ => return Err(OrderingError::Internal("status_note_corrupt")),
        };
        out.entry(r.patient_order_id)
            .or_default()
            .push(ExportedStatusEvent {
                version: r.version,
                from_status: r.from_status,
                to_status: r.to_status,
                reason_code: r.reason_code,
                actor_type: r.actor_type,
                created_at: r.created_at,
                has_note,
                note,
            });
    }
    Ok(out)
}

/// Membuka keterangan event `event_id` pesanan `order_id` (DEK wadah `status_note` pesanan, AAD = baris event). DEK
/// dibuka sekali per wadah per salinan (`keys`); wadah dimusnahkan = `None`. Galat lain tidak membawa isi apa pun.
async fn open_note(
    pool: &PgPool,
    keyring: Option<&dyn DataKeyring>,
    keys: &mut HashMap<Uuid, Option<DataKey>>,
    (order_id, event_id): (Uuid, Uuid),
    data_key_id: Uuid,
    note_enc: &[u8],
) -> Result<Option<Sensitive<String>>, OrderingError> {
    let Some(keyring) = keyring else {
        tracing::error!("patient_data_export_status_note_keyring_missing");
        return Err(OrderingError::Unavailable);
    };
    if let std::collections::hash_map::Entry::Vacant(e) = keys.entry(data_key_id) {
        e.insert(open_key(pool, keyring, order_id, data_key_id).await?);
    }
    let Some(Some(key)) = keys.get(&data_key_id) else {
        return Ok(None);
    };
    // Wadah lain (DEK pesanan lain) gagal di keyring; amplop dipindah dari baris lain gagal di AAD.
    if key.container() != Container::new(ContainerType::StatusNote, order_id) {
        return Err(note_error(CryptoError::ContainerMismatch));
    }
    let plain = key
        .open(
            EncryptionContext::ORDER_STATUS_EVENT_NOTE,
            event_id,
            note_enc,
        )
        .map_err(note_error)?;
    String::from_utf8(plain.expose().to_vec())
        .map(|s| Some(Sensitive::new(s)))
        .map_err(|_| note_error(CryptoError::DecryptionFailed))
}

/// DEK wadah `status_note` pesanan `order_id`; `None` bila sudah dimusnahkan.
async fn open_key(
    pool: &PgPool,
    keyring: &dyn DataKeyring,
    order_id: Uuid,
    data_key_id: Uuid,
) -> Result<Option<DataKey>, OrderingError> {
    let record = {
        let mut conn = pool.acquire().await.map_err(db)?;
        crypto::load_data_key(&mut conn, data_key_id)
            .await
            .map_err(note_error)?
            .ok_or_else(|| note_error(CryptoError::ContainerMismatch))?
    };
    match keyring
        .open_data_key(&record, Container::new(ContainerType::StatusNote, order_id))
        .await
    {
        Ok(key) => Ok(Some(key)),
        // Dimusnahkan (retensi atau permintaan hapus): keterangannya sudah tidak ada.
        Err(CryptoError::KeyShredded) => Ok(None),
        Err(e) => Err(note_error(e)),
    }
}

/// Galat membuka keterangan: OpenBao atau database tidak tersedia = `Unavailable`; selain itu galat internal. Hanya
/// nama kejadian ke log, tanpa ID, amplop, atau isi.
fn note_error(e: CryptoError) -> OrderingError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            OrderingError::Unavailable
        }
        _ => {
            tracing::error!("patient_data_export_status_note_unreadable");
            OrderingError::Internal("status_note")
        }
    }
}
