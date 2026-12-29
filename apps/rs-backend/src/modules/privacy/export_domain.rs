//! Aturan salinan data pribadi (US-1604; DD A17.5 `data_export_package`; T1 EP-16, ADR-018 butir 3).
//!
//! - Salinan hanya untuk permintaan "akses dan salinan" atau "portabilitas" yang sudah Selesai (US-1604 AC1 "permintaan
//!   ... disetujui" = diselesaikan Petugas PDP, US-1603 AC3; usulan KEPUTUSAN US-1604-A).
//! - Masa unduh 7 hari (UP-47, US-1604 AC2) dihitung dari saat permintaan Selesai (salinan siap), inklusif: hari ke-7
//!   masih berlaku, hari ke-8 tidak (TC-US-1604-3).
//! - Format dapat dibaca mesin: dokumen JSON ([`build_document`]). Format dapat dibaca orang `[TIDAK DIKETAHUI]`
//!   (bentuknya belum ditetapkan dokumen; PDF butuh dependensi baru, HTML butuh perluasan CHECK `mime_type`): belum
//!   dibuat dan tidak ada di kontrak.
//! - Isi: profil, identitas, dan anggota keluarga dari modul `profile`; pendaftaran klinik/lab dan pemesanan konsultasi
//!   beserta riwayat statusnya (dengan keterangan yang dibuka, TD-2361) dan isi keluhan awal konsultasi yang dibuka
//!   (TD-2360) serta kehadiran pihak pasien di sesi konsultasi (`attendance`: jenis kejadian dan jam server, tanpa
//!   kejadian atau data tenaga kesehatan) dari modul `ordering`, pembayaran yang diterima, percobaan pembayaran yang tidak dibayar (TD-2361), dana
//!   diterima yang tidak mengonfirmasi pesanan (TD-2561), dan refundnya dari modul `payment`; isi kotak
//!   notifikasi di dalam aplikasi beserta jenis pesanan tujuannya (TD-2460) dari modul `notification` (TD-1420,
//!   KEPUTUSAN-3440..3443). Kategori lain di US-1604 AC1 (isi chat, catatan konsultasi, resep) belum ada di sistem
//!   sehingga tidak ada datanya. Data yang sudah ada di modul lain tetapi belum disusun (tiket keluhan, riwayat
//!   persetujuan, berkas dokumen identitas, kepesertaan program perusahaan, hasil lab) dan rekam jejak pemrosesan dari
//!   audit dinyatakan terang di
//!   `omitted_categories` ([`OMITTED_CATEGORIES`],
//!   usulan TD US-1604-A; KEPUTUSAN-1752, KEPUTUSAN-2502). Setiap kategori baru yang mulai tersimpan di sistem wajib
//!   masuk salinan atau daftar ini.
//! - Cakupan per subjek (TC-US-1604-2): salinan pemilik akun memuat pesanan semua penerima layanan akun itu (pemilik
//!   akun adalah pemesan) dan kotak notifikasi akun; salinan anggota keluarga hanya pesanan untuk anggota itu, tanpa
//!   notifikasi (milik akun, bukan anggota).

use super::dsr_domain::DataSubjectRequestType;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Date, Duration, OffsetDateTime};

/// Masa unduh salinan sejak salinan siap (UP-47, US-1604 AC2).
pub(super) const DOWNLOAD_WINDOW: Duration = Duration::days(7);

/// Versi bentuk dokumen JSON salinan; dinaikkan bila bentuknya berubah tidak kompatibel.
pub(super) const DOCUMENT_FORMAT_VERSION: i64 = 1;

/// Kategori data yang tersimpan di sistem (atau, untuk rekam jejak pemrosesan, tersirat di audit) tetapi belum
/// disusun ke salinan versi ini: `(kategori, alasan, keterangan)`. Dinyatakan terang agar salinan tidak terkesan
/// lengkap (US-1604 AC1; usulan TD US-1604-A). Alasan `not_yet_included`: datanya ada di modul pemiliknya tetapi belum
/// diambil lewat `api.rs` modul itu; `not_yet_available`: susunan datanya belum ada di sistem.
pub(super) const OMITTED_CATEGORIES: &[(&str, &str, &str)] = &[
    (
        "complaint_tickets",
        "not_yet_included",
        "Tiket keluhan dan pesannya tersimpan di modul layanan pelanggan, belum disertakan di salinan ini.",
    ),
    (
        "consent_records",
        "not_yet_included",
        "Riwayat persetujuan tersimpan di modul persetujuan, belum disertakan di salinan ini.",
    ),
    (
        "identity_document",
        "not_yet_included",
        "Berkas dokumen identitas dan NIK lengkap tidak disertakan; salinan hanya memuat status dan 4 digit terakhir NIK.",
    ),
    (
        "corporate_program_participation",
        "not_yet_included",
        "Data kepesertaan program perusahaan dan pesanan perusahaan yang memuat Anda belum disertakan di salinan ini.",
    ),
    (
        "lab_results",
        "not_yet_included",
        "Hasil lab dan riwayat koreksinya tersimpan di modul hasil lab dan dapat dilihat serta diunduh di aplikasi; bentuknya di salinan masih menunggu keputusan, sehingga belum disertakan di salinan ini.",
    ),
    (
        "processing_history",
        "not_yet_available",
        "Rekam jejak pemrosesan data dari catatan audit belum dapat disusun.",
    ),
];

