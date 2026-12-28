//! Penulis tunggal jurnal berpasangan A13 (US-803 irisan 2; ADR-015 butir 4, ADR-004; T1).
//!
//! - Hanya crate ini yang boleh memuat SQL atas `journal_account`, `journal_entry`, dan `journal_line`
//!   (`module-tables.toml` `[crates.ledger-store]`, diperiksa arch-check; KEPUTUSAN-704). Draf dibentuk crate
//!   `ledger`, sehingga yang ditulis pasti seimbang; database tetap memeriksa ulang saat commit (KEPUTUSAN-700).
//! - Semua fungsi menulis di koneksi transaksi milik pemanggil (KEPUTUSAN-114), yaitu koneksi yang diberikan
//!   `audit::in_audited_tx`. [`Posting::Posted`] membawa event E-08 yang **wajib** diteruskan pemanggil ke daftar
//!   event transaksinya (KEPUTUSAN-705); setiap pemanggil wajib punya test E-08 di `audit-event-coverage.toml`.
//! - Posting ulang (KEPUTUSAN-706): kunci sama + isi sama = [`Posting::AlreadyPosted`] tanpa tulisan dan tanpa event
//!   (E-08 sudah di-commit bersama jurnal pertama); pemanggil membatalkan transaksinya dan memakai ID jurnal lama.
//!   Kunci sama + isi berbeda (jenis, waktu, keterangan, total, atau baris) = [`PostError::IdempotencyConflict`].
//! - Akun aktif + `FOR SHARE` hanya untuk jurnal asal; pembalik memakai akun jurnal asal walau sudah dihapus lunak,
//!   supaya jurnal lama tetap dapat dikoreksi (ADR-004, review DBA N3).
//! - Kolom rujukan kejadian (`patient_order_id`, `payment_capture_id`, `refund_id`, `partner_obligation_id`; DD A13.2)
//!   ada sejak migrasi `20261227300000` (TD-131) dan ditulis dari [`ledger::EntryDraft::references`]: jurnal asal
//!   dari [`ledger::Source`] (usulan KEPUTUSAN-707 opsi A), pembalik dari baris jurnal asal yang tersimpan. FK database
//!   (termasuk FK komposit) menolak rujukan ke kejadian yang tidak ada atau milik pesanan/refund lain.
//! - Gerbang posting tetap tertutup ([`PostError::PostingGateClosed`]) di build tanpa fitur `testing` (fitur itu
//!   hanya lewat dev-dependencies, untuk database sekali pakai), karena pemetaan kolom rujukan per jenis
//!   (KEPUTUSAN-707) masih menunggu pemilik modul dan bagan akun serta pola debit/kredit per kejadian
//!   `[TIDAK DIKETAHUI]` (TD-130). Membuka gerbang = keputusan tersendiri, bukan efek samping migrasi.
//! - Galat hanya membawa SQLSTATE (TD-03); event audit tanpa keterangan dan tanpa kunci idempotensi.

mod error;
mod repo;

pub use error::PostError;

use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, FieldRule, ObjectPolicy,
    ObjectRef, Outcome, Subject, Value,
};
use foundation::{Idr, Uuid, new_id};
use ledger::{
    EntryDraft, EntryKind, EntryType, Line, PostedEntry, REVERSAL_ENTRY_TYPE, References, Side,
};
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Daftar izin objek audit E-08: tanpa keterangan dan tanpa kunci idempotensi.
static JOURNAL_ENTRY_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "journal_entry",
    &[
        FieldRule::value("entry_type"),
        FieldRule::value("total_idr"),
        FieldRule::value("reverses_journal_entry_id"),
    ],
);

/// Tujuan akun (`journal_account.purpose_code`, DD A13.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountPurpose {
    /// `patient_funds`
    PatientFunds,
    /// `partner_share`
    PartnerShare,
    /// `margin_revenue`
    MarginRevenue,
    /// `gateway_fee`
    GatewayFee,
    /// `partner_refund_obligation`
    PartnerRefundObligation,
    /// `platform_refund_obligation`
    PlatformRefundObligation,
    /// `shipping_funds`
    ShippingFunds,
}

impl AccountPurpose {
    /// Nilai kolom database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PatientFunds => "patient_funds",
            Self::PartnerShare => "partner_share",
            Self::MarginRevenue => "margin_revenue",
            Self::GatewayFee => "gateway_fee",
            Self::PartnerRefundObligation => "partner_refund_obligation",
            Self::PlatformRefundObligation => "platform_refund_obligation",
            Self::ShippingFunds => "shipping_funds",
        }
    }
}

