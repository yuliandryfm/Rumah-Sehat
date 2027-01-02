//! Antarmuka publik modul `payment` untuk modul lain dan untuk perakitan aplikasi (US-802 slice 1, CR-057 Paket 2).
//!
//! - Port adaptor payment gateway ([`PaymentGateway`], [`NotificationVerifier`]) dan tipe kontraknya
//!   (ADR-015 butir 2).
//! - Adaptor DOKU: verifikasi notifikasi ([`DokuNotificationVerifier`]) dan Checkout ([`DokuCheckout`]) di atas
//!   transport yang disuntikkan ([`DokuTransport`]).
//! - Aturan murni: status percobaan pembayaran ([`AttemptStatus`], [`AttemptRules`] untuk `status_flow`) dan
//!   penilaian dana masuk ([`assess_receipt`]); referensi pembayaran dan pemilahan kanal ([`GatewayOrderRef`],
//!   [`classify`]).
//! - Use case penerimaan notifikasi ([`ingest_notification`]): verifikasi, lalu simpan idempoten per
//!   `gateway_event_id` bersama job pemrosesnya; rute HTTP ([`PaymentNotificationServices`]).
//! - Job pemroses notifikasi ([`NotificationProcessor`]) dengan penerima per kanal ([`PaymentConfirmationSink`]).

use foundation::Clock;
use sqlx::PgPool;

pub use super::doku::{
    DokuConfigError, DokuNotificationConfig, DokuNotificationVerifier, FreshnessWindow,
    MAX_BODY_BYTES as DOKU_MAX_BODY_BYTES, PROVIDER as DOKU_PROVIDER,
};
pub use super::doku_checkout::{
    CHECKOUT_PATH as DOKU_CHECKOUT_PATH, DEFAULT_MAX_DUE_MINUTES as DOKU_DEFAULT_MAX_DUE_MINUTES,
    DEFAULT_MAX_RESPONSE_BYTES as DOKU_DEFAULT_MAX_RESPONSE_BYTES,
    DEFAULT_MAX_SETTLEMENT_LINES as DOKU_DEFAULT_MAX_SETTLEMENT_LINES,
    DEFAULT_TIMEOUT as DOKU_DEFAULT_TIMEOUT, DokuCheckout, DokuCheckoutConfig,
    DokuCheckoutConfigError, DokuEnvironment, DokuHttpRequest, DokuHttpResponse, DokuMethod,
    DokuTransport, STATUS_PATH_PREFIX as DOKU_STATUS_PATH_PREFIX, SettlementValueEncoding,
    TransportError, TransportFuture,
};
/// DOKU tiruan untuk demo (KEPUTUSAN-1773): hanya lewat konfigurasi eksplisit, ditolak di production.
pub use super::doku_simulation::{
    DokuSimulation, DokuSimulationError, REQUEST_ID_PREFIX as SIMULATION_REQUEST_ID_PREFIX,
    SIMULATION_PROVIDER, SimulatedOutcome, valid_page_url as valid_simulation_page_url,
};
pub use super::domain::{
    AttemptRules, AttemptStatus, Lateness, NonPositiveAmount, NotificationEffect, ReceiptFacts,
    ReceiptOutcome, assess_receipt, notification_effect,
};
pub use super::error::PaymentError;
pub use super::gateway::{
    CreatePayment, CreatedPayment, DueMinutes, GatewayError, GatewayFuture, GatewayPaymentStatus,
    GatewayStatusReport, InvalidPaymentRequest, MAX_ORDER_AMOUNT_IDR, NotificationHeaders,
    NotificationKind, NotificationRejection, NotificationRequest, NotificationVerifier,
    PaymentGateway, PaymentInstruction, PaymentMethodCode, SettlementInstruction,
    VerifiedNotification,
};
pub use super::http::{
    DEFAULT_NOTIFICATION_CONCURRENCY, DEFAULT_NOTIFICATION_RATE, DOKU_NOTIFICATION_ROUTE,
    PaymentNotificationServices,
};
pub use super::notification_job::{
    ConfirmedPayment, JOB_TYPE as NOTIFICATION_JOB_TYPE, NotBuiltSink, NotificationProcessor,
    PaymentConfirmationSink, ProcessOutcome, SinkFuture, SinkOutcome, SinkUnavailable, StatusCheck,
    check_payment_status, job_types as notification_job_types,
};
/// Pembayaran pesanan pasien (US-802 slice 2): perakitan layanan dan penerima kanal pasien.
pub use super::patient_payment_config::{
    MAX_PATIENT_INSTRUCTION_MINUTES, PatientPayments, PatientPaymentsConfigError,
};
/// Job kedaluwarsa batas bayar PB-07 pesanan pendaftaran (TD-749 butir d; US-402 AC1, US-802 AC4).
pub use super::patient_payment_expiry::{
    UnpaidExpiry, UnpaidExpiryReport, UnpaidExpirySettings, expire_unpaid_registration,
    run_unpaid_registration_expiry, sweep_unpaid_registrations,
};
/// Bukti pembayaran untuk email "Pembayaran berhasil dan bukti bayar" (US-804 AC1, TD-750 butir a).
pub use super::patient_payment_receipt::PatientReceiptSource;

