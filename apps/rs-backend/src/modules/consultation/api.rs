//! Antarmuka publik modul `consultation` (coding-standards §1.3). Fungsi tulis menerima transaksi milik pemanggil
//! (KEPUTUSAN-114); DEK dibuat dan dibuka pemanggil sebelum transaksi dibuka (KEPUTUSAN-125).
//!
//! Keluhan awal (`chief_complaint_enc`) disegel dengan DEK wadah `consultation_chat` sesi dan konteks kolomnya
//! ([`EncryptionContext::CONSULTATION_SESSION_CHIEF_COMPLAINT`]); teksnya tidak pernah ke log, audit, outbox, atau galat
//! (ADR-038 butir 5, KEPUTUSAN-2292). Tidak ada jalur baca keluhan untuk tampilan: respons hanya memuat
//! `has_chief_complaint`; [`chief_complaint_matches`] hanya dipakai pembanding kiriman ulang idempoten (KEPUTUSAN-2290).
//! Satu-satunya jalur buka isi untuk dikeluarkan adalah [`chief_complaints_for_data_subject`]: salinan data pribadi
//! subjek data (US-1604, TD-2360), dengan pemeriksaan wadah DEK `consultation_chat` sesi yang tidak dapat dilewati.

use super::repo::{self, NewSessionRow};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, DataKeyRecord, DataKeyring, EncryptionContext,
    data_key_retention_state, insert_retention_anchor, load_data_key, load_data_keys,
    unanchored_data_keys,
};
use foundation::{Sensitive, Uuid};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::fmt;
use time::OffsetDateTime;

/// Kategori retensi kedua DEK sesi pesanan yang tidak pernah dibayar (ADR-038 butir 5, `[USER] KEPUTUSAN-2027` "masa
/// singkat"; lama retensinya `[TIDAK DIKETAHUI]`, sehingga belum ada pemusnahan otomatis).
pub const RETENTION_CONSULTATION_UNPAID: &str = "consultation_unpaid";

/// Kategori retensi DEK chat sesi yang pernah dikonfirmasi (ADR-038 butir 5; lama retensinya `[TIDAK DIKETAHUI]`,
/// L-05/L-06/PT-24).
pub const RETENTION_CONSULTATION_CHAT: &str = "consultation_chat";

/// Kategori retensi DEK klinis sesi yang pernah dikonfirmasi (ADR-038 butir 5; lama retensinya `[TIDAK DIKETAHUI]`).
pub const RETENTION_CONSULTATION_CLINICAL: &str = "consultation_clinical";

/// Galat modul tanpa rincian database atau isi keluhan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsultationError {
    /// Database tidak tersedia atau konflik kunci (transaksi pemanggil dibatalkan).
    Database,
    /// Data atau kunci tidak sesuai harapan; sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for ConsultationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database => f.write_str("database konsultasi"),
            Self::Internal(what) => write!(f, "galat internal konsultasi: {what}"),
        }
    }
}

impl std::error::Error for ConsultationError {}

fn db(_: sqlx::Error) -> ConsultationError {
    ConsultationError::Database
}

/// Sesi baru yang ditulis transaksi pemesanan.
pub struct NewSession<'a> {
    /// `consultation_session.id` = `container_id` kedua DEK.
    pub id: Uuid,
    /// Akun pasien pemesan.
    pub created_by: Uuid,
    /// Pesanan konsultasi.
    pub order_id: Uuid,
    /// Tenaga kesehatan slot.
    pub health_worker_id: Uuid,
    /// Slot yang dipesan.
    pub consultation_slot_id: Uuid,
    /// `chat` | `video` (sama dengan slot).
    pub consultation_mode: &'a str,
    /// Jam slot (disalin, ADR-038 butir 1).
    pub scheduled_start_at: OffsetDateTime,
    /// Akhir slot.
    pub scheduled_end_at: OffsetDateTime,
    /// Durasi sesi (menit) = selisih jam slot.
    pub duration_minutes: i32,
    /// Keluhan awal yang sudah divalidasi pemanggil (1–500 karakter); `None` = tidak diisi.
    pub chief_complaint: Option<&'a str>,
    /// DEK `consultation_chat` sesi ini (baris `data_key` sudah ditulis di transaksi yang sama).
    pub chat_key: &'a DataKey,
    /// DEK `consultation_clinical` sesi ini.
    pub clinical_key: &'a DataKey,
}

