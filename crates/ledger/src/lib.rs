//! Jurnal berpasangan Ruang Sehat (ADR-015 butir 4, ADR-004; US-803 AC3; data dictionary A13).
//!
//! Pustaka ini lapis aplikasi dari keseimbangan tiga lapis DD A13.3: setiap draf jurnal yang dapat dibuat
//! pustaka ini **pasti** seimbang, sehingga kepala dan baris yang ditulis repository modul `payment` dalam satu
//! transaksi lolos CHECK kepala (lapis 1) dan constraint trigger saat commit (lapis 2, migrasi
//! `20261201300000_payment_journal.sql`). Aturan yang dijaga:
//! - minimal satu baris debit dan satu baris kredit; setiap nominal **positif** (koreksi tidak pernah berupa
//!   baris negatif, ADR-004);
//! - jumlah debit = jumlah kredit, dihitung dengan aritmetika terperiksa [`Idr`] (luapan = galat, bukan
//!   pembulatan diam-diam, KEPUTUSAN-118). Pustaka ini tidak membagi atau membulatkan: sisa pembulatan dari
//!   perhitungan harga (AB-11a) yang membuat jurnal timpang Rp1 ditolak sebagai [`JournalError::Unbalanced`];
//! - jumlah baris muat di `journal_line.line_no smallint` dan total muat di `bigint`;
//! - koreksi = jurnal pembalik ([`reversal_of`]) yang mencerminkan baris jurnal asal dengan sisi terbalik; jurnal
//!   pembalik tidak dapat dibalik lagi (KEPUTUSAN-702). Karena jurnal immutable (ADR-004), jenis jurnal asal
//!   tidak dapat berubah setelah dibaca, jadi pemeriksaan ini tidak bersaing. "Satu pembalik per jurnal" dijaga
//!   index unik parsial di database.
//! - keterangan jurnal hanya teks konstan dari kode (`&'static str`), sehingga data pribadi dari masukan
//!   pengguna tidak dapat masuk ke kolom `description` ("tanpa data pribadi", DD A13.2) (KEPUTUSAN-703);
//! - kunci idempotensi hanya dibentuk pustaka dari jenis jurnal + UUID kejadian sumber (`<entry_type>:<uuid>`;
//!   pembalik: `reversal:<id jurnal asal>`), tidak pernah dari teks pemanggil atau klien (KEPUTUSAN-709);
//! - kolom rujukan kejadian (`patient_order_id`, `payment_capture_id`, `refund_id`, `partner_obligation_id`, DD A13.2,
//!   TD-131) ditetapkan [`Source`] menurut jenis jurnal (usulan KEPUTUSAN-707 opsi A, gagal-tertutup), dan UUID kunci
//!   idempotensi selalu sama dengan kolom rujukan utamanya (TD-166). Jenis tanpa pemetaan
//!   (`platform_obligation_recorded`, `[TIDAK DIKETAHUI]`) ditolak. Pembalik menyalin rujukan jurnal asal;
//! - pembalik tidak boleh bertanggal sebelum jurnal asal (gagal-tertutup sampai KEPUTUSAN-708 diputuskan).
//!
//! Kode akun dan bagan akun tidak ada di pustaka ini: baris merujuk ID akun dari tabel master
//! `journal_account` (kode akun [TIDAK DIKETAHUI], TD-130).

use std::fmt;

use foundation::{Idr, MoneyError, Uuid};
use time::OffsetDateTime;

/// Panjang maksimum keterangan jurnal (CHECK `ck_journal_entry_description_length`).
pub const DESCRIPTION_MAX_CHARS: usize = 500;
/// Panjang maksimum kunci idempotensi (CHECK `ck_journal_entry_idempotency_key_length`).
pub const IDEMPOTENCY_KEY_MAX_CHARS: usize = 200;
// Kunci terpanjang: jenis jurnal terpanjang + ':' + 36 karakter UUID, jauh di bawah batas.
const _: () = assert!("platform_obligation_recorded".len() + 1 + 36 <= IDEMPOTENCY_KEY_MAX_CHARS);
/// Jumlah baris maksimum satu jurnal: `journal_line.line_no` bertipe `smallint` dan dimulai dari 1.
pub const MAX_LINES: usize = i16::MAX as usize;

/// Sisi baris jurnal (`journal_line.side`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// `debit`
    Debit,
    /// `credit`
    Credit,
}

impl Side {
    /// Nilai kolom database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }

    /// Sisi lawan (dipakai jurnal pembalik).
    pub const fn opposite(self) -> Self {
        match self {
            Self::Debit => Self::Credit,
            Self::Credit => Self::Debit,
        }
    }

    /// Mengurai nilai kolom database.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "debit" => Some(Self::Debit),
            "credit" => Some(Self::Credit),
            _ => None,
        }
    }
}

/// Jenis kejadian uang untuk jurnal **asal** (`journal_entry.entry_type` selain `reversal`, DD A13.2).
/// Jurnal pembalik hanya dapat dibuat lewat [`reversal_of`], sehingga "pembalik tanpa rujukan" tidak dapat
/// dinyatakan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryType {
    /// `payment_received`
    PaymentReceived,
    /// `split_reported`
    SplitReported,
    /// `refund_created`
    RefundCreated,
    /// `refund_succeeded`
    RefundSucceeded,
    /// `partner_obligation_recorded`
    PartnerObligationRecorded,
    /// `partner_obligation_settled`
    PartnerObligationSettled,
    /// `platform_obligation_recorded`
    PlatformObligationRecorded,
}

/// Nilai `entry_type` untuk jurnal pembalik.
pub const REVERSAL_ENTRY_TYPE: &str = "reversal";

impl EntryType {
    /// Semua jenis jurnal asal (urutan CHECK DD A13.2).
    pub const ALL: [EntryType; 7] = [
        Self::PaymentReceived,
        Self::SplitReported,
        Self::RefundCreated,
        Self::RefundSucceeded,
        Self::PartnerObligationRecorded,
        Self::PartnerObligationSettled,
        Self::PlatformObligationRecorded,
    ];

    /// Nilai kolom database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PaymentReceived => "payment_received",
            Self::SplitReported => "split_reported",
            Self::RefundCreated => "refund_created",
            Self::RefundSucceeded => "refund_succeeded",
            Self::PartnerObligationRecorded => "partner_obligation_recorded",
            Self::PartnerObligationSettled => "partner_obligation_settled",
            Self::PlatformObligationRecorded => "platform_obligation_recorded",
        }
    }

    /// Mengurai nilai kolom database; `reversal` dan nilai lain = `None`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }
}

