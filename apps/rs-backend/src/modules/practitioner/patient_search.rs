//! Use case cari dan pilih tenaga kesehatan untuk aplikasi pasien (US-303 AC1-AC3; BR-010, BR-011, BR-012, BR-014).
//! Hanya baca, tanpa aksi sensitif (PRD US-303 "Audit: tidak ada aksi sensitif"), sehingga tanpa audit trail.
//!
//! Tenaga kesehatan tampil hanya bila **siap melayani** (AB-54) dan punya minimal satu slot yang dapat dipesan (AC1):
//! - akun `nakes` aktif (`identity::api::active_health_worker_accounts`; akun nonaktif US-207 tidak tampil);
//! - terverifikasi dan izin berlaku (STR disetujui, SIP disetujui dan belum berakhir menurut tanggal WIB), di
//!   `patient_search_repo`;
//! - klinik penaung aktif dan tampil untuk pasien (`catalog::api::consultation_clinics`: aktif, terintegrasi, margin
//!   berlaku; US-205 AC2);
//! - per jenis (chat/video) dapat dipesan bila punya tarif berlaku (US-301 AC2), harga bayar dapat dihitung (tarif +
//!   margin klinik, AB-10, US-301 AC5), dan punya slot kosong yang dapat dipesan. Jenis yang tidak memenuhi ketiganya
//!   tidak ikut di kartu; tenaga kesehatan tanpa satu pun jenis yang dapat dipesan tidak tampil (gagal-tertutup);
//! - syarat yang sama dengan pemesanan US-304 ([`Bookability`], TD-1002/TD-1204): profesi bertanda PPN `exempt`
//!   (KEPUTUSAN-2287; selain itu pemesanan `3213`), slot tidak sedang ditahan pesanan "Menunggu pembayaran" yang
//!   penahanannya belum habis (pasien mana pun), dan batas konfirmasi `B = min(start + PB-02, end − PB-03)` masih
//!   paling sedikit `M` = 5 menit lagi (KEPUTUSAN-2282; selain itu pemesanan `3208`). Jam = jam aplikasi pemanggil,
//!   sama dengan pemesanan. PB-01/02/03/07 yang belum ada = `503` `9003` (sama dengan pemesanan).
//!
//! Kartu (AC2): nama, jenis tenaga kesehatan, klinik penaung (BR-014), harga bayar dan durasi per jenis, serta slot
//! terdekat. Tidak memuat telepon, nomor STR/SIP, berkas, akun, maupun tarif rekanan dan margin (AB-13). Hasil kosong
//! bukan galat (AC3: aplikasi menampilkan "tidak ada tenaga kesehatan tersedia").
//!
//! Urutan (keputusan owner 2026-12-21, KEPUTUSAN-2023): slot kosong terdekat kartu (di antara jenis yang dapat
//! dipesan) lebih dahulu, sama cepat diurut nama, lalu ID. Halaman memakai keyset `(slot terdekat, nama, ID)` yang
//! dibawa utuh di cursor ([`SearchCursor`]); cursor tidak membaca ulang tenaga kesehatannya, sehingga tetap berlaku
//! walaupun tenaga kesehatan itu tidak lagi tampil di antara dua halaman. Kunci urutan berubah bila slot terdekat
//! terpesan, lewat, atau ditambah di antara dua halaman; tenaga kesehatan itu dapat muncul lagi atau terlewat di
//! halaman berikutnya (sifat keyset atas nilai yang berubah; aplikasi menyaring ID ganda). Waktu slot instan UTC
//! (RFC 3339); aplikasi menampilkannya di zona waktu perangkat (AB-41, ADR-017 butir 3).

use super::domain::Profession;
use super::patient_search_repo::{
    self as repo, After, CandidateRow, CandidateSearch, ClinicFilter, SlotRule,
};
use crate::modules::catalog::api::{self as catalog, ConsultationClinic};
use crate::modules::identity::api as identity;
use crate::modules::ordering::api::{self as ordering, ConsultationSlotCutoff, OrderingError};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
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
/// Batas atas tarif konsultasi (CHECK `ck_consultation_rate_fee_idr`, migrasi 20261221900000).
const MAX_FEE_IDR: i64 = 999_999_999_999;
/// Panjang nama tenaga kesehatan maksimum (CHECK `ck_health_worker_full_name`).
const MAX_NAME_CHARS: usize = 100;
/// Panjang teks cursor maksimum: mikrodetik (19) + `.` + UUID (36) + `.` + base64url 400 byte nama (534).
const MAX_CURSOR_CHARS: usize = 591;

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