impl fmt::Debug for NewSession<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Keluhan tidak pernah ikut format debug.
        f.debug_struct("NewSession")
            .field("id", &self.id)
            .field("order_id", &self.order_id)
            .finish_non_exhaustive()
    }
}

/// Wadah DEK yang wajib dipakai sesi `session_id` untuk `container_type`.
pub fn session_container(container_type: ContainerType, session_id: Uuid) -> Container {
    Container::new(container_type, session_id)
}

/// Menulis sesi di transaksi pemesanan pemanggil (sesudah kedua baris `data_key`). DEK yang bukan wadah sesi ini
/// ditolak sebelum menulis (lapis kedua: FK komposit dan `tg_consultation_session_container_guard`).
pub async fn insert_session_in_tx(
    conn: &mut PgConnection,
    s: &NewSession<'_>,
) -> Result<(), ConsultationError> {
    if s.chat_key.container() != session_container(ContainerType::ConsultationChat, s.id)
        || s.clinical_key.container()
            != session_container(ContainerType::ConsultationClinical, s.id)
    {
        return Err(ConsultationError::Internal("session_container"));
    }
    let sealed = s
        .chief_complaint
        .map(|text| {
            s.chat_key.seal(
                EncryptionContext::CONSULTATION_SESSION_CHIEF_COMPLAINT,
                s.id,
                text.as_bytes(),
            )
        })
        .transpose()
        .map_err(|_| ConsultationError::Internal("chief_complaint_seal"))?;
    repo::insert_session(
        conn,
        &NewSessionRow {
            id: s.id,
            created_by: s.created_by,
            patient_order_id: s.order_id,
            health_worker_id: s.health_worker_id,
            consultation_slot_id: s.consultation_slot_id,
            consultation_mode: s.consultation_mode,
            scheduled_start_at: s.scheduled_start_at,
            scheduled_end_at: s.scheduled_end_at,
            duration_minutes: s.duration_minutes,
            chief_complaint_enc: sealed.as_deref(),
            chat_data_key_id: s.chat_key.id(),
            clinical_data_key_id: s.clinical_key.id(),
        },
    )
    .await
    .map_err(db)
}

/// Sesi satu pesanan konsultasi (tanpa isi keluhan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// `consultation_session.id`.
    pub id: Uuid,
    /// Pesanan.
    pub order_id: Uuid,
    /// Tenaga kesehatan.
    pub health_worker_id: Uuid,
    /// Slot.
    pub consultation_slot_id: Uuid,
    /// `chat` | `video`.
    pub consultation_mode: String,
    /// Mulai sesi.
    pub scheduled_start_at: OffsetDateTime,
    /// Akhir sesi.
    pub scheduled_end_at: OffsetDateTime,
    /// Durasi (menit).
    pub duration_minutes: i32,
    /// Pasien menulis keluhan awal.
    pub has_chief_complaint: bool,
    /// DEK `consultation_chat`.
    pub chat_data_key_id: Uuid,
    /// DEK `consultation_clinical`.
    pub clinical_data_key_id: Uuid,
}

fn session(r: repo::SessionRow) -> Session {
    Session {
        id: r.id,
        order_id: r.patient_order_id,
        health_worker_id: r.health_worker_id,
        consultation_slot_id: r.consultation_slot_id,
        consultation_mode: r.consultation_mode,
        scheduled_start_at: r.scheduled_start_at,
        scheduled_end_at: r.scheduled_end_at,
        duration_minutes: r.duration_minutes,
        has_chief_complaint: r.chief_complaint_enc.is_some(),
        chat_data_key_id: r.chat_data_key_id,
        clinical_data_key_id: r.clinical_data_key_id,
    }
}