/// Total yang dibayar per pesanan pasien (nominal tangkapan dana = "Total" bukti pembayaran) untuk riwayat pendaftaran
/// (US-406 AC1, TD-753 butir b). Pesanan tanpa tangkapan dana tidak ada di hasil. Tanpa pemeriksaan kepemilikan:
/// pemanggil hanya mengirim ID pesanan milik pasien pemanggil. Tidak menulis apa pun.
pub async fn patient_order_paid_totals(
    pool: &PgPool,
    order_ids: &[foundation::Uuid],
) -> Result<std::collections::HashMap<foundation::Uuid, i64>, PaymentError> {
    super::patient_payment_receipt::paid_totals(pool, order_ids).await
}
/// Pembayaran, refund, percobaan tak dibayar, dan dana yang tidak mengonfirmasi pesanan pasien untuk salinan data
/// pribadi (US-1604 AC1, TD-1420, TD-2361, TD-2561).
pub use super::patient_payment_export::{
    CapturedPayment, OrderPaymentRecord, UnconfirmedReceipt, UnpaidAttempt,
};

/// Pembayaran yang diterima, refund, percobaan pembayaran tanpa dana masuk, dan dana diterima yang tidak mengonfirmasi
/// pesanan per pesanan di antara `order_ids` untuk salinan data pribadi pasien (US-1604 AC1, TD-1420, TD-2361,
/// TD-2561). Pesanan tanpa semuanya tidak ada di hasil. Tanpa pemeriksaan kepemilikan:
/// pemanggil (modul `privacy`) hanya mengirim ID pesanan pasien pemohon dari `ordering::api::orders_for_data_export`.
/// Tidak menulis apa pun; galat apa pun = [`PaymentError::Database`].
pub async fn patient_order_payments_for_data_export(
    pool: &PgPool,
    order_ids: &[foundation::Uuid],
) -> Result<std::collections::HashMap<foundation::Uuid, OrderPaymentRecord>, PaymentError> {
    super::patient_payment_export::order_payments(pool, order_ids).await
}
/// Pesanan pasien `order_id` sudah punya tangkapan dana (`payment_capture`), dibaca di transaksi pemanggil yang sudah
/// mengunci pesanannya. Dipakai job acuan retensi `consultation_unpaid` untuk memastikan pesanan "Kedaluwarsa" tidak
/// pernah dibayar (ADR-038 butir 5).
pub async fn patient_order_has_capture_in_tx(
    conn: &mut sqlx::PgConnection,
    order_id: foundation::Uuid,
) -> Result<bool, PaymentError> {
    super::patient_payment_repo::order_captured(conn, order_id)
        .await
        .map_err(|_| PaymentError::Database)
}

