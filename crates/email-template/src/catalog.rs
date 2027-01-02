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

/// Permintaan hak subjek data ditanggapi Petugas PDP (US-1603 AC3, matriks EP-10 baris "Permintaan hak subjek data
/// ditanggapi"): diselesaikan atau ditolak. Kalimat tidak memuat jenis permintaan, nomor permintaan, isi tanggapan, atau
/// alasan penolakan; semuanya dibaca di detail permintaan di aplikasi (salinan data pribadi US-1604 juga diunduh dari
/// sana). Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui user sebelum production.
pub fn data_subject_request_decision(completed: bool) -> Notification {
    if completed {
        Notification::from_catalog(
            "Permintaan atas data pribadi Anda sudah ditanggapi",
            "Permintaan data pribadi sudah ditanggapi",
            "Petugas Ruang Sehat sudah menyelesaikan permintaan Anda atas data pribadi. Buka aplikasi untuk membaca tanggapannya.",
        )
    } else {
        Notification::from_catalog(
            "Permintaan atas data pribadi Anda belum dapat dipenuhi",
            "Permintaan data pribadi belum dapat dipenuhi",
            "Petugas Ruang Sehat sudah menanggapi permintaan Anda atas data pribadi, tetapi permintaan itu belum dapat dipenuhi. Buka aplikasi untuk membaca tanggapan dan alasannya.",
        )
    }
}

/// Pengingat jadwal layanan terjadwal yang sudah terkonfirmasi (US-1002 AC1, matriks EP-10 baris "Pengingat jadwal
/// (PB-08)"). Dikirim pada waktu PB-08 (nilai awal 24 jam dan 1 jam sebelum jadwal, dapat diubah Super Admin), jadi
/// kalimat tidak menyebut sisa waktu. Tanpa nama layanan, rekanan, penerima layanan, atau waktu jadwal (AB-73); rinciannya
/// dibaca di detail pesanan di aplikasi. Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui
/// user sebelum production.
pub fn appointment_reminder() -> Notification {
    Notification::from_catalog(
        "Pengingat jadwal layanan Anda",
        "Jadwal layanan Anda segera tiba",
        "Anda memiliki jadwal layanan yang sudah terkonfirmasi dan akan segera dimulai. Buka aplikasi untuk melihat waktu, lokasi, dan kode check-in Anda.",
    )
}

/// Pengingat jadwal sesi konsultasi online yang sudah terkonfirmasi (US-1002 AC1 untuk konsultasi, TD-743(a); matriks
/// EP-10 baris "Pengingat jadwal (PB-08)"; kejadian `consultation_reminder`). Sama dengan [`appointment_reminder`]
/// kecuali kalimat penutup: sesi online tidak punya lokasi atau kode check-in. Tanpa nama tenaga kesehatan, keluhan,
/// penerima layanan, atau waktu sesi (AB-73). Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang
/// disetujui user sebelum production.
pub fn consultation_reminder() -> Notification {
    Notification::from_catalog(
        "Pengingat jadwal konsultasi Anda",
        "Jadwal konsultasi Anda segera tiba",
        "Anda memiliki jadwal konsultasi online yang sudah terkonfirmasi dan akan segera dimulai. Buka aplikasi untuk melihat waktu sesi Anda.",
    )
}