/// Sesi pesanan `order_id` (`None` bila pesanan itu tidak punya sesi). Kepemilikan pesanan diperiksa pemanggil.
pub async fn session_of_order(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Session>, ConsultationError> {
    Ok(repo::session_of_order(conn, order_id)
        .await
        .map_err(db)?
        .map(session))
}

/// Sesi pesanan-pesanan `order_ids` (riwayat konsultasi pasien, US-310 AC1), tanpa isi keluhan. Pesanan tanpa sesi tidak
/// ikut hasil. Kepemilikan pesanan diperiksa pemanggil.
pub async fn sessions_of_orders(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
) -> Result<Vec<Session>, ConsultationError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(repo::sessions_of_orders(conn, order_ids)
        .await
        .map_err(db)?
        .into_iter()
        .map(session)
        .collect())
}

/// Jadwal mulai satu sesi konsultasi (pengingat jadwal US-1002, TD-743(a)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionStart {
    /// Pesanan konsultasi.
    pub order_id: Uuid,
    /// Mulai sesi.
    pub scheduled_start_at: OffsetDateTime,
}

/// Satu halaman sesi sesudah kursor `after` (jadwal, ID pesanan) dalam urutan yang sama dengan hasil, yang mulai paling
/// lambat `until`, paling banyak `limit` sesi. Status pesanan tidak diperiksa (milik `ordering`); halaman berikutnya
/// dimulai dari sesi terakhir halaman ini.
pub async fn sessions_starting_after(
    conn: &mut PgConnection,
    after: (OffsetDateTime, Uuid),
    until: OffsetDateTime,
    limit: i64,
) -> Result<Vec<SessionStart>, ConsultationError> {
    Ok(
        repo::sessions_starting_after(conn, after.0, after.1, until, limit.max(1))
            .await
            .map_err(db)?
            .into_iter()
            .map(|r| SessionStart {
                order_id: r.patient_order_id,
                scheduled_start_at: r.scheduled_start_at,
            })
            .collect(),
    )
}

/// Hasil pembanding keluhan kiriman ulang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComplaintComparison {
    /// Keluhan tersimpan sama dengan kiriman (termasuk keduanya kosong).
    Same,
    /// Berbeda.
    Different,
    /// DEK wadah chat sudah dimusnahkan sehingga keluhan tidak dapat dibandingkan (KEPUTUSAN-2290: `3006`).
    KeyShredded,
}

/// Membandingkan keluhan tersimpan sesi pesanan `order_id` dengan `candidate` di memori, tanpa menyimpan sidik
/// (KEPUTUSAN-2290). Membuka DEK lewat keyring tanpa transaksi terbuka (KEPUTUSAN-125). Pesanan tanpa sesi = galat.
pub async fn chief_complaint_matches(
    pool: &PgPool,
    keyring: &dyn DataKeyring,
    order_id: Uuid,
    candidate: Option<&str>,
) -> Result<ComplaintComparison, ConsultationError> {
    let mut conn = pool.acquire().await.map_err(db)?;
    let row = repo::session_of_order(&mut conn, order_id)
        .await
        .map_err(db)?
        .ok_or(ConsultationError::Internal("session_missing"))?;
    let (stored, candidate) = match (row.chief_complaint_enc.as_deref(), candidate) {
        (None, None) => return Ok(ComplaintComparison::Same),
        (None, Some(_)) | (Some(_), None) => return Ok(ComplaintComparison::Different),
        (Some(s), Some(c)) => (s.to_vec(), c),
    };
    let record = load_data_key(&mut conn, row.chat_data_key_id)
        .await
        .map_err(|_| ConsultationError::Database)?
        .ok_or(ConsultationError::Internal("data_key_missing"))?;
    drop(conn);
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(ComplaintComparison::KeyShredded);
    }
    let key = keyring
        .open_data_key(
            &record,
            session_container(ContainerType::ConsultationChat, row.id),
        )
        .await
        .map_err(|_| ConsultationError::Internal("data_key_open"))?;
    let plain = key
        .open(
            EncryptionContext::CONSULTATION_SESSION_CHIEF_COMPLAINT,
            row.id,
            &stored,
        )
        .map_err(|_| ConsultationError::Internal("chief_complaint_open"))?;
    Ok(if plain.expose().as_slice() == candidate.as_bytes() {
        ComplaintComparison::Same
    } else {
        ComplaintComparison::Different
    })
}