/// Galat pembentukan jurnal. Semua varian adalah kesalahan pemanggil (bug atau data asal rusak), bukan
/// masukan pengguna; pemanggil memetakannya ke galat `Internal` (coding-standards §3) dan membatalkan transaksi.
#[derive(Clone, PartialEq, Eq)]
pub enum JournalError {
    /// Tidak ada baris.
    NoLines,
    /// Tidak ada baris di salah satu sisi.
    MissingSide(Side),
    /// Nominal baris ke-`index` (mulai 0) nol atau negatif.
    NonPositiveAmount {
        /// Indeks baris (mulai 0).
        index: usize,
        /// Nominal yang ditolak.
        amount: Idr,
    },
    /// Jumlah debit tidak sama dengan jumlah kredit.
    Unbalanced {
        /// Jumlah baris debit.
        debit: Idr,
        /// Jumlah baris kredit.
        credit: Idr,
    },
    /// Jumlah nominal meluap `i64`/`bigint`.
    Overflow,
    /// Jumlah baris melebihi [`MAX_LINES`].
    TooManyLines(usize),
    /// Keterangan kosong, memuat NUL (ditolak PostgreSQL), atau melebihi [`DESCRIPTION_MAX_CHARS`].
    InvalidDescription,
    /// Jurnal yang hendak dibalik adalah jurnal pembalik (KEPUTUSAN-702).
    ReversalOfReversal {
        /// ID jurnal pembalik yang hendak dibalik.
        entry_id: Uuid,
    },
    /// Waktu pembalik mendahului waktu jurnal asal (gagal-tertutup; aturan bisnisnya `[TIDAK DIKETAHUI]`,
    /// KEPUTUSAN-708).
    ReversalBeforeOriginal {
        /// ID jurnal asal.
        entry_id: Uuid,
    },
    /// Jurnal asal yang dibaca tidak konsisten (baris tidak seimbang atau tidak sama dengan total kepala).
    InconsistentOriginal {
        /// ID jurnal asal.
        entry_id: Uuid,
    },
    /// Kejadian sumber tidak cocok dengan jenis jurnal, atau jenis itu belum punya pemetaan kolom rujukan
    /// (`platform_obligation_recorded`: `[TIDAK DIKETAHUI]`, KEPUTUSAN-707). Tanpa rujukan yang benar jurnal tidak
    /// boleh ditulis, karena tabel T tidak dapat di-backfill (TD-131).
    SourceMismatch(EntryType),
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLines => f.write_str("jurnal tanpa baris"),
            Self::MissingSide(s) => write!(f, "jurnal tanpa baris {}", s.as_str()),
            // Tanpa nominal di teks galat (kelas Keu, DD §0.4): Display dapat masuk log; nominal tetap ada di field.
            Self::NonPositiveAmount { index, .. } => {
                write!(f, "nominal baris {index} tidak positif")
            }
            Self::Unbalanced { .. } => f.write_str("jurnal tidak seimbang"),
            Self::Overflow => f.write_str("luapan aritmetika uang di jurnal"),
            Self::TooManyLines(n) => write!(f, "jurnal {n} baris melebihi batas {MAX_LINES}"),
            Self::InvalidDescription => {
                f.write_str("keterangan jurnal kosong atau terlalu panjang")
            }
            Self::ReversalOfReversal { entry_id } => {
                write!(f, "jurnal pembalik {entry_id} tidak dapat dibalik")
            }
            Self::ReversalBeforeOriginal { entry_id } => {
                write!(f, "pembalik mendahului jurnal asal {entry_id}")
            }
            Self::InconsistentOriginal { entry_id } => {
                write!(f, "jurnal asal {entry_id} tidak konsisten")
            }
            Self::SourceMismatch(t) => {
                write!(
                    f,
                    "kejadian sumber tidak cocok dengan jurnal {}",
                    t.as_str()
                )
            }
        }
    }
}

impl std::error::Error for JournalError {}

impl From<MoneyError> for JournalError {
    fn from(_: MoneyError) -> Self {
        Self::Overflow
    }
}

/// Kunci idempotensi jurnal (`journal_entry.idempotency_key`, UQ): job yang diulang tidak membuat jurnal
/// ganda. Hanya dibentuk pustaka: `<entry_type>:<uuid kejadian sumber>` untuk jurnal asal ([`new_entry`]) dan
/// `reversal:<id jurnal asal>` untuk pembalik ([`reversal_of`]), sehingga tidak dapat memuat teks bebas dan satu
/// kejadian sumber hanya punya satu kunci per jenis (KEPUTUSAN-709).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    fn of(entry_type: &str, source_id: Uuid) -> Self {
        Self(format!("{entry_type}:{source_id}"))
    }

    /// Nilai kolom database.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Kolom rujukan kejadian di kepala jurnal (`journal_entry`, DD A13.2; TD-131). Jurnal asal mengisinya dari
/// [`Source`]; pembalik menyalin milik jurnal asal (KEPUTUSAN-707: `reversal` = sama dengan jurnal asal).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct References {
    /// `patient_order_id`.
    pub patient_order_id: Option<Uuid>,
    /// `payment_capture_id`.
    pub payment_capture_id: Option<Uuid>,
    /// `refund_id`.
    pub refund_id: Option<Uuid>,
    /// `partner_obligation_id`.
    pub partner_obligation_id: Option<Uuid>,
}

