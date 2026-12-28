//! DTO rekonsiliasi harian pembayaran korporat untuk Keuangan (US-1924; `openapi/backoffice.json`). Tanpa NPWP, tanpa
//! nomor rekening, tanpa data peserta. Referensi `KP-` ditampilkan agar Keuangan dapat mencocokkan di dasbor penyedia.

use super::reconciliation::DetailItem;
use super::reconciliation_domain::{JOURNAL_MATCHING_AVAILABLE, SPLIT_REPORT_AVAILABLE};
use super::reconciliation_repo::RunRow;
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use foundation::Uuid;
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

fn id(u: Uuid) -> String {
    u.hyphenated().to_string()
}

/// Kode tertutup dari database ke enum DTO; kode tak dikenal = galat internal (tidak dibocorkan).
macro_rules! closed_code {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident => $code:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub(super) enum $name {
            $($(#[$vm])* $variant),+
        }

        impl $name {
            fn parse(code: &str) -> Result<Self, CorporateError> {
                match code {
                    $($code => Ok(Self::$variant),)+
                    _ => Err(CorporateError::Internal(concat!("reconciliation_", stringify!($name)))),
                }
            }
        }
    };
}

closed_code!(
    /// Jenis putaran.
    ReconciliationTriggerDto {
        /// Job harian (tanggal bisnis = kemarin WIB).
        Scheduled => "scheduled",
        /// Dijalankan Keuangan (hari ini WIB sampai saat dijalankan).
        Manual => "manual",
    }
);

closed_code!(
    /// Tingkat temuan: `high` = peringatan tinggi (dana tanpa notifikasi, dana dikembalikan, pencatatan gagal).
    ReconciliationSeverityDto {
        /// Catatan.
        Info => "info",
        /// Perlu diperiksa.
        Warning => "warning",
        /// Peringatan tinggi.
        High => "high",
    }
);

closed_code!(
    /// Jenis pemeriksaan.
    ReconciliationCheckKindDto {
        /// Cek status percobaan yang belum final.
        StatusCheck => "status_check",
        /// Biaya tangkapan pada periode putaran.
        Capture => "capture",
    }
);

closed_code!(
    /// Temuan.
    ReconciliationFindingDto {
        /// Penyedia: belum dibayar atau status tidak dikenal.
        GatewayPending => "gateway_pending",
        /// Penyedia: gagal, kedaluwarsa, atau dibatalkan.
        GatewayNotPaid => "gateway_not_paid",
        /// Penyedia: dana dikembalikan.
        GatewayRefunded => "gateway_refunded",
        /// Cek status gagal; dicoba lagi pada putaran berikutnya.
        StatusCheckFailed => "status_check_failed",
        /// Dana tanpa notifikasi; invoice Lunas oleh rekonsiliasi.
        SettledWithoutNotification => "settled_without_notification",
        /// Dana tanpa notifikasi; tercatat untuk Keuangan tanpa ubah status (nominal berbeda, dana kedua, atau sesudah
        /// batal).
        ReceiptWithoutNotification => "receipt_without_notification",
        /// Penerimaan sudah tercatat lebih dulu.
        AlreadyRecorded => "already_recorded",
        /// Dana ditemukan tetapi belum dapat dicatat.
        SettlementFailed => "settlement_failed",
        /// Biaya aktual sama dengan tarif terkunci.
        FeeMatched => "fee_matched",
        /// Biaya aktual berbeda dari tarif terkunci; tagihan HR dan bagian klinik tidak berubah.
        FeeDifference => "fee_difference",
        /// Biaya aktual belum tersedia.
        FeeUnavailable => "fee_unavailable",
    }
);

closed_code!(
    /// Status percobaan saat diperiksa (sebelum rekonsiliasi mencatat dana).
    ReconciliationAttemptStatusDto {
        /// Dibuat.
        Created => "created",
        /// Halaman pembayaran dibuat.
        InstructionIssued => "instruction_issued",
        /// Lunas (tangkapan).
        Captured => "captured",
        /// Kedaluwarsa.
        Expired => "expired",
        /// Gagal dibuat.
        Failed => "failed",
        /// Dibatalkan karena HR mengganti metode, atau invoice dilunasi lewat instruksi lain.
        Cancelled => "cancelled",
    }
);

closed_code!(
    /// Status menurut penyedia.
    ReconciliationGatewayStatusDto {
        /// Belum dibayar.
        Pending => "pending",
        /// Dibayar.
        Paid => "paid",
        /// Gagal.
        Failed => "failed",
        /// Kedaluwarsa.
        Expired => "expired",
        /// Dibatalkan.
        Cancelled => "cancelled",
        /// Dana dikembalikan.
        Refunded => "refunded",
        /// Status tidak dikenal.
        Unknown => "unknown",
    }
);

/// Ringkasan satu putaran rekonsiliasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ReconciliationRunDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    reconciliation_run_id: String,
    trigger_kind: ReconciliationTriggerDto,
    /// Tanggal bisnis WIB.
    #[schema(format = Date, example = "2026-12-15")]
    business_date: String,
    /// Awal periode tangkapan (inklusif).
    #[schema(format = DateTime, example = "2026-12-14T17:00:00Z")]
    period_start: String,
    /// Akhir periode tangkapan (eksklusif).
    #[schema(format = DateTime, example = "2026-12-15T17:00:00Z")]
    period_end: String,
    #[schema(format = DateTime, example = "2026-12-15T17:09:58Z")]
    started_at: String,
    #[schema(format = DateTime, example = "2026-12-15T17:10:00Z")]
    finished_at: String,
    /// Penyedia yang diperiksa; `doku_simulation` = DOKU tiruan (KEPUTUSAN-1773), bukan dana sungguhan.
    #[schema(example = "doku_simulation")]
    gateway_provider: String,
    #[schema(minimum = 0, example = 4)]
    checked_attempt_count: i32,
    #[schema(minimum = 0, example = 12)]
    checked_capture_count: i32,
    #[schema(minimum = 0, example = 1)]
    warning_count: i32,
    #[schema(minimum = 0, example = 0)]
    high_count: i32,
    /// Batas per putaran tercapai; sisanya diperiksa pada putaran berikutnya.
    truncated: bool,
    /// Pencocokan tangkapan dengan jurnal tersedia. Selalu `false` sampai jurnal pelunasan korporat diposting.
    journal_matching_available: bool,
    /// Perbandingan laporan split tersedia. Selalu `false` sampai sumber laporan diketahui.
    split_report_available: bool,
}

