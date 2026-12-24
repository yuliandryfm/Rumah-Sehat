//! DTO pendaftaran klinik/lab pasien (`/patient/v1/clinic-lab-registrations`). Field JSON snake_case bahasa Inggris
//! (coding-standards §2.5), waktu ISO 8601 dengan offset (ADR-017 butir 1), Rupiah bilangan bulat; permintaan menolak
//! field yang tidak dikenal. Harga rekanan dan margin tidak pernah ke respons (AB-13).

use super::domain::{OrderStatus, RegistrationKind};
use super::service::OrderView;
use crate::modules::payment::api as payment;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Galat pemetaan DTO (selalu galat internal).
#[derive(Debug)]
pub(super) struct DtoError;

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339).map_err(|_| DtoError)
}

/// Isian pemesanan pendaftaran.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateRegistrationRequest {
    /// Penerima layanan milik akun pemanggil (UUID) yang identitasnya sudah "Disetujui" (US-107).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) care_recipient_id: String,
    /// Pilihan layanan rekanan (`service_offer_id` dari pencarian US-401).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) service_offer_id: String,
    /// ID slot di sistem rekanan (`slot_id` dari daftar jadwal rekanan).
    #[schema(min_length = 1, max_length = 64, example = "slot-20270301-0900")]
    pub(super) slot_id: String,
    /// Harga bayar satu orang yang ditampilkan ke pasien (Rupiah, tanpa PPN). Berbeda dari harga saat ini = `3209`.
    #[schema(minimum = 0, maximum = 999_999_999_999_i64, example = 105000)]
    pub(super) quoted_price_idr: i64,
}

/// Jenis pendaftaran.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RegistrationKindDto {
    /// Pendaftaran klinik.
    ClinicRegistration,
    /// Pendaftaran lab.
    LabRegistration,
}

impl From<RegistrationKind> for RegistrationKindDto {
    fn from(k: RegistrationKind) -> Self {
        match k {
            RegistrationKind::Clinic => Self::ClinicRegistration,
            RegistrationKind::Lab => Self::LabRegistration,
        }
    }
}

/// Status pendaftaran (DD §0.9; label PRD §3.6).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum OrderStatusDto {
    /// Menunggu pembayaran.
    AwaitingPayment,
    /// Terkonfirmasi.
    Confirmed,
    /// Kedaluwarsa.
    Expired,
    /// Dibatalkan pasien.
    CancelledByPatient,
    /// Dibatalkan rekanan.
    CancelledByPartner,
    /// Dibatalkan sistem.
    CancelledBySystem,
    /// Check-in.
    CheckedIn,
    /// Pasien tidak hadir.
    PatientNoShow,
    /// Selesai.
    Completed,
}

impl From<OrderStatus> for OrderStatusDto {
    fn from(s: OrderStatus) -> Self {
        match s {
            OrderStatus::AwaitingPayment => Self::AwaitingPayment,
            OrderStatus::Confirmed => Self::Confirmed,
            OrderStatus::Expired => Self::Expired,
            OrderStatus::CancelledByPatient => Self::CancelledByPatient,
            OrderStatus::CancelledByPartner => Self::CancelledByPartner,
            OrderStatus::CancelledBySystem => Self::CancelledBySystem,
            OrderStatus::CheckedIn => Self::CheckedIn,
            OrderStatus::PatientNoShow => Self::PatientNoShow,
            OrderStatus::Completed => Self::Completed,
        }
    }
}

impl From<OrderStatusDto> for OrderStatus {
    fn from(s: OrderStatusDto) -> Self {
        match s {
            OrderStatusDto::AwaitingPayment => Self::AwaitingPayment,
            OrderStatusDto::Confirmed => Self::Confirmed,
            OrderStatusDto::Expired => Self::Expired,
            OrderStatusDto::CancelledByPatient => Self::CancelledByPatient,
            OrderStatusDto::CancelledByPartner => Self::CancelledByPartner,
            OrderStatusDto::CancelledBySystem => Self::CancelledBySystem,
            OrderStatusDto::CheckedIn => Self::CheckedIn,
            OrderStatusDto::PatientNoShow => Self::PatientNoShow,
            OrderStatusDto::Completed => Self::Completed,
        }
    }
}

/// Filter dan halaman riwayat pendaftaran.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ListParams {
    /// Hanya pendaftaran untuk penerima layanan ini (milik akun pemanggil; milik akun lain = `3001`).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) care_recipient_id: Option<String>,
    /// Hanya pendaftaran berstatus ini.
    pub(super) status: Option<OrderStatusDto>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Rekanan pemberi layanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e")]
    pub(super) partner_id: String,
    pub(super) name: String,
    pub(super) address_line: String,
    pub(super) city_name: String,
    pub(super) province_name: String,
}

