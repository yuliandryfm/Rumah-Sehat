//! Katalog kejadian (matriks EP-10). Teks berstatus DRAF `[TIDAK DIKETAHUI]`: PRD menetapkan kejadian dan
//! larangan isi (AB-73), bukan kalimatnya; persetujuan copy menunggu user. Kalimat sengaja tidak menyebut alasan,
//! nilai, atau data klinis dan mengarahkan ke aplikasi.

use crate::types::Notification;

/// Label rujukan untuk nomor pesanan (D-F02).
pub const ORDER_NUMBER_LABEL: &str = "Nomor pesanan";

/// Verifikasi identitas diputuskan (US-201 AC2, matriks EP-10 baris 1).
pub fn identity_decision(approved: bool) -> Notification {
    if approved {
        Notification::from_catalog(
            "Verifikasi identitas Anda disetujui",
            "Verifikasi identitas disetujui",
            "Identitas Anda sudah diverifikasi. Buka aplikasi untuk melanjutkan.",
        )
    } else {
        Notification::from_catalog(
            "Verifikasi identitas Anda belum dapat disetujui",
            "Verifikasi identitas belum dapat disetujui",
            "Pengajuan verifikasi identitas Anda belum dapat disetujui. Buka aplikasi untuk melihat langkah berikutnya.",
        )
    }
}

/// Label tombol email HR korporat; tujuannya `Branding::app_link` pekerja email korporat (member area web).
pub const CORPORATE_BUTTON_LABEL: &str = "Buka member area korporat";

/// Invoice pesanan korporat terbit (US-1909 AC7, US-1906 AC2; kejadian `corporate_invoice_issued`). Email tanpa
/// lampiran dan tanpa nominal, jatuh tempo, atau rekening tujuan: semuanya dibaca HR di member area (US-1909 AC3,
/// AC7; ancaman B2B-03). Teks DRAF netral untuk pengembangan; wajib diganti teks yang disetujui user sebelum
/// production (TD-420).
pub fn corporate_invoice_issued() -> Notification {
    Notification::with_button(
        "Invoice pesanan layanan korporat sudah terbit",
        "Invoice pesanan sudah terbit",
        "Invoice untuk pesanan layanan perusahaan Anda sudah terbit. Rincian tagihan dan cara pembayarannya dapat dilihat di member area korporat Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Seluruh templat katalog (untuk test lintas templat).
pub fn all() -> Vec<Notification> {
    vec![
        identity_decision(true),
        identity_decision(false),
        corporate_invoice_issued(),
    ]
}