impl ReconciliationRunDto {
    pub(super) fn from_row(r: &RunRow) -> Result<Self, CorporateError> {
        Ok(Self {
            reconciliation_run_id: id(r.id),
            trigger_kind: ReconciliationTriggerDto::parse(&r.trigger_kind)?,
            business_date: super::dto::date(r.business_date)?,
            period_start: ts(r.period_start)?,
            period_end: ts(r.period_end)?,
            started_at: ts(r.started_at)?,
            finished_at: ts(r.finished_at)?,
            gateway_provider: r.gateway_provider.clone(),
            checked_attempt_count: r.checked_attempt_count,
            checked_capture_count: r.checked_capture_count,
            warning_count: r.warning_count,
            high_count: r.high_count,
            truncated: r.truncated,
            journal_matching_available: JOURNAL_MATCHING_AVAILABLE,
            split_report_available: SPLIT_REPORT_AVAILABLE,
        })
    }
}

/// Satu temuan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ReconciliationItemDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    b2b_payment_attempt_id: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8059")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    /// Nama perusahaan (salinan saat invoice terbit).
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: String,
    /// Referensi pembayaran di penyedia.
    #[schema(example = "KP-261215-5M8RTQ")]
    gateway_order_ref: String,
    #[schema(example = "QRIS")]
    method_code: String,
    /// Nama metode yang dilihat HR saat memilih (`display_name` tarif terkunci percobaan, TD-2502); tampilkan ini ke
    /// Keuangan, bukan `method_code`.
    #[schema(example = "QRIS")]
    method_name: String,
    /// Jumlah yang ditagihkan ke penyedia (Rupiah).
    #[schema(example = 3056500)]
    amount_idr: i64,
    check_kind: ReconciliationCheckKindDto,
    attempt_status: ReconciliationAttemptStatusDto,
    /// Hanya cek status yang berhasil dibaca.
    gateway_status: Option<ReconciliationGatewayStatusDto>,
    /// Nominal dibayar menurut penyedia (hanya status `paid`).
    #[schema(example = 3056500)]
    gateway_amount_idr: Option<i64>,
    finding: ReconciliationFindingDto,
    severity: ReconciliationSeverityDto,
    /// Biaya terkunci (non-QRIS: biaya yang dibayar HR; QRIS: potongan MDR dari bagian klinik). Hanya `capture`.
    #[schema(example = 4000)]
    locked_fee_idr: Option<i64>,
    /// Biaya aktual penyedia bila tersedia. Hanya `capture`.
    #[schema(example = 4440)]
    actual_fee_idr: Option<i64>,
    /// Biaya aktual dikurangi biaya terkunci (positif = penyedia memotong lebih besar). Hanya bila keduanya ada.
    #[schema(example = 440)]
    fee_difference_idr: Option<i64>,
}

