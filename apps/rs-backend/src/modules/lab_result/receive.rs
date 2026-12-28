//! Penerimaan hasil lab dari sistem lab rekanan (US-901: PDF dan/atau nilai terstruktur `tests[]`, TD-1100; ADR-014,
//! ADR-018, ADR-013). Modul kritis T1.
//!
//! Langkah-langkah, dipanggil gateway integrasi (`POST /partner/v1/lab-results`):
//!
//! 1. [`plan_partner_result`] di luar transaksi, hanya database, **sebelum** berkas divalidasi: pendaftaran LAB
//!    bernomor `order_number` milik rekanan pengirim dan berstatus "Terkonfirmasi"/"Check-in"/"Selesai"
//!    (KEPUTUSAN-2800); hasil `external_result_id` belum ada (versi 1) atau sudah ada (koreksi = versi berikutnya,
//!    alasan wajib, wadah belum dimusnahkan). Gagal di sini tidak menyentuh berkas.
//!
//!    [`seal_partner_result`] di luar transaksi, **sesudah** berkas (bila ada) divalidasi (layanan kunci,
//!    KEPUTUSAN-125; TD-1108): DEK baru untuk wadah `lab_result` versi 1 atau DEK wadah yang ada untuk koreksi; nilai
//!    terstruktur dan alasan koreksi dienkripsi DEK itu (AAD = ID versi). Gagal di sini = pemanggil melepas berkas
//!    tervalidasi.
//! 2. [`record_partner_result_in_tx`] di transaksi beraudit gateway (sesudah baris rekanan dikunci dan kunci
//!    idempotensi diperiksa): status pendaftaran dikunci `FOR SHARE` dan diperiksa ulang, rantai versi diperiksa ulang
//!    (pesan bersamaan = sementara, dikirim ulang), lalu DEK + `lab_result` (versi 1), `stored_file` PDF bila dikirim
//!    (pemilik = akun pasien pemilik pesanan, wadah `lab_result`), `lab_result_version` (dengan `payload_enc` bila ada
//!    nilai), notifikasi "hasil lab tersedia/dikoreksi" ke akun pemilik pesanan (tanpa nilai hasil, AB-73), dan event
//!    E-06 (aktor sistem rekanan, objek klinis tanpa nilai).
//!
//! E-17 tidak dicatat: penerimaan bukan pengiriman data pribadi ke pihak luar (PRD §7.1 E-17); pengiriman ke SATUSEHAT
//! milik RME (ADR-020).
//!
//! **Peserta pesanan korporat (US-1915 AC1, `POST /partner/v1/corporate-lab-results`):** sasaran
//! [`ResultTarget::CorporateParticipant`] = `participant_ref` (ID baris snapshot yang dikirim di `order_scheduled`) pada
//! pesanan yang rekanan pelaksananya pengirim (`corporate::api::partner_result_target`; tidak dikenal = jawaban sama,
//! ADR-014 butir 3). Diterima hanya bila pesanan Terjadwal/Selesai DAN peserta tertaut ke tepat satu akun pasien
//! (selain itu [`ReceiveError::NotAccepting`]; peserta belum tertaut ditolak tanpa efek, `[USER]`
//! PT-71). Wadah, versi, koreksi, dan enkripsi sama persis dengan pendaftaran lab; PDF milik akun tertaut
//! (`stored_file.owner_account_id`). Di transaksi, proyeksi status pesanan dikunci `FOR SHARE` (pencatat kehadiran
//! menguncinya `FOR UPDATE`). Notifikasi "hasil lab tersedia/dikoreksi" hanya bila hasil sudah DIRILIS saat diterima
//! (kehadiran berlaku Hadir dengan konfirmasi identitas, AC4, UP-87), beserta penanda rilis `lab_result_release_notice`;
//! hasil yang ditahan tidak memberi tahu siapa pun saat diterima, pemberitahuannya menyusul saat kehadiran Hadir +
//! identitas dikonfirmasi dicatat (`release.rs`, TD-2701), tepat satu kali per hasil. E-06 bersubjek penerima layanan
//! akun tertaut dan peserta korporat.