/// Kejadian sumber jurnal asal. Menentukan kolom rujukan yang wajib terisi dan UUID kunci idempotensi
/// (usulan KEPUTUSAN-707 opsi A, KEPUTUSAN-709, TD-166). Konsistensi antarkolom (refund dan tangkapan milik pesanan
/// itu, kewajiban milik refund itu) dijaga FK komposit database (migrasi `20261227300000`).
///
/// Syarat pemanggil (KEPUTUSAN-709, review keamanan US-803 irisan 2 L-1): setiap UUID WAJIB `id` baris yang dibuat
/// server di transaksi yang sama atau sebelumnya, tidak pernah dari body, path, query, atau header permintaan.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `payment_received`, `split_reported`: `patient_order_id` + `payment_capture_id`; kunci = `payment_capture_id`.
    Capture {
        /// `patient_order.id`.
        patient_order_id: Uuid,
        /// `payment_capture.id`.
        payment_capture_id: Uuid,
    },
    /// `refund_created`, `refund_succeeded`: `patient_order_id` + `refund_id`; kunci = `refund_id`.
    Refund {
        /// `patient_order.id`.
        patient_order_id: Uuid,
        /// `refund.id`.
        refund_id: Uuid,
    },
    /// `partner_obligation_recorded`, `partner_obligation_settled`: `partner_obligation_id` + `refund_id`
    /// (`partner_obligation.refund_id` wajib, DD A14.11); kunci = `partner_obligation_id`.
    PartnerObligation {
        /// `partner_obligation.id`.
        partner_obligation_id: Uuid,
        /// `refund.id` asal kewajiban.
        refund_id: Uuid,
    },
}

impl Source {
    /// `true` bila sumber ini sah untuk jenis jurnal itu. `platform_obligation_recorded` tidak pernah sah sampai
    /// kolom rujukannya ditetapkan (`[TIDAK DIKETAHUI]`, KEPUTUSAN-707).
    pub const fn fits(self, entry_type: EntryType) -> bool {
        matches!(
            (self, entry_type),
            (
                Self::Capture { .. },
                EntryType::PaymentReceived | EntryType::SplitReported
            ) | (
                Self::Refund { .. },
                EntryType::RefundCreated | EntryType::RefundSucceeded
            ) | (
                Self::PartnerObligation { .. },
                EntryType::PartnerObligationRecorded | EntryType::PartnerObligationSettled
            )
        )
    }

    /// UUID kunci idempotensi = kolom rujukan utama (TD-166).
    const fn key_id(self) -> Uuid {
        match self {
            Self::Capture {
                payment_capture_id, ..
            } => payment_capture_id,
            Self::Refund { refund_id, .. } => refund_id,
            Self::PartnerObligation {
                partner_obligation_id,
                ..
            } => partner_obligation_id,
        }
    }

    /// Kolom rujukan yang ditulis.
    pub const fn references(self) -> References {
        match self {
            Self::Capture {
                patient_order_id,
                payment_capture_id,
            } => References {
                patient_order_id: Some(patient_order_id),
                payment_capture_id: Some(payment_capture_id),
                refund_id: None,
                partner_obligation_id: None,
            },
            Self::Refund {
                patient_order_id,
                refund_id,
            } => References {
                patient_order_id: Some(patient_order_id),
                payment_capture_id: None,
                refund_id: Some(refund_id),
                partner_obligation_id: None,
            },
            Self::PartnerObligation {
                partner_obligation_id,
                refund_id,
            } => References {
                patient_order_id: None,
                payment_capture_id: None,
                refund_id: Some(refund_id),
                partner_obligation_id: Some(partner_obligation_id),
            },
        }
    }
}

/// Baris masukan pemanggil (sebelum diberi nomor).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LineDraft {
    /// `journal_account.id` (akun aktif; diperiksa repository saat menulis).
    pub account_id: Uuid,
    /// Sisi.
    pub side: Side,
    /// Nominal, wajib positif.
    pub amount: Idr,
}

impl LineDraft {
    /// Baris debit.
    pub const fn debit(account_id: Uuid, amount: Idr) -> Self {
        Self {
            account_id,
            side: Side::Debit,
            amount,
        }
    }

    /// Baris kredit.
    pub const fn credit(account_id: Uuid, amount: Idr) -> Self {
        Self {
            account_id,
            side: Side::Credit,
            amount,
        }
    }
}

/// Baris jurnal bernomor (`journal_line`), baik draf yang tervalidasi maupun hasil baca dari database.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// `line_no`, mulai 1 sesuai urutan masukan.
    pub line_no: i16,
    /// `journal_account_id`.
    pub account_id: Uuid,
    /// `side`.
    pub side: Side,
    /// `amount_idr` (> 0).
    pub amount: Idr,
}

/// Jenis draf: jurnal asal atau pembalik atas jurnal tertentu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Jurnal asal untuk satu kejadian uang.
    Original(EntryType),
    /// Jurnal pembalik (`entry_type = 'reversal'`, `reverses_journal_entry_id = of`).
    Reversal {
        /// Jurnal yang dibalik.
        of: Uuid,
    },
}

impl EntryKind {
    /// Nilai `journal_entry.entry_type`.
    pub const fn entry_type_str(self) -> &'static str {
        match self {
            Self::Original(t) => t.as_str(),
            Self::Reversal { .. } => REVERSAL_ENTRY_TYPE,
        }
    }

    /// Nilai `journal_entry.reverses_journal_entry_id`.
    pub const fn reverses(self) -> Option<Uuid> {
        match self {
            Self::Original(_) => None,
            Self::Reversal { of } => Some(of),
        }
    }
}

/// Draf jurnal yang **pasti seimbang**. Hanya dapat dibuat lewat [`new_entry`] atau [`reversal_of`]; field
/// privat supaya draf tidak dapat diubah setelah divalidasi.
#[derive(Clone, PartialEq, Eq)]
pub struct EntryDraft {
    kind: EntryKind,
    occurred_at: OffsetDateTime,
    description: &'static str,
    idempotency_key: IdempotencyKey,
    references: References,
    total: Idr,
    lines: Vec<Line>,
}

impl EntryDraft {
    /// Jenis jurnal.
    pub fn kind(&self) -> EntryKind {
        self.kind
    }
    /// Waktu kejadian uang (`occurred_at` kepala dan setiap baris).
    pub fn occurred_at(&self) -> OffsetDateTime {
        self.occurred_at
    }
    /// Keterangan (teks konstan dari kode).
    pub fn description(&self) -> &'static str {
        self.description
    }
    /// Kunci idempotensi.
    pub fn idempotency_key(&self) -> &IdempotencyKey {
        &self.idempotency_key
    }
    /// Kolom rujukan kejadian.
    pub fn references(&self) -> References {
        self.references
    }
    /// Total debit = total kredit (`total_debit_idr` = `total_credit_idr`).
    pub fn total(&self) -> Idr {
        self.total
    }
    /// Baris bernomor 1..n sesuai urutan masukan.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }
}

