//! Use case cari dan pilih tenaga kesehatan untuk aplikasi pasien (US-303 AC1-AC3; BR-010, BR-011, BR-012, BR-014).
//! Hanya baca, tanpa aksi sensitif (PRD US-303 "Audit: tidak ada aksi sensitif"), sehingga tanpa audit trail.
//!
//! Tenaga kesehatan tampil hanya bila **siap melayani** (AB-54) dan punya minimal satu slot di masa depan (AC1):
//! - akun `nakes` aktif (`identity::api::active_health_worker_accounts`; akun nonaktif US-207 tidak tampil);
//! - terverifikasi dan izin berlaku (STR disetujui, SIP disetujui dan belum berakhir menurut tanggal WIB), di
//!   `patient_search_repo`;
//! - klinik penaung aktif dan tampil untuk pasien (`catalog::api::consultation_clinics`: aktif, terintegrasi, margin
//!   berlaku; US-205 AC2);
//! - per jenis (chat/video) dapat dipesan bila punya tarif berlaku (US-301 AC2), harga bayar dapat dihitung (tarif +
//!   margin klinik, AB-10, US-301 AC5), dan punya slot kosong di masa depan. Jenis yang tidak memenuhi ketiganya tidak
//!   ikut di kartu; tenaga kesehatan tanpa satu pun jenis yang dapat dipesan tidak tampil (gagal-tertutup).
//!
//! Kartu (AC2): nama, jenis tenaga kesehatan, klinik penaung (BR-014), harga bayar dan durasi per jenis, serta slot
//! terdekat. Tidak memuat telepon, nomor STR/SIP, berkas, akun, maupun tarif rekanan dan margin (AB-13). Hasil kosong
//! bukan galat (AC3: aplikasi menampilkan "tidak ada tenaga kesehatan tersedia").
//!
//! Urutan: nama lalu ID (keyset). Aturan peringkat lain (misalnya slot terdekat dahulu) tidak ditetapkan dokumen
//! (`[TIDAK DIKETAHUI]`, pertanyaan owner). Waktu slot instan UTC (RFC 3339); aplikasi menampilkannya di zona waktu
//! perangkat (AB-41, ADR-017 butir 3).

use super::domain::Profession;
use super::patient_search_repo::{self as repo, CandidateRow, CandidateSearch};
use crate::modules::catalog::api::{self as catalog, ConsultationClinic};
use crate::modules::identity::api as identity;
use envelope::{ApiError, FieldError, Meta, ResponseCode, codes};
use foundation::Uuid;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::fmt;
use time::OffsetDateTime;

/// Ukuran halaman bawaan dan maksimum (coding-standards §2.5).
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;
/// Panjang maksimum teks pencarian nama (kolom `full_name` 1-100 karakter).
const MAX_SEARCH_CHARS: usize = 100;
/// Batas putaran baca satu halaman daftar. Baris yang lolos SQL tetapi gugur di pemeriksaan akun atau harga (jarang)
/// dilewati dengan membaca batch berikutnya; setelah batas ini halaman dikembalikan apa adanya dengan `has_more`.
const MAX_SCAN_ROUNDS: usize = 5;

/// Galat use case pencarian tenaga kesehatan. Pesan database tidak pernah diteruskan.
#[derive(Debug)]
pub(super) enum PatientSearchError {
    /// Parameter tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Tenaga kesehatan tidak ada atau tidak tampil untuk pasien (404 `3001`, tanpa membedakan sebabnya).
    NotFound,
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for PatientSearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(_) => f.write_str("parameter tidak valid"),
            Self::NotFound => f.write_str("tenaga kesehatan tidak ditemukan"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for PatientSearchError {}

impl ApiError for PatientSearchError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

impl From<sqlx::Error> for PatientSearchError {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}

impl From<catalog::CatalogError> for PatientSearchError {
    fn from(e: catalog::CatalogError) -> Self {
        match e {
            catalog::CatalogError::Database => Self::Database,
            _ => Self::Internal("catalog_consultation_clinics"),
        }
    }
}

fn invalid(field: &str, code: &str, message: &str) -> PatientSearchError {
    PatientSearchError::Validation(vec![FieldError::new(field, code, message)])
}

/// Jenis konsultasi (DD A4.5/A4.8 `consultation_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsultationMode {
    Chat,
    Video,
}

impl ConsultationMode {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Video => "video",
        }
    }

    fn parse(v: &str) -> Option<Self> {
        match v {
            "chat" => Some(Self::Chat),
            "video" => Some(Self::Video),
            _ => None,
        }
    }
}