use super::domain::{LAB_RESULT_POLICY, LabTest, PAYLOAD_SCHEMA_VERSION};
use super::error::ReceiveError;
use super::release;
use super::repo::{self, NewResult, NewResultTarget, NewVersion, RepoError};
use crate::modules::corporate::api::{
    self as corporate, LinkedParticipantAccount, ParticipantResultError, PartnerResultTarget,
};
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::ordering::api::{self as ordering, LabLinkError, PartnerLabRegistration};
use crate::modules::platform::api::{self as platform, FileContainer, FileError, ValidatedUpload};
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, ObjectRef, Outcome, Subject,
    Value,
};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, DataKeyRecord, DataKeyring, EncryptionContext,
    NewDataKey, SecretBytes, insert_data_key, load_data_key, secret_bytes,
};
use foundation::{FixedClock, Uuid, new_id};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use std::{fmt, io};
use time::OffsetDateTime;

const RECEIVED_ACTION: &str = "lab_result_received";
const CORRECTED_ACTION: &str = "lab_result_corrected";

/// Sasaran hasil dari rekanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultTarget<'a> {
    /// Pendaftaran lab pasien bernomor pesanan ini (US-901).
    LabOrder(&'a str),
    /// Peserta pesanan korporat `participant_ref` (ID baris snapshot di `order_scheduled`, US-1915).
    CorporateParticipant(Uuid),
}

/// Sasaran yang disimpan di antara langkah (nomor pesanan yang dinormalkan dari database, atau rujukan peserta).
#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnedTarget {
    LabOrder(String),
    CorporateParticipant(Uuid),
}

/// Sasaran pada jawaban ke rekanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedTarget {
    /// Nomor pesanan pendaftaran lab.
    LabOrder(String),
    /// `participant_ref` peserta pesanan korporat.
    CorporateParticipant(Uuid),
}

/// Pesan hasil dari rekanan yang isiannya sudah divalidasi bentuknya.
#[derive(Clone, Copy)]
pub struct PartnerLabResult<'a> {
    /// Rekanan pengirim (dari kredensial, ADR-014 butir 3).
    pub partner_id: Uuid,
    /// Pendaftaran lab atau peserta pesanan korporat.
    pub target: ResultTarget<'a>,
    /// ID hasil di sistem rekanan (sudah diperiksa [`super::api::valid_external_result_id`]).
    pub external_result_id: &'a str,
    /// Alasan koreksi yang sudah dinormalkan ([`super::api::normalize_correction_reason`]); `None` untuk hasil baru.
    pub correction_reason: Option<&'a str>,
    /// Nilai terstruktur yang sudah dinormalkan ([`super::api::normalize_tests`]); `None` bila hanya PDF.
    pub tests: Option<&'a [LabTest]>,
}

impl fmt::Debug for PartnerLabResult<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartnerLabResult")
            .field("partner_id", &self.partner_id)
            .field("correction", &self.correction_reason.is_some())
            .field("tests", &self.tests.map(<[LabTest]>::len))
            .finish_non_exhaustive()
    }
}

/// Hasil langkah 1: kunci wadah dan versi yang akan ditulis. Alasan koreksi hanya dalam bentuk terenkripsi.
pub struct PreparedLabResult {
    partner_id: Uuid,
    target: OwnedTarget,
    external_result_id: String,
    lab_result_id: Uuid,
    version_id: Uuid,
    version: i32,
    data_key_id: Uuid,
    /// Baris DEK baru untuk versi 1; `None` untuk koreksi.
    new_key: Option<NewDataKey>,
    correction_reason_enc: Option<Vec<u8>>,
    /// Nilai terstruktur terenkripsi (`payload_enc`); `None` bila hanya PDF.
    payload_enc: Option<Vec<u8>>,
}