/// Jurnal yang sudah tersimpan, sebagaimana dibaca repository (sumber jurnal pembalik).
#[derive(Clone, PartialEq, Eq)]
pub struct PostedEntry {
    /// `journal_entry.id`.
    pub id: Uuid,
    /// Jenis jurnal tersimpan.
    pub kind: EntryKind,
    /// `occurred_at` tersimpan.
    pub occurred_at: OffsetDateTime,
    /// `total_debit_idr` (= `total_credit_idr`, CHECK kepala).
    pub total: Idr,
    /// Kolom rujukan tersimpan (disalin ke pembalik).
    pub references: References,
    /// Baris tersimpan, urut `line_no`.
    pub lines: Vec<Line>,
}

/// Membentuk draf jurnal asal yang seimbang dari baris masukan. `source` = kejadian sumber; kolom rujukan dan kunci
/// idempotensi `<entry_type>:<uuid rujukan utama>` dibentuk dari sini (TD-166), jadi kunci tidak dapat merujuk
/// kejadian lain daripada kolom rujukannya.
///
/// Syarat pemanggil (KEPUTUSAN-709, review keamanan US-803 irisan 2 L-1): setiap UUID di `source` WAJIB `id` baris
/// yang dibuat server di transaksi yang sama atau sebelumnya (misalnya `payment_capture.id`), tidak pernah dari body,
/// path, query, atau header permintaan. Tipe `Uuid` tidak membuktikan asalnya; UUID dari klien memungkinkan pihak lain
/// memakai kunci lebih dulu sehingga posting sah gagal `IdempotencyConflict`. FK database menolak UUID yang tidak
/// merujuk baris yang ada atau milik pesanan lain.
///
/// Ditolak [`JournalError::SourceMismatch`] bila `source` tidak cocok dengan `entry_type` ([`Source::fits`]).
pub fn new_entry(
    entry_type: EntryType,
    source: Source,
    occurred_at: OffsetDateTime,
    description: &'static str,
    lines: &[LineDraft],
) -> Result<EntryDraft, JournalError> {
    if !source.fits(entry_type) {
        return Err(JournalError::SourceMismatch(entry_type));
    }
    build(
        EntryKind::Original(entry_type),
        occurred_at,
        description,
        IdempotencyKey::of(entry_type.as_str(), source.key_id()),
        source.references(),
        lines,
    )
}

/// Membentuk draf jurnal pembalik atas `original`: baris sama dengan sisi terbalik, urutan sama, total sama
/// (ADR-004, AB-26, AB-31). `occurred_at` = waktu koreksi, bukan waktu jurnal asal. Kunci idempotensi
/// `reversal:<id jurnal asal>`: satu jurnal hanya punya satu pembalik, jadi percobaan ulang selalu berkunci sama.
///
/// Ditolak bila `original` sendiri jurnal pembalik ([`JournalError::ReversalOfReversal`], KEPUTUSAN-702), bila
/// `occurred_at` mendahului jurnal asal ([`JournalError::ReversalBeforeOriginal`]), atau bila baris yang dibaca tidak seimbang atau tidak sama dengan total kepala
/// ([`JournalError::InconsistentOriginal`]; seharusnya mustahil karena lapis 1-2 database).
pub fn reversal_of(
    original: &PostedEntry,
    occurred_at: OffsetDateTime,
    description: &'static str,
) -> Result<EntryDraft, JournalError> {
    if let EntryKind::Reversal { .. } = original.kind {
        return Err(JournalError::ReversalOfReversal {
            entry_id: original.id,
        });
    }
    if occurred_at < original.occurred_at {
        return Err(JournalError::ReversalBeforeOriginal {
            entry_id: original.id,
        });
    }
    let inconsistent = JournalError::InconsistentOriginal {
        entry_id: original.id,
    };
    let numbered_in_order = original
        .lines
        .iter()
        .zip(1..=i16::MAX)
        .all(|(l, n)| l.line_no == n);
    if !numbered_in_order {
        return Err(inconsistent);
    }
    match balanced_total(original.lines.iter().map(|l| (l.side, l.amount))) {
        Ok(total) if total == original.total => {}
        _ => return Err(inconsistent),
    }
    let mirrored: Vec<LineDraft> = original
        .lines
        .iter()
        .map(|l| LineDraft {
            account_id: l.account_id,
            side: l.side.opposite(),
            amount: l.amount,
        })
        .collect();
    build(
        EntryKind::Reversal { of: original.id },
        occurred_at,
        description,
        IdempotencyKey::of(REVERSAL_ENTRY_TYPE, original.id),
        original.references,
        &mirrored,
    )
}

fn build(
    kind: EntryKind,
    occurred_at: OffsetDateTime,
    description: &'static str,
    idempotency_key: IdempotencyKey,
    references: References,
    lines: &[LineDraft],
) -> Result<EntryDraft, JournalError> {
    let trimmed = description.trim();
    if trimmed.is_empty()
        || description.contains('\0')
        || description.chars().count() > DESCRIPTION_MAX_CHARS
    {
        return Err(JournalError::InvalidDescription);
    }
    if lines.len() > MAX_LINES {
        return Err(JournalError::TooManyLines(lines.len()));
    }
    let total = balanced_total(lines.iter().map(|l| (l.side, l.amount)))?;
    let numbered = lines
        .iter()
        .zip(1..=i16::MAX)
        .map(|(l, line_no)| Line {
            line_no,
            account_id: l.account_id,
            side: l.side,
            amount: l.amount,
        })
        .collect();
    Ok(EntryDraft {
        kind,
        occurred_at,
        description,
        idempotency_key,
        references,
        total,
        lines: numbered,
    })
}

/// Memeriksa baris (tidak kosong, nominal positif, kedua sisi ada, seimbang) dan mengembalikan total satu sisi.
fn balanced_total(lines: impl Iterator<Item = (Side, Idr)>) -> Result<Idr, JournalError> {
    let mut debit = Idr::ZERO;
    let mut credit = Idr::ZERO;
    let mut debit_lines = 0_usize;
    let mut credit_lines = 0_usize;
    for (index, (side, amount)) in lines.enumerate() {
        if amount <= Idr::ZERO {
            return Err(JournalError::NonPositiveAmount { index, amount });
        }
        match side {
            Side::Debit => {
                debit = debit.checked_add(amount)?;
                debit_lines += 1;
            }
            Side::Credit => {
                credit = credit.checked_add(amount)?;
                credit_lines += 1;
            }
        }
    }
    if debit_lines == 0 && credit_lines == 0 {
        return Err(JournalError::NoLines);
    }
    if debit_lines == 0 {
        return Err(JournalError::MissingSide(Side::Debit));
    }
    if credit_lines == 0 {
        return Err(JournalError::MissingSide(Side::Credit));
    }
    if debit != credit {
        return Err(JournalError::Unbalanced { debit, credit });
    }
    Ok(debit)
}

