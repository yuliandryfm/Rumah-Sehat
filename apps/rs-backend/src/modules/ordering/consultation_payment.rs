//! Sisi pemesanan dari pembayaran pesanan konsultasi (US-304 AC2, ADR-038 butir 3.4–3.6 dan 4). Modul kritis T1 (harga,
//! pembayaran). Dipanggil modul `payment` lewat `api` (satu arah); modul ini tidak memanggil penyedia pembayaran.
//!
//! - [`payable_consultation`]: pesanan konsultasi milik pemanggil beserta harga saat ini = tarif tenaga kesehatan yang
//!   **berlaku sekarang** + margin efektif klinik (AB-17; perubahan sebelum bayar tampil sebagai total baru, US-801 AC5).
//!   Tenaga kesehatan tidak siap melayani = harga tidak tersedia; PPN profesi bukan "Bebas PPN" = tidak dapat dibayar
//!   (KEPUTUSAN-2287, gagal-tertutup).
//! - [`lock_consultation_payment_in_tx`]: kunci proyeksi status, lalu periksa ulang tenaga kesehatan (dibaca tanpa kunci,
//!   butir 3.6) dan PPN profesi (butir 4) sebelum harga terkunci dan percobaan ditulis.
//! - [`insert_parameter_snapshot_in_tx`]: nilai PB-01/PB-02/PB-03 yang berlaku saat harga dikunci (DD A8.8).
//! - [`assess_consultation_receipt_in_tx`], [`confirm_consultation_paid_in_tx`], [`expire_unpaid_consultation_in_tx`]:
//!   cabang konsultasi penerima pembayaran (butir 3.4).