impl fmt::Debug for PreparedLabResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedLabResult")
            .field("lab_result_id", &self.lab_result_id)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Hasil langkah 2 untuk jawaban ke rekanan (tanpa data pribadi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedLabResult {
    /// Pendaftaran lab atau peserta pesanan korporat.
    pub target: RecordedTarget,
    /// ID hasil di sistem rekanan.
    pub external_result_id: String,
    /// Nomor versi yang tersimpan (1 = hasil baru, > 1 = koreksi).
    pub version: i32,
}

fn link_error(e: LabLinkError) -> ReceiveError {
    match e {
        LabLinkError::Unavailable => ReceiveError::Unavailable,
        LabLinkError::Internal => ReceiveError::Internal("lab_registration"),
    }
}

fn corporate_error(e: ParticipantResultError) -> ReceiveError {
    match e {
        ParticipantResultError::Unavailable => ReceiveError::Unavailable,
        ParticipantResultError::Internal(_) => ReceiveError::Internal("corporate_participant"),
    }
}

/// Peserta korporat menerima hasil: dikenal untuk rekanan ini, pesanan Terjadwal/Selesai, dan tertaut ke tepat satu akun
/// pasien (PT-71: belum tertaut = ditolak, bawaan aman).
fn corporate_accepted(
    target: Option<PartnerResultTarget>,
) -> Result<(PartnerResultTarget, LinkedParticipantAccount), ReceiveError> {
    let target = target.ok_or(ReceiveError::UnknownParticipant)?;
    match target.linked {
        Some(linked) if target.accepting => Ok((target, linked)),
        _ => Err(ReceiveError::NotAccepting),
    }
}

fn repo_error(e: RepoError) -> ReceiveError {
    match e {
        RepoError::Unavailable => ReceiveError::Unavailable,
        RepoError::Other => ReceiveError::Internal("lab_result_repo"),
    }
}

fn crypto_error(e: CryptoError) -> ReceiveError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            ReceiveError::Unavailable
        }
        CryptoError::KeyShredded => ReceiveError::NotAccepting,
        _ => ReceiveError::Internal("lab_result_crypto"),
    }
}

fn accepted(reg: Option<PartnerLabRegistration>) -> Result<PartnerLabRegistration, ReceiveError> {
    let reg = reg.ok_or(ReceiveError::UnknownOrder)?;
    if !reg.accepts_result() {
        return Err(ReceiveError::NotAccepting);
    }
    Ok(reg)
}

/// Rencana hasil dari langkah 1a: pendaftaran sudah diperiksa, kunci belum disentuh.
enum Plan {
    /// Hasil baru (versi 1).
    New,
    /// Koreksi hasil `lab_result_id` (versi berikutnya) dengan wadah DEK `record`.
    Correction {
        lab_result_id: Uuid,
        latest_version: i32,
        record: DataKeyRecord,
        /// Alasan koreksi plaintext (TD-1900: dinolkan saat dibuang).
        reason: SecretBytes,
    },
}

/// Hasil langkah 1a ([`plan_partner_result`]): pemeriksaan database tanpa layanan kunci. Alasan koreksi dan nilai
/// hasil tidak tercetak.
pub struct PlannedLabResult {
    partner_id: Uuid,
    target: OwnedTarget,
    external_result_id: String,
    plan: Plan,
    /// JSON [`LabPayloadV1`](super::domain::LabPayloadV1) yang dienkripsi di langkah 1b; `None` bila hanya PDF. Plaintext nilai hasil (TD-1900):
    /// dinolkan saat dibuang, termasuk bila langkah 1b gagal.
    payload: Option<SecretBytes>,
}

impl fmt::Debug for PlannedLabResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannedLabResult")
            .field("partner_id", &self.partner_id)
            .field("correction", &matches!(self.plan, Plan::Correction { .. }))
            .field("values", &self.payload.is_some())
            .finish_non_exhaustive()
    }
}

/// Langkah 1a (di luar transaksi, hanya database). Lihat dokumentasi modul. Dipanggil **sebelum** berkas disentuh,
/// sehingga pesan yang pasti ditolak (pesanan tidak dikenal, status, alasan koreksi, wadah dimusnahkan) tidak
/// mengklaim slot unggah.
pub async fn plan_partner_result(
    pool: &PgPool,
    input: PartnerLabResult<'_>,
) -> Result<PlannedLabResult, ReceiveError> {
    let (target, mut conn, existing) = match input.target {
        ResultTarget::LabOrder(order_number) => {
            let reg = accepted(
                ordering::partner_lab_registration(pool, input.partner_id, order_number)
                    .await
                    .map_err(link_error)?,
            )?;
            let mut conn = pool
                .acquire()
                .await
                .map_err(|e| repo_error(repo::map_db(e)))?;
            let existing = repo::existing_result(&mut conn, reg.order_id, input.external_result_id)
                .await
                .map_err(repo_error)?;
            (OwnedTarget::LabOrder(reg.order_number), conn, existing)
        }
        ResultTarget::CorporateParticipant(participant_ref) => {
            let (t, _) = corporate_accepted(
                corporate::partner_result_target(pool, input.partner_id, participant_ref)
                    .await
                    .map_err(corporate_error)?,
            )?;
            let mut conn = pool
                .acquire()
                .await
                .map_err(|e| repo_error(repo::map_db(e)))?;
            let existing = repo::existing_corporate_result(
                &mut conn,
                t.corporate_order_id,
                t.corporate_participant_id,
                input.external_result_id,
            )
            .await
            .map_err(repo_error)?;
            (
                OwnedTarget::CorporateParticipant(participant_ref),
                conn,
                existing,
            )
        }
    };
    let plan = match existing {
        None => {
            if input.correction_reason.is_some() {
                return Err(ReceiveError::NotACorrection);
            }
            Plan::New
        }
        Some(found) => {
            let reason = input
                .correction_reason
                .ok_or(ReceiveError::CorrectionReasonRequired)?;
            let record = load_data_key(&mut conn, found.data_key_id)
                .await
                .map_err(crypto_error)?
                .ok_or(ReceiveError::Internal("data_key_missing"))?;
            // Wadah yang sudah dimusnahkan (retensi atau permintaan hapus) tidak menerima koreksi.
            if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
                return Err(ReceiveError::NotAccepting);
            }
            Plan::Correction {
                lab_result_id: found.id,
                latest_version: found.latest_version,
                record,
                reason: secret_bytes(reason.as_bytes().to_vec()),
            }
        }
    };
    drop(conn);
    let payload = input.tests.map(payload_json).transpose()?;
    Ok(PlannedLabResult {
        partner_id: input.partner_id,
        target,
        external_result_id: input.external_result_id.to_owned(),
        plan,
        payload,
    })
}