/// Nominal (kelas Keu) dan kunci idempotensi tidak pernah tercetak lewat `Debug` (review keamanan US-803 T-05).
struct Redacted;

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Debug for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLines => f.write_str("NoLines"),
            Self::MissingSide(s) => f.debug_tuple("MissingSide").field(s).finish(),
            Self::NonPositiveAmount { index, .. } => f
                .debug_struct("NonPositiveAmount")
                .field("index", index)
                .field("amount", &Redacted)
                .finish(),
            Self::Unbalanced { .. } => f
                .debug_struct("Unbalanced")
                .field("debit", &Redacted)
                .field("credit", &Redacted)
                .finish(),
            Self::Overflow => f.write_str("Overflow"),
            Self::TooManyLines(n) => f.debug_tuple("TooManyLines").field(n).finish(),
            Self::InvalidDescription => f.write_str("InvalidDescription"),
            Self::ReversalOfReversal { entry_id } => f
                .debug_struct("ReversalOfReversal")
                .field("entry_id", entry_id)
                .finish(),
            Self::ReversalBeforeOriginal { entry_id } => f
                .debug_struct("ReversalBeforeOriginal")
                .field("entry_id", entry_id)
                .finish(),
            Self::InconsistentOriginal { entry_id } => f
                .debug_struct("InconsistentOriginal")
                .field("entry_id", entry_id)
                .finish(),
            Self::SourceMismatch(t) => f.debug_tuple("SourceMismatch").field(t).finish(),
        }
    }
}

impl fmt::Debug for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IdempotencyKey").field(&Redacted).finish()
    }
}

impl fmt::Debug for LineDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineDraft")
            .field("account_id", &self.account_id)
            .field("side", &self.side)
            .field("amount", &Redacted)
            .finish()
    }
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("line_no", &self.line_no)
            .field("account_id", &self.account_id)
            .field("side", &self.side)
            .field("amount", &Redacted)
            .finish()
    }
}

impl fmt::Debug for EntryDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntryDraft")
            .field("kind", &self.kind)
            .field("occurred_at", &self.occurred_at)
            .field("description", &self.description)
            .field("idempotency_key", &self.idempotency_key)
            .field("references", &self.references)
            .field("total", &Redacted)
            .field("lines", &self.lines)
            .finish()
    }
}

impl fmt::Debug for PostedEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostedEntry")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("occurred_at", &self.occurred_at)
            .field("total", &Redacted)
            .field("references", &self.references)
            .field("lines", &self.lines)
            .finish()
    }
}