/// Instruksi pembayaran pada pembatalan pesanan "Menunggu pembayaran" oleh pasien (KEPUTUSAN-2240).
pub use super::patient_payment::InstructionOnCancel;

/// Memeriksa instruksi pembayaran pesanan pasien `order_id` di transaksi pembatalan pasien `conn` (modul `ordering`,
/// sesudah proyeksi pesanan dikunci): tanpa percobaan `pending` = [`InstructionOnCancel::Absent`]; percobaan `pending`
/// yang masih berlaku = [`InstructionOnCancel::Active`] tanpa efek; yang sudah lewat masa berlaku ditutup `expired`
/// oleh sistem dan event E-08-nya dikembalikan untuk ditulis pemanggil. Galat apa pun = [`PaymentError::Database`]
/// (pemanggil membatalkan transaksi); sebabnya hanya di log.
pub async fn patient_order_instruction_on_cancel_in_tx(
    conn: &mut sqlx::PgConnection,
    order_id: foundation::Uuid,
    partner_id: foundation::Uuid,
    now: time::OffsetDateTime,
    correlation_id: foundation::CorrelationId,
    context: &audit::AuditContext,
) -> Result<InstructionOnCancel, PaymentError> {
    super::patient_payment::instruction_on_cancel_in_tx(
        conn,
        order_id,
        partner_id,
        now,
        correlation_id,
        context,
    )
    .await
    .map_err(|e| {
        tracing::warn!(error = %e, "patient_order_cancel_instruction_check_failed");
        PaymentError::Database
    })
}
/// Pesanan pasien di antara `order_ids` yang instruksi pembayarannya masih berlaku pada `now`, sehingga pasien belum
/// dapat membatalkannya (KEPUTUSAN-2030/2240; aturan yang sama dengan pembatalan). Hanya baca; galat apa pun =
/// [`PaymentError::Database`].
pub async fn patient_orders_with_active_instruction(
    pool: &sqlx::PgPool,
    order_ids: &[foundation::Uuid],
    now: time::OffsetDateTime,
) -> Result<std::collections::HashSet<foundation::Uuid>, PaymentError> {
    super::patient_payment::orders_with_active_instruction(pool, order_ids, now)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "patient_order_active_instruction_read_failed");
            PaymentError::Database
        })
}
pub use super::patient_payment_sink::PatientPaymentSink;
pub use super::reference::{GatewayOrderRef, InvalidOrderRef, PaymentChannel, classify};
/// Mesin refund pasien (US-805, US-806, US-808, US-307): pembuatan RF-01 di transaksi pembatalan dan RF-04 di transaksi
/// "Tenaga kesehatan tidak hadir", eksekusi, PB-19, tampilan pasien.
pub use super::refund::{
    AutomaticRefund, CapturedFunds, PatientCancellationRefund, PatientRefundStatus,
    PatientRefundSummary, RefundCreated, RefundError, RefundSettings, RefundStep,
    RefundSweepReport, captured_funds_in_tx, confirm_with_provider,
    create_health_worker_no_show_refund_in_tx, create_patient_cancellation_refund_in_tx,
    execute_refund, flag_stale_refunds, patient_order_refunds, requeue_failed_refund,
    run_refund_executor, sweep_refunds,
};
pub use super::refund_domain::{
    LockedPriceFacts, PlanError, RefundPlan, RefundStatus, plan_partner_cause_full_refund,
    plan_patient_cancellation, refund_eligible,
};
pub use super::refund_gateway::{
    RefundAnswer, RefundGateway, RefundRequest, SimulatedRefund, SimulatedRefundGateway,
};
/// Notifikasi refund yang tertunda (TD-1905): dijalankan pekerja refund tiap putaran.
pub use super::refund_notification::{
    JOB_TYPE as REFUND_NOTIFICATION_JOB_TYPE, retry_refund_notifications,
};
/// Refund RF-14 otomatis sesudah PB-16 habis (US-802 AC3, US-806); dijalankan pekerja refund tiap putaran.
pub use super::refund_unconfirmed::refund_overdue_amount_mismatch;
pub use super::service::Ingested;
/// Batas laju dan konkurensi ekspor laporan transaksi pasien (TD-1622), dipasang di `AppState`.
pub use super::transaction_export_limit::{
    EXPORT_BUDGET as PATIENT_TRANSACTION_EXPORT_BUDGET,
    MAX_CONCURRENT_EXPORTS as PATIENT_TRANSACTION_MAX_CONCURRENT_EXPORTS,
    PatientTransactionExportLimits,
};