/// Isi keluhan awal satu sesi di salinan data pribadi subjek (TD-2360). `Debug` tidak pernah memuat isinya.
#[derive(Debug, Clone)]
pub enum SubjectChiefComplaint {
    /// Isi yang sudah dibuka.
    Text(Sensitive<String>),
    /// DEK wadah `consultation_chat` sesi sudah dimusnahkan (retensi atau permintaan hapus): isinya tidak lagi ada.
    Destroyed,
}

/// Membuka keluhan awal sesi pesanan `order_ids` untuk salinan data pribadi subjek data (US-1604 AC1, TD-2360). Hanya
/// boleh dipanggil dengan pesanan yang kepemilikannya sudah diperiksa pemanggil (pesanan pasien pemohon, atau pesanan
/// anggota keluarga subjek salinan); hasil hanya untuk pesanan yang sesinya menyimpan keluhan. Tanpa transaksi terbuka
/// saat keyring dipanggil (KEPUTUSAN-125); tanpa audit (pemanggil mencatat E-12 unduhan salinan).
///
/// Setiap DEK dibuka dengan wadah yang diharapkan = `consultation_chat` sesi itu (`container_id` = ID sesi), lalu
/// diperiksa ulang sebelum membuka amplop; AAD amplop = ID sesi dan konteks kolom keluhan. Wadah dimusnahkan =
/// [`SubjectChiefComplaint::Destroyed`]. Wadah tidak cocok, amplop dirusak atau dipindah, atau teks bukan UTF-8 =
/// [`ConsultationError::Internal`] (salinan gagal seluruhnya, tidak sebagian). OpenBao atau database tidak tersedia =
/// [`ConsultationError::Database`]. Isi keluhan tidak pernah ke log atau galat.
pub async fn chief_complaints_for_data_subject(
    pool: &PgPool,
    keyring: &dyn DataKeyring,
    order_ids: &[Uuid],
) -> Result<HashMap<Uuid, SubjectChiefComplaint>, ConsultationError> {
    let mut out = HashMap::new();
    if order_ids.is_empty() {
        return Ok(out);
    }
    let (rows, mut records) = {
        let mut conn = pool.acquire().await.map_err(db)?;
        let rows = repo::chief_complaints_of_orders(&mut conn, order_ids)
            .await
            .map_err(db)?;
        let key_ids: Vec<Uuid> = rows.iter().map(|r| r.chat_data_key_id).collect();
        let records: HashMap<Uuid, DataKeyRecord> = load_data_keys(&mut conn, &key_ids)
            .await
            .map_err(complaint_error)?
            .into_iter()
            .map(|k| (k.id, k))
            .collect();
        (rows, records)
    };
    for r in rows {
        // Lapis DB menjamin DEK ada (FK komposit); tidak ada = data tidak konsisten.
        let record = records
            .remove(&r.chat_data_key_id)
            .ok_or_else(|| complaint_error(CryptoError::ContainerMismatch))?;
        let expected = session_container(ContainerType::ConsultationChat, r.id);
        let key = match keyring.open_data_key(&record, expected).await {
            Ok(key) => key,
            Err(CryptoError::KeyShredded) => {
                out.insert(r.patient_order_id, SubjectChiefComplaint::Destroyed);
                continue;
            }
            Err(e) => return Err(complaint_error(e)),
        };
        // Lapis kedua: DEK yang dibuka harus wadah chat sesi ini (pemeriksaan wadah tidak bergantung pada keyring saja).
        if key.container() != expected {
            return Err(complaint_error(CryptoError::ContainerMismatch));
        }
        let plain = key
            .open(
                EncryptionContext::CONSULTATION_SESSION_CHIEF_COMPLAINT,
                r.id,
                &r.chief_complaint_enc,
            )
            .map_err(complaint_error)?;
        let text = String::from_utf8(plain.expose().to_vec())
            .map_err(|_| complaint_error(CryptoError::DecryptionFailed))?;
        out.insert(
            r.patient_order_id,
            SubjectChiefComplaint::Text(Sensitive::new(text)),
        );
    }
    Ok(out)
}

