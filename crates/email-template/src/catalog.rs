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

/// Seluruh templat katalog (untuk test lintas templat).
pub fn all() -> Vec<Notification> {
    vec![identity_decision(true), identity_decision(false)]
}