/// Pendaftaran klinik/lab milik pemanggil.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RegistrationDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) order_id: String,
    /// Nomor pesanan yang dibaca manusia (`RS-YYMMDD-XXXXXX`).
    #[schema(example = "RS-270301-2HQ8WN")]
    pub(super) order_number: String,
    pub(super) kind: RegistrationKindDto,
    pub(super) status: OrderStatusDto,
    /// Penerima layanan. Pendaftaran selalu punya penerima; ID tetap terisi walau anggota keluarga sudah dihapus dari
    /// akun (riwayat tetap dapat dilihat, US-109 AC3), tetapi ID itu tidak lagi dapat dipakai sebagai filter
    /// `care_recipient_id` riwayat (`3001`).
    #[schema(required)]
    pub(super) care_recipient_id: Option<String>,
    /// Nama penerima layanan (US-403 AC1, US-406), juga untuk anggota keluarga yang sudah dihapus dari akun (riwayat
    /// tetap dapat dilihat, US-109 AC3); `null` bila data penerima tidak lagi tersedia.
    #[schema(required, example = "Sari Contoh")]
    pub(super) care_recipient_name: Option<String>,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e")]
    pub(super) service_offer_id: String,
    /// Nama layanan saat dipesan.
    pub(super) service_name: String,
    /// Rekanan; `null` bila data rekanan tidak lagi tersedia.
    #[schema(required)]
    pub(super) partner: Option<PartnerDto>,
    /// Mulai jadwal.
    #[schema(format = DateTime)]
    pub(super) scheduled_start_at: String,
    /// Akhir jadwal.
    #[schema(format = DateTime)]
    pub(super) scheduled_end_at: String,
    /// Zona waktu tampilan jadwal (IANA) dari rekanan.
    #[schema(example = "Asia/Jakarta")]
    pub(super) time_zone: String,
    /// Harga bayar per orang (Rupiah) tanpa PPN dan tanpa biaya metode pembayaran. Tindakan tambahan di lokasi dibayar
    /// di luar aplikasi (AB-16).
    #[schema(example = 105000)]
    pub(super) price_idr: i64,
    /// Total pembayaran (Rupiah) yang diterima untuk pesanan ini, sama dengan "Total" di bukti pembayaran (harga layanan,
    /// PPN, dan biaya transaksi metode; US-406 AC1, US-804 AC1). `null` bila pesanan belum dibayar (misalnya
    /// `awaiting_payment`, atau `expired` sebelum dibayar); pesanan yang sudah dibayar lalu dibatalkan tetap memuat nilai
    /// yang dibayar.
    #[schema(required, minimum = 1, example = 105000)]
    pub(super) total_paid_idr: Option<i64>,
    /// `true` = PPN belum dihitung (pengaturan pajak belum ditetapkan, KEPUTUSAN-669); total final saat pembayaran.
    pub(super) tax_pending: bool,
    /// Batas waktu pembayaran (slot ditahan sampai waktu ini, PB-07); hanya saat `awaiting_payment`.
    #[schema(format = DateTime, required)]
    pub(super) payment_due_at: Option<String>,
    /// Kode check-in 8 karakter (US-403); hanya saat `confirmed`.
    #[schema(required, example = "2HQ8WN4K")]
    pub(super) check_in_code: Option<String>,
    /// `true` = pasien dapat membatalkan sekarang (`POST .../{order_id}/cancel`): status `awaiting_payment` dan tidak ada
    /// instruksi pembayaran (VA/QRIS) yang masih berlaku. Selama instruksi masih berlaku `false`; tombol batal
    /// disembunyikan (KEPUTUSAN-2030).
    pub(super) can_cancel: bool,
    /// `true` = pasien dapat membatalkan pesanan yang sudah dibayar sekarang: status `confirmed` dan jadwal belum mulai
    /// (US-805). Pembatalan lewat `GET .../cancellation-terms` (nominal refund) lalu `POST .../cancel-paid`.
    pub(super) can_cancel_paid: bool,
    /// Refund terbaru pesanan ini (US-806, US-808); `null` bila tidak ada refund.
    #[schema(required)]
    pub(super) refund: Option<RegistrationRefundDto>,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
}

/// Status refund bagi pasien. `handling` = sedang ditangani Ruang Sehat (refund gagal dieksekusi atau perlu dicek; pasien
/// diberi tahu bahwa refund sedang ditangani, AB-32).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RefundStatusDto {
    /// Diproses.
    Processing,
    /// Berhasil.
    Succeeded,
    /// Sedang ditangani Ruang Sehat.
    Handling,
}

impl From<payment::PatientRefundStatus> for RefundStatusDto {
    fn from(s: payment::PatientRefundStatus) -> Self {
        match s {
            payment::PatientRefundStatus::Processing => Self::Processing,
            payment::PatientRefundStatus::Succeeded => Self::Succeeded,
            payment::PatientRefundStatus::Handling => Self::Handling,
        }
    }
}

/// Refund satu pesanan untuk pasien. Tanpa rincian kewajiban rekanan dan referensi penyedia.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RegistrationRefundDto {
    pub(super) status: RefundStatusDto,
    /// Nominal yang dikembalikan (Rupiah).
    #[schema(minimum = 1, example = 105000)]
    pub(super) amount_idr: i64,
    /// Refund dibuat.
    #[schema(format = DateTime)]
    pub(super) created_at: String,
    /// Status terakhir berubah.
    #[schema(format = DateTime)]
    pub(super) updated_at: String,
}