impl From<OrderingError> for PatientSearchError {
    fn from(e: OrderingError) -> Self {
        match e {
            // `Unavailable` = PB-01/02/03/07 belum ada (sama dengan pemesanan `9003`).
            OrderingError::Database | OrderingError::Unavailable => Self::Database,
            _ => Self::Internal("ordering_consultation_slot_rule"),
        }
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

/// Cursor halaman pencarian: posisi keyset `(slot terdekat, nama, ID)` kartu terakhir yang sudah diperiksa, dibawa
/// utuh (pola `corporate::domain::QueueCursor`). Bagi klien tidak bermakna (opaque): dikirim kembali apa adanya.
///
/// Bentuk teks: `<mikrodetik epoch Unix>.<UUID ber-tanda-hubung>.<nama, base64url tanpa padding>`. PostgreSQL
/// menyimpan `timestamptz` dalam mikrodetik, jadi pembulatan ke mikrodetik tidak menggeser posisi. Nama yang sama
/// sudah tampil di kartu halaman sebelumnya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SearchCursor {
    next_slot_start_at: OffsetDateTime,
    full_name: String,
    id: Uuid,
}

impl SearchCursor {
    fn of(r: &CandidateRow) -> Self {
        Self {
            next_slot_start_at: r.next_slot_start_at,
            full_name: r.full_name.clone(),
            id: r.id,
        }
    }

    fn after(&self) -> After<'_> {
        After {
            next_slot_start_at: self.next_slot_start_at,
            full_name: &self.full_name,
            id: self.id,
        }
    }

    /// Teks cursor untuk `data.next_cursor`.
    fn encode(&self) -> String {
        format!(
            "{}.{}.{}",
            self.next_slot_start_at.unix_timestamp_nanos() / 1_000,
            self.id.hyphenated(),
            URL_SAFE_NO_PAD.encode(self.full_name.as_bytes())
        )
    }

    /// Membaca cursor dari klien; `None` bila bentuknya tidak sah (termasuk cursor lama berisi UUID saja).
    fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_CURSOR_CHARS {
            return None;
        }
        let mut parts = text.splitn(3, '.');
        let (micros, id, name) = (parts.next()?, parts.next()?, parts.next()?);
        if micros.is_empty() || micros.len() > 19 || !micros.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if id.len() != 36 || name.is_empty() {
            return None;
        }
        let micros: i64 = micros.parse().ok()?;
        let nanos = i128::from(micros).checked_mul(1_000)?;
        let next_slot_start_at = OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()?;
        let id = Uuid::parse_str(id).ok()?;
        let full_name = String::from_utf8(URL_SAFE_NO_PAD.decode(name).ok()?).ok()?;
        if full_name.chars().count() > MAX_NAME_CHARS {
            return None;
        }
        Some(Self {
            next_slot_start_at,
            full_name,
            id,
        })
    }
}

fn search_cursor(raw: Option<&str>) -> Result<Option<SearchCursor>, PatientSearchError> {
    raw.map(|t| {
        SearchCursor::parse(t)
            .ok_or_else(|| invalid("cursor", "invalid_format", "Cursor tidak valid"))
    })
    .transpose()
}