/// Langkah 1b (di luar transaksi, layanan kunci): DEK baru untuk wadah hasil baru, atau alasan koreksi dienkripsi DEK
/// wadah yang ada. Dipanggil setelah berkas tervalidasi (TD-1108: layanan kunci tidak dipanggil untuk slot yang tidak
/// dapat dipakai); galat di sini = pemanggil melepas berkas tervalidasi.
pub async fn seal_partner_result(
    keyring: &dyn DataKeyring,
    planned: PlannedLabResult,
) -> Result<PreparedLabResult, ReceiveError> {
    let version_id = new_id();
    let PlannedLabResult {
        partner_id,
        target,
        external_result_id,
        plan,
        payload,
    } = planned;
    match plan {
        Plan::New => {
            let lab_result_id = new_id();
            let (row, key) = keyring
                .create_data_key(Container::new(ContainerType::LabResult, lab_result_id))
                .await
                .map_err(crypto_error)?;
            let data_key_id = key.id();
            let payload_enc = seal_payload(&key, version_id, payload.as_ref())?;
            drop(key);
            Ok(PreparedLabResult {
                partner_id,
                target,
                external_result_id,
                lab_result_id,
                version_id,
                version: 1,
                data_key_id,
                new_key: Some(row),
                correction_reason_enc: None,
                payload_enc,
            })
        }
        Plan::Correction {
            lab_result_id,
            latest_version,
            record,
            reason,
        } => {
            let key = keyring
                .open_data_key(
                    &record,
                    Container::new(ContainerType::LabResult, lab_result_id),
                )
                .await
                .map_err(crypto_error)?;
            let enc = key
                .seal(
                    EncryptionContext::LAB_RESULT_VERSION_CORRECTION_REASON,
                    version_id,
                    reason.expose(),
                )
                .map_err(crypto_error)?;
            let payload_enc = seal_payload(&key, version_id, payload.as_ref())?;
            drop(key);
            let version = latest_version
                .checked_add(1)
                .ok_or(ReceiveError::Internal("version_overflow"))?;
            Ok(PreparedLabResult {
                partner_id,
                target,
                external_result_id,
                lab_result_id,
                version_id,
                version,
                data_key_id: record.id,
                new_key: None,
                correction_reason_enc: Some(enc),
                payload_enc,
            })
        }
    }
}

/// Nilai terstruktur dienkripsi DEK wadah dengan AAD = ID versi (`lab_result_version.payload_enc`, DD A10.8).
fn seal_payload(
    key: &DataKey,
    version_id: Uuid,
    payload: Option<&SecretBytes>,
) -> Result<Option<Vec<u8>>, ReceiveError> {
    payload
        .map(|plain| {
            key.seal(
                EncryptionContext::LAB_RESULT_VERSION_PAYLOAD,
                version_id,
                plain.expose(),
            )
        })
        .transpose()
        .map_err(crypto_error)
}