/// Pelaku dan konteks audit milik pemanggil.
#[derive(Debug, Clone)]
pub struct PostingContext {
    /// Aktor event E-08.
    pub actor: Actor,
    /// Akun pelaku untuk `created_by`; `None` bila sistem.
    pub created_by: Option<Uuid>,
    /// Sumber dan ID korelasi.
    pub audit: AuditContext,
    /// Subjek data bila jurnal menyangkut satu penerima layanan.
    pub subject: Option<Subject>,
}

/// Hasil posting.
#[derive(Debug)]
#[must_use = "event E-08 wajib diteruskan ke transaksi teraudit pemanggil (KEPUTUSAN-705)"]
pub enum Posting {
    /// Jurnal baru tertulis di transaksi pemanggil.
    Posted {
        /// ID jurnal.
        entry_id: Uuid,
        /// Event E-08 untuk daftar event `in_audited_tx` pemanggil.
        event: Box<AuditEvent>,
    },
    /// Kunci dan isi yang sama sudah tercatat; tidak ada tulisan dan tidak ada event (KEPUTUSAN-706).
    AlreadyPosted {
        /// ID jurnal yang sudah ada.
        entry_id: Uuid,
    },
}

/// Akun aktif untuk tujuan dan rekanan itu; gagal-tertutup bila belum ditetapkan (TD-130).
pub async fn resolve_account(
    conn: &mut PgConnection,
    purpose: AccountPurpose,
    partner_id: Option<Uuid>,
) -> Result<Uuid, PostError> {
    repo::active_account(conn, purpose.as_str(), partner_id)
        .await?
        .ok_or(PostError::AccountNotConfigured)
}

/// Menulis jurnal asal. Percobaan ulang dikenali lebih dulu, sehingga tetap berhasil walau akunnya sudah dihapus.
pub async fn post_entry(
    conn: &mut PgConnection,
    ctx: &PostingContext,
    draft: &EntryDraft,
) -> Result<Posting, PostError> {
    if draft.kind().reverses().is_some() {
        return Err(PostError::ReversalNotAllowedHere);
    }
    posting_gate()?;
    if let Some(entry_id) = replayed(conn, draft).await? {
        return Ok(Posting::AlreadyPosted { entry_id });
    }
    let mut ids: Vec<Uuid> = draft.lines().iter().map(|l| l.account_id).collect();
    ids.sort_unstable();
    ids.dedup();
    if repo::lock_active_accounts(conn, &ids).await?.len() != ids.len() {
        return Err(PostError::AccountInactive);
    }
    write(conn, ctx, draft, "journal_entry_posted").await
}

/// Menulis jurnal pembalik atas `original_id` dari baris yang tersimpan (US-803 AC3). Kunci idempotensi
/// `reversal:<original_id>`, jadi percobaan ulang dengan waktu dan keterangan yang sama adalah posting ulang. Kolom
/// rujukan disalin dari jurnal asal (KEPUTUSAN-707: `reversal` = sama dengan jurnal asal), tidak dari pemanggil.
pub async fn reverse_entry(
    conn: &mut PgConnection,
    ctx: &PostingContext,
    original_id: Uuid,
    occurred_at: OffsetDateTime,
    description: &'static str,
) -> Result<Posting, PostError> {
    posting_gate()?;
    let row = repo::entry_by_id(conn, original_id)
        .await?
        .ok_or(PostError::OriginalNotFound)?;
    let original = load(conn, &row).await?;
    let draft =
        ledger::reversal_of(&original, occurred_at, description).map_err(PostError::Rule)?;
    if let Some(entry_id) = replayed(conn, &draft).await? {
        return Ok(Posting::AlreadyPosted { entry_id });
    }
    write(conn, ctx, &draft, "journal_entry_reversed").await
}

/// Gerbang posting (TD-131, KEPUTUSAN-707, TD-130): tertutup untuk semua jenis jurnal di luar build uji sampai
/// pemetaan rujukan disahkan dan bagan akun serta pola debit/kredit ditetapkan.
fn posting_gate() -> Result<(), PostError> {
    if cfg!(feature = "testing") {
        Ok(())
    } else {
        Err(PostError::PostingGateClosed)
    }
}

async fn write(
    conn: &mut PgConnection,
    ctx: &PostingContext,
    draft: &EntryDraft,
    action: &'static str,
) -> Result<Posting, PostError> {
    let entry_id = new_id();
    if !repo::insert_entry(conn, entry_id, ctx.created_by, draft).await? {
        // Kalah balapan di kunci idempotensi, atau (tanpa baris berkunci itu) di index satu pembalik per jurnal.
        return match replayed(conn, draft).await? {
            Some(entry_id) => Ok(Posting::AlreadyPosted { entry_id }),
            None if draft.kind().reverses().is_some() => Err(PostError::AlreadyReversed),
            None => Err(PostError::Corrupt),
        };
    }
    for line in draft.lines() {
        repo::insert_line(conn, entry_id, ctx.created_by, draft.occurred_at(), line).await?;
    }
    let event = Box::new(event(ctx, draft, entry_id, action)?);
    Ok(Posting::Posted { entry_id, event })
}