/// Format berkas salinan (CHECK `format` DD A17.5). Hanya format dapat dibaca mesin yang sudah dibuat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportFormat {
    /// Dapat dibaca mesin (JSON).
    MachineReadable,
}

impl ExportFormat {
    /// Nilai kolom `format`.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::MachineReadable => "machine_readable",
        }
    }
}

/// Jenis permintaan yang menghasilkan salinan (US-1604 AC1).
pub(super) const fn produces_copy(t: DataSubjectRequestType) -> bool {
    matches!(
        t,
        DataSubjectRequestType::AccessCopy | DataSubjectRequestType::Portability
    )
}

/// Batas akhir unduh untuk salinan yang siap pada `ready_at`.
pub(super) fn available_until(ready_at: OffsetDateTime) -> OffsetDateTime {
    ready_at + DOWNLOAD_WINDOW
}

/// Apakah salinan yang siap pada `ready_at` masih dapat diunduh pada `now` (batas inklusif).
pub(super) fn still_downloadable(ready_at: OffsetDateTime, now: OffsetDateTime) -> bool {
    now <= available_until(ready_at)
}

/// Data diri satu penerima layanan di salinan.
pub(super) struct PersonRecord<'a> {
    pub(super) care_recipient_id: foundation::Uuid,
    pub(super) is_account_owner: bool,
    pub(super) relationship: Option<&'a str>,
    pub(super) full_name: &'a str,
    pub(super) birth_date: Date,
    pub(super) sex: &'a str,
    pub(super) recorded_at: OffsetDateTime,
}

/// Kontak akun (hanya bila subjek adalah pemilik akun).
pub(super) struct AccountContact<'a> {
    pub(super) phone: Option<&'a str>,
    pub(super) email: Option<&'a str>,
}

/// Satu alamat pemilik akun.
pub(super) struct AddressRecord<'a> {
    pub(super) label: Option<&'a str>,
    pub(super) recipient_name: &'a str,
    pub(super) recipient_phone: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) notes: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) is_default: bool,
}

/// Status identitas subjek (AB-05).
pub(super) struct IdentityRecord<'a> {
    pub(super) status: &'a str,
    pub(super) nik_last4: Option<&'a str>,
    pub(super) submitted_at: Option<OffsetDateTime>,
}

/// Pembayaran yang diterima untuk satu pesanan.
pub(super) struct PaymentRecord<'a> {
    pub(super) paid_at: OffsetDateTime,
    pub(super) amount_idr: i64,
    pub(super) method_code: &'a str,
    pub(super) method_name: &'a str,
}

/// Satu percobaan pembayaran tanpa dana masuk (TD-2361).
pub(super) struct UnpaidAttemptRecord<'a> {
    pub(super) created_at: OffsetDateTime,
    pub(super) method_code: &'a str,
    pub(super) method_name: &'a str,
    pub(super) amount_idr: i64,
    pub(super) expires_at: OffsetDateTime,
    pub(super) status: &'a str,
    pub(super) status_updated_at: OffsetDateTime,
}

/// Satu baris riwayat status pesanan (TD-2361). `note` = isi keterangan yang sudah dibuka; tidak pernah ke log.
pub(super) struct StatusEventRecord<'a> {
    pub(super) version: i32,
    pub(super) from_status: Option<&'a str>,
    pub(super) to_status: &'a str,
    pub(super) reason_code: Option<&'a str>,
    pub(super) actor_type: &'a str,
    pub(super) created_at: OffsetDateTime,
    pub(super) has_note: bool,
    pub(super) note: Option<&'a str>,
}

/// Dana diterima yang tidak mengonfirmasi pesanan (TD-2561); `refund` = refund atas dana itu bila ada (juga tercantum
/// di daftar refund pesanan).
pub(super) struct UnconfirmedReceiptRecord<'a> {
    pub(super) received_at: OffsetDateTime,
    pub(super) amount_idr: i64,
    pub(super) outcome: &'a str,
    pub(super) method_code: &'a str,
    pub(super) method_name: &'a str,
    pub(super) refund: Option<RefundRecord>,
}