use super::consultation_domain::{CONSULTATION_KIND, ConsultationStatus, confirmation_deadline};
use super::consultation_repo as crepo;
use super::domain::OrderStatus;
use super::error::OrderingError;
use super::payment_link::{
    LockedRegistration, PaidConfirmation, PayableRegistration, PractitionerNotice, PriceSource,
    RegistrationPrice, ServicePrice, SystemConfirms, SystemExpires, SystemTransitionError,
    status_event, transition_error,
};
use super::payment_repo as prepo;
use super::repo::{OrderStatusStore, RepoError};
use super::service::{catalog_err, parameter_duration, profile_err, repo_err};
use crate::modules::catalog::api::{self as catalog, TaxTreatment};
use crate::modules::consultation::api::{self as consultation, Session};
use crate::modules::identity::api as identity;
use crate::modules::platform::api::{self as platform, ParameterKey};
use crate::modules::practitioner::api::{self as practitioner, ReadyHealthWorker};
use crate::modules::profile::api as profile;
use audit::{AuditContext, AuditEvent};
use foundation::{CorrelationId, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use status_flow::TransitionRules;
use time::OffsetDateTime;

/// Kode parameter yang disalin bersama harga terkunci konsultasi dan lingkupnya.
pub(super) const SNAPSHOT_PARAMETERS: [(&str, &str); 3] =
    [("pb_01", CONSULTATION_KIND), ("pb_02", ""), ("pb_03", "")];

fn db_unavailable<E>(_: E) -> OrderingError {
    OrderingError::Database
}

/// Tenaga kesehatan sesi siap melayani untuk klinik pesanan: terverifikasi, STR/SIP berlaku (tanggal WIB), akun aktif,
/// dan masih dinaungi klinik `partner_id` (AB-54, ADR-038 butir 3.4 langkah 5). Dibaca tanpa kunci.
async fn health_worker_ready_for(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
    partner_id: Uuid,
) -> Result<Option<ReadyHealthWorker>, OrderingError> {
    let Some(hw) = practitioner::ready_health_worker(conn, health_worker_id, false)
        .await
        .map_err(db_unavailable)?
        .filter(|h| h.partner_id == partner_id)
    else {
        return Ok(None);
    };
    let active = identity::health_worker_account_active(conn, hw.account_id)
        .await
        .map_err(db_unavailable)?;
    Ok(active.then_some(hw))
}

/// Pesanan konsultasi `order_id` milik akun pasien `account_id` beserta harga saat ini. Tidak ada, milik pasien lain,
/// atau jenis lain = [`OrderingError::NotFound`] (bentuk kueri kepemilikan ADR-038 butir 12). Tidak menulis.
pub async fn payable_consultation(
    pool: &PgPool,
    account_id: Uuid,
    order_id: Uuid,
) -> Result<PayableRegistration, OrderingError> {
    let patient_id = profile::patient_id_of_account(pool, account_id)
        .await
        .map_err(profile_err)?
        .ok_or(OrderingError::NotFound)?;
    let mut conn = pool.acquire().await.map_err(db_unavailable)?;
    let row = crepo::own_order(&mut conn, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::NotFound)?;
    let session = consultation::session_of_order(&mut conn, order_id)
        .await
        .map_err(db_unavailable)?
        .ok_or(OrderingError::Internal("session_missing"))?;
    // Status konsultasi (TD-1781): "Berlangsung" dan "Tenaga kesehatan tidak hadir" sah, bukan galat.
    let status =
        ConsultationStatus::parse(&row.status).ok_or(OrderingError::Internal("order_status"))?;
    let price = current_price(&mut conn, &session, row.partner_id).await?;
    if let RegistrationPrice::Ready(p) = price
        && p.price_total_idr != row.unit_price_idr
    {
        tracing::info!(patient_order_id = %row.order_id, "consultation_price_changed_before_payment");
    }
    Ok(PayableRegistration {
        order_id: row.order_id,
        patient_id,
        order_number: row.order_number,
        order_kind: CONSULTATION_KIND,
        partner_id: row.partner_id,
        scheduled_start_at: session.scheduled_start_at,
        awaiting_payment: status == ConsultationStatus::AwaitingPayment,
        status: status.as_str(),
        hold_expires_at: row.hold_expires_at,
        price,
    })
}

/// Harga saat ini sesi `session` di klinik `partner_id` (ADR-038 butir 4).
async fn current_price(
    conn: &mut PgConnection,
    session: &Session,
    partner_id: Uuid,
) -> Result<RegistrationPrice, OrderingError> {
    let Some(hw) = health_worker_ready_for(conn, session.health_worker_id, partner_id).await?
    else {
        return Ok(RegistrationPrice::Unavailable);
    };
    match catalog::consultation_tax_treatment(conn, &hw.profession)
        .await
        .map_err(catalog_err)?
    {
        Some(TaxTreatment::Exempt) => {}
        Some(TaxTreatment::Taxable) | None => return Ok(RegistrationPrice::TaxNotSupported),
    }
    let Some(rate) =
        practitioner::current_rate(conn, session.health_worker_id, &session.consultation_mode)
            .await
            .map_err(db_unavailable)?
    else {
        return Ok(RegistrationPrice::Unavailable);
    };
    let Some(p) = catalog::consultation_price(conn, partner_id, rate.fee_idr)
        .await
        .map_err(catalog_err)?
    else {
        return Ok(RegistrationPrice::Unavailable);
    };
    Ok(RegistrationPrice::Ready(ServicePrice {
        source: PriceSource::ConsultationRate(rate.id),
        margin_source: p.margin_source,
        margin: p.margin,
        partner_total_idr: p.fee_idr,
        margin_total_idr: p.margin_idr,
        price_total_idr: p.price_idr,
    }))
}

/// Mengunci proyeksi status pesanan konsultasi `order_id` di transaksi pembuatan percobaan bayar (`FOR UPDATE`, urutan
/// 3.2 langkah 3). Selama "Menunggu pembayaran", tenaga kesehatan diperiksa ulang tanpa kunci (tidak siap = galat
/// [`OrderingError::SlotUnavailable`], pemanggil menjawab `3210`) dan PPN profesi dibaca ulang (bukan "Bebas PPN" =
/// [`OrderingError::NotBookable`], `3213`), sebelum apa pun ditulis (ADR-038 butir 3.6 dan 4). `None` = bukan pesanan
/// konsultasi.
pub async fn lock_consultation_payment_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<LockedRegistration>, OrderingError> {
    let Some(r) = crepo::lock_consultation(&mut *conn, order_id)
        .await
        .map_err(repo_err)?
    else {
        return Ok(None);
    };
    let status =
        ConsultationStatus::parse(&r.status).ok_or(OrderingError::Internal("order_status"))?;
    if status == ConsultationStatus::AwaitingPayment {
        let session = consultation::session_of_order(&mut *conn, order_id)
            .await
            .map_err(db_unavailable)?
            .ok_or(OrderingError::Internal("session_missing"))?;
        let hw = health_worker_ready_for(&mut *conn, session.health_worker_id, r.partner_id)
            .await?
            .ok_or(OrderingError::SlotUnavailable)?;
        if catalog::consultation_tax_treatment(&mut *conn, &hw.profession)
            .await
            .map_err(catalog_err)?
            != Some(TaxTreatment::Exempt)
        {
            return Err(OrderingError::NotBookable);
        }
    }
    Ok(Some(LockedRegistration {
        awaiting_payment: status == ConsultationStatus::AwaitingPayment,
        expired: status == ConsultationStatus::Expired,
        hold_expires_at: r.hold_expires_at,
        partner_id: r.partner_id,
    }))
}

/// Menyalin nilai parameter `parameters` (pasangan kode dan lingkup) yang berlaku `now` ke harga terkunci `lock_id`
/// (DD A8.8): konsultasi [`SNAPSHOT_PARAMETERS`], pendaftaran klinik/lab PB-01 lingkup jenis pesanannya (TD-1608).
/// Parameter tidak ada = [`OrderingError::Unavailable`] tanpa efek (gagal-tertutup).
pub(super) async fn insert_parameter_snapshot_in_tx(
    conn: &mut PgConnection,
    account_id: Uuid,
    lock_id: Uuid,
    parameters: &[(&'static str, &'static str)],
    now: OffsetDateTime,
) -> Result<(), OrderingError> {
    for &(code, scope) in parameters {
        let key = ParameterKey::new(code, scope).ok_or(OrderingError::Internal("parameter_key"))?;
        let value = platform::business_parameter_at(&mut *conn, key, now)
            .await
            .map_err(db_unavailable)?
            .ok_or_else(|| {
                tracing::error!(parameter = code, "lock_snapshot_parameter_missing");
                OrderingError::Unavailable
            })?;
        crepo::insert_snapshot(
            &mut *conn,
            &crepo::NewSnapshot {
                id: new_id(),
                created_by: account_id,
                lock_id,
                business_parameter_id: value.id,
                param_code: code,
                scope_key: scope,
                value_number: value.value,
                unit: value.unit.as_str(),
            },
        )
        .await
        .map_err(repo_err)?;
    }
    Ok(())
}

/// Proyeksi status pesanan konsultasi yang dikunci penerima pembayaran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedConsultation {
    /// Kode status.
    pub status: &'static str,
    /// "Menunggu pembayaran".
    pub awaiting_payment: bool,
    /// "Dibatalkan pasien".
    pub cancelled_by_patient: bool,
    /// Klinik penaung (tenant event).
    pub partner_id: Uuid,
}