/// Bentuk serialisasi [`LabPayloadV1`](super::domain::LabPayloadV1) yang meminjam nilai (JSON identik, tanpa salinan `LabTest` yang tidak dinolkan).
#[derive(Serialize)]
struct LabPayloadRef<'a> {
    tests: &'a [LabTest],
}

/// Penghitung panjang keluaran serialisasi (tanpa menyimpan isi).
struct ByteCount(usize);

impl io::Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(buf.len())
            .ok_or_else(|| io::Error::other("length overflow"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// JSON [`LabPayloadV1`](super::domain::LabPayloadV1) nilai hasil sebagai [`SecretBytes`] (TD-1900, pola `DataKey::open`): panjang dihitung dulu
/// lalu ditulis ke buffer berkapasitas tepat, sehingga tidak ada realokasi yang meninggalkan salinan plaintext tanpa
/// dinolkan; buffer dibungkus sebelum galat diperiksa sehingga isi parsial pun dinolkan.
fn payload_json(tests: &[LabTest]) -> Result<SecretBytes, ReceiveError> {
    let payload = LabPayloadRef { tests };
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, &payload)
        .map_err(|_| ReceiveError::Internal("lab_result_payload"))?;
    let mut buf = Vec::with_capacity(count.0);
    let written = serde_json::to_writer(&mut buf, &payload);
    let buf = secret_bytes(buf);
    written.map_err(|_| ReceiveError::Internal("lab_result_payload"))?;
    if buf.expose().len() != count.0 {
        return Err(ReceiveError::Internal("lab_result_payload"));
    }
    Ok(buf)
}

fn code(v: &str) -> Result<Code, ReceiveError> {
    Code::new(v).map_err(|_| ReceiveError::Internal("audit_code"))
}

fn received_event(
    p: &PreparedLabResult,
    has_pdf: bool,
    care_recipient_id: Uuid,
    corporate_participant_id: Option<Uuid>,
    context: &AuditContext,
) -> Result<AuditEvent, ReceiveError> {
    let action = if p.version == 1 {
        RECEIVED_ACTION
    } else {
        CORRECTED_ACTION
    };
    let attached = Value::code("attached").map_err(|_| ReceiveError::Internal("audit_value"))?;
    let mut e = AuditEvent::new(
        EventCode::E06,
        code(action)?,
        Actor::partner_system(p.partner_id),
        ObjectRef::with_uuid(&LAB_RESULT_POLICY, p.lab_result_id).version(p.version),
    )
    .subject(Subject::care_recipient(care_recipient_id))
    .tenant(p.partner_id)
    .outcome(Outcome::success())
    .context(context);
    if let Some(participant) = corporate_participant_id {
        e = e.subject(Subject::corporate_participant(participant));
    }
    // Objek klinis: hanya nama field yang tercatat (nilai dibuang kebijakan objek, PRD §7.3).
    if has_pdf {
        e = e.change(FieldChange::new("pdf_file", None, Some(attached.clone())));
    }
    if p.payload_enc.is_some() {
        e = e.change(FieldChange::new("values", None, Some(attached.clone())));
    }
    if p.correction_reason_enc.is_some() {
        e = e.change(FieldChange::new("correction_reason", None, Some(attached)));
    }
    Ok(e)
}

/// Kunci wadah hasil menurut sasaran.
#[derive(Debug, Clone, Copy)]
enum OwnerKey {
    LabOrder(Uuid),
    Corporate {
        order_id: Uuid,
        participant_id: Uuid,
        client_id: Uuid,
    },
}

/// Pemilik hasil yang sudah diperiksa ulang di transaksi.
struct Owner {
    key: OwnerKey,
    /// Akun pemilik berkas dan penerima notifikasi; `None` = pemilik pesanan tanpa akun.
    account_id: Option<Uuid>,
    /// Subjek data hasil.
    care_recipient_id: Uuid,
    /// Subjek peserta korporat (hanya hasil peserta).
    corporate_participant_id: Option<Uuid>,
    /// Memberi tahu pemilik (hasil peserta korporat hanya bila sudah dirilis).
    notify: bool,
    recorded: RecordedTarget,
}

/// Langkah 2 di transaksi pemanggil. Mengembalikan jawaban untuk rekanan dan event E-06 yang wajib ditulis pemanggil
/// di transaksi yang sama. `upload` = PDF tervalidasi, `None` bila hasil hanya berisi nilai terstruktur. Galat apa pun
/// = pemanggil membatalkan transaksi dan membuang `upload`.
pub async fn record_partner_result_in_tx(
    conn: &mut PgConnection,
    prepared: &PreparedLabResult,
    upload: Option<&ValidatedUpload>,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<(RecordedLabResult, AuditEvent), ReceiveError> {
    let owner = match &prepared.target {
        OwnedTarget::LabOrder(order_number) => {
            let reg = accepted(
                ordering::lock_partner_lab_registration(
                    &mut *conn,
                    prepared.partner_id,
                    order_number,
                )
                .await
                .map_err(link_error)?,
            )?;
            let owner_account_id = profile::account_id_of_patient(&mut *conn, reg.patient_id)
                .await
                .map_err(|_| ReceiveError::Unavailable)?;
            Owner {
                key: OwnerKey::LabOrder(reg.order_id),
                account_id: owner_account_id,
                care_recipient_id: reg.care_recipient_id,
                corporate_participant_id: None,
                notify: true,
                recorded: RecordedTarget::LabOrder(reg.order_number),
            }
        }
        OwnedTarget::CorporateParticipant(participant_ref) => {
            let (t, linked) = corporate_accepted(
                corporate::lock_partner_result_target(
                    &mut *conn,
                    prepared.partner_id,
                    *participant_ref,
                )
                .await
                .map_err(corporate_error)?,
            )?;
            Owner {
                key: OwnerKey::Corporate {
                    order_id: t.corporate_order_id,
                    participant_id: t.corporate_participant_id,
                    client_id: t.corporate_client_id,
                },
                account_id: Some(linked.account_id),
                care_recipient_id: linked.care_recipient_id,
                corporate_participant_id: Some(t.corporate_participant_id),
                // Hasil yang ditahan (AC4) tidak memberi tahu siapa pun.
                notify: t.released,
                recorded: RecordedTarget::CorporateParticipant(*participant_ref),
            }
        }
    };
    // Rantai versi diperiksa ulang: pesan lain untuk hasil yang sama di antara langkah 1 dan 2 = sementara.
    let existing = match owner.key {
        OwnerKey::LabOrder(order_id) => {
            repo::existing_result(&mut *conn, order_id, &prepared.external_result_id).await
        }
        OwnerKey::Corporate {
            order_id,
            participant_id,
            ..
        } => {
            repo::existing_corporate_result(
                &mut *conn,
                order_id,
                participant_id,
                &prepared.external_result_id,
            )
            .await
        }
    }
    .map_err(repo_error)?;
    let consistent = match (&prepared.new_key, existing) {
        (Some(_), None) => true,
        (None, Some(e)) => {
            e.id == prepared.lab_result_id
                && e.data_key_id == prepared.data_key_id
                && e.latest_version.checked_add(1) == Some(prepared.version)
        }
        _ => false,
    };
    if !consistent {
        return Err(ReceiveError::Unavailable);
    }
    if let Some(row) = &prepared.new_key {
        insert_data_key(&mut *conn, row)
            .await
            .map_err(crypto_error)?;
        let target = match owner.key {
            OwnerKey::LabOrder(order_id) => NewResultTarget::LabOrder(order_id),
            OwnerKey::Corporate {
                order_id,
                participant_id,
                client_id,
            } => NewResultTarget::Corporate {
                order_id,
                participant_id,
                client_id,
            },
        };
        repo::insert_result(
            &mut *conn,
            &NewResult {
                id: prepared.lab_result_id,
                created_at: now,
                target,
                partner_id: prepared.partner_id,
                external_result_id: &prepared.external_result_id,
                data_key_id: prepared.data_key_id,
            },
        )
        .await
        .map_err(repo_error)?;
    }
    let owner_account_id = owner.account_id;
    let clock = FixedClock::new(now);
    // US-901 AC1 "PDF dan/atau nilai terstruktur" (CHECK ck_lab_result_version_content; pemanggil menjamin salah satu).
    if upload.is_none() && prepared.payload_enc.is_none() {
        return Err(ReceiveError::Internal("lab_result_empty"));
    }
    let pdf_file_id = match upload {
        None => None,
        Some(upload) => Some(
            platform::record_partner_stored_file(
                &mut *conn,
                &clock,
                upload,
                owner_account_id,
                Some(FileContainer {
                    container_type: ContainerType::LabResult,
                    container_id: prepared.lab_result_id,
                }),
            )
            .await
            .map_err(|e| match e {
                FileError::NotFound => ReceiveError::UploadSlotGone,
                _ => ReceiveError::Internal("stored_file"),
            })?,
        ),
    };
    repo::insert_version(
        &mut *conn,
        &NewVersion {
            id: prepared.version_id,
            created_at: now,
            lab_result_id: prepared.lab_result_id,
            version: prepared.version,
            pdf_file_id,
            payload_enc: prepared.payload_enc.as_deref(),
            correction_reason_enc: prepared.correction_reason_enc.as_deref(),
            payload_schema_version: PAYLOAD_SCHEMA_VERSION,
        },
    )
    .await
    .map_err(repo_error)?;
    // Pemilik pesanan tanpa akun (dihapus/dianonimkan) = tanpa notifikasi; hasil tetap tersimpan. Hasil peserta korporat
    // yang belum dirilis (AC4) = tanpa notifikasi.
    if let Some(account_id) = owner_account_id.filter(|_| owner.notify) {
        // Hasil peserta korporat yang dirilis saat diterima: penanda rilis dicatat supaya rilis ulang sesudah koreksi
        // kehadiran tidak memberi tahu lagi (TD-2701). Pemberitahuan penerimaan sendiri tidak berubah.
        if owner.corporate_participant_id.is_some() {
            release::mark_released(&mut *conn, prepared.lab_result_id, now)
                .await
                .map_err(repo_error)?;
        }
        let event = if prepared.version == 1 {
            NotificationEvent::LabResultAvailable
        } else {
            NotificationEvent::LabResultCorrected
        };
        notify_patient(
            &mut *conn,
            event,
            account_id,
            prepared.lab_result_id,
            &clock,
        )
        .await
        .map_err(|_| ReceiveError::Unavailable)?;
    }
    let event = received_event(
        prepared,
        pdf_file_id.is_some(),
        owner.care_recipient_id,
        owner.corporate_participant_id,
        context,
    )?;
    Ok((
        RecordedLabResult {
            target: owner.recorded,
            external_result_id: prepared.external_result_id.clone(),
            version: prepared.version,
        },
        event,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::lab_result::domain::LabPayloadV1;

    fn sample() -> Vec<LabTest> {
        vec![
            LabTest {
                code_system: Some("http://loinc.org".to_owned()),
                code: Some("718-7".to_owned()),
                display: "Hemoglobin".to_owned(),
                value: "13.5".to_owned(),
                unit: Some("g/dL".to_owned()),
                reference_range: Some("12.0-16.0".to_owned()),
            },
            LabTest {
                code_system: None,
                code: None,
                display: "Catatan \"uji\" é".to_owned(),
                value: "Negatif".to_owned(),
                unit: None,
                reference_range: None,
            },
        ]
    }

    // trace: TD-1900: JSON nilai hasil dari jalur peminjaman identik dengan serialisasi `LabPayloadV1` (skema 1 yang
    // dibaca `service::version_values`), dibungkus `SecretBytes` (tersamar, dinolkan saat dibuang) dan ditulis ke
    // buffer berkapasitas tepat (tanpa realokasi).
    #[test]
    fn lab_value_json_is_wrapped_and_written_without_reallocation() {
        let tests = sample();
        let plain = payload_json(&tests).unwrap();
        let expected = serde_json::to_vec(&LabPayloadV1 {
            tests: tests.clone(),
        })
        .unwrap();
        assert_eq!(plain.expose().as_slice(), expected.as_slice());
        assert_eq!(plain.expose().capacity(), plain.expose().len());
        assert_eq!(format!("{plain:?}"), "[REDACTED]");
        let back: LabPayloadV1 = serde_json::from_slice(plain.expose()).unwrap();
        assert_eq!(back.tests, tests);
    }

    // trace: TD-1900 negatif: rencana berisi nilai dan alasan koreksi tidak mencetak plaintext lewat `Debug`.
    #[test]
    fn planned_result_debug_does_not_print_plaintext() {
        let planned = PlannedLabResult {
            partner_id: Uuid::nil(),
            target: OwnedTarget::LabOrder("RS-UJI-1".to_owned()),
            external_result_id: "HSL-UJI".to_owned(),
            plan: Plan::New,
            payload: Some(payload_json(&sample()).unwrap()),
        };
        let shown = format!("{planned:?}");
        assert!(!shown.contains("13.5"), "{shown}");
        assert!(!shown.contains("Hemoglobin"), "{shown}");
        assert!(shown.contains("values: true"), "{shown}");
    }
}