/// Pembayaran pesanan berhasil dan bukti bayar (US-804 AC1, matriks EP-10 baris "Pembayaran berhasil dan bukti bayar";
/// kejadian `payment_succeeded`). Dikirim sesudah dana tertangkap dan pesanan terkonfirmasi. Pekerja email wajib
/// melampirkan blok bukti lewat [`Notification::with_receipt`] (nomor transaksi, tanggal, rincian harga, metode, nama
/// rekanan, pernyataan platform; KEPUTUSAN-1806); tanpa nama layanan atau penerima layanan (AB-73). Kalimat mengikuti
/// layar hasil wireframe A07 ("Pesanan Anda terkonfirmasi. Bukti pembayaran juga dikirim ke email."). Teks DRAF netral
/// `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui user sebelum production.
pub fn payment_succeeded() -> Notification {
    Notification::from_catalog(
        "Pembayaran Anda berhasil",
        "Pembayaran berhasil",
        "Pembayaran Anda sudah diterima dan pesanan Anda terkonfirmasi. Bukti pembayarannya ada di bawah ini dan juga dapat dilihat di aplikasi.",
    )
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

/// Invoice korporat Lunas lewat payment gateway (CR-057 Paket 3, US-1922 AC1; kejadian `corporate_invoice_paid`). Tanpa
/// nominal, nomor invoice, metode, atau referensi pembayaran: rinciannya dibaca HR di member area (pola
/// `corporate_invoice_issued`, ancaman B2B-03). Teks DRAF netral; wajib diganti teks yang disetujui user sebelum
/// production (TD-420).
pub fn corporate_invoice_paid() -> Notification {
    Notification::with_button(
        "Pembayaran invoice layanan korporat sudah diterima",
        "Pembayaran invoice sudah diterima",
        "Pembayaran invoice pesanan layanan perusahaan Anda sudah kami terima dan invoice berstatus Lunas. Rinciannya dapat dilihat di menu Tagihan pada member area korporat Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Pengajuan perubahan nama badan usaha, NIB, atau NPWP diputuskan Verifikator (CR-054 P2 Bagian B; jawaban pemilik Q4,
/// KEPUTUSAN-1600: email ke semua HR aktif tanpa NPWP). Kalimat tidak memuat nama, NIB, NPWP, atau alasan; rinciannya
/// dibaca di Profil perusahaan member area. Teks DRAF netral; wajib diganti teks yang disetujui user sebelum production
/// (TD-420).
pub fn corporate_legal_change_decision(approved: bool) -> Notification {
    if approved {
        Notification::with_button(
            "Perubahan data perusahaan Anda disetujui",
            "Perubahan data perusahaan disetujui",
            "Pengajuan perubahan data perusahaan Anda sudah disetujui tim Ruang Sehat dan data baru sudah berlaku. Invoice yang sudah terbit tetap memakai data lama. Rinciannya dapat dilihat di Profil perusahaan pada member area korporat Ruang Sehat.",
            CORPORATE_BUTTON_LABEL,
        )
    } else {
        Notification::with_button(
            "Perubahan data perusahaan Anda belum dapat disetujui",
            "Perubahan data perusahaan belum dapat disetujui",
            "Pengajuan perubahan data perusahaan Anda belum dapat disetujui tim Ruang Sehat, sehingga data perusahaan tidak berubah. Alasannya dapat dilihat di Profil perusahaan pada member area korporat Ruang Sehat.",
            CORPORATE_BUTTON_LABEL,
        )
    }
}

/// Super Admin HR baru ditetapkan tim Ruang Sehat lewat pemulihan akses (CR-054 P2 Bagian B; jawaban pemilik Q3,
/// KEPUTUSAN-1599: email ke semua HR). Tanpa nama atau email HR yang ditetapkan; daftarnya dibaca di menu Tim HR. Teks
/// DRAF netral (TD-420).
pub fn corporate_super_admin_assigned() -> Notification {
    Notification::with_button(
        "Super Admin HR perusahaan Anda diperbarui",
        "Super Admin HR diperbarui",
        "Tim Ruang Sehat telah menetapkan Super Admin HR baru untuk perusahaan Anda setelah memeriksa bukti kewenangan. Daftar Super Admin HR dapat dilihat di menu Tim HR pada member area korporat Ruang Sehat. Bila Anda tidak mengenali perubahan ini, hubungi Layanan Pelanggan Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Alamat dan/atau telepon kantor perusahaan diubah Super Admin HR (CR-054 P2 Bagian A, TD-605; keputusan pemilik
/// KEPUTUSAN-1618: email ke semua HR aktif, termasuk pengubah, karena telepon kantor dipakai aturan J3 pemulihan akses).
/// Kalimat tidak memuat alamat, telepon, nama perusahaan, NIB, NPWP, atau nama pengubah; data terbaru dibaca di Profil
/// perusahaan member area. Teks DRAF netral; wajib diganti teks yang disetujui user sebelum production (TD-420).
pub fn corporate_office_contact_changed() -> Notification {
    Notification::with_button(
        "Kontak kantor perusahaan Anda diubah",
        "Kontak kantor perusahaan diubah",
        "Alamat atau telepon kantor perusahaan Anda di Ruang Sehat telah diubah oleh Super Admin HR. Data terbaru dapat dilihat di Profil perusahaan pada member area korporat Ruang Sehat. Bila ini bukan perubahan yang sah, segera hubungi Layanan Pelanggan Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Peran Super Admin HR salah satu anggota Tim HR diubah oleh Super Admin HR di member area: dijadikan Super Admin,
/// dicabut, atau mundur (CR-054, TD-605 sisa; KEPUTUSAN-1970). Dikirim ke semua HR
/// aktif perusahaan termasuk pengubah dan HR yang perannya berubah, sama dengan penetapan oleh Verifikator
/// (KEPUTUSAN-1599) dan ubah kontak kantor (KEPUTUSAN-1618). Kalimat tidak memuat nama, email, arah perubahan, nama
/// perusahaan, NIB, atau NPWP; susunan peran terbaru dibaca di menu Tim HR. Teks DRAF netral; wajib diganti teks yang
/// disetujui user sebelum production (TD-420).
pub fn corporate_member_role_changed() -> Notification {
    Notification::with_button(
        "Peran Super Admin HR di perusahaan Anda berubah",
        "Peran Super Admin HR berubah",
        "Peran Super Admin HR salah satu anggota Tim HR perusahaan Anda di Ruang Sehat baru saja diubah oleh Super Admin HR. Susunan peran terbaru dapat dilihat di menu Tim HR pada member area korporat Ruang Sehat. Bila ini bukan perubahan yang sah, segera hubungi Layanan Pelanggan Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Pesanan korporat ditutup manual oleh tim Ruang Sehat setelah kasusnya diselesaikan di luar aplikasi (US-1925 AC6;
/// kejadian `corporate_order_closed_manually`, `[USER]` Q5 = A, KEPUTUSAN-1638). Tanpa nominal, nomor invoice, dan
/// alasan internal Keuangan (AC6 "email tanpa nominal", AC9 "HR tidak melihat alasan internal"); status dibaca HR di
/// menu Pesanan member area. Teks DRAF netral; wajib diganti teks yang disetujui user sebelum production (TD-420).
pub fn corporate_order_closed_manually() -> Notification {
    Notification::with_button(
        "Pesanan layanan korporat Anda ditutup",
        "Pesanan layanan korporat ditutup",
        "Salah satu pesanan layanan perusahaan Anda telah ditutup oleh tim Ruang Sehat setelah penyelesaiannya disepakati. Pesanan ini tidak akan dijadwalkan atau dilaksanakan. Statusnya dapat dilihat di menu Pesanan pada member area korporat Ruang Sehat. Bila ada pertanyaan, hubungi Layanan Pelanggan Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Jadwal pelaksanaan pesanan korporat diubah Layanan Pelanggan setelah klinik menolak atau perusahaan meminta jadwal
/// ulang (`[USER]` KEPUTUSAN-1791; kejadian `corporate_order_rescheduled`). Tanpa tanggal, jam, lokasi, nama klinik,
/// dan sebab perubahan (sebab adalah catatan internal); jadwal baru dibaca HR di menu Pesanan member area. Teks DRAF
/// netral; wajib diganti teks yang disetujui user sebelum production (TD-420).
pub fn corporate_order_rescheduled() -> Notification {
    Notification::with_button(
        "Jadwal pesanan layanan korporat Anda diubah",
        "Jadwal pesanan layanan korporat diubah",
        "Jadwal pelaksanaan salah satu pesanan layanan perusahaan Anda telah diubah oleh tim Ruang Sehat. Jadwal terbaru dapat dilihat di menu Pesanan pada member area korporat Ruang Sehat. Peserta yang sudah menautkan undangan juga diberi tahu. Bila ada pertanyaan, hubungi Layanan Pelanggan Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Jadwal layanan korporat peserta tertaut diubah (`[USER]` KEPUTUSAN-1791 "peserta diberi tahu"; kejadian
/// `corporate_service_rescheduled`). Tanpa nama perusahaan, layanan, klinik, waktu, atau lokasi (AB-73); jadwal baru
/// dibaca di aplikasi. Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui user sebelum
/// production.
pub fn corporate_service_rescheduled() -> Notification {
    Notification::from_catalog(
        "Jadwal layanan korporat Anda diubah",
        "Jadwal layanan korporat diubah",
        "Jadwal salah satu layanan dari perusahaan Anda telah diubah. Buka aplikasi untuk melihat tanggal, jam, dan lokasi terbaru.",
    )
}

/// Jadwal pelaksanaan pesanan korporat ditetapkan pertama kali oleh tim Ruang Sehat setelah invoice Lunas (US-1911
/// AC1; `[USER]` KEPUTUSAN-1809; kejadian `corporate_order_scheduled`). Pekerja email wajib melampirkan blok jadwal
/// lewat [`crate::Notification::with_schedule`] (layanan, tanggal dan jam dalam zona waktu lokasi AB-40). Tanpa nominal,
/// nomor invoice, alamat, dan catatan internal; lokasi dan rincian lain dibaca HR di menu Pesanan member area. Teks
/// DRAF netral; wajib diganti teks yang disetujui user sebelum production (TD-420).
pub fn corporate_order_scheduled() -> Notification {
    Notification::with_button(
        "Pesanan layanan korporat Anda sudah dijadwalkan",
        "Pesanan layanan korporat sudah dijadwalkan",
        "Salah satu pesanan layanan perusahaan Anda sudah dijadwalkan oleh tim Ruang Sehat. Lokasi dan rinciannya dapat dilihat di menu Pesanan pada member area korporat Ruang Sehat. Peserta yang sudah menautkan undangan juga diberi tahu. Bila ada pertanyaan, hubungi Layanan Pelanggan Ruang Sehat.",
        CORPORATE_BUTTON_LABEL,
    )
}

/// Jadwal layanan korporat peserta tertaut ditetapkan pertama kali (US-1911 AC1; `[USER]` KEPUTUSAN-1809; kejadian
/// `corporate_service_scheduled`). Pekerja email wajib melampirkan blok jadwal tanpa nama layanan lewat
/// [`crate::Notification::with_schedule`] dan [`crate::ServiceSchedule::time_only`] (tanggal dan jam dalam zona waktu
/// lokasi AB-40). Tanpa nama layanan (preseden US-1908: email ke peserta tanpa nama layanan atau istilah kesehatan),
/// nama perusahaan, alamat, nominal, atau data klinis (AB-73); layanan dan lokasi dibaca di aplikasi. Teks DRAF netral
/// `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui user sebelum production.
pub fn corporate_service_scheduled() -> Notification {
    Notification::from_catalog(
        "Layanan korporat Anda sudah dijadwalkan",
        "Layanan korporat sudah dijadwalkan",
        "Salah satu layanan dari perusahaan Anda sudah dijadwalkan. Buka aplikasi untuk melihat lokasi dan rinciannya.",
    )
}

/// Hasil lab tersedia atau dikoreksi lab rekanan (US-901 AC2, AC3; matriks EP-10 baris "Hasil lab tersedia atau
/// dikoreksi": email dan di dalam aplikasi). Tanpa nama pemeriksaan, nilai, rekanan, penerima layanan, atau alasan koreksi
/// (AB-73); hasil dibuka di aplikasi setelah login. Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang
/// disetujui user sebelum production.
pub fn lab_result_available(corrected: bool) -> Notification {
    if corrected {
        Notification::from_catalog(
            "Hasil lab Anda diperbarui",
            "Hasil lab diperbarui",
            "Laboratorium mengirim pembaruan untuk hasil lab Anda. Buka aplikasi untuk melihat hasil terbaru.",
        )
    } else {
        Notification::from_catalog(
            "Hasil lab Anda sudah tersedia",
            "Hasil lab sudah tersedia",
            "Hasil lab Anda sudah dapat dilihat. Buka aplikasi untuk melihat dan mengunduhnya.",
        )
    }
}

/// Refund pasien dibuat (US-806 AC1 "pasien diberi tahu", matriks EP-10 baris "Pesanan dibatalkan rekanan, tenaga
/// kesehatan tidak hadir, refund dibuat"; kejadian `refund_created`, TD-1801), misalnya sesudah pasien membatalkan
/// pesanan terbayar. Tanpa nominal, nama layanan, rekanan, atau penerima layanan (AB-73); status dan nominal dibaca di
/// detail pesanan. Lama proses refund tidak disebut (bergantung penyedia dan metode pembayaran, `[TIDAK DIKETAHUI]`).
/// Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui user sebelum production.
pub fn refund_created() -> Notification {
    Notification::from_catalog(
        "Refund Anda sedang diproses",
        "Refund dibuat",
        "Refund untuk pesanan Anda sudah dibuat dan sedang diproses. Kami akan memberi tahu Anda lagi saat refund selesai. Buka aplikasi untuk melihat rinciannya di detail pesanan.",
    )
}

/// Refund pasien berhasil atau gagal (US-808 AC1-AC2, matriks EP-10 baris "Klaim diputuskan, refund berhasil atau
/// gagal"; kejadian `refund_succeeded` dan `refund_failed`). Refund gagal masuk antrean Keuangan dan pasien diberi tahu
/// bahwa refund sedang ditangani (AB-32), tanpa kode galat penyedia. Tanpa nominal, nama layanan, rekanan, atau penerima
/// layanan (AB-73); status dan nominal dibaca di detail pesanan. Waktu dana sampai di rekening pasien tidak disebut
/// (bergantung metode pembayaran, `[TIDAK DIKETAHUI]`). Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks
/// yang disetujui user sebelum production.
pub fn refund_outcome(succeeded: bool) -> Notification {
    if succeeded {
        Notification::from_catalog(
            "Refund Anda berhasil diproses",
            "Refund berhasil",
            "Refund untuk pesanan Anda sudah berhasil diproses oleh penyedia pembayaran. Buka aplikasi untuk melihat rinciannya di detail pesanan.",
        )
    } else {
        Notification::from_catalog(
            "Refund Anda sedang ditangani",
            "Refund sedang ditangani",
            "Refund untuk pesanan Anda belum berhasil diproses otomatis dan sekarang ditangani tim Ruang Sehat. Buka aplikasi untuk melihat statusnya di detail pesanan.",
        )
    }
}

/// Klaim refund pasien ditolak Layanan Pelanggan atau Super Admin (US-807 AC4 "pasien diberi tahu alasannya", matriks EP-10
/// baris "Klaim diputuskan"; kejadian `refund_claim_rejected`). Alasan penolakan TIDAK dimuat di email (catatan bebas
/// admin dapat memuat data kesehatan, AB-73); pasien membacanya di detail klaim di aplikasi. Tanpa nominal, nama
/// layanan, atau rekanan. Teks DRAF netral `[TIDAK DIKETAHUI]` (TD-135); wajib diganti teks yang disetujui user sebelum
/// production.
pub fn refund_claim_rejected() -> Notification {
    Notification::from_catalog(
        "Klaim refund Anda tidak disetujui",
        "Klaim refund tidak disetujui",
        "Klaim refund untuk pesanan Anda sudah diperiksa dan tidak disetujui. Buka aplikasi untuk membaca alasannya di detail klaim.",
    )
}

/// Label tombol email admin Ruang Sehat (tujuan: `Branding::app_link` pekerja email admin = Back Office).
pub const ADMIN_BUTTON_LABEL: &str = "Buka Back Office";

/// Sub-peran sensitif (Super Admin, Auditor, Verifikator, Keuangan, Petugas PDP) diberikan ke sebuah akun admin
/// (US-208 AC8, UP-76 d-2, KEPUTUSAN-220; kejadian `admin_sensitive_role_granted`, kanal email admin US-1003). Dikirim ke
/// semua Super Admin dan Auditor aktif. Pekerja email admin wajib melampirkan blok rincian lewat
/// [`crate::Notification::with_role_grant`] (pemberi, penerima, sub-peran, waktu WIB). Tanpa password, kode faktor
/// kedua, tautan undangan, atau NIK staf. Teks DRAF netral `[TIDAK DIKETAHUI]`; wajib diganti teks yang disetujui user
/// sebelum production.
pub fn admin_sensitive_role_granted() -> Notification {
    Notification::with_button(
        "Sub-peran sensitif diberikan di Back Office Ruang Sehat",
        "Sub-peran sensitif diberikan",
        "Sub-peran sensitif baru saja diberikan ke sebuah akun admin Ruang Sehat. Rinciannya tercantum di bawah. Bila pemberian ini tidak Anda kenali, periksa akun itu di menu Kelola admin dan jejaknya di Audit Log Back Office.",
        ADMIN_BUTTON_LABEL,
    )
}

/// Klaim refund pasien melewati batas keputusan PB-05 tanpa keputusan dan dieskalasi ke Super Admin (US-807 AC5, AB-33;
/// kejadian `admin_refund_claim_escalated`, kanal email admin US-1003; TD-2894). Dikirim ke semua Super Admin aktif.
/// Tanpa nomor pesanan, nama pasien, alasan klaim, nominal, atau nama rekanan: rinciannya dibaca di antrean klaim Back
/// Office (E-05 saat membuka detail). Teks DRAF netral `[TIDAK DIKETAHUI]`; wajib diganti teks yang disetujui user
/// sebelum production.
pub fn admin_refund_claim_escalated() -> Notification {
    Notification::with_button(
        "Klaim refund terlambat diputuskan dan dieskalasi ke Super Admin",
        "Klaim refund dieskalasi",
        "Sebuah klaim refund pasien melewati batas waktu keputusan tanpa keputusan Layanan Pelanggan dan kini hanya dapat diputuskan oleh Super Admin. Buka antrean klaim refund di Back Office dan saring klaim tereskalasi untuk memeriksanya.",
        ADMIN_BUTTON_LABEL,
    )
}

/// Label tombol email tenaga kesehatan (US-1003, TD-1003); tujuannya `Branding::app_link` pekerja email tenaga
/// kesehatan (`NOTICE_PRACTITIONER_APP_LINK`, aplikasi tenaga kesehatan), bukan aplikasi pasien.
pub const PRACTITIONER_BUTTON_LABEL: &str = "Buka aplikasi tenaga kesehatan";

/// Pengajuan verifikasi tenaga kesehatan diputuskan Verifikator (US-203 AC1 "akun menjadi aktif", AC3 "diberi tahu
/// alasannya"; kejadian `practitioner_verification_approved`/`practitioner_verification_rejected`). Kalimat tidak memuat
/// kode atau label alasan, nomor STR/SIP, atau nama klinik: alasan dibaca di layar status verifikasi aplikasi tenaga
/// kesehatan (`GET /practitioner/v1/me/verification`) setelah login. Teks DRAF netral `[TIDAK DIKETAHUI]`; wajib diganti
/// teks yang disetujui user sebelum production.
pub fn practitioner_verification_decision(approved: bool) -> Notification {
    if approved {
        Notification::with_button(
            "Pengajuan verifikasi tenaga kesehatan Anda disetujui",
            "Verifikasi tenaga kesehatan disetujui",
            "Dokumen izin dan afiliasi klinik Anda sudah diverifikasi Ruang Sehat. Buka aplikasi untuk melihat status akun Anda.",
            PRACTITIONER_BUTTON_LABEL,
        )
    } else {
        Notification::with_button(
            "Pengajuan verifikasi tenaga kesehatan Anda belum dapat disetujui",
            "Verifikasi tenaga kesehatan belum dapat disetujui",
            "Pengajuan verifikasi Anda belum dapat disetujui. Buka aplikasi untuk membaca alasannya dan memperbaiki pengajuan.",
            PRACTITIONER_BUTTON_LABEL,
        )
    }
}

/// Sesi konsultasi baru terkonfirmasi untuk tenaga kesehatan (US-304 AC2 "tenaga kesehatan diberi tahu", US-1003 AC1;
/// ADR-038 butir 11; kejadian `practitioner_consultation_booked`/`practitioner_consultation_booked_started`). Varian
/// `started` = konfirmasi pada atau sesudah jam mulai sesi ("sesi sudah dimulai, pasien menunggu", `[USER]`
/// KEPUTUSAN-2026). Tanpa nama pasien, keluhan, jenis konsultasi, atau waktu sesi (API-05, M-10, AB-73): rincian dibaca
/// di aplikasi setelah login. Teks DRAF netral `[TIDAK DIKETAHUI]`; wajib diganti teks yang disetujui user sebelum
/// production.
pub fn practitioner_consultation_booked(started: bool) -> Notification {
    if started {
        Notification::with_button(
            "Sesi konsultasi Anda sudah dimulai dan pasien menunggu",
            "Pasien menunggu di sesi konsultasi",
            "Ada sesi konsultasi yang baru terkonfirmasi setelah jam mulainya, dan pasien sudah menunggu. Buka aplikasi sekarang untuk memulai sesi.",
            PRACTITIONER_BUTTON_LABEL,
        )
    } else {
        Notification::with_button(
            "Ada sesi konsultasi baru untuk Anda",
            "Sesi konsultasi baru terkonfirmasi",
            "Pasien sudah memesan dan membayar sesi konsultasi dengan Anda. Buka aplikasi untuk melihat jadwalnya.",
            PRACTITIONER_BUTTON_LABEL,
        )
    }
}

/// Seluruh templat katalog (untuk test lintas templat).
pub fn all() -> Vec<Notification> {
    vec![
        identity_decision(true),
        identity_decision(false),
        data_subject_request_decision(true),
        data_subject_request_decision(false),
        appointment_reminder(),
        consultation_reminder(),
        payment_succeeded(),
        corporate_invoice_issued(),
        corporate_invoice_paid(),
        corporate_legal_change_decision(true),
        corporate_legal_change_decision(false),
        corporate_super_admin_assigned(),
        corporate_office_contact_changed(),
        corporate_member_role_changed(),
        corporate_order_closed_manually(),
        corporate_order_rescheduled(),
        corporate_service_rescheduled(),
        corporate_order_scheduled(),
        corporate_service_scheduled(),
        lab_result_available(false),
        lab_result_available(true),
        admin_sensitive_role_granted(),
        admin_refund_claim_escalated(),
        practitioner_verification_decision(true),
        practitioner_verification_decision(false),
        practitioner_consultation_booked(false),
        practitioner_consultation_booked(true),
    ]
}