/// Tarif tertinggi yang harga bayarnya dapat dihitung di klinik `clinic` (0 = tidak ada). Harga bayar = tarif +
/// margin, tidak turun bila tarif naik, sehingga himpunan tarif yang dapat diberi harga berbentuk `1..=maks`; dicari
/// biner lewat [`ConsultationClinic::patient_price_idr`] tanpa membuka margin (AB-13).
fn max_priceable_fee_idr(clinic: &ConsultationClinic) -> i64 {
    let priced = |fee: i64| clinic.patient_price_idr(fee).is_some();
    if !priced(1) {
        return 0;
    }
    if priced(MAX_FEE_IDR) {
        return MAX_FEE_IDR;
    }
    // Invarian: priced(lo) dan !priced(hi).
    let (mut lo, mut hi) = (1_i64, MAX_FEE_IDR);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if priced(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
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

/// Syarat dapat dipesan pada `now` (TD-1002, TD-1204): batas waktu dan penahanan dari `ordering`, profesi bertanda PPN
/// `exempt` dari `catalog`. Dibaca sekali per permintaan.
struct Bookability {
    cutoff: ConsultationSlotCutoff,
    patient_late_us: i64,
    practitioner_late_us: i64,
    max_slot_duration_us: i64,
    blocked_slots: Vec<Uuid>,
    professions: Vec<String>,
}

impl Bookability {
    /// `Ok(None)` = tidak ada yang dapat dipesan (tanpa profesi bertanda `exempt`, atau PB-07 < M): hasil kosong.
    async fn at(pool: &PgPool, now: OffsetDateTime) -> Result<Option<Self>, PatientSearchError> {
        let professions = catalog::bookable_consultation_professions(pool).await?;
        if professions.is_empty() {
            return Ok(None);
        }
        let Some(cutoff) = ordering::consultation_slot_cutoff(pool, now).await? else {
            return Ok(None);
        };
        let micros = |d: time::Duration| {
            i64::try_from(d.whole_microseconds())
                .map_err(|_| PatientSearchError::Internal("consultation_parameter_range"))
        };
        Ok(Some(Self {
            patient_late_us: micros(cutoff.patient_late)?,
            practitioner_late_us: micros(cutoff.practitioner_late)?,
            max_slot_duration_us: micros(cutoff.max_slot_duration)?,
            cutoff,
            blocked_slots: ordering::blocked_consultation_slots(pool, now).await?,
            professions,
        }))
    }

    fn rule(&self) -> SlotRule<'_> {
        SlotRule {
            patient_late_us: self.patient_late_us,
            practitioner_late_us: self.practitioner_late_us,
            min_deadline: self.cutoff.min_deadline,
            earliest_start: self.cutoff.earliest_start(),
            blocked_slots: &self.blocked_slots,
            max_slot_duration_us: self.max_slot_duration_us,
            professions: &self.professions,
        }
    }
}

/// Klinik yang tampil dalam bentuk filter SQL (ID dan tarif tertinggi yang dapat diberi harga, indeks sejajar)
/// beserta peta ID → klinik untuk harga kartu. ID ganda dibuang (yang pertama dipakai, sama untuk filter SQL dan peta):
/// `unnest` filter di-JOIN ke tenaga kesehatan, sehingga ID ganda akan menggandakan kartu (TD-945 butir c).
fn clinic_filter(clinics: &[ConsultationClinic]) -> ClinicIndex<'_> {
    let mut index = ClinicIndex {
        ids: Vec::with_capacity(clinics.len()),
        max_fee_idr: Vec::with_capacity(clinics.len()),
        by_id: HashMap::with_capacity(clinics.len()),
    };
    for c in clinics {
        if let std::collections::hash_map::Entry::Vacant(slot) = index.by_id.entry(c.id) {
            slot.insert(c);
            index.ids.push(c.id);
            index.max_fee_idr.push(max_priceable_fee_idr(c));
        }
    }
    index
}

/// Hasil [`clinic_filter`]: ID unik.
struct ClinicIndex<'a> {
    ids: Vec<Uuid>,
    max_fee_idr: Vec<i64>,
    by_id: HashMap<Uuid, &'a ConsultationClinic>,
}