/// Galat membuka keluhan untuk salinan: OpenBao atau database tidak tersedia = [`ConsultationError::Database`]; selain
/// itu galat internal. Hanya nama kejadian ke log, tanpa ID, amplop, atau isi.
fn complaint_error(e: CryptoError) -> ConsultationError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            ConsultationError::Database
        }
        _ => {
            tracing::error!("patient_data_export_chief_complaint_unreadable");
            ConsultationError::Internal("chief_complaint_unreadable")
        }
    }
}

/// Menulis acuan retensi `consultation_unpaid` untuk KEDUA DEK sesi (pesanan yang tidak pernah dibayar dan tidak dapat
/// dikonfirmasi lagi, ADR-038 butir 5), di transaksi pemanggil. Acuan yang sudah ada ditolak database (sekali-isi).
pub async fn write_unpaid_retention_anchors_in_tx(
    conn: &mut PgConnection,
    s: &Session,
    anchor_at: OffsetDateTime,
    created_by: Option<Uuid>,
) -> Result<(), ConsultationError> {
    for key in [s.chat_data_key_id, s.clinical_data_key_id] {
        insert_retention_anchor(
            conn,
            key,
            RETENTION_CONSULTATION_UNPAID,
            anchor_at,
            created_by,
        )
        .await
        .map_err(|_| ConsultationError::Database)?;
    }
    Ok(())
}

/// Menulis acuan retensi sesi yang **pernah dikonfirmasi** saat pesanannya berpindah ke status akhir (ADR-038 butir 5:
/// DEK chat berkategori `consultation_chat`, DEK klinis `consultation_clinical`), di transaksi transisi pemanggil.
/// Acuan yang sudah ada ditolak database (sekali-isi, KEPUTUSAN-155).
pub async fn write_session_retention_anchors_in_tx(
    conn: &mut PgConnection,
    s: &Session,
    anchor_at: OffsetDateTime,
    created_by: Option<Uuid>,
) -> Result<(), ConsultationError> {
    for (key, category) in [
        (s.chat_data_key_id, RETENTION_CONSULTATION_CHAT),
        (s.clinical_data_key_id, RETENTION_CONSULTATION_CLINICAL),
    ] {
        insert_retention_anchor(conn, key, category, anchor_at, created_by)
            .await
            .map_err(|_| ConsultationError::Database)?;
    }
    Ok(())
}

/// Menulis acuan `consultation_unpaid` hanya untuk DEK sesi yang **belum** beracuan (job acuan pesanan kedaluwarsa tanpa
/// bayar, ADR-038 butir 5, TD-1301), di transaksi pemanggil yang sudah mengunci pesanannya. Mengembalikan jumlah acuan
/// yang ditulis (0 = keduanya sudah beracuan, misalnya putaran job sebelumnya; tanpa galat). Tanpa pembuat (aktor sistem).
pub async fn write_missing_unpaid_retention_anchors_in_tx(
    conn: &mut PgConnection,
    s: &Session,
    anchor_at: OffsetDateTime,
) -> Result<usize, ConsultationError> {
    let missing = unanchored_data_keys(conn, &[s.chat_data_key_id, s.clinical_data_key_id])
        .await
        .map_err(|_| ConsultationError::Database)?;
    for key in &missing {
        insert_retention_anchor(conn, *key, RETENTION_CONSULTATION_UNPAID, anchor_at, None)
            .await
            .map_err(|_| ConsultationError::Database)?;
    }
    Ok(missing.len())
}