/// Isian pembatalan pesanan yang sudah dibayar (US-805 AC1, AC3).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CancelPaidRequest {
    /// Nominal refund yang dilihat dan dikonfirmasi pasien (`refund.amount_idr` dari `GET .../cancellation-terms`);
    /// 0 = pasien menyetujui pembatalan tanpa refund (RF-02). Berbeda dari perhitungan server = `3230`.
    #[schema(minimum = 0, maximum = 999_999_999_999_i64, example = 105000)]
    pub(super) accepted_refund_idr: i64,
}

/// Rincian refund bila pasien membatalkan sekarang.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundTermsDto {
    /// `true` = RF-01 (refund); `false` = RF-02 (sisa waktu kurang dari PB-01 atau harga layanan Rp0, tanpa refund).
    pub(super) eligible: bool,
    /// Nominal yang dikembalikan (harga layanan; biaya transaksi non-QRIS tidak kembali); 0 bila tidak ada refund.
    #[schema(minimum = 0, example = 105000)]
    pub(super) amount_idr: i64,
    /// Batas pembatalan berbayar-kembali dalam jam sebelum jadwal (PB-01 yang berlaku saat harga dikunci, AB-17).
    #[schema(minimum = 1, example = 24)]
    pub(super) window_hours: i64,
    /// Batas pembatalan dengan refund = mulai jadwal dikurangi PB-01. Pembatalan sesudahnya tanpa refund.
    #[schema(format = DateTime)]
    pub(super) cutoff_at: String,
}

/// Syarat pembatalan pesanan yang sudah dibayar (US-805 AC1, AC3, AC4).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CancellationTermsDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) order_id: String,
    /// `true` = pesanan dapat dibatalkan sekarang (`confirmed`, jadwal belum mulai); `false` = tombol batal tidak tersedia.
    pub(super) can_cancel: bool,
    /// Mulai jadwal.
    #[schema(format = DateTime)]
    pub(super) scheduled_start_at: String,
    /// Rincian refund; `null` bila `can_cancel` false.
    #[schema(required)]
    pub(super) refund: Option<RefundTermsDto>,
}

impl CancellationTermsDto {
    pub(super) fn from_terms(
        order_id: foundation::Uuid,
        t: super::cancel_paid::PaidTerms,
    ) -> Result<Self, DtoError> {
        Ok(Self {
            order_id: order_id.hyphenated().to_string(),
            can_cancel: t.can_cancel,
            scheduled_start_at: ts(t.schedule_start_at)?,
            refund: t
                .refund
                .map(|r| {
                    Ok::<_, DtoError>(RefundTermsDto {
                        eligible: r.eligible,
                        amount_idr: r.amount_idr,
                        window_hours: r.window_hours,
                        cutoff_at: ts(r.cutoff_at)?,
                    })
                })
                .transpose()?,
        })
    }
}

impl RegistrationDto {
    pub(super) fn from_view(v: OrderView) -> Result<Self, DtoError> {
        Ok(Self {
            order_id: v.order_id.hyphenated().to_string(),
            order_number: v.order_number,
            kind: v.kind.into(),
            status: v.status.into(),
            care_recipient_id: v.care_recipient_id.map(|id| id.hyphenated().to_string()),
            care_recipient_name: v.care_recipient_name,
            service_offer_id: v.offer_id.hyphenated().to_string(),
            service_name: v.service_name,
            partner: v.partner.map(|p| PartnerDto {
                partner_id: p.id.hyphenated().to_string(),
                name: p.display_name,
                address_line: p.address_line,
                city_name: p.city_name,
                province_name: p.province_name,
            }),
            scheduled_start_at: ts(v.scheduled_start_at)?,
            scheduled_end_at: ts(v.scheduled_end_at)?,
            time_zone: v.time_zone,
            price_idr: v.unit_price_idr,
            total_paid_idr: v.total_paid_idr,
            tax_pending: v.tax_pending,
            payment_due_at: v.payment_due_at.map(ts).transpose()?,
            check_in_code: v.check_in_code,
            can_cancel: v.can_cancel,
            can_cancel_paid: v.can_cancel_paid,
            refund: v
                .refund
                .map(|r| {
                    Ok::<_, DtoError>(RegistrationRefundDto {
                        status: r.status.into(),
                        amount_idr: r.amount_idr,
                        created_at: ts(r.created_at)?,
                        updated_at: ts(r.updated_at)?,
                    })
                })
                .transpose()?,
            created_at: ts(v.created_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pendaftaran (dibuat atau kiriman ulang).
    RegistrationEnvelope {
        data: RegistrationDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons syarat pembatalan pesanan yang sudah dibayar.
    CancellationTermsEnvelope {
        data: CancellationTermsDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons pendaftaran baru.
    RegistrationCreatedEnvelope {
        data: RegistrationDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons riwayat pendaftaran.
    RegistrationListEnvelope {
        page: RegistrationDto,
        RegistrationListData
    }
);
