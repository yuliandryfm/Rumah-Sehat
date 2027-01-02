//! Kebijakan endpoint modul `payment` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1; default deny).

use authz::{AdminSubRole, Policy};

/// Membaca dan mengisi tarif biaya layanan pembayaran segmen korporat dan pasien: hanya Keuangan (US-1927, ADR-015
/// butir 8 dan ADR-036 butir 5 "diatur Keuangan", DD A6.4; segmen pasien TD-749(g)). Sub-peran lain `403` (tercatat
/// middleware), realm lain `401`.
pub(super) fn payment_method_fees() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Antrean dana pasien yang perlu dikembalikan secara manual (TD-1205, KEPUTUSAN-2029): hanya Keuangan (US-808
/// "Sebagai Keuangan"; refund diproses Keuangan). Sub-peran lain `403` (tercatat middleware), realm lain `401`.
pub(super) fn refund_queue() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Tindak lanjut refund pasien dan kewajiban rekanan (TD-1942; US-808 "Sebagai Keuangan", AC2 proses ulang, AC5 tandai
/// kewajiban Selesai; transfer manual KEPUTUSAN-2029): hanya Keuangan, sama dengan aksi tulis laporan transaksi
/// (ekspor, KEPUTUSAN-2701). Sub-peran lain `403` (tercatat middleware), realm lain `401`.
pub(super) fn refund_finance() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Daftar pengajuan pembalikan kewajiban rekanan Selesai beserta alasannya (TD-2740, keputusan owner P1 2026-12-28):
/// Keuangan (pengaju) dan Super Admin (pemutus) membaca. Sub-peran lain `403` (tercatat middleware), realm lain `401`.
pub(super) fn obligation_reversal_requests() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance, AdminSubRole::SuperAdmin])
}

/// Keputusan atas pengajuan pembalikan kewajiban rekanan Selesai (keputusan owner P1 2026-12-28): hanya Super Admin;
/// Keuangan dan sub-peran lain `403`. Pemutus bukan pengaju diperiksa per objek di service (`3235`).
pub(super) fn obligation_reversal_decision() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin])
}

/// Antrean, detail, dan keputusan klaim refund pasien (US-807 AC3-AC5, AB-33, wireframe C03): Layanan Pelanggan dan Super
/// Admin. Wewenang per klaim (sebelum eskalasi Layanan Pelanggan, sesudahnya Super Admin) diperiksa di service (`3242`).
/// Sub-peran lain `403` (tercatat middleware), realm lain `401`.
pub(super) fn refund_claim_review() -> Policy {
    Policy::rs_admin(&[AdminSubRole::CustomerService, AdminSubRole::SuperAdmin])
}

/// Laporan transaksi pasien dan ringkasannya (US-811 AC1; test-plan TC-US-811-2): Keuangan dan Super Admin membaca.
/// Sub-peran lain `403` (tercatat middleware), realm lain `401`. Layanan Pelanggan (hanya pesanan terkait klaim atau
/// tiket miliknya) menunggu modul klaim (US-807), jadi belum diberi akses.
pub(super) fn transaction_report() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance, AdminSubRole::SuperAdmin])
}

/// Ekspor CSV laporan transaksi pasien (US-811 AC3 "Keuangan mengekspor", E-12): hanya Keuangan; Super Admin ditolak.
pub(super) fn transaction_export() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}

/// Pembayaran pesanan pasien (`/patient/v1/clinic-lab-registrations/{order_id}/payment-*`, `/patient/v1/payment-
/// simulations`, US-802 slice 2): hanya akun berjenis pasien. Kepemilikan pesanan diperiksa per objek di service (KU-03:
/// milik akun lain = 404).
pub(super) fn patient() -> Policy {
    Policy::patient()
}