/// Pesanan konsultasi yang sesinya sudah berakhir, untuk job acuan `consultation_unpaid` (ADR-038 butir 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndedUnpaidCandidate {
    /// ID pesanan.
    pub patient_order_id: Uuid,
    /// Masih ada DEK sesi tanpa acuan retensi (perlu acuan); `false` = kedua DEK sudah beracuan (selesai).
    pub needs_anchor: bool,
    /// Akhir jadwal sesi (`<= now`); dasar peringatan kursor tertahan job acuan (TD-2200).
    pub scheduled_end_at: OffsetDateTime,
}

/// Dari pesanan konsultasi `order_ids`, yang sesinya sudah berakhir pada `now` (`scheduled_end_at <= now`), masing-masing
/// dengan penanda masih punya DEK sesi tanpa acuan retensi (calon job acuan `consultation_unpaid`, ADR-038 butir 5) atau
/// sudah selesai. Pesanan yang sesinya belum berakhir tidak dikembalikan. Status pesanan dan tangkapan dana diperiksa
/// pemanggil di bawah kunci. Urutan menurut ID pesanan.
pub async fn unpaid_anchor_candidates(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
    now: OffsetDateTime,
) -> Result<Vec<EndedUnpaidCandidate>, ConsultationError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ended = repo::ended_session_keys(conn, order_ids, now)
        .await
        .map_err(db)?;
    let keys: Vec<Uuid> = ended
        .iter()
        .flat_map(|e| [e.chat_data_key_id, e.clinical_data_key_id])
        .collect();
    let open = unanchored_data_keys(conn, &keys)
        .await
        .map_err(|_| ConsultationError::Database)?;
    Ok(ended
        .into_iter()
        .map(|e| EndedUnpaidCandidate {
            patient_order_id: e.patient_order_id,
            needs_anchor: open.contains(&e.chat_data_key_id)
                || open.contains(&e.clinical_data_key_id),
            scheduled_end_at: e.scheduled_end_at,
        })
        .collect())
}

/// DEK `consultation_chat` sesi masih dapat dipakai: belum punya acuan retensi dan belum dimusnahkan (syarat konfirmasi
/// pembayaran, ADR-038 butir 3.4 langkah 5 dan butir 5 lapis kedua).
pub async fn chat_key_open_for_confirmation(
    conn: &mut PgConnection,
    s: &Session,
) -> Result<bool, ConsultationError> {
    let state = data_key_retention_state(conn, s.chat_data_key_id)
        .await
        .map_err(|_| ConsultationError::Database)?
        .ok_or(ConsultationError::Internal("data_key_missing"))?;
    Ok(state == (false, false))
}

/// Peran peserta sesi (DD A9.2 `participant_role`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Participant {
    /// Pemilik akun pasien yang memesan sesi (juga saat penerima layanan anggota keluarga).
    Patient,
    /// Tenaga kesehatan sesi (bagian aplikasi tenaga kesehatan belum dibangun).
    HealthWorker,
}

impl Participant {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::HealthWorker => "health_worker",
        }
    }
}

/// Waktu bergabung pertama tiap pihak di satu sesi (PRD §3.5; jam server, bukan jam perangkat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Attendance {
    /// Pasien pertama kali bergabung.
    pub patient_joined_at: Option<OffsetDateTime>,
    /// Tenaga kesehatan pertama kali bergabung.
    pub health_worker_joined_at: Option<OffsetDateTime>,
}