/// Mengunci proyeksi status pesanan konsultasi `order_id` (`FOR UPDATE`, butir 3.4 langkah 1). `None` = bukan pesanan
/// konsultasi.
pub async fn lock_consultation_receipt_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<LockedConsultation>, SystemTransitionError> {
    let Some(r) = crepo::lock_consultation(conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
    else {
        return Ok(None);
    };
    // Dana yang tiba saat sesi "Berlangsung" atau sesudahnya tetap tercatat (TD-1781), tidak dianggap data rusak.
    let status = ConsultationStatus::parse(&r.status).ok_or(SystemTransitionError::Corrupt)?;
    Ok(Some(LockedConsultation {
        status: status.as_str(),
        awaiting_payment: status == ConsultationStatus::AwaitingPayment,
        cancelled_by_patient: status == ConsultationStatus::CancelledByPatient,
        partner_id: r.partner_id,
    }))
}

/// Hasil penilaian "dapat dilayani" (butir 3.4 langkah 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsultationServiceability {
    /// Semua syarat terpenuhi: dana boleh ditangkap.
    Serviceable,
    /// Slot, jam, batas waktu, atau wadah DEK tidak lagi memungkinkan (`slot_unavailable`).
    SlotUnavailable,
    /// Tenaga kesehatan tidak siap melayani atau berpindah klinik (`health_worker_unavailable`).
    HealthWorkerUnavailable,
}

