//! Penautan dan rilis hasil lab lengkap peserta pesanan korporat (US-1915; BR-143, ADR-028 butir 2-3, UP-87
//! `[USER] C21-P4`). Modul kritis T1 (isolasi tenant ADR-028, berkas klinis ADR-018). Modul ini hanya MEMBACA tabel
//! korporat; hasil lab sendiri milik modul `lab_result` (US-901/US-902), yang memanggil fungsi di sini lewat
//! `corporate::api`.
//!
//! **Pemilik hasil (AC1, AC2):** hanya akun pasien yang menerima undangan peserta itu (`corporate_invitation_response`
//! `accepted`, ADR-028 butir 2: penautan hanya oleh peserta yang sudah masuk, tanpa pencocokan email otomatis). Bila
//! lebih dari satu akun (atau satu akun dengan dua penerima layanan) tertaut ke peserta yang sama (TD-618), pemilik
//! dianggap TIDAK ADA (gagal-tertutup): hasil tidak diterima dan tidak dirilis ke siapa pun. HR, akun perusahaan, dan
//! admin Ruang Sehat tidak pernah menjadi pemilik (ADR-028 butir 3: hasil lengkap tanpa jalur baca HR/admin).
//!
//! **Rilis (AC4, UP-87):** hasil dirilis ke akun pemilik hanya bila kehadiran BERLAKU peserta (baris tanpa pengganti,
//! KEPUTUSAN-1792) berstatus `attended` DAN `identity_confirmed` (klinik pelaksana atau Layanan Pelanggan menyatakan
//! identitas peserta sudah dicocokkan di lokasi layanan). Diperiksa setiap kali dibaca: koreksi kehadiran menjadi Tidak
//! hadir atau tanpa konfirmasi identitas menahan kembali hasil pada permintaan berikutnya. Cara pencocokan = centang
//! eksplisit `identity_confirmed` oleh klinik atau CS (`[USER]` PT-66, 2026-12-28).
//!
//! **Identitas akun tertaut cocok dengan peserta (temuan keamanan P-1):** centang klinik hanya membuktikan bahwa ORANG
//! yang hadir adalah peserta di snapshot; penautan sendiri hanya bersyarat email akun sama dengan email snapshot, dan
//! email itu diisi atau diimpor HR. Tanpa syarat tambahan, HR dapat memasang emailnya sendiri untuk karyawan A, menerima
//! undangan dengan akun pasiennya, lalu menerima hasil lengkap A sesudah A hadir (melanggar ADR-028 butir 3). Karena itu
//! hasil juga hanya dirilis bila penerima layanan pemilik akun tertaut berstatus identitas "Disetujui" (US-201) DAN
//! nama lengkap (dinormalkan: huruf kecil, tanda baca menjadi spasi, spasi dirapatkan; [`names_match`]) serta tanggal
//! lahirnya sama dengan baris snapshot peserta ([`identity_match`]). Belum diverifikasi, menunggu, ditolak, atau tidak
//! cocok = hasil DITAHAN untuk akun itu (`404` seragam seperti hasil yang belum dirilis) dan Layanan Pelanggan
//! menindaklanjuti. Dihitung ulang setiap pembacaan, sama dengan syarat kehadiran (KEPUTUSAN-3823): perubahan nama atau
//! tanggal lahir yang mengembalikan identitas ke "Menunggu verifikasi" (US-105 AC3) menahan hasil sampai disetujui lagi.
//! Nama dan tanggal lahir terverifikasi = nilai YANG DIAJUKAN dan disetujui Verifikator (salinan beku per permintaan
//! verifikasi, `profile::api::verified_identities`), bukan data profil saat ini (review DBA k33 BLOKIR-1, review
//! keamanan B-2). Baris snapshot yang dihapus tetap dicocokkan dengan nilainya; baris yang DIANONIMKAN mengikuti aturan
//! penanda rilis di bawah.
//!
//! **Swafoto memegang KTP (KEPUTUSAN-4007, `[USER]`):** akun pasien yang terhubung ke perusahaan wajib verifikasi
//! identitas dengan swafoto memegang KTP. "Disetujui" untuk gerbang di modul ini berarti pengajuan yang disetujui juga
//! memuat swafoto yang dilihat Verifikator (`VerifiedIdentity::selfie_verified`); tanpa swafoto = `NotVerified`
//! (hasil ditahan, persetujuan berbagi gagal `identity_not_verified`), termasuk identitas yang disetujui sebelum
//! swafoto diwajibkan (gagal-tertutup; akun mengajukan ulang dengan swafoto). Layanan lain (US-107) tidak terdampak.
//!
//! **Peserta dihapus atau dianonimkan dari pesanan (KEPUTUSAN-3106; KEPUTUSAN-3963, TD-2704):**
//! hasil yang sudah dirilis TETAP tampil di akun pasien tertaut; yang dicabut hanya kaitan perusahaan dan akses HR
//! (ringkasan HR menutup peserta itu di `result_summary.rs`; HR tidak pernah punya jalur baca hasil lengkap). Tidak ada
//! yang memusnahkan DEK wadah `lab_result` karena penghapusan peserta. Pembacaan pasien ([`participant_result_access`],
//! [`released_participants_of_account`]):
//! - baris snapshot DIHAPUS (`deleted_at`, nama dan tanggal lahir utuh): syarat rilis sama dengan peserta aktif
//!   (kehadiran + identitas cocok);
//! - baris snapshot DIANONIMKAN (`anonymized_at`; pekerja privasi TD-1840 menimpa nama dan tanggal lahir, jadi
//!   pencocokan identitas tidak lagi bermakna): dirilis = kehadiran berlaku Hadir + identitas dikonfirmasi DAN hasil itu
//!   sudah punya penanda rilis `lab_result_release_notice` (ditulis hanya saat syarat rilis lengkap, termasuk identitas
//!   cocok, terpenuhi: penerimaan yang langsung dirilis atau pemberitahuan rilis TD-2701). Modul ini menandai baris
//!   seperti itu dengan `release_marker_required`; pemeriksaan penanda per hasil dilakukan modul `lab_result` (pemilik
//!   tabel penanda) (review DBA k33 BLOKIR-2). Hasil yang tampil hanya karena identitas disetujui SESUDAH kehadiran
//!   dicatat belum punya penanda (belum ada pemicu pemberitahuan saat persetujuan identitas), sehingga DITAHAN begitu
//!   peserta dianonimkan (gagal-tertutup, TD-2874).
//!
//! Penerimaan dari rekanan ([`partner_result_target`], [`lock_partner_result_target`]) tetap menolak peserta yang dihapus
//! atau dianonimkan (hasil baru maupun koreksi), dan kehadirannya tidak dapat dicatat lagi (`attendance.rs`), jadi hasil
//! yang masih DITAHAN saat peserta dihapus tetap ditahan (KEPUTUSAN-3964).
//!
//! **Peserta belum tertaut (AC3, `[USER]` PT-71, 2026-12-28):** hasil dari rekanan DITOLAK (`409` `3225`, tanpa efek;
//! data tetap di sistem klinik), tidak disimpan untuk orang tanpa akun.