fn parse_profession(v: &str) -> Option<Profession> {
    [
        Profession::Doctor,
        Profession::Psychologist,
        Profession::Physiotherapist,
        Profession::MedicalStaff,
    ]
    .into_iter()
    .find(|p| p.as_str() == v)
}

/// Klinik penaung pada kartu (BR-014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClinicView {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) city_name: String,
}

/// Satu jenis konsultasi yang dapat dipesan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModeOffer {
    pub(super) mode: ConsultationMode,
    /// Harga bayar pasien = tarif + margin klinik (AB-10).
    pub(super) price_idr: i64,
    pub(super) duration_minutes: i32,
    pub(super) next_slot_start_at: OffsetDateTime,
}

/// Kartu tenaga kesehatan (US-303 AC2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HealthWorkerCard {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) profession: Profession,
    pub(super) clinic: ClinicView,
    /// Urut chat lalu video; minimal satu.
    pub(super) modes: Vec<ModeOffer>,
    /// Slot terdekat di antara jenis yang dapat dipesan.
    pub(super) next_slot_start_at: OffsetDateTime,
}

/// Slot kosong yang dapat dipilih (dasar pemesanan US-304).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OpenSlot {
    pub(super) id: Uuid,
    pub(super) mode: ConsultationMode,
    pub(super) start_at: OffsetDateTime,
    pub(super) end_at: OffsetDateTime,
}

/// Masukan pencarian dari query string (belum divalidasi).
pub(super) struct SearchInput<'a> {
    pub(super) profession: Option<&'a str>,
    pub(super) q: Option<&'a str>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Masukan daftar slot dari query string (belum divalidasi).
pub(super) struct SlotInput<'a> {
    pub(super) mode: Option<&'a str>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Teks pencarian nama: dipangkas; kosong = tanpa filter; lebih dari 100 karakter ditolak. Pola `ILIKE` "mengandung"
/// dengan `%`, `_`, dan `\` di-escape (teks biasa, tanpa wildcard dari pengguna).
fn name_pattern(raw: Option<&str>) -> Result<Option<String>, PatientSearchError> {
    let Some(text) = raw.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > MAX_SEARCH_CHARS {
        return Err(invalid(
            "q",
            "too_long",
            "Teks pencarian paling banyak 100 karakter",
        ));
    }
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    Ok(Some(pattern))
}

fn page_size(limit: Option<i64>) -> Result<i64, PatientSearchError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(invalid(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )),
    }
}

fn cursor(raw: Option<&str>) -> Result<Option<Uuid>, PatientSearchError> {
    raw.map(Uuid::parse_str)
        .transpose()
        .map_err(|_| invalid("cursor", "invalid_format", "Cursor tidak valid"))
}

fn profession_filter(raw: Option<&str>) -> Result<Option<Profession>, PatientSearchError> {
    raw.map(|v| {
        parse_profession(v).ok_or_else(|| {
            invalid(
                "profession",
                "invalid_value",
                "Jenis tenaga kesehatan tidak dikenal",
            )
        })
    })
    .transpose()
}

fn mode_filter(raw: Option<&str>) -> Result<Option<ConsultationMode>, PatientSearchError> {
    raw.map(|v| {
        ConsultationMode::parse(v)
            .ok_or_else(|| invalid("mode", "invalid_value", "Jenis konsultasi tidak dikenal"))
    })
    .transpose()
}

/// Jenis yang dapat dipesan dari kolom satu jenis: tarif, durasi, harga bayar, dan slot terdekat semuanya ada.
fn mode_offer(
    mode: ConsultationMode,
    fee_idr: Option<i64>,
    duration_minutes: Option<i32>,
    next: Option<OffsetDateTime>,
    clinic: &ConsultationClinic,
) -> Option<ModeOffer> {
    Some(ModeOffer {
        mode,
        price_idr: clinic.patient_price_idr(fee_idr?)?,
        duration_minutes: duration_minutes?,
        next_slot_start_at: next?,
    })
}