impl ConsultationServiceability {
    /// Alasan kedaluwarsa pesanan yang masih menunggu (butir 3.4 langkah 7); `None` bila dapat dilayani.
    pub const fn expiry_reason(self) -> Option<&'static str> {
        match self {
            Self::Serviceable => None,
            Self::SlotUnavailable => Some("slot_unavailable"),
            Self::HealthWorkerUnavailable => Some("health_worker_unavailable"),
        }
    }
}

/// Batas konfirmasi `B` dari snapshot harga terkunci `lock_id` (PB-02/PB-03 saat percobaan dibuat, butir 4).
async fn snapshot_deadline(
    conn: &mut PgConnection,
    lock_id: Uuid,
    session: &Session,
) -> Result<Option<OffsetDateTime>, SystemTransitionError> {
    let rows = crepo::snapshot_of_lock(conn, lock_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    let find = |code: &str| {
        rows.iter().find(|r| r.param_code == code).and_then(|r| {
            platform::ParameterUnit::parse(&r.unit)
                .and_then(|u| parameter_duration(r.value_number, u))
        })
    };
    Ok(match (find("pb_02"), find("pb_03")) {
        (Some(pb_02), Some(pb_03)) => Some(confirmation_deadline(
            session.scheduled_start_at,
            session.scheduled_end_at,
            pb_02,
            pb_03,
        )),
        _ => None,
    })
}

/// Butir 3.4 langkah 5 untuk pesanan "Menunggu pembayaran" atau "Kedaluwarsa" yang sudah dikunci pemanggil: slot sesi
/// dikunci `FOR UPDATE`, **lalu** jam dibaca (`now` diambil pemanggil sesudah fungsi ini mengunci, lewat `clock`), lalu
/// semua syarat dinilai. Harga terkunci `lock_id` = milik percobaan yang dibayar. Tidak menulis.
pub async fn assess_consultation_receipt_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    partner_id: Uuid,
    lock_id: Uuid,
    clock: &dyn foundation::Clock,
) -> Result<(ConsultationServiceability, OffsetDateTime), SystemTransitionError> {
    let session = consultation::session_of_order(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    let slot = practitioner::lock_booking_slot_in_tx(&mut *conn, session.consultation_slot_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    // Jam sesudah kunci pesanan dan slot didapat (butir 3.4 langkah 5).
    let now = clock.now();
    let verdict = |v| Ok((v, now));
    if slot.deleted
        || slot.booked_order_id.is_some()
        || slot.start_at != session.scheduled_start_at
        || slot.end_at != session.scheduled_end_at
    {
        return verdict(ConsultationServiceability::SlotUnavailable);
    }
    let hold = crepo::hold_on_slot(&mut *conn, slot.id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    let own_hold_active = match &hold {
        Some(h) if h.order_id == order_id => h.expires_at > now,
        Some(h) if h.expires_at > now => {
            return verdict(ConsultationServiceability::SlotUnavailable);
        }
        _ => false,
    };
    if !own_hold_active {
        let within = snapshot_deadline(&mut *conn, lock_id, &session)
            .await?
            .is_some_and(|b| now < b);
        if !within {
            return verdict(ConsultationServiceability::SlotUnavailable);
        }
    }
    let ready = health_worker_ready_for(&mut *conn, session.health_worker_id, partner_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if ready.is_none() {
        return verdict(ConsultationServiceability::HealthWorkerUnavailable);
    }
    if !consultation::chat_key_open_for_confirmation(&mut *conn, &session)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
    {
        return verdict(ConsultationServiceability::SlotUnavailable);
    }
    verdict(ConsultationServiceability::Serviceable)
}

/// Transisi sistem pesanan konsultasi yang sudah dikunci pemanggil. Mengembalikan event E-09 dan klinik penaung.
#[allow(clippy::too_many_arguments)] // satu transisi sistem; semua argumen wajib
async fn consultation_system_transition<R: TransitionRules<OrderStatus> + Sync>(
    conn: &mut PgConnection,
    order_id: Uuid,
    rules: &R,
    to: OrderStatus,
    reason_code: Option<&'static str>,
    correlation_id: CorrelationId,
    action: &'static str,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<(AuditEvent, crepo::LockedConsultationRow), SystemTransitionError> {
    let locked = crepo::lock_consultation(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    let mut store = OrderStatusStore {
        conn: &mut *conn,
        order_id,
        order_kind: CONSULTATION_KIND,
        event_id: new_id(),
        actor_account_id: None,
        actor_partner_id: None,
        reason_code,
        correlation_id,
        at: now,
    };
    let step = status_flow::transition(&mut store, rules, to)
        .await
        .map_err(transition_error)?;
    let event = status_event(
        action,
        context,
        order_id,
        locked.care_recipient_id,
        locked.partner_id,
        step.version,
        step.from,
        to,
    )?;
    Ok((event, locked))
}

/// Menjadikan pesanan konsultasi `order_id` "Kedaluwarsa" oleh sistem dengan alasan `reason_code` dan menghapus
/// penahanannya di transaksi yang sama (invarian butir 3.5): job PB-07, pengambilalihan penahanan, nominal berbeda, dan
/// tidak dapat dilayani. Pesanan yang tidak lagi menunggu pembayaran = [`SystemTransitionError::NotAllowed`] tanpa efek.
/// Mengembalikan event E-09 dan klinik penaung. `now` = jam aplikasi pemanggil, waktu event status (TD-2520).
pub async fn expire_unpaid_consultation_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    reason_code: &'static str,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<(AuditEvent, Uuid), SystemTransitionError> {
    let (event, locked) = consultation_system_transition(
        &mut *conn,
        order_id,
        &SystemExpires,
        OrderStatus::Expired,
        Some(reason_code),
        correlation_id,
        "patient_order_expired",
        context,
        now,
    )
    .await?;
    // "Menunggu pembayaran" ⇔ tepat satu penahanan (butir 3.5); selain itu invarian rusak.
    let released = prepo::delete_hold(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if released != 1 {
        tracing::error!(patient_order_id = %order_id, released, "consultation_hold_invariant_broken");
        return Err(SystemTransitionError::Corrupt);
    }
    Ok((event, locked.partner_id))
}

/// Butir 3.4 langkah 6 sesudah tangkapan ditulis: pesanan "Terkonfirmasi" oleh sistem (alasan `payment_captured`), slot
/// dipesan (`booked_order_id`, tepat satu baris; trigger 3.7 membaca status pesanan sehingga transisi lebih dulu),
/// penahanan milik pesanan ini dihapus (0 atau 1 baris). Tanpa pesan ke sistem klinik (butir 11). Mengembalikan akun
/// tenaga kesehatan sesi yang wajib diberi tahu pemanggil di transaksi yang sama ([`PractitionerNotice`]; `now` = jam
/// konfirmasi yang dibaca pemanggil sesudah kunci: pada atau sesudah jam mulai = templat "sudah dimulai").
pub async fn confirm_consultation_paid_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<PaidConfirmation, SystemTransitionError> {
    // TD-1584: akun pasien pemilik dikunci bersama (`FOR KEY SHARE`) sebelum pesanan menjadi Terkonfirmasi. Penonaktifan
    // akun (US-207 AC3) mengunci akun `FOR UPDATE` lalu membaca pesanan terbayar: bila konfirmasi lebih dulu, penonaktifan
    // menunggu dan melihat pesanan terbayar (ditolak); bila penonaktifan lebih dulu, konfirmasi menunggu dan pesanan
    // dikonfirmasi sesudahnya (sama dengan dana yang tiba sesudah akun nonaktif, dana sudah diterima).
    let owner = crepo::lock_consultation(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    let owner_account = profile::account_id_of_patient(&mut *conn, owner.patient_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if let Some(account_id) = owner_account {
        identity::lock_patient_account_shared(&mut *conn, account_id)
            .await
            .map_err(|_| SystemTransitionError::Unavailable)?;
    }
    let (event, locked) = consultation_system_transition(
        &mut *conn,
        order_id,
        &SystemConfirms,
        OrderStatus::Confirmed,
        Some("payment_captured"),
        correlation_id,
        "patient_order_paid",
        context,
        now,
    )
    .await?;
    let session = consultation::session_of_order(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    let booked = practitioner::book_slot_in_tx(&mut *conn, session.consultation_slot_id, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if booked != 1 {
        tracing::error!(patient_order_id = %order_id, "consultation_slot_book_failed");
        return Err(SystemTransitionError::Corrupt);
    }
    crepo::delete_slot_hold(&mut *conn, order_id, session.consultation_slot_id)
        .await
        .map_err(|e| match e {
            RepoError::Unavailable => SystemTransitionError::Unavailable,
            _ => SystemTransitionError::Corrupt,
        })?;
    let patient_account_id = profile::account_id_of_patient(&mut *conn, locked.patient_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    // Tenaga kesehatan baru saja dinilai siap melayani di transaksi ini (butir 3.4 langkah 5); tidak ada = rusak.
    let practitioner_account_id =
        practitioner::account_of_health_worker(&mut *conn, session.health_worker_id)
            .await
            .map_err(|_| SystemTransitionError::Unavailable)?
            .ok_or(SystemTransitionError::Corrupt)?;
    Ok(PaidConfirmation {
        event,
        partner_notified: false,
        patient_account_id,
        practitioner: Some(PractitionerNotice {
            account_id: practitioner_account_id,
            session_started: now >= session.scheduled_start_at,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-1943 (semua status pesanan konsultasi PRD §3.6 dikenal penerima pembayaran; kode asing = rusak)
    #[test]
    fn every_consultation_status_is_known_to_the_receipt_lock() {
        for raw in [
            "awaiting_payment",
            "confirmed",
            "expired",
            "cancelled_by_patient",
            "cancelled_by_partner",
            "in_progress",
            "health_worker_no_show",
            "patient_no_show",
            "completed",
        ] {
            assert_eq!(
                ConsultationStatus::parse(raw).map(ConsultationStatus::as_str),
                Some(raw),
                "{raw}"
            );
        }
        for raw in ["", "IN_PROGRESS", "assigned", "in_progress "] {
            assert_eq!(
                ConsultationStatus::parse(raw).map(ConsultationStatus::as_str),
                None,
                "{raw}"
            );
        }
    }

    // trace: ADR-038 butir 3.4 langkah 7 (alasan kedaluwarsa karena tidak dapat dilayani)
    #[test]
    fn unavailability_maps_to_expiry_reasons() {
        assert_eq!(
            ConsultationServiceability::Serviceable.expiry_reason(),
            None
        );
        assert_eq!(
            ConsultationServiceability::SlotUnavailable.expiry_reason(),
            Some("slot_unavailable")
        );
        assert_eq!(
            ConsultationServiceability::HealthWorkerUnavailable.expiry_reason(),
            Some("health_worker_unavailable")
        );
    }

    // trace: ADR-038 butir 4 (snapshot PB-01 lingkup konsultasi, PB-02, PB-03; PB-07 tidak disimpan)
    #[test]
    fn snapshot_covers_pb_01_02_03_only() {
        let codes: Vec<_> = SNAPSHOT_PARAMETERS.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes, ["pb_01", "pb_02", "pb_03"]);
        assert_eq!(SNAPSHOT_PARAMETERS[0].1, "consultation");
    }
}