/// Kehadiran sesi `session_id` (baris `joined` paling awal per peran, DD A9.2). Peran yang tidak dikenal = data rusak.
pub async fn attendance_of(
    conn: &mut PgConnection,
    session_id: Uuid,
) -> Result<Attendance, ConsultationError> {
    let mut a = Attendance::default();
    for row in repo::first_joins(conn, session_id).await.map_err(db)? {
        if row.participant_role == Participant::Patient.as_str() {
            a.patient_joined_at = Some(row.joined_at);
        } else if row.participant_role == Participant::HealthWorker.as_str() {
            a.health_worker_joined_at = Some(row.joined_at);
        } else {
            return Err(ConsultationError::Internal("participant_role"));
        }
    }
    Ok(a)
}

/// Mencatat `who` (akun `account_id`) bergabung di sesi `session_id` pada jam server `at` di transaksi pemanggil (US-305
/// AC1, US-306 AC1; ADR-016 butir 3), hanya bila peran itu belum pernah bergabung: membuka ulang ruang sesi tidak
/// menambah baris dan tidak menggeser waktu bergabung pertama. Pemanggil (modul `ordering`) wajib sudah mengunci pesanan
/// sesi (`order_state FOR UPDATE`) dan memeriksa status serta jendela waktu sesi. Mengembalikan kehadiran sesudahnya.
pub async fn record_first_join_in_tx(
    conn: &mut PgConnection,
    session_id: Uuid,
    who: Participant,
    account_id: Uuid,
    at: OffsetDateTime,
) -> Result<Attendance, ConsultationError> {
    repo::insert_first_join(
        conn,
        foundation::new_id(),
        session_id,
        who.as_str(),
        account_id,
        at,
    )
    .await
    .map_err(db)?;
    attendance_of(conn, session_id).await
}

/// Dari pesanan konsultasi `order_ids`, yang sesinya sudah mulai pada `now` (`scheduled_start_at <= now`), urut ID
/// pesanan: calon job ketidakhadiran US-307 dan "Selesai" US-305 AC4/US-306 AC3. Kehadiran sengaja tidak disaring di sini:
/// bergabung sesudah batas pihak itu tetap ketidakhadiran, dan batasnya (PB dari snapshot harga terkunci) hanya
/// diketahui pemanggil. Hanya penyaring baca-saja; status, batas, dan kehadiran dinilai ulang pemanggil di bawah kunci
/// pesanan ([`attendance_of`]).
pub async fn started_sessions(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, ConsultationError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    repo::started_sessions(conn, order_ids, now)
        .await
        .map_err(db)
}

/// Satu kejadian kehadiran pihak pasien di sesi untuk salinan data pribadi subjek (US-1604 AC1): jenis kejadian dan jam
/// server saja. Tanpa ID akun dan tanpa baris tenaga kesehatan (data pihak lain).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectAttendanceEvent {
    /// Pesanan konsultasi sesi.
    pub order_id: Uuid,
    /// `joined` | `left`.
    pub event_type: String,
    /// Jam server kejadian.
    pub occurred_at: OffsetDateTime,
}

/// Kehadiran peran pasien di sesi pesanan `order_ids` untuk salinan data pribadi subjek data (US-1604 AC1), urut
/// pesanan lalu waktu. Hanya boleh dipanggil dengan pesanan yang kepemilikannya sudah diperiksa pemanggil (pola
/// [`chief_complaints_for_data_subject`]). Kejadian tenaga kesehatan tidak pernah dibaca. Tanpa audit (pemanggil
/// mencatat E-12 unduhan salinan).
pub async fn patient_attendance_for_data_subject(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
) -> Result<Vec<SubjectAttendanceEvent>, ConsultationError> {
    if order_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(repo::patient_attendance_of_orders(conn, order_ids)
        .await
        .map_err(db)?
        .into_iter()
        .map(|r| SubjectAttendanceEvent {
            order_id: r.patient_order_id,
            event_type: r.event_type,
            occurred_at: r.created_at,
        })
        .collect())
}