/// Cari tenaga kesehatan yang siap melayani berdasarkan jenis dan/atau bagian nama (US-303 AC1). Urut slot kosong
/// terdekat, lalu nama, lalu ID (KEPUTUSAN-2023); cursor = [`SearchCursor`] baris terakhir yang sudah diperiksa.
pub(super) async fn search(
    pool: &PgPool,
    now: OffsetDateTime,
    input: &SearchInput<'_>,
) -> Result<(Vec<HealthWorkerCard>, Meta), PatientSearchError> {
    let profession = profession_filter(input.profession)?;
    let pattern = name_pattern(input.q)?;
    let limit = page_size(input.limit)?;
    let mut after = search_cursor(input.cursor)?;
    let keep = usize::try_from(limit).map_err(|_| PatientSearchError::Internal("limit"))?;

    let clinics = catalog::consultation_clinics(pool).await?;
    let bookability = if clinics.is_empty() {
        None
    } else {
        Bookability::at(pool, now).await?
    };
    let Some(bookability) = bookability else {
        return Ok((
            Vec::new(),
            Meta {
                next_cursor: None,
                has_more: false,
            },
        ));
    };
    let rule = bookability.rule();
    let index = clinic_filter(&clinics);

    let fetch = limit.saturating_add(1);
    // Kartu beserta posisi keyset barisnya.
    let mut out: Vec<(HealthWorkerCard, SearchCursor)> = Vec::with_capacity(keep + 1);
    let mut exhausted = false;
    for _ in 0..MAX_SCAN_ROUNDS {
        let rows = repo::candidates(
            pool,
            &CandidateSearch {
                rule: &rule,
                clinics: ClinicFilter {
                    ids: &index.ids,
                    max_fee_idr: &index.max_fee_idr,
                },
                profession: profession.map(Profession::as_str),
                name_pattern: pattern.as_deref(),
                only_id: None,
                after: after.as_ref().map(SearchCursor::after),
                fetch,
            },
        )
        .await?;
        exhausted = i64::try_from(rows.len()).map_or(true, |n| n < fetch);
        let active = active_accounts(pool, &rows).await?;
        for r in rows {
            let position = SearchCursor::of(&r);
            after = Some(position.clone());
            if let Some(c) = card(r, &index.by_id, &active)? {
                out.push((c, position));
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
        (true, out.last().map(|(_, p)| p.encode()))
    } else if exhausted {
        (false, None)
    } else {
        // Batas putaran tercapai: lanjutkan dari baris terakhir yang sudah diperiksa.
        (true, after.as_ref().map(SearchCursor::encode))
    };
    Ok((
        out.into_iter().map(|(c, _)| c).collect(),
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Kartu satu tenaga kesehatan bila tampil untuk pasien; selain itu [`PatientSearchError::NotFound`] (tidak ada,
/// terhapus, belum terverifikasi, izin berakhir, akun nonaktif, klinik tidak tampil, atau tanpa jenis yang dapat
/// dipesan; tidak dibedakan, KU-03).
pub(super) async fn detail(
    pool: &PgPool,
    now: OffsetDateTime,
    health_worker_id: Uuid,
) -> Result<HealthWorkerCard, PatientSearchError> {
    let (card, _) = detail_with_rule(pool, now, health_worker_id).await?;
    Ok(card)
}

/// [`detail`] beserta syarat dapat dipesan yang dipakai, supaya daftar slot memakai syarat yang sama.
async fn detail_with_rule(
    pool: &PgPool,
    now: OffsetDateTime,
    health_worker_id: Uuid,
) -> Result<(HealthWorkerCard, Bookability), PatientSearchError> {
    let clinics = catalog::consultation_clinics(pool).await?;
    if clinics.is_empty() {
        return Err(PatientSearchError::NotFound);
    }
    let bookability = Bookability::at(pool, now)
        .await?
        .ok_or(PatientSearchError::NotFound)?;
    let index = clinic_filter(&clinics);
    let rows = repo::candidates(
        pool,
        &CandidateSearch {
            rule: &bookability.rule(),
            clinics: ClinicFilter {
                ids: &index.ids,
                max_fee_idr: &index.max_fee_idr,
            },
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
        if let Some(c) = card(r, &index.by_id, &active)? {
            return Ok((c, bookability));
        }
    }
    Err(PatientSearchError::NotFound)
}

/// Slot kosong yang masih dapat dipesan ([`Bookability`]) untuk jenis yang dapat dipesan (US-303 "melihat jadwalnya"; dasar pilih slot US-304
/// AC1), urut waktu mulai lalu ID. Tenaga kesehatan yang tidak tampil = [`PatientSearchError::NotFound`]. Filter
/// `mode` untuk jenis yang tidak dapat dipesan menghasilkan daftar kosong.
pub(super) async fn slots(
    pool: &PgPool,
    now: OffsetDateTime,
    health_worker_id: Uuid,
    input: &SlotInput<'_>,
) -> Result<(Vec<OpenSlot>, Meta), PatientSearchError> {
    let mode = mode_filter(input.mode)?;
    let limit = page_size(input.limit)?;
    let after = cursor(input.cursor)?;
    let keep = usize::try_from(limit).map_err(|_| PatientSearchError::Internal("limit"))?;
    let (hw, bookability) = detail_with_rule(pool, now, health_worker_id).await?;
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
    let mut rows = repo::open_slots(
        pool,
        hw.id,
        &modes,
        after,
        limit.saturating_add(1),
        &bookability.rule(),
    )
    .await?;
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
            next_slot_start_at: [chat.1, video.1]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(OffsetDateTime::UNIX_EPOCH),
        }
    }

    // trace: KEPUTUSAN-2023 (cursor membawa posisi utuh slot terdekat, nama, ID; opaque; bentuk lain ditolak)
    #[test]
    fn search_cursor_round_trips_and_rejects_malformed_text() {
        let c = SearchCursor {
            next_slot_start_at: datetime!(2030-01-06 02:00:00.123456 UTC),
            full_name: "dr. Sintetis, Sp.A. (Anak) ü 名".into(),
            id: Uuid::parse_str("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b").unwrap(),
        };
        let text = c.encode();
        assert!(
            text.starts_with("1893895200123456.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b."),
            "{text}"
        );
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "aman di URL tanpa escape: {text}"
        );
        assert_eq!(SearchCursor::parse(&text), Some(c));
        assert_eq!(
            search_cursor(Some(&text))
                .unwrap()
                .unwrap()
                .full_name
                .chars()
                .count(),
            30
        );

        // Nama terpanjang (100 karakter 4 byte) muat dalam batas panjang cursor.
        let longest = SearchCursor {
            next_slot_start_at: datetime!(2030-01-06 02:00 UTC),
            full_name: "😀".repeat(MAX_NAME_CHARS),
            id: Uuid::max(),
        };
        let text = longest.encode();
        assert!(text.len() <= MAX_CURSOR_CHARS, "{}", text.len());
        assert_eq!(SearchCursor::parse(&text), Some(longest));

        let id = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
        let name = URL_SAFE_NO_PAD.encode("dr. A");
        for bad in [
            id.to_string(), // cursor lama: UUID saja
            String::new(),
            format!("1893895200000000.{id}"),
            format!("1893895200000000.{id}."),
            format!("-1.{id}.{name}"),
            format!("x.{id}.{name}"),
            format!("99999999999999999999.{id}.{name}"),
            format!("1893895200000000.bukan-uuid-bukan-uuid-bukan-uuid-xxxx.{name}"),
            format!("1893895200000000.{id}.***"),
            format!(
                "1893895200000000.{id}.{}",
                URL_SAFE_NO_PAD.encode([0xff, 0xfe])
            ),
            format!(
                "1893895200000000.{id}.{}",
                URL_SAFE_NO_PAD.encode("a".repeat(MAX_NAME_CHARS + 1))
            ),
            format!("1893895200000000.{id}.{}", "A".repeat(MAX_CURSOR_CHARS)),
        ] {
            assert_eq!(SearchCursor::parse(&bad), None, "{bad}");
            assert_eq!(rejected_field(search_cursor(Some(&bad))), "cursor", "{bad}");
        }
    }

    // trace: KEPUTUSAN-2023, US-301 AC5 (slot terdekat di SQL hanya untuk tarif yang dapat diberi harga)
    #[test]
    fn max_priceable_fee_is_the_last_fee_with_a_price() {
        for bp in [0, 1, 1_000, 10_000] {
            let clinic = crate::modules::catalog::api::consultation_clinic_for_test(
                Uuid::nil(),
                "Klinik Sintetis",
                bp,
            );
            let max = max_priceable_fee_idr(&clinic);
            assert!(clinic.patient_price_idr(max).is_some(), "{bp}");
            if max < MAX_FEE_IDR {
                assert!(clinic.patient_price_idr(max + 1).is_none(), "{bp}");
            }
        }
        let ten =
            crate::modules::catalog::api::consultation_clinic_for_test(Uuid::nil(), "K", 1_000);
        assert_eq!(max_priceable_fee_idr(&ten), 909_090_909_090);
        let zero = crate::modules::catalog::api::consultation_clinic_for_test(Uuid::nil(), "K", 0);
        assert_eq!(max_priceable_fee_idr(&zero), MAX_FEE_IDR);
        // Margin rusak: tidak ada tarif yang dapat diberi harga.
        let broken =
            crate::modules::catalog::api::consultation_clinic_for_test(Uuid::nil(), "K", 10_001);
        assert_eq!(max_priceable_fee_idr(&broken), 0);
    }

    // trace: US-303 AC1; TD-945 butir c (ID klinik ganda tidak menggandakan kartu tenaga kesehatan)
    #[test]
    fn clinic_filter_drops_duplicate_ids_and_keeps_the_first() {
        use crate::modules::catalog::api::consultation_clinic_for_test as clinic;
        let (a, b) = (Uuid::nil(), Uuid::max());
        let clinics = [
            clinic(a, "Klinik A", 1_000),
            clinic(b, "Klinik B", 0),
            clinic(a, "Klinik A ganda", 10_001),
        ];
        let index = clinic_filter(&clinics);
        assert_eq!(index.ids, vec![a, b]);
        assert_eq!(
            index.max_fee_idr,
            vec![
                max_priceable_fee_idr(&clinics[0]),
                max_priceable_fee_idr(&clinics[1])
            ]
        );
        assert_eq!(index.by_id.len(), 2);
        assert_eq!(index.by_id[&a].display_name, "Klinik A");
        assert_eq!(clinic_filter(&[]).ids, Vec::<Uuid>::new());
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