use super::service::db_error;
use crate::modules::corporate::error::CorporateError;
use crate::modules::profile::api::{self as profile, VerifiedIdentity};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use time::Date;

/// Galat pembacaan penautan dan rilis hasil peserta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticipantResultError {
    /// Database tidak tersedia (dicoba ulang).
    Unavailable,
    /// Data rusak (galat program); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl From<CorporateError> for ParticipantResultError {
    fn from(e: CorporateError) -> Self {
        match e {
            CorporateError::Internal(w) => Self::Internal(w),
            _ => Self::Unavailable,
        }
    }
}

/// Akun pasien yang tertaut ke peserta dan penerima layanan pemilik akun itu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkedParticipantAccount {
    /// Akun pasien penerima undangan.
    pub account_id: Uuid,
    /// Penerima layanan pemilik akun yang dirujuk penautan.
    pub care_recipient_id: Uuid,
}

/// Peserta pesanan yang dirujuk rekanan dengan `participant_ref` untuk penerimaan hasil (US-1915 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartnerResultTarget {
    /// Pesanan korporat.
    pub corporate_order_id: Uuid,
    /// Peserta perusahaan.
    pub corporate_participant_id: Uuid,
    /// Perusahaan pemilik pesanan (tenant).
    pub corporate_client_id: Uuid,
    /// Pesanan Terjadwal atau Selesai (hanya itu yang menerima hasil).
    pub accepting: bool,
    /// Tepat satu akun pasien tertaut; `None` = belum tertaut atau tertaut ganda (PT-71, TD-618).
    pub linked: Option<LinkedParticipantAccount>,
    /// Hasil langsung terlihat oleh akun tertaut (kehadiran berlaku Hadir dengan konfirmasi identitas, dan identitas
    /// terverifikasi akun tertaut cocok dengan snapshot peserta, temuan P-1).
    pub released: bool,
}

/// Akses satu peserta untuk pembacaan hasil oleh akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParticipantResultAccess {
    /// Tepat satu akun pasien tertaut; `None` = belum tertaut atau tertaut ganda.
    pub owner: Option<LinkedParticipantAccount>,
    /// Kehadiran berlaku Hadir dengan konfirmasi identitas, dan identitas terverifikasi akun tertaut cocok dengan
    /// snapshot peserta (temuan P-1); untuk baris snapshot yang dianonimkan, pencocokan identitas diganti syarat penanda
    /// rilis per hasil ([`Self::release_marker_required`]).
    pub released: bool,
    /// Baris snapshot dianonimkan: hasil hanya boleh tampil bila `released` DAN hasil itu sudah punya penanda rilis
    /// `lab_result_release_notice` (diperiksa pemanggil di modul `lab_result`; review DBA k33 BLOKIR-2, KEPUTUSAN-3963).
    /// Pemanggil yang menulis penanda tidak boleh menulisnya untuk baris seperti ini.
    pub release_marker_required: bool,
}