/// Jurnal berkunci sama: `Some` bila seluruh isinya sama, galat bila berbeda (KEPUTUSAN-706).
async fn replayed(conn: &mut PgConnection, draft: &EntryDraft) -> Result<Option<Uuid>, PostError> {
    let Some(row) = repo::entry_by_key(conn, draft.idempotency_key().as_str()).await? else {
        return Ok(None);
    };
    let stored = load(conn, &row).await?;
    let same = stored.kind == draft.kind()
        && stored.references == draft.references()
        && micros(stored.occurred_at) == micros(draft.occurred_at())
        && row.description == draft.description()
        && stored.total == draft.total()
        && stored.lines == draft.lines();
    if same {
        Ok(Some(row.id))
    } else {
        Err(PostError::IdempotencyConflict)
    }
}

/// PostgreSQL menyimpan mikrodetik; jam aplikasi dapat membawa nanodetik. Pembulatan ke bawah sama dengan cara sqlx
/// mengirim nilai (di atas tahun 2000).
fn micros(t: OffsetDateTime) -> i128 {
    t.unix_timestamp_nanos().div_euclid(1_000)
}

async fn load(conn: &mut PgConnection, row: &repo::EntryRow) -> Result<PostedEntry, PostError> {
    let kind = match row.reverses_journal_entry_id {
        Some(of) if row.entry_type == REVERSAL_ENTRY_TYPE => EntryKind::Reversal { of },
        None => EntryKind::Original(EntryType::parse(&row.entry_type).ok_or(PostError::Corrupt)?),
        Some(_) => return Err(PostError::Corrupt),
    };
    let lines = repo::lines(conn, row.id)
        .await?
        .into_iter()
        .map(|l| {
            Ok(Line {
                line_no: l.line_no,
                account_id: l.journal_account_id,
                side: Side::parse(&l.side).ok_or(PostError::Corrupt)?,
                amount: Idr::new(l.amount_idr),
            })
        })
        .collect::<Result<Vec<_>, PostError>>()?;
    Ok(PostedEntry {
        id: row.id,
        kind,
        occurred_at: row.occurred_at,
        total: Idr::new(row.total_debit_idr),
        references: References {
            patient_order_id: row.patient_order_id,
            payment_capture_id: row.payment_capture_id,
            refund_id: row.refund_id,
            partner_obligation_id: row.partner_obligation_id,
        },
        lines,
    })
}

fn event(
    ctx: &PostingContext,
    draft: &EntryDraft,
    entry_id: Uuid,
    action: &'static str,
) -> Result<AuditEvent, PostError> {
    let kind = draft.kind();
    let entry_type = Value::code(kind.entry_type_str()).map_err(|_| PostError::Audit)?;
    let mut e = AuditEvent::new(
        EventCode::E08,
        Code::new(action).map_err(|_| PostError::Audit)?,
        ctx.actor.clone(),
        ObjectRef::with_uuid(&JOURNAL_ENTRY_OBJECT, entry_id),
    )
    .outcome(Outcome::success())
    .context(&ctx.audit)
    .change(FieldChange::new("entry_type", None, Some(entry_type)))
    .change(FieldChange::new(
        "total_idr",
        None,
        Some(Value::Idr(draft.total())),
    ));
    if let Some(of) = kind.reverses() {
        e = e.change(FieldChange::new(
            "reverses_journal_entry_id",
            None,
            Some(Value::Uuid(of)),
        ));
    }
    if let Some(subject) = ctx.subject {
        e = e.subject(subject);
    }
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-131, KEPUTUSAN-707, TD-130 (gerbang tertutup tanpa fitur `testing`)
    #[test]
    fn posting_gate_is_closed_unless_built_for_tests() {
        let r = posting_gate();
        if cfg!(feature = "testing") {
            assert!(r.is_ok());
        } else {
            assert!(matches!(r, Err(PostError::PostingGateClosed)));
        }
    }

    #[test]
    fn purposes_match_the_database_check() {
        let all = [
            AccountPurpose::PatientFunds,
            AccountPurpose::PartnerShare,
            AccountPurpose::MarginRevenue,
            AccountPurpose::GatewayFee,
            AccountPurpose::PartnerRefundObligation,
            AccountPurpose::PlatformRefundObligation,
            AccountPurpose::ShippingFunds,
        ];
        let names: Vec<&str> = all.iter().map(|p| p.as_str()).collect();
        assert_eq!(
            names,
            [
                "patient_funds",
                "partner_share",
                "margin_revenue",
                "gateway_fee",
                "partner_refund_obligation",
                "platform_refund_obligation",
                "shipping_funds"
            ]
        );
    }
}