/// Satu refund pesanan (status dari sudut pandang pasien).
pub(super) struct RefundRecord {
    pub(super) status: &'static str,
    pub(super) amount_idr: i64,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
}

/// Detail pendaftaran klinik/lab.
pub(super) struct RegistrationDetail<'a> {
    pub(super) service_name: &'a str,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) time_zone: &'a str,
}

/// Detail sesi konsultasi.
pub(super) struct ConsultationDetail<'a> {
    pub(super) consultation_mode: &'a str,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) duration_minutes: i32,
    pub(super) health_worker_name: Option<&'a str>,
    pub(super) health_worker_profession: Option<&'a str>,
    pub(super) has_chief_complaint: bool,
    /// Isi keluhan awal yang sudah dibuka (TD-2360); `None` bila tidak diisi atau wadahnya sudah dimusnahkan. Tidak
    /// pernah ke log.
    pub(super) chief_complaint: Option<&'a str>,
    /// Kehadiran pihak pasien di sesi, urut waktu (US-305/US-306). Tanpa ID akun dan tanpa kejadian tenaga kesehatan.
    pub(super) patient_attendance: Vec<AttendanceRecord<'a>>,
}

/// Satu kejadian kehadiran pihak pasien di sesi konsultasi.
pub(super) struct AttendanceRecord<'a> {
    /// `joined` | `left`.
    pub(super) event_type: &'a str,
    /// Jam server kejadian.
    pub(super) occurred_at: OffsetDateTime,
}

/// Detail per jenis pesanan; `None` = detail tidak ditemukan (pesanannya tetap disalin).
pub(super) enum OrderDetail<'a> {
    Registration(Option<RegistrationDetail<'a>>),
    Consultation(Option<ConsultationDetail<'a>>),
}

/// Satu pesanan dalam cakupan subjek beserta pembayaran dan refundnya.
pub(super) struct OrderRecord<'a> {
    pub(super) order_id: foundation::Uuid,
    pub(super) order_number: &'a str,
    pub(super) order_kind: &'a str,
    pub(super) care_recipient_id: Option<foundation::Uuid>,
    pub(super) partner_name: Option<&'a str>,
    pub(super) status: &'a str,
    pub(super) status_updated_at: OffsetDateTime,
    pub(super) created_at: OffsetDateTime,
    pub(super) quoted_price_idr: Option<i64>,
    pub(super) detail: OrderDetail<'a>,
    pub(super) payment: Option<PaymentRecord<'a>>,
    pub(super) refunds: Vec<RefundRecord>,
    /// Percobaan pembayaran tanpa dana masuk, terbaru dulu (TD-2361).
    pub(super) unpaid_payment_attempts: Vec<UnpaidAttemptRecord<'a>>,
    /// Dana diterima yang tidak mengonfirmasi pesanan, terbaru dulu (TD-2561).
    pub(super) unconfirmed_payment_receipts: Vec<UnconfirmedReceiptRecord<'a>>,
    /// Riwayat status, versi naik (TD-2361).
    pub(super) status_history: Vec<StatusEventRecord<'a>>,
}

/// Satu notifikasi di kotak notifikasi akun.
pub(super) struct NotificationRecord<'a> {
    pub(super) created_at: OffsetDateTime,
    pub(super) event_type: &'a str,
    pub(super) template_code: &'a str,
    pub(super) target_type: Option<&'a str>,
    pub(super) target_id: Option<foundation::Uuid>,
    /// Jenis pesanan tujuan bila tujuan pesanan pasien (TD-2460).
    pub(super) order_kind: Option<&'a str>,
    pub(super) read_at: Option<OffsetDateTime>,
}

/// Masukan dokumen salinan.
pub(super) struct DocumentInput<'a> {
    pub(super) generated_at: OffsetDateTime,
    pub(super) request_number: &'a str,
    pub(super) request_type: DataSubjectRequestType,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) completed_at: OffsetDateTime,
    pub(super) subject: PersonRecord<'a>,
    pub(super) contact: Option<AccountContact<'a>>,
    pub(super) addresses: Vec<AddressRecord<'a>>,
    pub(super) identity: IdentityRecord<'a>,
    /// Anggota keluarga (hanya bila subjek adalah pemilik akun).
    pub(super) family_members: Vec<PersonRecord<'a>>,
    /// Pesanan pendaftaran klinik/lab dan konsultasi dalam cakupan subjek, terbaru dulu.
    pub(super) orders: Vec<OrderRecord<'a>>,
    /// Kotak notifikasi akun (hanya bila subjek adalah pemilik akun), terbaru dulu.
    pub(super) notifications: Vec<NotificationRecord<'a>>,
}