/// Hasil pencocokan identitas akun tertaut dengan baris snapshot peserta (temuan P-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum IdentityMatch {
    /// Identitas "Disetujui" dengan swafoto memegang KTP (KEPUTUSAN-4007) dan nama + tanggal lahir sama dengan snapshot.
    Matched,
    /// Identitas belum "Disetujui" (belum diunggah, menunggu, ditolak), penerima layanan tidak aktif, atau identitas
    /// "Disetujui" dengan nama + tanggal lahir cocok tetapi pengajuannya tanpa swafoto memegang KTP (KEPUTUSAN-4007).
    NotVerified,
    /// Identitas "Disetujui" tetapi nama atau tanggal lahir berbeda dari snapshot.
    Mismatch,
}

/// Nama dinormalkan untuk pencocokan: huruf kecil, setiap karakter bukan huruf/angka menjadi pemisah, spasi dirapatkan.
/// Aturan nama profil dan peserta sama-sama hanya mengizinkan huruf, spasi, titik, koma, apostrof, dan tanda hubung,
/// jadi perbedaan yang diabaikan hanya kapitalisasi, spasi, dan tanda baca itu.
fn normalized_name(name: &str) -> String {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Dua nama lengkap sama menurut [`normalized_name`]. Nama kosong sesudah dinormalkan tidak pernah cocok.
pub(in crate::modules::corporate) fn names_match(a: &str, b: &str) -> bool {
    let a = normalized_name(a);
    !a.is_empty() && a == normalized_name(b)
}

/// Keputusan murni: identitas terverifikasi (bila ada) dibanding nama dan tanggal lahir snapshot (bila ada). Snapshot
/// tidak ditemukan = tidak ada yang dapat dicocokkan = `NotVerified` (gagal-tertutup). Cocok tetapi pengajuan yang
/// disetujui tanpa swafoto memegang KTP = `NotVerified` (KEPUTUSAN-4007, gagal-tertutup; termasuk identitas yang
/// disetujui sebelum swafoto diwajibkan). Tidak cocok tetap `Mismatch` walau tanpa swafoto, supaya penolakan awal
/// penerimaan undangan (`invitation/patient.rs`) tidak melemah.
fn decide_identity(
    verified: Option<&VerifiedIdentity>,
    snapshot: Option<(&str, Date)>,
) -> IdentityMatch {
    match (verified, snapshot) {
        (None, _) | (Some(_), None) => IdentityMatch::NotVerified,
        (Some(v), Some((name, birth_date)))
            if v.birth_date == birth_date && names_match(&v.full_name, name) =>
        {
            if v.selfie_verified {
                IdentityMatch::Matched
            } else {
                IdentityMatch::NotVerified
            }
        }
        (Some(_), Some(_)) => IdentityMatch::Mismatch,
    }
}

struct SnapshotIdentityRow {
    full_name: String,
    birth_date: Date,
}

/// Pencocokan identitas penerima layanan `care_recipient_id` (pemilik akun tertaut atau calon tertaut) dengan baris
/// snapshot peserta `participant_id` pesanan `order_id` milik `client_id` (temuan P-1). Baris snapshot dibaca walau
/// sudah dihapus atau ditandai anonim (hasil yang sudah dirilis tetap milik akun tertaut, KEPUTUSAN-3963). Tidak menulis
/// apa pun; nilai nama dan tanggal lahir tidak pernah dicatat ke log.
pub(in crate::modules::corporate) async fn identity_match(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
    care_recipient_id: Uuid,
) -> Result<IdentityMatch, ParticipantResultError> {
    let verified = profile::verified_identities(&mut *conn, &[care_recipient_id])
        .await
        .map_err(|_| ParticipantResultError::Unavailable)?;
    let Some(verified) = verified.get(&care_recipient_id) else {
        return Ok(IdentityMatch::NotVerified);
    };
    let snapshot = sqlx::query_as!(
        SnapshotIdentityRow,
        r#"SELECT p.full_name, p.birth_date
           FROM app.corporate_order_participant p
           WHERE p.corporate_order_id = $1 AND p.corporate_participant_id = $2 AND p.corporate_client_id = $3"#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(decide_identity(
        Some(verified),
        snapshot
            .as_ref()
            .map(|s| (s.full_name.as_str(), s.birth_date)),
    ))
}