/// Rujukan memuat UUID kunci idempotensi (TD-166), jadi ikut disamarkan seperti kunci (review keamanan US-803 T-05);
/// hanya kolom yang terisi yang disebut.
impl fmt::Debug for References {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("References");
        for (name, v) in [
            ("patient_order_id", self.patient_order_id),
            ("payment_capture_id", self.payment_capture_id),
            ("refund_id", self.refund_id),
            ("partner_obligation_id", self.partner_obligation_id),
        ] {
            if v.is_some() {
                d.field(name, &Redacted);
            }
        }
        d.finish()
    }
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Capture { .. } => "Capture",
            Self::Refund { .. } => "Refund",
            Self::PartnerObligation { .. } => "PartnerObligation",
        };
        f.debug_tuple(name).field(&Redacted).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const AT: OffsetDateTime = datetime!(2026-12-01 03:00 UTC);
    const LATER: OffsetDateTime = datetime!(2026-12-02 02:00 UTC);

    fn acc(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    const SRC: Uuid = Uuid::from_u128(0x5c);
    const ORDER: Uuid = Uuid::from_u128(0x0d);

    /// Sumber yang cocok untuk jenis itu, dengan rujukan utama `id`.
    fn src_of(t: EntryType, id: Uuid) -> Source {
        match t {
            EntryType::PaymentReceived | EntryType::SplitReported => Source::Capture {
                patient_order_id: ORDER,
                payment_capture_id: id,
            },
            EntryType::RefundCreated | EntryType::RefundSucceeded => Source::Refund {
                patient_order_id: ORDER,
                refund_id: id,
            },
            EntryType::PartnerObligationRecorded
            | EntryType::PartnerObligationSettled
            | EntryType::PlatformObligationRecorded => Source::PartnerObligation {
                partner_obligation_id: id,
                refund_id: ORDER,
            },
        }
    }

    fn src(t: EntryType) -> Source {
        src_of(t, SRC)
    }

    fn payment_lines() -> Vec<LineDraft> {
        vec![
            LineDraft::debit(acc(1), Idr::new(110_000)),
            LineDraft::credit(acc(2), Idr::new(100_000)),
            LineDraft::credit(acc(3), Idr::new(10_000)),
        ]
    }

    fn posted(draft: &EntryDraft, id: u128) -> PostedEntry {
        PostedEntry {
            id: Uuid::from_u128(id),
            kind: draft.kind(),
            occurred_at: draft.occurred_at(),
            total: draft.total(),
            references: draft.references(),
            lines: draft.lines().to_vec(),
        }
    }

    #[test]
    fn balanced_entry_is_numbered_and_totalled() {
        let d = new_entry(
            EntryType::PaymentReceived,
            src(EntryType::PaymentReceived),
            AT,
            "Pembayaran diterima",
            &payment_lines(),
        )
        .unwrap();
        assert_eq!(d.total(), Idr::new(110_000));
        assert_eq!(d.kind().entry_type_str(), "payment_received");
        assert_eq!(d.kind().reverses(), None);
        assert_eq!(d.occurred_at(), AT);
        assert_eq!(d.description(), "Pembayaran diterima");
        assert_eq!(
            d.idempotency_key().as_str(),
            "payment_received:00000000-0000-0000-0000-00000000005c"
        );
        let nos: Vec<i16> = d.lines().iter().map(|l| l.line_no).collect();
        assert_eq!(nos, vec![1, 2, 3]);
        assert_eq!(d.lines()[1].side, Side::Credit);
        assert_eq!(d.lines()[1].account_id, acc(2));
    }

    // trace: ADR-015 butir 4 (jurnal seimbang diperiksa di aplikasi)
    #[test]
    fn unbalanced_is_rejected() {
        let lines = [
            LineDraft::debit(acc(1), Idr::new(100)),
            LineDraft::credit(acc(2), Idr::new(99)),
        ];
        let e = new_entry(
            EntryType::SplitReported,
            src(EntryType::SplitReported),
            AT,
            "x",
            &lines,
        )
        .unwrap_err();
        assert_eq!(
            e,
            JournalError::Unbalanced {
                debit: Idr::new(100),
                credit: Idr::new(99)
            }
        );
    }

    #[test]
    fn rounding_residue_of_one_rupiah_is_rejected_not_absorbed() {
        // 100000 dibagi tiga dengan pembulatan ke bawah = 33333 x 3 = 99999: jurnal timpang Rp1 ditolak, tidak
        // pernah "disesuaikan" diam-diam oleh pustaka.
        let lines = [
            LineDraft::debit(acc(1), Idr::new(100_000)),
            LineDraft::credit(acc(2), Idr::new(33_333)),
            LineDraft::credit(acc(3), Idr::new(33_333)),
            LineDraft::credit(acc(4), Idr::new(33_333)),
        ];
        let e = new_entry(
            EntryType::SplitReported,
            src(EntryType::SplitReported),
            AT,
            "x",
            &lines,
        )
        .unwrap_err();
        assert_eq!(
            e,
            JournalError::Unbalanced {
                debit: Idr::new(100_000),
                credit: Idr::new(99_999)
            }
        );
        // Sisa ditempatkan eksplisit oleh pemanggil (33334) = seimbang.
        let fixed = [
            LineDraft::debit(acc(1), Idr::new(100_000)),
            LineDraft::credit(acc(2), Idr::new(33_334)),
            LineDraft::credit(acc(3), Idr::new(33_333)),
            LineDraft::credit(acc(4), Idr::new(33_333)),
        ];
        assert!(
            new_entry(
                EntryType::SplitReported,
                src(EntryType::SplitReported),
                AT,
                "x",
                &fixed
            )
            .is_ok()
        );
    }

    #[test]
    fn empty_and_one_sided_are_rejected() {
        assert_eq!(
            new_entry(
                EntryType::RefundCreated,
                src(EntryType::RefundCreated),
                AT,
                "x",
                &[]
            )
            .unwrap_err(),
            JournalError::NoLines
        );
        let only_debit = [LineDraft::debit(acc(1), Idr::new(5))];
        assert_eq!(
            new_entry(
                EntryType::RefundCreated,
                src(EntryType::RefundCreated),
                AT,
                "x",
                &only_debit
            )
            .unwrap_err(),
            JournalError::MissingSide(Side::Credit)
        );
        let only_credit = [
            LineDraft::credit(acc(1), Idr::new(5)),
            LineDraft::credit(acc(2), Idr::new(5)),
        ];
        assert_eq!(
            new_entry(
                EntryType::RefundCreated,
                src(EntryType::RefundCreated),
                AT,
                "x",
                &only_credit
            )
            .unwrap_err(),
            JournalError::MissingSide(Side::Debit)
        );
    }

    #[test]
    fn zero_and_negative_amounts_are_rejected() {
        for bad in [0_i64, -1, i64::MIN] {
            let lines = [
                LineDraft::debit(acc(1), Idr::new(10)),
                LineDraft::credit(acc(2), Idr::new(bad)),
                LineDraft::credit(acc(3), Idr::new(10)),
            ];
            assert_eq!(
                new_entry(
                    EntryType::RefundCreated,
                    src(EntryType::RefundCreated),
                    AT,
                    "x",
                    &lines
                )
                .unwrap_err(),
                JournalError::NonPositiveAmount {
                    index: 1,
                    amount: Idr::new(bad)
                },
                "{bad}"
            );
        }
    }

    #[test]
    fn sum_overflow_is_an_error() {
        let lines = [
            LineDraft::debit(acc(1), Idr::new(i64::MAX)),
            LineDraft::debit(acc(2), Idr::new(1)),
            LineDraft::credit(acc(3), Idr::new(1)),
        ];
        assert_eq!(
            new_entry(
                EntryType::PaymentReceived,
                src(EntryType::PaymentReceived),
                AT,
                "x",
                &lines
            )
            .unwrap_err(),
            JournalError::Overflow
        );
        // Tepat i64::MAX di kedua sisi masih sah (muat di bigint).
        let max = [
            LineDraft::debit(acc(1), Idr::new(i64::MAX)),
            LineDraft::credit(acc(2), Idr::new(i64::MAX - 1)),
            LineDraft::credit(acc(3), Idr::new(1)),
        ];
        assert_eq!(
            new_entry(
                EntryType::PaymentReceived,
                src(EntryType::PaymentReceived),
                AT,
                "x",
                &max
            )
            .unwrap()
            .total(),
            Idr::new(i64::MAX)
        );
    }

    #[test]
    fn too_many_lines_is_rejected_and_limit_is_accepted() {
        let mut lines = vec![LineDraft::credit(acc(2), Idr::new(MAX_LINES as i64 - 1))];
        lines.extend(std::iter::repeat_n(
            LineDraft::debit(acc(1), Idr::new(1)),
            MAX_LINES - 1,
        ));
        let ok = new_entry(
            EntryType::SplitReported,
            src(EntryType::SplitReported),
            AT,
            "x",
            &lines,
        )
        .unwrap();
        assert_eq!(ok.lines().last().unwrap().line_no, i16::MAX);
        lines.push(LineDraft::debit(acc(1), Idr::new(1)));
        assert_eq!(
            new_entry(
                EntryType::SplitReported,
                src(EntryType::SplitReported),
                AT,
                "x",
                &lines
            )
            .unwrap_err(),
            JournalError::TooManyLines(MAX_LINES + 1)
        );
    }

    #[test]
    fn description_must_be_non_blank_and_bounded() {
        let lines = payment_lines();
        for bad in ["", "   ", "a\0b"] {
            assert_eq!(
                new_entry(
                    EntryType::PaymentReceived,
                    src(EntryType::PaymentReceived),
                    AT,
                    bad,
                    &lines
                )
                .unwrap_err(),
                JournalError::InvalidDescription
            );
        }
        let long: &'static str = Box::leak("a".repeat(DESCRIPTION_MAX_CHARS + 1).into_boxed_str());
        assert_eq!(
            new_entry(
                EntryType::PaymentReceived,
                src(EntryType::PaymentReceived),
                AT,
                long,
                &lines
            )
            .unwrap_err(),
            JournalError::InvalidDescription
        );
        let edge: &'static str = Box::leak("é".repeat(DESCRIPTION_MAX_CHARS).into_boxed_str());
        assert!(
            new_entry(
                EntryType::PaymentReceived,
                src(EntryType::PaymentReceived),
                AT,
                edge,
                &lines
            )
            .is_ok()
        );
    }

    // trace: KEPUTUSAN-709
    #[test]
    fn idempotency_keys_are_derived_from_type_and_source_only() {
        let lines = payment_lines();
        let a = new_entry(
            EntryType::RefundCreated,
            src(EntryType::RefundCreated),
            AT,
            "x",
            &lines,
        )
        .unwrap();
        let b = new_entry(
            EntryType::RefundCreated,
            src(EntryType::RefundCreated),
            LATER,
            "y",
            &lines,
        )
        .unwrap();
        let c = new_entry(
            EntryType::RefundSucceeded,
            src(EntryType::RefundSucceeded),
            AT,
            "x",
            &lines,
        )
        .unwrap();
        // Kejadian sumber sama = kunci sama walau isi lain (isi lain = konflik idempotensi di repository).
        assert_eq!(a.idempotency_key(), b.idempotency_key());
        assert_ne!(a.idempotency_key(), c.idempotency_key());
        let r = reversal_of(&posted(&a, 0x77), LATER, "z").unwrap();
        assert_eq!(
            r.idempotency_key().as_str(),
            "reversal:00000000-0000-0000-0000-000000000077"
        );
        for t in EntryType::ALL
            .into_iter()
            .filter(|t| *t != EntryType::PlatformObligationRecorded)
        {
            let k = new_entry(t, src_of(t, Uuid::max()), AT, "x", &lines).unwrap();
            let k = k.idempotency_key().as_str();
            assert!(k.len() <= IDEMPOTENCY_KEY_MAX_CHARS);
            assert!(k.bytes().all(|b| b.is_ascii_graphic()), "{k}");
        }
    }

    // trace: KEPUTUSAN-708 (gagal-tertutup sampai diputuskan)
    #[test]
    fn reversal_before_original_is_rejected_and_same_instant_is_accepted() {
        let p = posted(
            &new_entry(
                EntryType::RefundCreated,
                src(EntryType::RefundCreated),
                AT,
                "x",
                &payment_lines(),
            )
            .unwrap(),
            9,
        );
        let early = AT - time::Duration::microseconds(1);
        assert_eq!(
            reversal_of(&p, early, "y").unwrap_err(),
            JournalError::ReversalBeforeOriginal {
                entry_id: Uuid::from_u128(9)
            }
        );
        assert!(reversal_of(&p, AT, "y").is_ok());
    }

    // trace: US-803 AC3 (koreksi sebagai entri pembalik), ADR-004
    #[test]
    fn reversal_mirrors_original_lines() {
        let orig = new_entry(
            EntryType::PaymentReceived,
            src(EntryType::PaymentReceived),
            AT,
            "Pembayaran diterima",
            &payment_lines(),
        )
        .unwrap();
        let p = posted(&orig, 77);
        let rev = reversal_of(&p, LATER, "Koreksi pembayaran").unwrap();
        assert_eq!(
            rev.kind(),
            EntryKind::Reversal {
                of: Uuid::from_u128(77)
            }
        );
        assert_eq!(rev.kind().entry_type_str(), REVERSAL_ENTRY_TYPE);
        assert_eq!(rev.kind().reverses(), Some(Uuid::from_u128(77)));
        assert_eq!(rev.total(), orig.total());
        assert_eq!(rev.occurred_at(), LATER);
        assert_eq!(rev.lines().len(), orig.lines().len());
        for (r, o) in rev.lines().iter().zip(orig.lines()) {
            assert_eq!(r.line_no, o.line_no);
            assert_eq!(r.account_id, o.account_id);
            assert_eq!(r.amount, o.amount);
            assert_eq!(r.side, o.side.opposite());
        }
    }

    // trace: US-803 AC3, KEPUTUSAN-702
    #[test]
    fn reversal_of_a_reversal_is_rejected() {
        let orig = new_entry(
            EntryType::RefundCreated,
            src(EntryType::RefundCreated),
            AT,
            "x",
            &payment_lines(),
        )
        .unwrap();
        let rev = reversal_of(&posted(&orig, 1), LATER, "y").unwrap();
        let posted_rev = posted(&rev, 2);
        assert_eq!(
            reversal_of(&posted_rev, LATER, "z").unwrap_err(),
            JournalError::ReversalOfReversal {
                entry_id: Uuid::from_u128(2)
            }
        );
    }

    #[test]
    fn inconsistent_original_is_rejected() {
        let orig = new_entry(
            EntryType::RefundCreated,
            src(EntryType::RefundCreated),
            AT,
            "x",
            &payment_lines(),
        )
        .unwrap();
        let inconsistent = JournalError::InconsistentOriginal {
            entry_id: Uuid::from_u128(5),
        };
        // Total kepala tidak sama dengan baris.
        let mut p = posted(&orig, 5);
        p.total = Idr::new(1);
        assert_eq!(reversal_of(&p, LATER, "y").unwrap_err(), inconsistent);
        // Baris hilang (tidak seimbang).
        let mut p = posted(&orig, 5);
        p.lines.pop();
        assert_eq!(reversal_of(&p, LATER, "y").unwrap_err(), inconsistent);
        // Nomor baris tidak berurutan.
        let mut p = posted(&orig, 5);
        p.lines.swap(0, 1);
        assert_eq!(reversal_of(&p, LATER, "y").unwrap_err(), inconsistent);
        // Tanpa baris.
        let mut p = posted(&orig, 5);
        p.lines.clear();
        assert_eq!(reversal_of(&p, LATER, "y").unwrap_err(), inconsistent);
    }

    // trace: TD-131, KEPUTUSAN-707 (usulan opsi A, gagal-tertutup)
    #[test]
    fn source_must_fit_the_entry_type_and_undecided_types_are_rejected() {
        let lines = payment_lines();
        let refund = Source::Refund {
            patient_order_id: ORDER,
            refund_id: SRC,
        };
        let capture = Source::Capture {
            patient_order_id: ORDER,
            payment_capture_id: SRC,
        };
        let obligation = Source::PartnerObligation {
            partner_obligation_id: SRC,
            refund_id: ORDER,
        };
        for (t, s) in [
            (EntryType::PaymentReceived, refund),
            (EntryType::SplitReported, obligation),
            (EntryType::RefundCreated, capture),
            (EntryType::RefundSucceeded, obligation),
            (EntryType::PartnerObligationRecorded, refund),
            (EntryType::PartnerObligationSettled, capture),
            (EntryType::PlatformObligationRecorded, refund),
            (EntryType::PlatformObligationRecorded, capture),
            (EntryType::PlatformObligationRecorded, obligation),
        ] {
            assert_eq!(
                new_entry(t, s, AT, "x", &lines).unwrap_err(),
                JournalError::SourceMismatch(t)
            );
        }
    }

    // trace: TD-166 (kunci idempotensi terikat ke kolom rujukan), DD A13.2
    #[test]
    fn key_uuid_is_the_primary_reference_column() {
        let lines = payment_lines();
        let (a, b) = (Uuid::from_u128(0xa1), Uuid::from_u128(0xb2));
        let cases = [
            (
                EntryType::PaymentReceived,
                Source::Capture {
                    patient_order_id: a,
                    payment_capture_id: b,
                },
                References {
                    patient_order_id: Some(a),
                    payment_capture_id: Some(b),
                    ..References::default()
                },
            ),
            (
                EntryType::RefundSucceeded,
                Source::Refund {
                    patient_order_id: a,
                    refund_id: b,
                },
                References {
                    patient_order_id: Some(a),
                    refund_id: Some(b),
                    ..References::default()
                },
            ),
            (
                EntryType::PartnerObligationRecorded,
                Source::PartnerObligation {
                    partner_obligation_id: b,
                    refund_id: a,
                },
                References {
                    refund_id: Some(a),
                    partner_obligation_id: Some(b),
                    ..References::default()
                },
            ),
        ];
        for (t, s, refs) in cases {
            let d = new_entry(t, s, AT, "x", &lines).unwrap();
            assert_eq!(d.references(), refs);
            assert_eq!(d.idempotency_key().as_str(), format!("{}:{b}", t.as_str()));
        }
    }

    // trace: KEPUTUSAN-707 (`reversal` = rujukan jurnal asal), ADR-004
    #[test]
    fn reversal_copies_the_original_references() {
        let orig = new_entry(
            EntryType::RefundCreated,
            src(EntryType::RefundCreated),
            AT,
            "x",
            &payment_lines(),
        )
        .unwrap();
        let rev = reversal_of(&posted(&orig, 3), LATER, "y").unwrap();
        assert_eq!(rev.references(), orig.references());
        assert_eq!(rev.references().refund_id, Some(SRC));
    }

    #[test]
    fn enums_round_trip_database_values() {
        for t in EntryType::ALL {
            assert_eq!(EntryType::parse(t.as_str()), Some(t));
        }
        assert_eq!(EntryType::parse(REVERSAL_ENTRY_TYPE), None);
        assert_eq!(EntryType::parse("adjustment"), None);
        for s in [Side::Debit, Side::Credit] {
            assert_eq!(Side::parse(s.as_str()), Some(s));
            assert_eq!(s.opposite().opposite(), s);
        }
        assert_eq!(Side::parse("kiri"), None);
    }

    // trace: review keamanan US-803 T-05
    #[test]
    fn debug_never_prints_amounts_or_keys() {
        const N: i64 = 987_654_321;
        let lines = [
            LineDraft::debit(acc(1), Idr::new(N)),
            LineDraft::credit(acc(2), Idr::new(N)),
        ];
        let d = new_entry(
            EntryType::PaymentReceived,
            src(EntryType::PaymentReceived),
            AT,
            "x",
            &lines,
        )
        .unwrap();
        let e = posted(&d, 1);
        let idr = Idr::new(N);
        for text in [
            format!("{d:?}"),
            format!("{d:#?}"),
            format!("{e:?}"),
            format!("{lines:?}"),
            format!("{:?}", d.lines()),
            format!("{:?}", d.idempotency_key()),
            format!(
                "{:?}",
                JournalError::NonPositiveAmount {
                    index: 0,
                    amount: idr
                }
            ),
            format!(
                "{:?}",
                JournalError::Unbalanced {
                    debit: idr,
                    credit: idr
                }
            ),
        ] {
            assert!(!text.contains("987"), "{text}");
            assert!(!text.contains("00000000005c"), "{text}");
            assert!(text.contains("[REDACTED]"), "{text}");
        }
        for e in [
            JournalError::NoLines,
            JournalError::MissingSide(Side::Debit),
            JournalError::Overflow,
            JournalError::TooManyLines(2),
            JournalError::InvalidDescription,
            JournalError::ReversalOfReversal { entry_id: acc(1) },
            JournalError::ReversalBeforeOriginal { entry_id: acc(1) },
            JournalError::InconsistentOriginal { entry_id: acc(1) },
            JournalError::SourceMismatch(EntryType::RefundCreated),
        ] {
            assert!(!format!("{e:?}").is_empty());
        }
    }

    #[test]
    fn errors_have_messages_without_panicking() {
        let all = [
            JournalError::NoLines,
            JournalError::MissingSide(Side::Debit),
            JournalError::NonPositiveAmount {
                index: 0,
                amount: Idr::ZERO,
            },
            JournalError::Unbalanced {
                debit: Idr::new(1),
                credit: Idr::new(2),
            },
            JournalError::Overflow,
            JournalError::TooManyLines(40_000),
            JournalError::InvalidDescription,
            JournalError::ReversalOfReversal {
                entry_id: Uuid::nil(),
            },
            JournalError::ReversalBeforeOriginal {
                entry_id: Uuid::nil(),
            },
            JournalError::InconsistentOriginal {
                entry_id: Uuid::nil(),
            },
            JournalError::SourceMismatch(EntryType::PlatformObligationRecorded),
        ];
        for e in all {
            assert!(!e.to_string().is_empty());
        }
        assert_eq!(
            JournalError::from(MoneyError::Overflow),
            JournalError::Overflow
        );
    }
}