/// Galat penyusunan dokumen (selalu galat internal).
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DocumentError;

fn ts(t: OffsetDateTime) -> Result<String, DocumentError> {
    t.format(&Rfc3339).map_err(|_| DocumentError)
}

fn person(p: &PersonRecord<'_>) -> Result<Value, DocumentError> {
    Ok(json!({
        "care_recipient_id": p.care_recipient_id.hyphenated().to_string(),
        "is_account_owner": p.is_account_owner,
        "relationship": p.relationship,
        "full_name": p.full_name,
        "birth_date": p.birth_date.to_string(),
        "sex": p.sex,
        "recorded_at": ts(p.recorded_at)?,
    }))
}

fn opt_ts(t: Option<OffsetDateTime>) -> Result<Value, DocumentError> {
    Ok(json!(t.map(ts).transpose()?))
}

fn refund(r: &RefundRecord) -> Result<Value, DocumentError> {
    Ok(json!({
        "status": r.status,
        "amount_idr": r.amount_idr,
        "created_at": ts(r.created_at)?,
        "updated_at": ts(r.updated_at)?,
    }))
}

fn order(o: &OrderRecord<'_>) -> Result<Value, DocumentError> {
    let payment = match &o.payment {
        Some(p) => json!({
            "paid_at": ts(p.paid_at)?,
            "amount_idr": p.amount_idr,
            "method_code": p.method_code,
            "method_name": p.method_name,
        }),
        None => Value::Null,
    };
    let refunds = o
        .refunds
        .iter()
        .map(refund)
        .collect::<Result<Vec<_>, DocumentError>>()?;
    let unconfirmed = o
        .unconfirmed_payment_receipts
        .iter()
        .map(|r| {
            Ok(json!({
                "received_at": ts(r.received_at)?,
                "amount_idr": r.amount_idr,
                "outcome": r.outcome,
                "method_code": r.method_code,
                "method_name": r.method_name,
                "refund": r.refund.as_ref().map(refund).transpose()?,
            }))
        })
        .collect::<Result<Vec<_>, DocumentError>>()?;
    let unpaid = o
        .unpaid_payment_attempts
        .iter()
        .map(|a| {
            Ok(json!({
                "created_at": ts(a.created_at)?,
                "method_code": a.method_code,
                "method_name": a.method_name,
                "amount_idr": a.amount_idr,
                "expires_at": ts(a.expires_at)?,
                "status": a.status,
                "status_updated_at": ts(a.status_updated_at)?,
            }))
        })
        .collect::<Result<Vec<_>, DocumentError>>()?;
    let history = o
        .status_history
        .iter()
        .map(|e| {
            Ok(json!({
                "version": e.version,
                "from_status": e.from_status,
                "to_status": e.to_status,
                "reason_code": e.reason_code,
                "actor_type": e.actor_type,
                "changed_at": ts(e.created_at)?,
                "has_note": e.has_note,
                "note": e.note,
            }))
        })
        .collect::<Result<Vec<_>, DocumentError>>()?;
    let mut v = json!({
        "order_id": o.order_id.hyphenated().to_string(),
        "order_number": o.order_number,
        "order_kind": o.order_kind,
        "care_recipient_id": o.care_recipient_id.map(|id| id.hyphenated().to_string()),
        "partner_name": o.partner_name,
        "status": o.status,
        "status_updated_at": ts(o.status_updated_at)?,
        "created_at": ts(o.created_at)?,
        "quoted_price_idr": o.quoted_price_idr,
        "payment": payment,
        "unpaid_payment_attempts": unpaid,
        "unconfirmed_payment_receipts": unconfirmed,
        "refunds": refunds,
        "status_history": history,
    });
    let obj = v.as_object_mut().ok_or(DocumentError)?;
    match &o.detail {
        OrderDetail::Registration(d) => {
            let d = d.as_ref();
            obj.insert("service_name".into(), json!(d.map(|d| d.service_name)));
            obj.insert(
                "scheduled_start_at".into(),
                opt_ts(d.map(|d| d.scheduled_start_at))?,
            );
            obj.insert(
                "scheduled_end_at".into(),
                opt_ts(d.map(|d| d.scheduled_end_at))?,
            );
            obj.insert("time_zone".into(), json!(d.map(|d| d.time_zone)));
        }
        OrderDetail::Consultation(d) => {
            let d = d.as_ref();
            obj.insert(
                "consultation_mode".into(),
                json!(d.map(|d| d.consultation_mode)),
            );
            obj.insert(
                "scheduled_start_at".into(),
                opt_ts(d.map(|d| d.scheduled_start_at))?,
            );
            obj.insert(
                "scheduled_end_at".into(),
                opt_ts(d.map(|d| d.scheduled_end_at))?,
            );
            obj.insert(
                "duration_minutes".into(),
                json!(d.map(|d| d.duration_minutes)),
            );
            obj.insert(
                "health_worker".into(),
                match d {
                    Some(d) => json!({
                        "full_name": d.health_worker_name,
                        "profession": d.health_worker_profession,
                    }),
                    None => Value::Null,
                },
            );
            obj.insert(
                "has_chief_complaint".into(),
                json!(d.map(|d| d.has_chief_complaint)),
            );
            obj.insert(
                "chief_complaint".into(),
                json!(d.and_then(|d| d.chief_complaint)),
            );
            let attendance = d
                .map(|d| d.patient_attendance.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|a| {
                    Ok(json!({
                        "participant_role": "patient",
                        "event_type": a.event_type,
                        "occurred_at": ts(a.occurred_at)?,
                    }))
                })
                .collect::<Result<Vec<_>, DocumentError>>()?;
            obj.insert("attendance".into(), Value::Array(attendance));
        }
    }
    Ok(v)
}