impl ReconciliationItemDto {
    fn from_item(item: DetailItem) -> Result<Self, CorporateError> {
        let DetailItem {
            row: r,
            method_name,
        } = item;
        let fee_difference_idr = match (r.actual_fee_idr, r.locked_fee_idr) {
            (Some(a), Some(l)) => Some(
                a.checked_sub(l)
                    .ok_or(CorporateError::Internal("fee_difference"))?,
            ),
            _ => None,
        };
        Ok(Self {
            b2b_payment_attempt_id: id(r.b2b_payment_attempt_id),
            b2b_invoice_id: id(r.b2b_invoice_id),
            invoice_number: r.invoice_number,
            company_legal_name: r.company_legal_name,
            gateway_order_ref: r.gateway_order_ref,
            method_code: r.method_code,
            method_name,
            amount_idr: r.amount_idr,
            check_kind: ReconciliationCheckKindDto::parse(&r.check_kind)?,
            attempt_status: ReconciliationAttemptStatusDto::parse(&r.attempt_status)?,
            gateway_status: r
                .gateway_status
                .as_deref()
                .map(ReconciliationGatewayStatusDto::parse)
                .transpose()?,
            gateway_amount_idr: r.gateway_amount_idr,
            finding: ReconciliationFindingDto::parse(&r.finding)?,
            severity: ReconciliationSeverityDto::parse(&r.severity)?,
            locked_fee_idr: r.locked_fee_idr,
            actual_fee_idr: r.actual_fee_idr,
            fee_difference_idr,
        })
    }
}

/// Detail putaran: ringkasan dan semua temuan (tingkat tertinggi dulu).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ReconciliationRunDetailDto {
    run: ReconciliationRunDto,
    items: Vec<ReconciliationItemDto>,
}

impl ReconciliationRunDetailDto {
    pub(super) fn new(run: &RunRow, items: Vec<DetailItem>) -> Result<Self, CorporateError> {
        Ok(Self {
            run: ReconciliationRunDto::from_row(run)?,
            items: items
                .into_iter()
                .map(ReconciliationItemDto::from_item)
                .collect::<Result<_, _>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar putaran rekonsiliasi.
    ReconciliationRunListEnvelope {
        items: ReconciliationRunDto,
        ReconciliationRunListData
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons detail putaran rekonsiliasi.
    ReconciliationRunDetailEnvelope {
        data: ReconciliationRunDetailDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons putaran rekonsiliasi yang baru dijalankan.
    ReconciliationRunCreatedEnvelope {
        data: ReconciliationRunDetailDto,
        created
    }
);