/// Kartu dari baris SQL bila klinik tampil, akun aktif, dan minimal satu jenis dapat dipesan; selain itu `None`.
fn card(
    r: CandidateRow,
    clinics: &HashMap<Uuid, &ConsultationClinic>,
    active_accounts: &HashSet<Uuid>,
) -> Result<Option<HealthWorkerCard>, PatientSearchError> {
    let Some(clinic) = clinics.get(&r.partner_id) else {
        return Ok(None);
    };
    if !active_accounts.contains(&r.account_id) {
        return Ok(None);
    }
    let profession = parse_profession(&r.profession)
        .ok_or(PatientSearchError::Internal("health_worker_profession"))?;
    let modes: Vec<ModeOffer> = [
        mode_offer(
            ConsultationMode::Chat,
            r.chat_fee_idr,
            r.chat_duration_minutes,
            r.chat_next_start_at,
            clinic,
        ),
        mode_offer(
            ConsultationMode::Video,
            r.video_fee_idr,
            r.video_duration_minutes,
            r.video_next_start_at,
            clinic,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    let Some(next_slot_start_at) = modes.iter().map(|m| m.next_slot_start_at).min() else {
        return Ok(None);
    };
    Ok(Some(HealthWorkerCard {
        id: r.id,
        full_name: r.full_name,
        profession,
        clinic: ClinicView {
            id: clinic.id,
            display_name: clinic.display_name.clone(),
            city_name: clinic.city_name.clone(),
        },
        modes,
        next_slot_start_at,
    }))
}

async fn active_accounts(
    pool: &PgPool,
    rows: &[CandidateRow],
) -> Result<HashSet<Uuid>, PatientSearchError> {
    if rows.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.account_id).collect();
    Ok(identity::active_health_worker_accounts(pool, &ids)
        .await
        .map_err(|_| PatientSearchError::Database)?
        .into_iter()
        .collect())
}

/// Cari tenaga kesehatan yang siap melayani berdasarkan jenis dan/atau bagian nama (US-303 AC1). Urut nama lalu ID;
/// cursor = ID tenaga kesehatan terakhir halaman sebelumnya.
pub(super) async fn search(
    pool: &PgPool,
    input: &SearchInput<'_>,
) -> Result<(Vec<HealthWorkerCard>, Meta), PatientSearchError> {
    let profession = profession_filter(input.profession)?;
    let pattern = name_pattern(input.q)?;
    let limit = page_size(input.limit)?;
    let mut after = cursor(input.cursor)?;
    let keep = usize::try_from(limit).map_err(|_| PatientSearchError::Internal("limit"))?;

    let clinics = catalog::consultation_clinics(pool).await?;
    if clinics.is_empty() {
        return Ok((
            Vec::new(),
            Meta {
                next_cursor: None,
                has_more: false,
            },
        ));
    }
    let clinic_ids: Vec<Uuid> = clinics.iter().map(|c| c.id).collect();
    let by_id: HashMap<Uuid, &ConsultationClinic> = clinics.iter().map(|c| (c.id, c)).collect();

    let fetch = limit.saturating_add(1);
    let mut out: Vec<HealthWorkerCard> = Vec::with_capacity(keep + 1);
    let mut last_scanned: Option<Uuid> = None;
    let mut exhausted = false;
    for _ in 0..MAX_SCAN_ROUNDS {
        let rows = repo::candidates(
            pool,
            &CandidateSearch {
                clinic_ids: &clinic_ids,
                profession: profession.map(Profession::as_str),
                name_pattern: pattern.as_deref(),
                only_id: None,
                after,
                fetch,
            },
        )
        .await?;
        exhausted = i64::try_from(rows.len()).map_or(true, |n| n < fetch);
        let active = active_accounts(pool, &rows).await?;
        for r in rows {
            let id = r.id;
            last_scanned = Some(id);
            after = Some(id);
            if let Some(c) = card(r, &by_id, &active)? {
                out.push(c);
                if out.len() > keep {
                    break;
                }
            }
        }
        if out.len() > keep || exhausted {
            break;
        }
    }
    let (has_more, next_cursor) = if out.len() > keep {
        out.truncate(keep);
        (true, out.last().map(|c| c.id))
    } else if exhausted {
        (false, None)
    } else {
        // Batas putaran tercapai: lanjutkan dari baris terakhir yang sudah diperiksa.
        (true, last_scanned)
    };
    Ok((
        out,
        Meta {
            next_cursor: next_cursor.map(|id| id.hyphenated().to_string()),
            has_more,
        },
    ))
}

/// Kartu satu tenaga kesehatan bila tampil untuk pasien; selain itu [`PatientSearchError::NotFound`] (tidak ada,
/// terhapus, belum terverifikasi, izin berakhir, akun nonaktif, klinik tidak tampil, atau tanpa jenis yang dapat
/// dipesan; tidak dibedakan, KU-03).
pub(super) async fn detail(
    pool: &PgPool,
    health_worker_id: Uuid,
) -> Result<HealthWorkerCard, PatientSearchError> {
    let clinics = catalog::consultation_clinics(pool).await?;
    let clinic_ids: Vec<Uuid> = clinics.iter().map(|c| c.id).collect();
    if clinic_ids.is_empty() {
        return Err(PatientSearchError::NotFound);
    }
    let by_id: HashMap<Uuid, &ConsultationClinic> = clinics.iter().map(|c| (c.id, c)).collect();
    let rows = repo::candidates(
        pool,
        &CandidateSearch {
            clinic_ids: &clinic_ids,
            profession: None,
            name_pattern: None,
            only_id: Some(health_worker_id),
            after: None,
            fetch: 1,
        },
    )
    .await?;
    let active = active_accounts(pool, &rows).await?;
    for r in rows {
        if let Some(c) = card(r, &by_id, &active)? {
            return Ok(c);
        }
    }
    Err(PatientSearchError::NotFound)
}

/// Slot kosong di masa depan untuk jenis yang dapat dipesan (US-303 "melihat jadwalnya"; dasar pilih slot US-304
/// AC1), urut waktu mulai lalu ID. Tenaga kesehatan yang tidak tampil = [`PatientSearchError::NotFound`]. Filter
/// `mode` untuk jenis yang tidak dapat dipesan menghasilkan daftar kosong.
pub(super) async fn slots(
    pool: &PgPool,
    health_worker_id: Uuid,
    input: &SlotInput<'_>,
) -> Result<(Vec<OpenSlot>, Meta), PatientSearchError> {
    let mode = mode_filter(input.mode)?;
    let limit = page_size(input.limit)?;
    let after = cursor(input.cursor)?;
    let keep = usize::try_from(limit).map_err(|_| PatientSearchError::Internal("limit"))?;
    let hw = detail(pool, health_worker_id).await?;
    let modes: Vec<String> = hw
        .modes
        .iter()
        .map(|m| m.mode)
        .filter(|m| mode.is_none_or(|want| want == *m))
        .map(|m| m.as_str().to_string())
        .collect();
    if modes.is_empty() {
        return Ok((
            Vec::new(),
            Meta {
                next_cursor: None,
                has_more: false,
            },
        ));
    }
    let mut rows = repo::open_slots(pool, hw.id, &modes, after, limit.saturating_add(1)).await?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|r| {
            Ok(OpenSlot {
                id: r.id,
                mode: ConsultationMode::parse(&r.consultation_mode)
                    .ok_or(PatientSearchError::Internal("consultation_slot_mode"))?,
                start_at: r.start_at,
                end_at: r.end_at,
            })
        })
        .collect::<Result<Vec<_>, PatientSearchError>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn rejected_field(r: Result<impl fmt::Debug, PatientSearchError>) -> String {
        match r {
            Err(PatientSearchError::Validation(f)) => f[0].field.clone(),
            other => panic!("{other:?}"),
        }
    }

    // trace: US-303 AC1 (cari nama sebagai teks biasa; jenis dari daftar tertutup US-202 AC1)
    #[test]
    fn filters_are_validated_and_escaped() {
        assert_eq!(name_pattern(None).unwrap(), None);
        assert_eq!(name_pattern(Some("  ")).unwrap(), None);
        assert_eq!(
            name_pattern(Some(" Sari ")).unwrap().as_deref(),
            Some("%Sari%")
        );
        assert_eq!(
            name_pattern(Some(r"a%_\b")).unwrap().as_deref(),
            Some(r"%a\%\_\\b%")
        );
        assert_eq!(rejected_field(name_pattern(Some(&"a".repeat(101)))), "q");
        assert_eq!(
            profession_filter(Some("psychologist")).unwrap(),
            Some(Profession::Psychologist)
        );
        assert_eq!(
            profession_filter(Some("medical_staff")).unwrap(),
            Some(Profession::MedicalStaff)
        );
        assert_eq!(
            rejected_field(profession_filter(Some("bidan"))),
            "profession"
        );
        assert_eq!(
            mode_filter(Some("video")).unwrap(),
            Some(ConsultationMode::Video)
        );
        assert_eq!(rejected_field(mode_filter(Some("phone"))), "mode");
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(rejected_field(page_size(Some(0))), "limit");
        assert_eq!(rejected_field(page_size(Some(101))), "limit");
        assert_eq!(rejected_field(cursor(Some("x"))), "cursor");
    }

    // trace: coding-standards §4 (kode respons terdaftar)
    #[test]
    fn errors_map_to_registered_codes() {
        for (e, code) in [
            (PatientSearchError::Validation(vec![]), "1001"),
            (PatientSearchError::NotFound, "3001"),
            (PatientSearchError::Database, "9003"),
            (PatientSearchError::Internal("x"), "9001"),
        ] {
            assert_eq!(e.response_code().as_str(), code, "{e}");
        }
    }

    fn row(
        chat: (Option<i64>, Option<OffsetDateTime>),
        video: (Option<i64>, Option<OffsetDateTime>),
    ) -> CandidateRow {
        CandidateRow {
            id: Uuid::nil(),
            account_id: Uuid::max(),
            partner_id: Uuid::nil(),
            full_name: "dr. Sintetis".into(),
            profession: "doctor".into(),
            chat_fee_idr: chat.0,
            chat_duration_minutes: chat.0.map(|_| 30),
            chat_next_start_at: chat.1,
            video_fee_idr: video.0,
            video_duration_minutes: video.0.map(|_| 45),
            video_next_start_at: video.1,
        }
    }

    // trace: US-303 AC1, AC2; US-301 AC2 (jenis tanpa tarif atau tanpa slot tidak dapat dipesan); AB-54 (akun aktif,
    // klinik tampil)
    #[test]
    fn card_keeps_only_bookable_modes_and_requires_active_account_and_visible_clinic() {
        // Klinik dengan margin dibentuk lewat catalog; di test unit cukup lewat konstruktor uji catalog.
        let clinic = crate::modules::catalog::api::consultation_clinic_for_test(
            Uuid::nil(),
            "Klinik Sintetis",
            1_000,
        );
        let clinics: HashMap<Uuid, &ConsultationClinic> = HashMap::from([(Uuid::nil(), &clinic)]);
        let active: HashSet<Uuid> = HashSet::from([Uuid::max()]);
        let t1 = datetime!(2030-01-07 02:00 UTC);
        let t2 = datetime!(2030-01-06 02:00 UTC);

        let c = card(
            row((Some(75_000), Some(t1)), (Some(100_000), Some(t2))),
            &clinics,
            &active,
        )
        .unwrap()
        .unwrap();
        assert_eq!(c.modes.len(), 2);
        assert_eq!(c.modes[0].mode, ConsultationMode::Chat);
        assert_eq!(c.modes[0].price_idr, 82_500);
        assert_eq!(c.modes[1].price_idr, 110_000);
        assert_eq!(c.next_slot_start_at, t2);
        assert_eq!(c.clinic.display_name, "Klinik Sintetis");

        // Video bertarif tanpa slot: hanya chat.
        let c = card(
            row((Some(75_000), Some(t1)), (Some(100_000), None)),
            &clinics,
            &active,
        )
        .unwrap()
        .unwrap();
        assert_eq!(c.modes.len(), 1);
        assert_eq!(c.next_slot_start_at, t1);

        // NEG: tanpa jenis yang dapat dipesan.
        assert!(
            card(row((None, None), (Some(100_000), None)), &clinics, &active)
                .unwrap()
                .is_none()
        );
        // NEG: tarif melewati batas Rupiah setelah margin = harga tidak tersedia = tidak dapat dipesan.
        assert!(
            card(
                row((Some(999_999_999_999), Some(t1)), (None, None)),
                &clinics,
                &active
            )
            .unwrap()
            .is_none()
        );
        // NEG: akun tidak aktif.
        assert!(
            card(
                row((Some(75_000), Some(t1)), (None, None)),
                &clinics,
                &HashSet::new()
            )
            .unwrap()
            .is_none()
        );
        // NEG: klinik tidak tampil.
        assert!(
            card(
                row((Some(75_000), Some(t1)), (None, None)),
                &HashMap::new(),
                &active
            )
            .unwrap()
            .is_none()
        );
    }
}