fn notification(n: &NotificationRecord<'_>) -> Result<Value, DocumentError> {
    Ok(json!({
        "created_at": ts(n.created_at)?,
        "event_type": n.event_type,
        "template_code": n.template_code,
        "target_type": n.target_type,
        "target_id": n.target_id.map(|id| id.hyphenated().to_string()),
        "order_kind": n.order_kind,
        "read_at": opt_ts(n.read_at)?,
    }))
}

/// Menyusun dokumen JSON salinan data pribadi (format dapat dibaca mesin). Hanya data subjek permintaan; anggota
/// keluarga hanya tercantum bila subjeknya pemilik akun (TC-US-1604-2).
pub(super) fn build_document(input: &DocumentInput<'_>) -> Result<Vec<u8>, DocumentError> {
    let mut profile = person(&input.subject)?;
    if let (Some(c), Some(obj)) = (&input.contact, profile.as_object_mut()) {
        obj.insert("phone".into(), json!(c.phone));
        obj.insert("email".into(), json!(c.email));
        let addresses: Vec<Value> = input
            .addresses
            .iter()
            .map(|a| {
                json!({
                    "label": a.label,
                    "recipient_name": a.recipient_name,
                    "recipient_phone": a.recipient_phone,
                    "address_line": a.address_line,
                    "province_name": a.province_name,
                    "city_name": a.city_name,
                    "postal_code": a.postal_code,
                    "notes": a.notes,
                    "time_zone": a.time_zone,
                    "is_default": a.is_default,
                })
            })
            .collect();
        obj.insert("addresses".into(), Value::Array(addresses));
    }
    let family = input
        .family_members
        .iter()
        .map(person)
        .collect::<Result<Vec<_>, _>>()?;
    let mut registrations = Vec::new();
    let mut consultations = Vec::new();
    for o in &input.orders {
        match o.detail {
            OrderDetail::Registration(_) => registrations.push(order(o)?),
            OrderDetail::Consultation(_) => consultations.push(order(o)?),
        }
    }
    let notifications = input
        .notifications
        .iter()
        .map(notification)
        .collect::<Result<Vec<_>, _>>()?;
    let doc = json!({
        "document": "ruang_sehat_personal_data_copy",
        "format_version": DOCUMENT_FORMAT_VERSION,
        "generated_at": ts(input.generated_at)?,
        "request": {
            "request_number": input.request_number,
            "request_type": input.request_type.as_str(),
            "submitted_at": ts(input.submitted_at)?,
            "completed_at": ts(input.completed_at)?,
        },
        "profile": profile,
        "identity": {
            "status": input.identity.status,
            "nik_last4": input.identity.nik_last4,
            "submitted_at": input.identity.submitted_at.map(ts).transpose()?,
        },
        "family_members": family,
        "clinic_lab_registrations": registrations,
        "consultation_bookings": consultations,
        "in_app_notifications": notifications,
        "omitted_categories": OMITTED_CATEGORIES
            .iter()
            .map(|(category, reason, note)| json!({"category": category, "reason": reason, "note": note}))
            .collect::<Vec<_>>(),
    });
    serde_json::to_vec_pretty(&doc).map_err(|_| DocumentError)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::Uuid;
    use time::macros::{date, datetime};

    fn owner(id: Uuid) -> PersonRecord<'static> {
        PersonRecord {
            care_recipient_id: id,
            is_account_owner: true,
            relationship: None,
            full_name: "Pasien Sintetis",
            birth_date: date!(1990 - 01 - 02),
            sex: "female",
            recorded_at: datetime!(2027-01-01 00:00 UTC),
        }
    }

    #[test]
    fn only_copy_request_types_produce_a_copy() {
        assert!(produces_copy(DataSubjectRequestType::AccessCopy));
        assert!(produces_copy(DataSubjectRequestType::Portability));
        for t in [
            DataSubjectRequestType::Information,
            DataSubjectRequestType::Rectification,
            DataSubjectRequestType::Erasure,
            DataSubjectRequestType::Restriction,
            DataSubjectRequestType::Objection,
        ] {
            assert!(!produces_copy(t));
        }
    }

    #[test]
    fn day_seven_is_still_downloadable_and_day_eight_is_not() {
        let ready = datetime!(2027-03-01 03:00 UTC);
        assert!(still_downloadable(ready, ready));
        assert!(still_downloadable(ready, ready + Duration::days(7)));
        assert!(!still_downloadable(
            ready,
            ready + Duration::days(7) + Duration::seconds(1)
        ));
        assert!(!still_downloadable(ready, ready + Duration::days(8)));
    }

    // trace: US-1604 AC1 (KEPUTUSAN-1752: kategori yang belum disusun dinyatakan terang)
    #[test]
    fn document_is_json_with_profile_identity_family_and_declared_omissions() {
        let id = foundation::new_id();
        let member = foundation::new_id();
        let input = DocumentInput {
            generated_at: datetime!(2027-03-02 00:00 UTC),
            request_number: "DSR-1",
            request_type: DataSubjectRequestType::Portability,
            submitted_at: datetime!(2027-03-01 00:00 UTC),
            completed_at: datetime!(2027-03-01 12:00 UTC),
            subject: owner(id),
            contact: Some(AccountContact {
                phone: Some("+6281200000000"),
                email: Some("pasien@example.com"),
            }),
            addresses: vec![],
            identity: IdentityRecord {
                status: "approved",
                nik_last4: Some("1234"),
                submitted_at: None,
            },
            family_members: vec![PersonRecord {
                care_recipient_id: member,
                is_account_owner: false,
                relationship: Some("child"),
                ..owner(member)
            }],
            orders: vec![],
            notifications: vec![],
        };
        let v: Value = serde_json::from_slice(&build_document(&input).unwrap()).unwrap();
        assert_eq!(v["format_version"], 1);
        assert_eq!(v["request"]["request_type"], "portability");
        assert_eq!(v["profile"]["email"], "pasien@example.com");
        assert_eq!(v["identity"]["nik_last4"], "1234");
        assert_eq!(v["family_members"][0]["relationship"], "child");
        assert_eq!(v["clinic_lab_registrations"], json!([]));
        assert_eq!(v["consultation_bookings"], json!([]));
        assert_eq!(v["in_app_notifications"], json!([]));
        let omitted: Vec<&str> = v["omitted_categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["category"].as_str().unwrap())
            .collect();
        // trace: TD-1420 (pendaftaran/pembayaran, konsultasi, notifikasi kini disalin; hasil lab tetap dinyatakan
        // terang karena bentuknya menunggu keputusan owner); TD-2360/TD-2561 (keluhan awal dan dana yang tidak
        // mengonfirmasi pesanan kini disalin)
        assert_eq!(
            omitted,
            [
                "complaint_tickets",
                "consent_records",
                "identity_document",
                "corporate_program_participation",
                "lab_results",
                "processing_history"
            ]
        );
        assert_eq!(v["omitted_categories"][5]["reason"], "not_yet_available");
        assert_eq!(v["omitted_categories"][4]["reason"], "not_yet_included");
        assert_eq!(v["omitted_categories"][0]["reason"], "not_yet_included");
        assert!(
            v["omitted_categories"][4]["note"]
                .as_str()
                .unwrap()
                .contains("menunggu keputusan")
        );
    }

    // trace: US-1604 AC1, TD-1420 (pendaftaran klinik/lab + pembayaran + refund, konsultasi, notifikasi; KEPUTUSAN-3440)
    #[test]
    fn orders_payments_and_notifications_are_listed_per_category() {
        let id = foundation::new_id();
        let (reg, consult, bare, target) = (
            foundation::new_id(),
            foundation::new_id(),
            foundation::new_id(),
            foundation::new_id(),
        );
        let at = datetime!(2027-03-01 02:00 UTC);
        let input = DocumentInput {
            generated_at: datetime!(2027-03-02 00:00 UTC),
            request_number: "DSR-2",
            request_type: DataSubjectRequestType::AccessCopy,
            submitted_at: datetime!(2027-03-01 00:00 UTC),
            completed_at: datetime!(2027-03-01 12:00 UTC),
            subject: owner(id),
            contact: None,
            addresses: vec![],
            identity: IdentityRecord {
                status: "not_submitted",
                nik_last4: None,
                submitted_at: None,
            },
            family_members: vec![],
            orders: vec![
                OrderRecord {
                    order_id: reg,
                    order_number: "RS-270301-AAAAAA",
                    order_kind: "lab_registration",
                    care_recipient_id: Some(id),
                    partner_name: Some("Lab Sintetis"),
                    status: "cancelled_by_patient",
                    status_updated_at: at,
                    created_at: at,
                    quoted_price_idr: Some(110_000),
                    detail: OrderDetail::Registration(Some(RegistrationDetail {
                        service_name: "Cek darah lengkap",
                        scheduled_start_at: datetime!(2027-03-05 01:00 UTC),
                        scheduled_end_at: datetime!(2027-03-05 02:00 UTC),
                        time_zone: "Asia/Jakarta",
                    })),
                    payment: Some(PaymentRecord {
                        paid_at: at,
                        amount_idr: 110_000,
                        method_code: "QRIS",
                        method_name: "QRIS Sintetis",
                    }),
                    refunds: vec![RefundRecord {
                        status: "succeeded",
                        amount_idr: 110_000,
                        created_at: at,
                        updated_at: at,
                    }],
                    unconfirmed_payment_receipts: vec![UnconfirmedReceiptRecord {
                        received_at: datetime!(2027-03-01 02:05 UTC),
                        amount_idr: 110_000,
                        outcome: "duplicate",
                        method_code: "QRIS",
                        method_name: "QRIS Sintetis",
                        refund: Some(RefundRecord {
                            status: "processing",
                            amount_idr: 110_000,
                            created_at: at,
                            updated_at: at,
                        }),
                    }],
                    unpaid_payment_attempts: vec![UnpaidAttemptRecord {
                        created_at: datetime!(2027-03-01 01:00 UTC),
                        method_code: "VA_SINTETIS",
                        method_name: "VA Sintetis",
                        amount_idr: 112_500,
                        expires_at: datetime!(2027-03-01 01:30 UTC),
                        status: "cancelled",
                        status_updated_at: datetime!(2027-03-01 01:10 UTC),
                    }],
                    status_history: vec![
                        StatusEventRecord {
                            version: 1,
                            from_status: None,
                            to_status: "awaiting_payment",
                            reason_code: None,
                            actor_type: "patient",
                            created_at: at,
                            has_note: false,
                            note: None,
                        },
                        StatusEventRecord {
                            version: 2,
                            from_status: Some("awaiting_payment"),
                            to_status: "cancelled_by_patient",
                            reason_code: Some("patient_request"),
                            actor_type: "patient",
                            created_at: at,
                            has_note: true,
                            note: Some("Keterangan sintetis"),
                        },
                    ],
                },
                OrderRecord {
                    order_id: consult,
                    order_number: "RS-270301-BBBBBB",
                    order_kind: "consultation",
                    care_recipient_id: Some(id),
                    partner_name: None,
                    status: "awaiting_payment",
                    status_updated_at: at,
                    created_at: at,
                    quoted_price_idr: Some(75_000),
                    detail: OrderDetail::Consultation(Some(ConsultationDetail {
                        consultation_mode: "video",
                        scheduled_start_at: datetime!(2027-03-06 03:00 UTC),
                        scheduled_end_at: datetime!(2027-03-06 03:30 UTC),
                        duration_minutes: 30,
                        health_worker_name: Some("Dokter Sintetis"),
                        health_worker_profession: Some("doctor"),
                        has_chief_complaint: true,
                        chief_complaint: Some("Keluhan sintetis"),
                        patient_attendance: vec![AttendanceRecord {
                            event_type: "joined",
                            occurred_at: datetime!(2027-03-06 03:01 UTC),
                        }],
                    })),
                    payment: None,
                    refunds: vec![],
                    unconfirmed_payment_receipts: vec![UnconfirmedReceiptRecord {
                        received_at: at,
                        amount_idr: 70_000,
                        outcome: "amount_mismatch",
                        method_code: "VA_SINTETIS",
                        method_name: "VA Sintetis",
                        refund: None,
                    }],
                    unpaid_payment_attempts: vec![],
                    status_history: vec![],
                },
                OrderRecord {
                    order_id: bare,
                    order_number: "RS-270301-CCCCCC",
                    order_kind: "clinic_registration",
                    care_recipient_id: Some(id),
                    partner_name: None,
                    status: "expired",
                    status_updated_at: at,
                    created_at: at,
                    quoted_price_idr: None,
                    detail: OrderDetail::Registration(None),
                    payment: None,
                    refunds: vec![],
                    unconfirmed_payment_receipts: vec![],
                    unpaid_payment_attempts: vec![],
                    status_history: vec![],
                },
            ],
            notifications: vec![NotificationRecord {
                created_at: at,
                event_type: "identity_approved",
                template_code: "identity_approved",
                target_type: Some("identity_verification_request"),
                target_id: Some(target),
                order_kind: None,
                read_at: None,
            }],
        };
        let v: Value = serde_json::from_slice(&build_document(&input).unwrap()).unwrap();
        let regs = v["clinic_lab_registrations"].as_array().unwrap();
        assert_eq!(regs.len(), 2);
        assert_eq!(regs[0]["order_id"], reg.to_string());
        assert_eq!(regs[0]["service_name"], "Cek darah lengkap");
        assert_eq!(regs[0]["scheduled_start_at"], "2027-03-05T01:00:00Z");
        assert_eq!(regs[0]["payment"]["amount_idr"], 110_000);
        assert_eq!(regs[0]["payment"]["method_code"], "QRIS");
        assert_eq!(regs[0]["payment"]["method_name"], "QRIS Sintetis");
        assert_eq!(regs[0]["refunds"][0]["status"], "succeeded");
        // TD-2361: percobaan tak dibayar dan riwayat status beserta keterangannya.
        let attempt = &regs[0]["unpaid_payment_attempts"][0];
        assert_eq!(attempt["method_name"], "VA Sintetis");
        assert_eq!(attempt["expires_at"], "2027-03-01T01:30:00Z");
        assert_eq!(attempt["status"], "cancelled");
        let history = regs[0]["status_history"].as_array().unwrap();
        assert_eq!(history.len(), 2);
        assert!(history[0]["from_status"].is_null());
        assert_eq!(history[0]["has_note"], false);
        assert!(history[0]["note"].is_null());
        assert_eq!(history[1]["to_status"], "cancelled_by_patient");
        assert_eq!(history[1]["reason_code"], "patient_request");
        assert_eq!(history[1]["note"], "Keterangan sintetis");
        // TD-2561: dana yang tidak mengonfirmasi pesanan beserta refund atas dana itu.
        let receipt = &regs[0]["unconfirmed_payment_receipts"][0];
        assert_eq!(receipt["received_at"], "2027-03-01T02:05:00Z");
        assert_eq!(receipt["outcome"], "duplicate");
        assert_eq!(receipt["amount_idr"], 110_000);
        assert_eq!(receipt["method_name"], "QRIS Sintetis");
        assert_eq!(receipt["refund"]["status"], "processing");
        assert_eq!(regs[1]["unconfirmed_payment_receipts"], json!([]));
        assert_eq!(regs[1]["unpaid_payment_attempts"], json!([]));
        assert_eq!(regs[1]["status_history"], json!([]));
        // Detail yang tidak ditemukan: pesanan tetap disalin dengan nilai kosong.
        assert_eq!(regs[1]["status"], "expired");
        assert!(regs[1]["service_name"].is_null());
        assert!(regs[1]["payment"].is_null());
        let consults = v["consultation_bookings"].as_array().unwrap();
        assert_eq!(consults.len(), 1);
        assert_eq!(consults[0]["consultation_mode"], "video");
        assert_eq!(consults[0]["health_worker"]["profession"], "doctor");
        assert_eq!(consults[0]["has_chief_complaint"], true);
        // TD-2360: isi keluhan awal yang sudah dibuka.
        assert_eq!(consults[0]["chief_complaint"], "Keluhan sintetis");
        // Kehadiran pihak pasien (US-305/US-306): peran, jenis kejadian, jam server; tanpa ID akun.
        assert_eq!(
            consults[0]["attendance"],
            json!([{"participant_role": "patient", "event_type": "joined",
                    "occurred_at": "2027-03-06T03:01:00Z"}])
        );
        assert_eq!(
            consults[0]["unconfirmed_payment_receipts"][0]["outcome"],
            "amount_mismatch"
        );
        assert!(consults[0]["unconfirmed_payment_receipts"][0]["refund"].is_null());
        assert!(consults[0].get("service_name").is_none());
        assert_eq!(
            v["in_app_notifications"][0]["target_id"],
            target.to_string()
        );
        assert!(v["in_app_notifications"][0]["read_at"].is_null());
        assert!(v["in_app_notifications"][0]["order_kind"].is_null());
        // Minimisasi: tanpa kode check-in, referensi penyedia, atau harga rekanan/margin.
        let text = v.to_string();
        for forbidden in [
            "check_in_code",
            "gateway",
            "idempotency",
            "partner_price",
            "margin",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
    }
}
