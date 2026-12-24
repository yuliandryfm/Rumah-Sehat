//! Galat modul `corporate` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md §3). Modul Korporat belum punya kode modul di registry §2.1; F1-T104 hanya
//! memakai kode umum modul `00`: keputusan atas pengajuan yang sudah diputuskan = `3005` "Konflik status"
//! (transisi kalah dari transisi yang tersimpan lebih dulu, AB-36).

use crate::modules::platform::api::FileError;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case modul Korporat. Pesan dan isi tidak pernah memuat NPWP (klasifikasi Terbatas, DD A20).
#[derive(Debug)]
pub enum CorporateError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`, KEPUTUSAN-789).
    PayloadTooLarge,
    /// Perusahaan atau dokumen tidak ada (404, KU-03).
    NotFound,
    /// Perusahaan pemanggil belum Aktif untuk fitur ini (403 `2003`; pertahanan berlapis di belakang middleware
    /// kebijakan `corporate_hr`, CR-047 Paket 2).
    Forbidden,
    /// Masukan tidak valid (422).
    Validation(Vec<FieldError>),
    /// Keputusan atas pengajuan yang sudah diputuskan atau tidak lagi menunggu verifikasi (409,
    /// US-1902 AC4).
    AlreadyDecided,
    /// NIB sudah dipakai perusahaan Aktif lain yang belum terhapus (409, US-1903 AC4, CR-035).
    NibAlreadyRegistered,
    /// Email HR pertama sudah dipakai akun di realm `korporat` (409, US-1903 AC1).
    HrEmailAlreadyRegistered,
    /// Teks persetujuan pendaftaran sudah berganti (409, US-104 AC3).
    ConsentOutdated,
    /// Dokumen tidak dapat dikelola pada status perusahaan ini (409, US-1901 AC6, F1-T102).
    DocumentsNotManageable,
    /// Pengajuan belum memuat NIB, NPWP, dan bukti kewenangan sehingga tidak dapat disetujui (409, F1-T102).
    DocumentsIncomplete,
    /// Dokumen aktif berbeda dari versi yang dilihat Verifikator saat memutuskan (409, F1-T102).
    DocumentsChanged,
    /// Pengajuan ulang atas perusahaan yang tidak berstatus Ditolak (409 `3005`, US-1902 AC3, F1-T102b).
    NotResubmittable,
    /// Pengajuan ulang tanpa ketiga dokumen wajib (409 `3115`, F1-T102b).
    ResubmissionIncomplete,
    /// Persetujuan atas pengajuan yang NIB-nya sudah dipakai perusahaan Aktif lain (409 `3116`, CR-035).
    NibInUseByActive,
    /// Pesanan korporat: jumlah peserta melebihi maksimal paket (409 `3121`, KEPUTUSAN-1143, TD-342).
    OrderAboveMaximum,
    /// Pesanan korporat: tarif PPN belum diatur Keuangan (409 `3122`, KEPUTUSAN-1142, TD-342).
    OrderTaxRateNotSet,
    /// Pesanan korporat: harga, tarif, atau ketersediaan berubah sejak ringkasan (409 `3123`, US-1906 AC4).
    OrderQuoteChanged,
    /// Pesanan korporat: daftar peserta berubah sejak pratinjau atau ringkasan (409 `3131`, CR-051 US-1906 AC4,
    /// KEPUTUSAN-1423).
    OrderParticipantsChanged,
    /// Impor peserta: hasil per baris berubah sejak pratinjau (409 `3132`, CR-051 P5, US-1907 AC2/AC5).
    ParticipantImportChanged,
    /// Pembatalan pesanan: invoice berlakunya sudah punya alokasi pembayaran hidup, termasuk sebagian (409 `3133`,
    /// US-1920 AC4, KEPUTUSAN-1434).
    OrderHasPayment,
    /// Penetapan jadwal pesanan yang belum lunas (409 `3175`, US-1911 AC2, AB-83).
    OrderNotPaid,
    /// `quote_id` sudah dipakai untuk pesanan dengan isian berbeda atau perusahaan lain (409 `3006`, KU-05).
    IdempotencyConflict,
    /// Penagihan korporat belum aktif: rekening tujuan invoice belum dikonfigurasi (409 `3124`, KEPUTUSAN-1321).
    BillingInactive,
    /// Invoice pengganti untuk perusahaan yang sudah dihapus lunak (409 `3125`, TD-443, KEPUTUSAN-1373).
    InvoiceCompanyDeleted,
    /// Peserta perusahaan: email, nomor HP, atau nomor induk karyawan sudah dipakai peserta aktif lain di perusahaan yang
    /// sama (409 `3126`, US-1918 AC5, KEPUTUSAN-1420); galat per field tanpa isi peserta lain.
    ParticipantDuplicate(Vec<FieldError>),
    /// Peserta perusahaan sudah diubah sejak dibuka (409 `3127`, US-1918 AC9, KEPUTUSAN-1426, KEPUTUSAN-1450).
    ParticipantVersionConflict,
    /// Grup peserta: nama sama (tanpa beda huruf) dengan grup aktif lain di perusahaan yang sama (409 `3128`, US-1919
    /// AC3, KEPUTUSAN-1424); galat per field `name`.
    ParticipantGroupNameDuplicate(Vec<FieldError>),
    /// Grup peserta sudah diubah sejak dibuka (409 `3129`, US-1919 AC4, KEPUTUSAN-1504).
    ParticipantGroupVersionConflict,
    /// Mutasi bank sudah tercatat dengan kunci yang sama (409 `3140`, US-1910 AC5, KEPUTUSAN-1542).
    PaymentEntryDuplicate,
    /// Total alokasi melebihi sisa mutasi (409 `3141`, US-1910 AC1a).
    AllocationExceedsEntry,
    /// Alokasi melebihi sisa tagihan invoice (409 `3142`, Q2 = b, KEPUTUSAN-1547).
    AllocationExceedsInvoice,
    /// Invoice tujuan alokasi tidak Terbit (409 `3143`).
    InvoiceNotAllocatable,
    /// Pembalik alokasi invoice Lunas setelah pesanan terjadwal (409 `3144`, Q3 = A, KEPUTUSAN-1549).
    PaymentReversalRefused,
    /// Mutasi atau invoice masih memiliki alokasi hidup (409 `3145`).
    PaymentLiveAllocations,
    /// Alokasi lintas perusahaan tanpa konfirmasi (409 `3146`, Q5 = A, KEPUTUSAN-1550).
    CrossCompanyUnacknowledged,
    /// Penyetuju sama dengan pengaju (409 `3147`, US-1910 AC7, KEPUTUSAN-1540).
    PaymentSeparationOfDuties,
    /// Pengajuan perubahan data legal perusahaan masih menunggu keputusan Verifikator (409 `3135`, CR-054 P2 Bagian B).
    LegalChangeOpen,
    /// Petugas tidak boleh memproses aksi ini: email akun petugas sama dengan email akun HR pengaju atau sasaran setelah
    /// dinormalisasi (409 `3117`, pola KEPUTUSAN-940; CR-054 P2 Bagian B).
    SeparationOfDuties,
    /// Tautan undangan peserta tidak berlaku (409 `3136`, US-1908 AC5): satu jawaban untuk semua sebab.
    InvitationInvalid,
    /// Email akun pasien berbeda dari email undangan (409 `3137`, US-1908 AC4, UP-83).
    InvitationEmailMismatch,
    /// Batas kirim ulang undangan per peserta atau per perusahaan per hari tercapai (429 `3138`, US-1908 AC1b).
    InvitationResendLimited,
    /// Undangan peserta tidak dapat dikirim ulang saat ini (409 `3139`, US-1908 AC1b).
    InvitationNotResendable,
    /// Metode pembayaran tidak tersedia untuk invoice ini (409 `3150`, US-1921 AC8).
    PaymentMethodUnavailable,
    /// Pembayaran gateway belum dapat dibuat (409 `3151`, ADR-036 butir 2).
    PaymentNotReady,
    /// Masih ada instruksi pembayaran aktif yang tidak dirujuk untuk diganti (409 `3152`, US-1921 AC6, US-1920 AC10,
    /// US-1909 AC8).
    PaymentInstructionActive,
    /// Invoice tidak dapat dibayar (409 `3153`, US-1921 AC4).
    InvoiceNotPayable,
    /// Biaya metode berubah sejak ditampilkan (409 `3155`, US-1921 AC9).
    PaymentFeeChanged,
    /// Pesanan tidak dapat ditutup manual pada statusnya (409 `3156`, US-1925 AC8).
    OrderClosureNotAllowed,
    /// Pesanan sudah punya pengajuan penutupan manual yang menunggu (409 `3157`, US-1925 AC8).
    OrderClosurePending,
    /// Payment gateway melewati batas waktu (504 `4001`, US-1921 AC7).
    UpstreamTimeout,
    /// Payment gateway menolak atau menjawab tidak sah (502 `4002`, US-1921 AC7).
    UpstreamBadGateway,
    /// Invoice sudah punya nomor faktur pajak berlaku (409 `3260`, US-1926 AC4).
    TaxInvoiceRefActive,
    /// Kehadiran peserta: pesanan belum Terjadwal atau Selesai (409 `3290`, US-1912 AC1).
    AttendanceUnavailable,
    /// Kehadiran peserta dicatat sebelum hari layanan (409 `3291`, KEPUTUSAN-1788).
    AttendanceBeforeServiceDay,
    /// Ringkasan hasil peserta: pesanan belum Terjadwal atau Selesai (409 `3292`, US-1914).
    ResultSummaryUnavailable,
    /// Ringkasan hasil peserta dicatat sebelum hari layanan (409 `3293`, US-1914).
    ResultSummaryBeforeServiceDay,
    /// Transisi status kalah bersaing atau tidak sah (409 `3005`, AB-36).
    StatusConflict,
    /// Batas laju pendaftaran terlampaui (429).
    RateLimited,
    /// Galat berkas dari modul `platform`.
    File(FileError),
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for CorporateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::AlreadyDecided => f.write_str("pengajuan sudah diputuskan"),
            Self::NibAlreadyRegistered => f.write_str("NIB sudah terdaftar"),
            Self::HrEmailAlreadyRegistered => f.write_str("email HR sudah dipakai"),
            Self::ConsentOutdated => f.write_str("teks persetujuan sudah berganti"),
            Self::DocumentsNotManageable => f.write_str("dokumen tidak dapat dikelola"),
            Self::DocumentsIncomplete => f.write_str("dokumen belum lengkap"),
            Self::DocumentsChanged => f.write_str("dokumen berubah sejak dilihat"),
            Self::NotResubmittable => f.write_str("pengajuan tidak dapat diajukan ulang"),
            Self::ResubmissionIncomplete => {
                f.write_str("dokumen belum lengkap untuk pengajuan ulang")
            }
            Self::NibInUseByActive => f.write_str("NIB dipakai perusahaan Aktif lain"),
            Self::OrderAboveMaximum => f.write_str("jumlah peserta melebihi maksimal paket"),
            Self::OrderTaxRateNotSet => f.write_str("pengaturan pajak belum lengkap"),
            Self::OrderQuoteChanged => f.write_str("ringkasan pesanan berubah"),
            Self::OrderHasPayment => f.write_str("pesanan sudah menerima pembayaran"),
            Self::OrderNotPaid => f.write_str("pesanan belum lunas"),
            Self::OrderParticipantsChanged => f.write_str("daftar peserta pesanan berubah"),
            Self::ParticipantImportChanged => f.write_str("pratinjau impor peserta berubah"),
            Self::IdempotencyConflict => f.write_str("quote_id dipakai dengan isi berbeda"),
            Self::BillingInactive => f.write_str("penagihan korporat belum aktif"),
            Self::InvoiceCompanyDeleted => f.write_str("perusahaan invoice sudah dihapus"),
            Self::ParticipantDuplicate(_) => f.write_str("data peserta duplikat"),
            Self::ParticipantVersionConflict => f.write_str("data peserta sudah diubah"),
            Self::ParticipantGroupNameDuplicate(_) => f.write_str("nama grup peserta duplikat"),
            Self::ParticipantGroupVersionConflict => f.write_str("grup peserta sudah diubah"),
            Self::PaymentEntryDuplicate => f.write_str("mutasi bank sudah tercatat"),
            Self::AllocationExceedsEntry => f.write_str("alokasi melebihi sisa mutasi"),
            Self::AllocationExceedsInvoice => f.write_str("alokasi melebihi sisa tagihan"),
            Self::InvoiceNotAllocatable => f.write_str("invoice tidak dapat menerima pembayaran"),
            Self::PaymentReversalRefused => f.write_str("pembalik alokasi ditolak"),
            Self::PaymentLiveAllocations => f.write_str("masih ada alokasi hidup"),
            Self::CrossCompanyUnacknowledged => {
                f.write_str("alokasi lintas perusahaan belum dikonfirmasi")
            }
            Self::PaymentSeparationOfDuties => f.write_str("pemisahan tugas pembayaran"),
            Self::LegalChangeOpen => f.write_str("pengajuan perubahan data masih terbuka"),
            Self::SeparationOfDuties => f.write_str("pemisahan tugas"),
            Self::InvitationInvalid => f.write_str("undangan tidak berlaku"),
            Self::InvitationEmailMismatch => f.write_str("email undangan berbeda"),
            Self::InvitationResendLimited => f.write_str("batas kirim ulang undangan"),
            Self::InvitationNotResendable => f.write_str("undangan tidak dapat dikirim ulang"),
            Self::PaymentMethodUnavailable => f.write_str("metode pembayaran tidak tersedia"),
            Self::PaymentNotReady => f.write_str("pembayaran gateway belum siap"),
            Self::PaymentInstructionActive => f.write_str("instruksi pembayaran masih aktif"),
            Self::InvoiceNotPayable => f.write_str("invoice tidak dapat dibayar"),
            Self::PaymentFeeChanged => f.write_str("biaya metode berubah"),
            Self::OrderClosureNotAllowed => f.write_str("pesanan tidak dapat ditutup manual"),
            Self::OrderClosurePending => f.write_str("pengajuan penutupan masih menunggu"),
            Self::UpstreamTimeout => f.write_str("payment gateway melewati batas waktu"),
            Self::UpstreamBadGateway => f.write_str("payment gateway tidak menjawab dengan benar"),
            Self::TaxInvoiceRefActive => f.write_str("nomor faktur pajak masih berlaku"),
            Self::AttendanceUnavailable => f.write_str("kehadiran belum tersedia"),
            Self::AttendanceBeforeServiceDay => f.write_str("hari layanan belum tiba"),
            Self::ResultSummaryUnavailable => f.write_str("ringkasan hasil belum tersedia"),
            Self::ResultSummaryBeforeServiceDay => f.write_str("hari layanan belum tiba"),
            Self::StatusConflict => f.write_str("konflik status"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::File(e) => write!(f, "berkas: {e}"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for CorporateError {}

impl ApiError for CorporateError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::NotFound => codes::NOT_FOUND,
            Self::Forbidden => codes::FORBIDDEN,
            Self::Validation(_) => codes::INVALID,
            Self::AlreadyDecided => codes::STATUS_CONFLICT,
            Self::NibAlreadyRegistered => codes::NIB_ALREADY_REGISTERED,
            Self::HrEmailAlreadyRegistered => codes::HR_EMAIL_ALREADY_REGISTERED,
            Self::ConsentOutdated => codes::REGISTRATION_CONSENT_OUTDATED,
            Self::DocumentsNotManageable => codes::DOCUMENTS_NOT_MANAGEABLE,
            Self::DocumentsIncomplete => codes::DOCUMENTS_INCOMPLETE,
            Self::DocumentsChanged => codes::DOCUMENTS_CHANGED,
            Self::NotResubmittable => codes::STATUS_CONFLICT,
            Self::ResubmissionIncomplete => codes::RESUBMISSION_DOCUMENTS_INCOMPLETE,
            Self::NibInUseByActive => codes::NIB_IN_USE_BY_ACTIVE,
            Self::OrderAboveMaximum => codes::CORPORATE_ORDER_ABOVE_MAXIMUM,
            Self::OrderTaxRateNotSet => codes::CORPORATE_ORDER_TAX_RATE_NOT_SET,
            Self::OrderQuoteChanged => codes::CORPORATE_ORDER_QUOTE_CHANGED,
            Self::OrderParticipantsChanged => codes::CORPORATE_ORDER_PARTICIPANTS_CHANGED,
            Self::ParticipantImportChanged => codes::CORPORATE_PARTICIPANT_IMPORT_CHANGED,
            Self::OrderHasPayment => codes::CORPORATE_ORDER_HAS_PAYMENT,
            Self::OrderNotPaid => codes::CORPORATE_ORDER_NOT_PAID,
            Self::IdempotencyConflict => codes::IDEMPOTENCY_KEY_REUSED,
            Self::BillingInactive => codes::CORPORATE_BILLING_INACTIVE,
            Self::InvoiceCompanyDeleted => codes::CORPORATE_INVOICE_COMPANY_DELETED,
            Self::ParticipantDuplicate(_) => codes::CORPORATE_PARTICIPANT_DUPLICATE,
            Self::ParticipantVersionConflict => codes::CORPORATE_PARTICIPANT_VERSION_CONFLICT,
            Self::ParticipantGroupNameDuplicate(_) => {
                codes::CORPORATE_PARTICIPANT_GROUP_NAME_DUPLICATE
            }
            Self::ParticipantGroupVersionConflict => {
                codes::CORPORATE_PARTICIPANT_GROUP_VERSION_CONFLICT
            }
            Self::PaymentEntryDuplicate => codes::BANK_STATEMENT_ENTRY_DUPLICATE,
            Self::AllocationExceedsEntry => codes::PAYMENT_ALLOCATION_EXCEEDS_ENTRY,
            Self::AllocationExceedsInvoice => codes::PAYMENT_ALLOCATION_EXCEEDS_INVOICE,
            Self::InvoiceNotAllocatable => codes::INVOICE_NOT_ALLOCATABLE,
            Self::PaymentReversalRefused => codes::PAYMENT_REVERSAL_REFUSED,
            Self::PaymentLiveAllocations => codes::PAYMENT_LIVE_ALLOCATIONS,
            Self::CrossCompanyUnacknowledged => codes::PAYMENT_CROSS_COMPANY_UNACKNOWLEDGED,
            Self::PaymentSeparationOfDuties => codes::PAYMENT_SEPARATION_OF_DUTIES,
            Self::LegalChangeOpen => codes::CORPORATE_LEGAL_CHANGE_OPEN,
            Self::SeparationOfDuties => codes::RECOVERY_SEPARATION_OF_DUTIES,
            Self::InvitationInvalid => codes::CORPORATE_INVITATION_INVALID,
            Self::InvitationEmailMismatch => codes::CORPORATE_INVITATION_EMAIL_MISMATCH,
            Self::InvitationResendLimited => codes::CORPORATE_INVITATION_RESEND_LIMITED,
            Self::InvitationNotResendable => codes::CORPORATE_INVITATION_NOT_RESENDABLE,
            Self::PaymentMethodUnavailable => codes::CORPORATE_PAYMENT_METHOD_UNAVAILABLE,
            Self::PaymentNotReady => codes::CORPORATE_PAYMENT_NOT_READY,
            Self::PaymentInstructionActive => codes::CORPORATE_PAYMENT_INSTRUCTION_ACTIVE,
            Self::InvoiceNotPayable => codes::CORPORATE_INVOICE_NOT_PAYABLE,
            Self::PaymentFeeChanged => codes::CORPORATE_PAYMENT_FEE_CHANGED,
            Self::OrderClosureNotAllowed => codes::CORPORATE_ORDER_CLOSURE_NOT_ALLOWED,
            Self::OrderClosurePending => codes::CORPORATE_ORDER_CLOSURE_PENDING,
            Self::UpstreamTimeout => codes::UPSTREAM_TIMEOUT,
            Self::UpstreamBadGateway => codes::UPSTREAM_BAD_GATEWAY,
            Self::TaxInvoiceRefActive => codes::CORPORATE_TAX_INVOICE_REF_ACTIVE,
            Self::AttendanceUnavailable => codes::CORPORATE_ATTENDANCE_UNAVAILABLE,
            Self::AttendanceBeforeServiceDay => codes::CORPORATE_ATTENDANCE_BEFORE_SERVICE_DAY,
            Self::ResultSummaryUnavailable => codes::CORPORATE_RESULT_SUMMARY_UNAVAILABLE,
            Self::ResultSummaryBeforeServiceDay => {
                codes::CORPORATE_RESULT_SUMMARY_BEFORE_SERVICE_DAY
            }
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::File(e) => e.response_code(),
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e)
            | Self::ParticipantDuplicate(e)
            | Self::ParticipantGroupNameDuplicate(e) => e,
            Self::File(e) => e.field_errors(),
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (CorporateError::BadRequest, "1003"),
            (CorporateError::UnsupportedMediaType, "1004"),
            (CorporateError::PayloadTooLarge, "1005"),
            (CorporateError::NotFound, "3001"),
            (CorporateError::Forbidden, "2003"),
            (CorporateError::Validation(vec![]), "1001"),
            (CorporateError::AlreadyDecided, "3005"),
            (CorporateError::NibAlreadyRegistered, "3110"),
            (CorporateError::HrEmailAlreadyRegistered, "3111"),
            (CorporateError::ConsentOutdated, "3106"),
            (CorporateError::DocumentsNotManageable, "3112"),
            (CorporateError::DocumentsIncomplete, "3113"),
            (CorporateError::DocumentsChanged, "3114"),
            (CorporateError::NotResubmittable, "3005"),
            (CorporateError::ResubmissionIncomplete, "3115"),
            (CorporateError::NibInUseByActive, "3116"),
            (CorporateError::OrderAboveMaximum, "3121"),
            (CorporateError::OrderTaxRateNotSet, "3122"),
            (CorporateError::OrderQuoteChanged, "3123"),
            (CorporateError::IdempotencyConflict, "3006"),
            (CorporateError::BillingInactive, "3124"),
            (CorporateError::InvoiceCompanyDeleted, "3125"),
            (CorporateError::ParticipantDuplicate(vec![]), "3126"),
            (CorporateError::ParticipantVersionConflict, "3127"),
            (
                CorporateError::ParticipantGroupNameDuplicate(vec![]),
                "3128",
            ),
            (CorporateError::ParticipantGroupVersionConflict, "3129"),
            (CorporateError::ParticipantImportChanged, "3132"),
            (CorporateError::OrderHasPayment, "3133"),
            (CorporateError::PaymentEntryDuplicate, "3140"),
            (CorporateError::AllocationExceedsEntry, "3141"),
            (CorporateError::AllocationExceedsInvoice, "3142"),
            (CorporateError::InvoiceNotAllocatable, "3143"),
            (CorporateError::PaymentReversalRefused, "3144"),
            (CorporateError::PaymentLiveAllocations, "3145"),
            (CorporateError::CrossCompanyUnacknowledged, "3146"),
            (CorporateError::PaymentSeparationOfDuties, "3147"),
            (CorporateError::LegalChangeOpen, "3135"),
            (CorporateError::SeparationOfDuties, "3117"),
            (CorporateError::InvitationInvalid, "3136"),
            (CorporateError::InvitationEmailMismatch, "3137"),
            (CorporateError::InvitationResendLimited, "3138"),
            (CorporateError::InvitationNotResendable, "3139"),
            (CorporateError::PaymentMethodUnavailable, "3150"),
            (CorporateError::PaymentNotReady, "3151"),
            (CorporateError::PaymentInstructionActive, "3152"),
            (CorporateError::InvoiceNotPayable, "3153"),
            (CorporateError::PaymentFeeChanged, "3155"),
            (CorporateError::OrderClosureNotAllowed, "3156"),
            (CorporateError::OrderClosurePending, "3157"),
            (CorporateError::UpstreamTimeout, "4001"),
            (CorporateError::UpstreamBadGateway, "4002"),
            (CorporateError::TaxInvoiceRefActive, "3260"),
            (CorporateError::AttendanceUnavailable, "3290"),
            (CorporateError::AttendanceBeforeServiceDay, "3291"),
            (CorporateError::ResultSummaryUnavailable, "3292"),
            (CorporateError::ResultSummaryBeforeServiceDay, "3293"),
            (CorporateError::StatusConflict, "3005"),
            (CorporateError::RateLimited, "1006"),
            (CorporateError::File(FileError::NotFound), "3001"),
            (CorporateError::Database, "9003"),
            (CorporateError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