/// Menerima satu notifikasi payment gateway: verifikasi keaslian (penolakan dicatat di security log, tidak
/// disimpan), lalu simpan idempoten per `gateway_event_id` (US-802 AC2). Kiriman ulang dengan isi sama →
/// `duplicate = true` tanpa baris kedua; isi berbeda → [`PaymentError::NotificationConflict`]. Notifikasi pembayaran
/// berhasil yang baru tersimpan mendapat satu job pemroses di transaksi yang sama (CR-057 Paket 2C).
pub async fn ingest_notification(
    pool: &PgPool,
    verifier: &dyn NotificationVerifier,
    clock: &dyn Clock,
    route: &str,
    request: NotificationRequest<'_>,
) -> Result<Ingested, PaymentError> {
    super::service::ingest_notification(pool, verifier, clock, route, request).await
}

// ---------------------------------------------------------------- tarif biaya layanan pembayaran (CR-057 Paket 1C)

pub use super::error::FeeSettingError;
pub use super::fee::{
    ChargedTo, CorporateChargeError, CorporateMethodCharge, FeeError, FeeFormula, MethodFee,
    QRIS_METHOD_CODE, clinic_share_fits, corporate_charge, corporate_charges,
    corporate_clinic_share,
};

/// Tarif biaya layanan pembayaran segmen korporat yang berlaku pada instan `at`, satu per metode (US-1927 AC1, AC3;
/// ADR-036 butir 5). Metode tanpa tarif berlaku tidak ada di hasil, sehingga tidak ditawarkan ke HR (gagal tertutup).
/// Pemanggil (pembayaran invoice korporat, Paket 3) memakai instan dari jam database di transaksinya dan menghitung
/// biaya dengan [`corporate_charges`]; ID tarif dikunci pada percobaan pembayaran. Tidak menulis apa pun.
pub async fn corporate_method_fees_at(
    conn: &mut sqlx::PgConnection,
    at: time::OffsetDateTime,
) -> Result<Vec<MethodFee>, FeeSettingError> {
    super::fee_service::corporate_fees_at(conn, at).await
}

/// Nama tampilan tarif `fee_id` yang terkunci pada percobaan pembayaran (nama metode yang dilihat pembayar saat memilih;
/// TD-1741). Tarif terhapus lunak tetap dibaca karena ini rujukan historis; `None` bila ID tidak dikenal. Tidak menulis
/// apa pun.
pub async fn locked_method_display_name(
    conn: &mut sqlx::PgConnection,
    fee_id: foundation::Uuid,
) -> Result<Option<String>, sqlx::Error> {
    super::fee_repo::display_name_of(conn, fee_id).await
}

/// Nama tampilan beberapa tarif terkunci sekaligus (versi kumpulan [`locked_method_display_name`], mis. temuan satu
/// putaran rekonsiliasi korporat, TD-2502): tarif terhapus lunak tetap dibaca; ID yang tidak dikenal tidak ada di hasil.
/// Tidak menulis apa pun.
pub async fn locked_method_display_names(
    pool: &PgPool,
    fee_ids: &[foundation::Uuid],
) -> Result<std::collections::HashMap<foundation::Uuid, String>, sqlx::Error> {
    if fee_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    Ok(
        super::patient_payment_export_repo::method_display_names(pool, fee_ids)
            .await?
            .into_iter()
            .collect(),
    )
}
