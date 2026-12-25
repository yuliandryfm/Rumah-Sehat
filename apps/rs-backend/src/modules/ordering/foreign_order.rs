//! Pencatatan percobaan membuka pesanan akun lain (KU-03; pesanan layanan kesehatan termasuk data kesehatan, AB-70).
//! Modul kritis T1 (isolasi data, ADR-012).
//!
//! Pola KEPUTUSAN-2862 (TD-1642), dipakai detail konsultasi serta syarat pembatalan dan pembatalan sesudah bayar
//! klinik/lab dan konsultasi (TD-1782): pemanggil selalu menerima `3001` yang sama dengan "tidak ada"; pemilik dibaca
//! **hanya** di jalur "tidak ditemukan" (jalur berhasil tidak bertambah kueri), dan bila pesanan ada tetapi milik pasien
//! lain, penolakan dicatat lewat `authz` (security log + E-05 hasil gagal objek `patient_order` dengan subjek penerima
//! layanan pesanan itu; ditulis antrean penolakan di luar jalur permintaan). ID yang tidak ada tidak dicatat apa pun.

use super::error::OrderingError;
use super::repo;
use super::service::repo_err;
use authz::{Principal, SensitiveTarget, visible_object, visible_sensitive_object};
use foundation::Uuid;
use sqlx::PgPool;

/// Kelompok jenis pesanan sebuah rute (rute per jenis, ADR-038 butir 12): pesanan jenis lain di rute ini juga "tidak
/// ada" dan tidak dicatat sebagai percobaan atas pesanan akun lain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderFamily {
    /// Sesi konsultasi online.
    Consultation,
    /// Pendaftaran klinik atau lab.
    Registration,
}

impl OrderFamily {
    fn kinds(self) -> &'static [&'static str] {
        match self {
            Self::Consultation => &["consultation"],
            Self::Registration => &["clinic_registration", "lab_registration"],
        }
    }
}

/// Mencatat penolakan bila pesanan `order_id` (jenis `family`) ada tetapi bukan milik pasien `patient_id`; tidak ada =
/// tanpa catatan. Tidak pernah mengubah jawaban pemanggil.
pub(super) async fn report_foreign_order(
    pool: &PgPool,
    principal: &Principal,
    route: &'static str,
    patient_id: Uuid,
    order_id: Uuid,
    family: OrderFamily,
) -> Result<(), OrderingError> {
    let kinds: Vec<String> = family.kinds().iter().map(|k| (*k).to_string()).collect();
    let owner = repo::order_owner(pool, order_id, &kinds)
        .await
        .map_err(repo_err)?;
    // Hasil keputusan selalu "tidak ditemukan" bagi pemanggil; yang dipakai hanya efek pencatatannya.
    let Some(o) = owner.filter(|o| o.patient_id != patient_id) else {
        return Ok(());
    };
    match o.care_recipient_id {
        Some(subject) => {
            let _ = visible_sensitive_object(
                principal,
                route,
                Some(o),
                |_| false,
                |_| SensitiveTarget {
                    object_type: "patient_order",
                    object_id: order_id,
                    subject_care_recipient_id: subject,
                },
            );
        }
        // Penerima layanan sudah tidak tercatat (dianonimkan): tanpa subjek, hanya security log.
        None => {
            let _ = visible_object(principal, route, Some(o), |_| false);
        }
    }
    Ok(())
}

/// Meneruskan `result`; bila `NotFound`, percobaan atas pesanan akun lain dicatat lebih dulu ([`report_foreign_order`])
/// dan jawabannya tetap `NotFound`. Galat pencatatan (database) menggantikan `NotFound` seperti jalur detail.
pub(super) async fn reported_if_foreign<T>(
    result: Result<T, OrderingError>,
    pool: &PgPool,
    principal: &Principal,
    route: &'static str,
    patient_id: Uuid,
    order_id: Uuid,
    family: OrderFamily,
) -> Result<T, OrderingError> {
    match result {
        Err(OrderingError::NotFound) => {
            report_foreign_order(pool, principal, route, patient_id, order_id, family).await?;
            Err(OrderingError::NotFound)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-1782, ADR-038 butir 12 (rute per jenis: pesanan jenis lain di rute ini "tidak ada", tanpa catatan)
    #[test]
    fn each_family_covers_only_the_kinds_of_its_routes() {
        assert_eq!(OrderFamily::Consultation.kinds(), ["consultation"]);
        assert_eq!(
            OrderFamily::Registration.kinds(),
            ["clinic_registration", "lab_registration"]
        );
    }
}