/// Akun tertaut `owner` (bila ada) lolos pencocokan identitas untuk peserta itu.
async fn owner_identity_matched(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
    owner: Option<LinkedParticipantAccount>,
) -> Result<bool, ParticipantResultError> {
    let Some(owner) = owner else {
        return Ok(false);
    };
    let m = identity_match(
        conn,
        client_id,
        order_id,
        participant_id,
        owner.care_recipient_id,
    )
    .await?;
    Ok(m == IdentityMatch::Matched)
}

/// Gerbang persetujuan berbagi untuk penautan pemanggil (US-1913, TD-2872): hasil pencocokan identitas penerima layanan
/// `care_recipient_id` dengan snapshot ([`identity_match`]) dan apakah persetujuan dari penautan itu DIHORMATI HR saat
/// ini (penautan tunggal = penautan pemanggil DAN `Matched` DAN baris snapshot peserta masih terdaftar, yaitu
/// `deleted_at` dan `anonymized_at` kosong; syarat yang sama dengan `result_summary::shared_rows`, yang memakai
/// [`identity_matched_owners`] dan menyaring snapshot terhapus atau dianonimkan, KEPUTUSAN-3106). Gagal-tertutup: baris
/// snapshot tidak ada = tidak dihormati. Hanya baca; dihitung ulang setiap pemanggilan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) struct ConsentGate {
    /// Pencocokan identitas penautan pemanggil.
    pub(in crate::modules::corporate) identity: IdentityMatch,
    /// Persetujuan dari penautan pemanggil akan dihormati pembacaan HR (`result_summary::shared_rows`).
    pub(in crate::modules::corporate) honoured: bool,
}

/// Lihat [`ConsentGate`]. Empat kueri tetap (identitas terverifikasi dan snapshot, penautan, penanda terdaftar).
pub(in crate::modules::corporate) async fn consent_gate(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
    care_recipient_id: Uuid,
) -> Result<ConsentGate, ParticipantResultError> {
    let identity = identity_match(
        &mut *conn,
        client_id,
        order_id,
        participant_id,
        care_recipient_id,
    )
    .await?;
    let owner = unique_link(&mut *conn, client_id, order_id, participant_id).await?;
    let registered = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.corporate_order_participant p
             WHERE p.corporate_order_id = $1 AND p.corporate_participant_id = $2 AND p.corporate_client_id = $3
               AND p.deleted_at IS NULL AND p.anonymized_at IS NULL) AS "registered!""#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(ConsentGate {
        identity,
        honoured: registered
            && identity == IdentityMatch::Matched
            && owner.is_some_and(|o| o.care_recipient_id == care_recipient_id),
    })
}

struct ParticipantLinkRow {
    corporate_participant_id: Uuid,
    account_id: Uuid,
    care_recipient_id: Option<Uuid>,
}

struct ParticipantSnapshotRow {
    corporate_participant_id: Uuid,
    full_name: String,
    birth_date: Date,
}

/// Akun tertaut TUNGGAL setiap peserta di `participants` pesanan `order_id` yang identitas terverifikasinya cocok dengan
/// snapshot peserta ([`identity_match`] = `Matched`); peserta yang belum tertaut, tertaut ganda, belum terverifikasi,
/// atau tidak cocok TIDAK ADA di peta. Gerbang yang sama dengan rilis hasil lengkap, dipakai pembacaan ringkasan HR atas
/// persetujuan berbagi (AB-87, `result_summary::shared_rows`; temuan keamanan B-1). Semantik sama persis dengan
/// pemeriksaan satu peserta ([`unique_link`] dan [`identity_match`]: [`unique_of`] dan [`decide_identity`] yang sama;
/// baris snapshot dibaca walau dihapus atau dianonimkan, penyaringan itu tugas pemanggil), tetapi dengan jumlah kueri tetap per panggilan: penautan, identitas terverifikasi
/// (`profile::api::verified_identities`), dan snapshot, masing-masing satu kueri berapa pun jumlah pesertanya. Hanya
/// baca; nama dan tanggal lahir tidak keluar fungsi ini dan tidak pernah dicatat ke log.
pub(in crate::modules::corporate) async fn identity_matched_owners(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participants: &[Uuid],
) -> Result<HashMap<Uuid, LinkedParticipantAccount>, ParticipantResultError> {
    if participants.is_empty() {
        return Ok(HashMap::new());
    }
    let links = sqlx::query_as!(
        ParticipantLinkRow,
        r#"SELECT DISTINCT i.corporate_participant_id, r.account_id, r.care_recipient_id
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_participant_id = ANY($2) AND i.corporate_client_id = $3
             AND r.decision = 'accepted'"#,
        order_id,
        participants,
        client_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    let mut grouped: HashMap<Uuid, Vec<LinkRow>> = HashMap::new();
    for l in links {
        grouped
            .entry(l.corporate_participant_id)
            .or_default()
            .push(LinkRow {
                account_id: l.account_id,
                care_recipient_id: l.care_recipient_id,
            });
    }
    let owners: HashMap<Uuid, LinkedParticipantAccount> = grouped
        .into_iter()
        .filter_map(|(participant, rows)| unique_of(&rows).map(|o| (participant, o)))
        .collect();
    if owners.is_empty() {
        return Ok(HashMap::new());
    }
    let mut recipients: Vec<Uuid> = owners.values().map(|o| o.care_recipient_id).collect();
    recipients.sort_unstable();
    recipients.dedup();
    let verified = profile::verified_identities(&mut *conn, &recipients)
        .await
        .map_err(|_| ParticipantResultError::Unavailable)?;
    let linked: Vec<Uuid> = owners.keys().copied().collect();
    let snapshots: HashMap<Uuid, (String, Date)> = sqlx::query_as!(
        ParticipantSnapshotRow,
        r#"SELECT p.corporate_participant_id, p.full_name, p.birth_date
           FROM app.corporate_order_participant p
           WHERE p.corporate_order_id = $1 AND p.corporate_participant_id = ANY($2) AND p.corporate_client_id = $3"#,
        order_id,
        linked.as_slice(),
        client_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?
    .into_iter()
    .map(|r| (r.corporate_participant_id, (r.full_name, r.birth_date)))
    .collect();
    Ok(owners
        .into_iter()
        .filter(|(participant, owner)| {
            decide_identity(
                verified.get(&owner.care_recipient_id),
                snapshots
                    .get(participant)
                    .map(|(name, birth)| (name.as_str(), *birth)),
            ) == IdentityMatch::Matched
        })
        .collect())
}

/// Peserta yang hasilnya dirilis ke satu akun pasien, beserta label tampilan pesanannya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasedParticipant {
    pub corporate_order_id: Uuid,
    pub corporate_participant_id: Uuid,
    /// Penerima layanan pemilik akun yang dirujuk penautan.
    pub care_recipient_id: Uuid,
    /// Nomor pesanan korporat (`PK-...`); `None` untuk pesanan lama tanpa nomor.
    pub order_number: Option<String>,
    /// Nama perusahaan pemesan.
    pub company_name: String,
    /// Nama layanan/paket terkunci saat konfirmasi.
    pub service_name: Option<String>,
    /// Baris snapshot dianonimkan: hanya hasil yang sudah punya penanda rilis yang boleh tampil (lihat
    /// [`ParticipantResultAccess::release_marker_required`]).
    pub release_marker_required: bool,
}

struct TargetRow {
    corporate_order_id: Uuid,
    corporate_participant_id: Uuid,
    corporate_client_id: Uuid,
    status: String,
}

struct LinkRow {
    account_id: Uuid,
    care_recipient_id: Option<Uuid>,
}

/// Penautan `accepted` peserta `participant_id` pesanan `order_id`: tepat satu pasangan (akun, penerima layanan) atau
/// `None` (tidak ada / ganda).
async fn unique_link(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Option<LinkedParticipantAccount>, ParticipantResultError> {
    let rows = sqlx::query_as!(
        LinkRow,
        r#"SELECT DISTINCT r.account_id, r.care_recipient_id
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_participant_id = $2 AND i.corporate_client_id = $3
             AND r.decision = 'accepted'"#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(unique_of(&rows))
}

/// Keputusan murni penautan tunggal: tepat satu pasangan (akun, penerima layanan) berbeda dengan penerima layanan
/// terisi; nol atau lebih dari satu = `None` (gagal-tertutup, TD-618). Dipakai versi satu peserta dan versi batch.
fn unique_of(rows: &[LinkRow]) -> Option<LinkedParticipantAccount> {
    match rows {
        [only] => only
            .care_recipient_id
            .map(|care_recipient_id| LinkedParticipantAccount {
                account_id: only.account_id,
                care_recipient_id,
            }),
        _ => None,
    }
}

/// Kehadiran berlaku peserta = Hadir dengan konfirmasi identitas (UP-87).
async fn identity_confirmed_attendance(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<bool, ParticipantResultError> {
    let confirmed = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.corporate_order_attendance a
              WHERE a.corporate_order_id = $1 AND a.corporate_participant_id = $2 AND a.corporate_client_id = $3
                AND a.status = 'attended' AND a.identity_confirmed
                AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance n
                                 WHERE n.previous_id = a.id AND n.corporate_order_id = a.corporate_order_id
                                   AND n.corporate_participant_id = a.corporate_participant_id)
           ) AS "confirmed!""#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(confirmed)
}

async fn target_of(
    conn: &mut PgConnection,
    row: TargetRow,
) -> Result<PartnerResultTarget, ParticipantResultError> {
    let linked = unique_link(
        &mut *conn,
        row.corporate_client_id,
        row.corporate_order_id,
        row.corporate_participant_id,
    )
    .await?;
    let confirmed = identity_confirmed_attendance(
        &mut *conn,
        row.corporate_client_id,
        row.corporate_order_id,
        row.corporate_participant_id,
    )
    .await?;
    // Hasil yang ditahan karena identitas akun tidak cocok tetap DISIMPAN untuk akun tertaut (tanpa pemberitahuan dan
    // tanpa penanda rilis); rilis menunggu identitas disetujui dan cocok (temuan P-1).
    let released = confirmed
        && owner_identity_matched(
            &mut *conn,
            row.corporate_client_id,
            row.corporate_order_id,
            row.corporate_participant_id,
            linked,
        )
        .await?;
    Ok(PartnerResultTarget {
        corporate_order_id: row.corporate_order_id,
        corporate_participant_id: row.corporate_participant_id,
        corporate_client_id: row.corporate_client_id,
        accepting: matches!(row.status.as_str(), "scheduled" | "completed"),
        linked,
        released,
    })
}

/// Peserta `participant_ref` (ID baris snapshot yang dikirim di `order_scheduled`, US-1917) pada pesanan yang rekanan
/// pelaksananya `partner_id`, tanpa kunci (langkah rencana di luar transaksi). Tidak ada, pesanan rekanan lain, atau
/// baris snapshot dihapus/dianonimkan = `None` (jawaban sama, ADR-014 butir 3).
pub async fn partner_result_target(
    pool: &PgPool,
    partner_id: Uuid,
    participant_ref: Uuid,
) -> Result<Option<PartnerResultTarget>, ParticipantResultError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    let row = sqlx::query_as!(
        TargetRow,
        r#"SELECT p.corporate_order_id, p.corporate_participant_id, p.corporate_client_id, st.status
           FROM app.corporate_order_participant p
           JOIN app.corporate_order o ON o.id = p.corporate_order_id AND o.corporate_client_id = p.corporate_client_id
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = o.id AND st.corporate_client_id = o.corporate_client_id
           WHERE p.id = $1 AND o.partner_id = $2 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL"#,
        participant_ref,
        partner_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    match row {
        None => Ok(None),
        Some(row) => target_of(&mut conn, row).await.map(Some),
    }
}

/// Seperti [`partner_result_target`] di transaksi pemanggil, dengan proyeksi status pesanan dikunci `FOR SHARE`:
/// pencatat kehadiran mengunci baris yang sama `FOR UPDATE` (`attendance::lock_order_gate`), jadi koreksi kehadiran
/// bersamaan tidak menyelip di antara pemeriksaan rilis dan penulisan hasil.
pub async fn lock_partner_result_target(
    conn: &mut PgConnection,
    partner_id: Uuid,
    participant_ref: Uuid,
) -> Result<Option<PartnerResultTarget>, ParticipantResultError> {
    let row = sqlx::query_as!(
        TargetRow,
        r#"SELECT p.corporate_order_id, p.corporate_participant_id, p.corporate_client_id, st.status
           FROM app.corporate_order_participant p
           JOIN app.corporate_order o ON o.id = p.corporate_order_id AND o.corporate_client_id = p.corporate_client_id
           JOIN app.corporate_order_state st
             ON st.corporate_order_id = o.id AND st.corporate_client_id = o.corporate_client_id
           WHERE p.id = $1 AND o.partner_id = $2 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL
           FOR SHARE OF st"#,
        participant_ref,
        partner_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    match row {
        None => Ok(None),
        Some(row) => target_of(conn, row).await.map(Some),
    }
}

/// Pemilik dan status rilis hasil peserta `participant_id` pesanan `order_id` milik `client_id` (pembacaan pasien,
/// US-1915 AC1-AC2, AC4). Baris snapshot yang dihapus atau dianonimkan tetap mengikuti syarat kehadiran yang sama:
/// hasil yang sudah dirilis tetap milik akun tertaut (KEPUTUSAN-3963).
pub async fn participant_result_access(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<ParticipantResultAccess, ParticipantResultError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    participant_result_access_in_tx(&mut conn, client_id, order_id, participant_id).await
}

/// Seperti [`participant_result_access`] di koneksi/transaksi pemanggil, sehingga kehadiran yang baru ditulis di
/// transaksi itu ikut terlihat (TD-2701: pemberitahuan saat hasil yang ditahan dirilis). Tanpa kunci; pemanggil
/// pencatat kehadiran sudah mengunci proyeksi status pesanan `FOR UPDATE`.
pub async fn participant_result_access_in_tx(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<ParticipantResultAccess, ParticipantResultError> {
    let owner = unique_link(&mut *conn, client_id, order_id, participant_id).await?;
    let confirmed =
        identity_confirmed_attendance(&mut *conn, client_id, order_id, participant_id).await?;
    let anonymized = snapshot_anonymized(&mut *conn, client_id, order_id, participant_id).await?;
    // Baris dianonimkan: nama/tanggal lahir sudah ditimpa, jadi pencocokan identitas diganti penanda rilis per hasil
    // yang diperiksa pemanggil (BLOKIR-2).
    let released = confirmed
        && owner.is_some()
        && (anonymized
            || owner_identity_matched(&mut *conn, client_id, order_id, participant_id, owner)
                .await?);
    Ok(ParticipantResultAccess {
        owner,
        released,
        release_marker_required: anonymized,
    })
}

/// Baris snapshot peserta sudah dianonimkan (`anonymized_at`). Baris tidak ditemukan = `false` (tidak ada yang dirilis:
/// tanpa snapshot pencocokan identitas gagal).
async fn snapshot_anonymized(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<bool, ParticipantResultError> {
    let anonymized = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.corporate_order_participant p
              WHERE p.corporate_order_id = $1 AND p.corporate_participant_id = $2 AND p.corporate_client_id = $3
                AND p.anonymized_at IS NOT NULL
           ) AS "anonymized!""#,
        order_id,
        participant_id,
        client_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    Ok(anonymized)
}

/// Semua peserta yang hasilnya dirilis ke akun pasien `account_id` (US-1915 AC1, AC4): tertaut hanya ke akun ini
/// (penautan ganda dikecualikan), kehadiran berlaku Hadir dengan konfirmasi identitas, termasuk peserta yang baris
/// snapshotnya sudah dihapus atau dianonimkan (KEPUTUSAN-3963), dan identitas terverifikasi penerima
/// layanan tertaut cocok dengan snapshot peserta (temuan P-1). Baris dianonimkan tidak dicocokkan identitasnya dan
/// ditandai `release_marker_required` (pemanggil hanya menampilkan hasil berpenanda rilis, BLOKIR-2). Urutan stabil
/// (pesanan, peserta).
pub async fn released_participants_of_account(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<ReleasedParticipant>, ParticipantResultError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    let rows = sqlx::query_as!(
        ReleasedCandidateRow,
        r#"SELECT DISTINCT p.corporate_order_id, p.corporate_participant_id,
                  r.care_recipient_id AS "care_recipient_id!", n.order_number AS "order_number?",
                  c.legal_name AS company_name, l.service_name AS "service_name?",
                  p.full_name, p.birth_date, (p.anonymized_at IS NOT NULL) AS "anonymized!"
           FROM app.corporate_invitation_response r
           JOIN app.corporate_invitation i
             ON i.id = r.corporate_invitation_id AND i.corporate_client_id = r.corporate_client_id
           JOIN app.corporate_order_participant p
             ON p.corporate_order_id = i.corporate_order_id AND p.corporate_participant_id = i.corporate_participant_id
            AND p.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_client c ON c.id = p.corporate_client_id
           JOIN app.corporate_order_attendance a
             ON a.corporate_order_id = p.corporate_order_id AND a.corporate_participant_id = p.corporate_participant_id
            AND a.corporate_client_id = p.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = p.corporate_order_id
           LEFT JOIN app.corporate_order_number n ON n.corporate_order_id = p.corporate_order_id
           WHERE r.account_id = $1 AND r.decision = 'accepted' AND r.care_recipient_id IS NOT NULL
             AND a.status = 'attended' AND a.identity_confirmed
             AND NOT EXISTS (SELECT 1 FROM app.corporate_order_attendance x
                              WHERE x.previous_id = a.id AND x.corporate_order_id = a.corporate_order_id
                                AND x.corporate_participant_id = a.corporate_participant_id)
             AND NOT EXISTS (SELECT 1 FROM app.corporate_invitation_response r2
                               JOIN app.corporate_invitation i2
                                 ON i2.id = r2.corporate_invitation_id AND i2.corporate_client_id = r2.corporate_client_id
                              WHERE i2.corporate_order_id = p.corporate_order_id
                                AND i2.corporate_participant_id = p.corporate_participant_id
                                AND r2.decision = 'accepted'
                                AND (r2.account_id <> r.account_id
                                     OR r2.care_recipient_id IS DISTINCT FROM r.care_recipient_id))
           ORDER BY p.corporate_order_id, p.corporate_participant_id"#,
        account_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| ParticipantResultError::from(db_error(e)))?;
    let mut recipients: Vec<Uuid> = rows.iter().map(|r| r.care_recipient_id).collect();
    recipients.sort_unstable();
    recipients.dedup();
    let verified = profile::verified_identities(&mut conn, &recipients)
        .await
        .map_err(|_| ParticipantResultError::Unavailable)?;
    Ok(rows
        .into_iter()
        .filter(|r| {
            r.anonymized
                || decide_identity(
                    verified.get(&r.care_recipient_id),
                    Some((r.full_name.as_str(), r.birth_date)),
                ) == IdentityMatch::Matched
        })
        .map(|r| ReleasedParticipant {
            corporate_order_id: r.corporate_order_id,
            corporate_participant_id: r.corporate_participant_id,
            care_recipient_id: r.care_recipient_id,
            order_number: r.order_number,
            company_name: r.company_name,
            service_name: r.service_name,
            release_marker_required: r.anonymized,
        })
        .collect())
}

/// Calon peserta dirilis beserta nama dan tanggal lahir snapshot untuk pencocokan identitas (tidak keluar modul).
struct ReleasedCandidateRow {
    corporate_order_id: Uuid,
    corporate_participant_id: Uuid,
    care_recipient_id: Uuid,
    order_number: Option<String>,
    company_name: String,
    service_name: Option<String>,
    full_name: String,
    birth_date: Date,
    anonymized: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verified(name: &str, birth: Date) -> VerifiedIdentity {
        VerifiedIdentity {
            full_name: name.to_owned(),
            birth_date: birth,
            selfie_verified: true,
        }
    }

    fn date(y: i32, m: u8, d: u8) -> Date {
        Date::from_calendar_date(
            y,
            time::Month::try_from(m).unwrap_or(time::Month::January),
            d,
        )
        .unwrap_or(Date::MIN)
    }

    // trace: TD-2871, TD-618 (penautan ganda gagal-tertutup), KEPUTUSAN-4001 (tepat satu akun tertaut)
    #[test]
    fn only_exactly_one_distinct_link_with_a_care_recipient_is_an_owner() {
        let (a, b, cr) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let row = |account_id, care_recipient_id| LinkRow {
            account_id,
            care_recipient_id,
        };
        assert_eq!(
            unique_of(&[row(a, Some(cr))]),
            Some(LinkedParticipantAccount {
                account_id: a,
                care_recipient_id: cr
            })
        );
        assert_eq!(unique_of(&[]), None);
        assert_eq!(unique_of(&[row(a, None)]), None);
        assert_eq!(unique_of(&[row(a, Some(cr)), row(b, Some(cr))]), None);
        assert_eq!(unique_of(&[row(a, Some(cr)), row(a, Some(b))]), None);
    }

    // trace: temuan keamanan P-1 (rilis hasil hanya ke akun yang identitas terverifikasinya cocok dengan snapshot),
    // ADR-028 butir 3, US-1915 AC4, US-201
    #[test]
    fn names_match_ignores_case_spacing_and_punctuation_only() {
        assert!(names_match("Siti Aminah", "siti  aminah"));
        assert!(names_match("Siti-Aminah", "SITI AMINAH"));
        assert!(names_match("Muh. Ali, S.T.", "muh ali s t"));
        assert!(names_match(" Dewi ", "dewi"));
        assert!(!names_match("Siti Aminah", "Siti Amina"));
        assert!(!names_match("Siti Aminah", "Aminah Siti"));
        assert!(!names_match("Siti Aminah", "Siti"));
        assert!(!names_match("...", "..."));
        assert!(!names_match("", ""));
    }

    // trace: temuan keamanan P-1; ADR-028 butir 3 (HR tidak pernah membaca hasil lengkap)
    #[test]
    fn identity_matches_only_verified_owner_with_same_name_and_birth_date() {
        let birth = date(1990, 4, 12);
        let ok = verified("Dewi Lestari", birth);
        assert_eq!(
            decide_identity(Some(&ok), Some(("dewi lestari", birth))),
            IdentityMatch::Matched
        );
        assert_eq!(
            decide_identity(None, Some(("Dewi Lestari", birth))),
            IdentityMatch::NotVerified
        );
        // Akun HR terverifikasi atas namanya sendiri: email boleh sama, identitas tidak.
        let hr = verified("Rina Personalia", date(1985, 1, 2));
        assert_eq!(
            decide_identity(Some(&hr), Some(("Dewi Lestari", birth))),
            IdentityMatch::Mismatch
        );
        assert_eq!(
            decide_identity(Some(&ok), Some(("Dewi Lestari", date(1990, 4, 13)))),
            IdentityMatch::Mismatch
        );
        assert_eq!(
            decide_identity(
                Some(&verified("Dewi Lestary", birth)),
                Some(("Dewi Lestari", birth))
            ),
            IdentityMatch::Mismatch
        );
        assert_eq!(decide_identity(Some(&ok), None), IdentityMatch::NotVerified);
    }

    // trace: KEPUTUSAN-4007 (akun tertaut perusahaan wajib swafoto memegang KTP), TD-2849, ADR-028 butir 3
    #[test]
    fn approved_identity_without_selfie_is_not_verified_but_mismatch_stays_mismatch() {
        let birth = date(1990, 4, 12);
        let no_selfie = VerifiedIdentity {
            selfie_verified: false,
            ..verified("Dewi Lestari", birth)
        };
        assert_eq!(
            decide_identity(Some(&no_selfie), Some(("Dewi Lestari", birth))),
            IdentityMatch::NotVerified
        );
        assert_eq!(
            decide_identity(Some(&no_selfie), Some(("Rina Personalia", birth))),
            IdentityMatch::Mismatch
        );
        assert_eq!(
            decide_identity(Some(&no_selfie), None),
            IdentityMatch::NotVerified
        );
    }
}
