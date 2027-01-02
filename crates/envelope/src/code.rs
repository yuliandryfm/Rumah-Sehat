//! Tipe `ResponseCode`: `metadata.rc` 4 digit beserta status HTTP dan pesannya (ADR-034 butir 8).

use http::StatusCode;
use serde::{Serialize, Serializer};

/// Kode respons terdaftar. Pesan sama untuk setiap kemunculan kode (ADR-034 butir 6) dan status HTTP melekat pada
/// kode, sehingga ketiganya disimpan bersama dan tidak mungkin berbeda.
///
/// Konstruksi hanya di [`codes`] (konstanta, divalidasi saat compile; `tests/registry.rs` menolak tempat lain). Kode
/// baru wajib ditambahkan ke `docs/05-response-codes.md` pada commit yang sama; test yang sama memeriksanya.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResponseCode {
    rc: &'static str,
    status: StatusCode,
    message: &'static str,
}

/// Benar bila `s` tepat 4 digit ASCII (`^[0-9]{4}$`).
pub(crate) const fn is_valid_shape(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [b'0'..=b'9', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
    )
}

/// `rc` sukses satu-satunya (docs/API-STANDARD.md §2 aturan 1).
pub(crate) const fn is_success_rc(s: &str) -> bool {
    matches!(s.as_bytes(), b"0000")
}

impl ResponseCode {
    /// Membuat kode dari literal. Bentuk salah, pesan kosong, status selain 2xx/4xx/5xx, atau `0000` pada status
    /// galat (dan sebaliknya) menggagalkan compile bila dipakai di `const` (coding-standards §3.4).
    pub const fn new(rc: &'static str, status: StatusCode, message: &'static str) -> Self {
        assert!(is_valid_shape(rc), "rc harus 4 digit");
        assert!(!message.is_empty(), "pesan tidak boleh kosong");
        let http = status.as_u16();
        assert!(
            (http >= 200 && http < 300) || (http >= 400 && http < 600),
            "status HTTP harus 2xx, 4xx, atau 5xx"
        );
        assert!(
            is_success_rc(rc) == (http < 300),
            "0000 hanya untuk status 2xx, dan status 2xx hanya 0000"
        );
        Self {
            rc,
            status,
            message,
        }
    }

    /// `metadata.rc` sebagai teks.
    pub const fn as_str(&self) -> &'static str {
        self.rc
    }

    /// `metadata.message` (Bahasa Indonesia).
    pub const fn message(&self) -> &'static str {
        self.message
    }

    /// Status HTTP untuk header.
    pub const fn http_status(&self) -> StatusCode {
        self.status
    }

    /// Benar bila kode ini sukses (`0000`).
    pub const fn is_success(&self) -> bool {
        is_success_rc(self.rc)
    }
}

impl Serialize for ResponseCode {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.rc)
    }
}

/// Seluruh kode respons, didefinisikan satu kali di sini (ADR-034 butir 8). Kode umum registry §3, kode modul §4.
pub mod codes {
    use super::ResponseCode;
    use http::StatusCode;

    pub const OK: ResponseCode = ResponseCode::new("0000", StatusCode::OK, "Berhasil");
    pub const CREATED: ResponseCode = ResponseCode::new("0000", StatusCode::CREATED, "Berhasil");
    pub const ACCEPTED: ResponseCode = ResponseCode::new("0000", StatusCode::ACCEPTED, "Berhasil");
    pub const INVALID: ResponseCode =
        ResponseCode::new("1001", StatusCode::UNPROCESSABLE_ENTITY, "Data tidak valid");
    pub const BAD_REQUEST: ResponseCode = ResponseCode::new(
        "1003",
        StatusCode::BAD_REQUEST,
        "Permintaan tidak dapat dibaca",
    );
    pub const UNSUPPORTED_MEDIA_TYPE: ResponseCode = ResponseCode::new(
        "1004",
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "Jenis berkas tidak didukung",
    );
    pub const PAYLOAD_TOO_LARGE: ResponseCode = ResponseCode::new(
        "1005",
        StatusCode::PAYLOAD_TOO_LARGE,
        "Permintaan atau berkas terlalu besar",
    );
    pub const RATE_LIMITED: ResponseCode = ResponseCode::new(
        "1006",
        StatusCode::TOO_MANY_REQUESTS,
        "Terlalu banyak permintaan",
    );
    pub const UNAUTHENTICATED: ResponseCode = ResponseCode::new(
        "2001",
        StatusCode::UNAUTHORIZED,
        "Belum login atau sesi berakhir",
    );
    pub const FORBIDDEN: ResponseCode =
        ResponseCode::new("2003", StatusCode::FORBIDDEN, "Tidak diizinkan");
    pub const ACCOUNT_INACTIVE: ResponseCode =
        ResponseCode::new("2004", StatusCode::UNAUTHORIZED, "Akun nonaktif");
    /// Token sah, tetapi aktivasi akun belum tercatat (realm `korporat`, KEPUTUSAN-855).
    pub const ACCOUNT_PENDING_ACTIVATION: ResponseCode = ResponseCode::new(
        "2007",
        StatusCode::UNAUTHORIZED,
        "Aktivasi akun belum selesai",
    );
    pub const NOT_FOUND: ResponseCode =
        ResponseCode::new("3001", StatusCode::NOT_FOUND, "Data tidak ditemukan");
    pub const STATUS_CONFLICT: ResponseCode =
        ResponseCode::new("3005", StatusCode::CONFLICT, "Konflik status");
    pub const IDEMPOTENCY_KEY_REUSED: ResponseCode = ResponseCode::new(
        "3006",
        StatusCode::CONFLICT,
        "Kunci idempotensi sudah dipakai dengan isi berbeda",
    );
    pub const UPSTREAM_TIMEOUT: ResponseCode = ResponseCode::new(
        "4001",
        StatusCode::GATEWAY_TIMEOUT,
        "Layanan pihak ketiga melewati batas waktu",
    );
    pub const UPSTREAM_BAD_GATEWAY: ResponseCode = ResponseCode::new(
        "4002",
        StatusCode::BAD_GATEWAY,
        "Layanan pihak ketiga tidak merespons dengan benar",
    );
    pub const INTERNAL: ResponseCode = ResponseCode::new(
        "9001",
        StatusCode::INTERNAL_SERVER_ERROR,
        "Terjadi kesalahan pada sistem",
    );
    pub const UNAVAILABLE: ResponseCode = ResponseCode::new(
        "9003",
        StatusCode::SERVICE_UNAVAILABLE,
        "Layanan sedang tidak tersedia",
    );

    // Kode modul (registry §4).
    /// CSRF/Origin ditolak; dipancarkan BFF, bukan API Rust.
    pub const CSRF_REJECTED: ResponseCode = ResponseCode::new(
        "2005",
        StatusCode::FORBIDDEN,
        "Permintaan tidak dapat diverifikasi",
    );
    /// Dihentikan (KEPUTUSAN-577); nomor tidak dipakai ulang.
    pub const SERVICE_MASTER_FORBIDDEN: ResponseCode = ResponseCode::new(
        "2006",
        StatusCode::FORBIDDEN,
        "Akun ini belum diizinkan mengelola master jenis layanan",
    );
    /// Admin mengubah sub-peran atau menonaktifkan akunnya sendiri (US-208 AC3, AC5).
    pub const SELF_ACTION_REJECTED: ResponseCode = ResponseCode::new(
        "3101",
        StatusCode::CONFLICT,
        "Aksi atas akun sendiri tidak diizinkan",
    );
    /// Super Admin aktif terakhir (US-208 AC2).
    pub const LAST_SUPER_ADMIN: ResponseCode = ResponseCode::new(
        "3102",
        StatusCode::CONFLICT,
        "Super Admin aktif terakhir tidak dapat dicabut",
    );
    /// Auditor aktif terakhir (US-208 AC7).
    pub const LAST_AUDITOR: ResponseCode = ResponseCode::new(
        "3103",
        StatusCode::CONFLICT,
        "Auditor aktif terakhir tidak dapat dicabut",
    );
    /// Versi teks persetujuan yang dikirim pendaftar bukan versi berlaku.
    pub const CONSENT_OUTDATED: ResponseCode = ResponseCode::new(
        "3104",
        StatusCode::CONFLICT,
        "Versi teks persetujuan sudah berganti",
    );
    /// HR aktif terakhir perusahaan (US-1904 AC2).
    pub const LAST_ACTIVE_CORPORATE_HR: ResponseCode = ResponseCode::new(
        "3105",
        StatusCode::CONFLICT,
        "HR aktif terakhir perusahaan tidak dapat dinonaktifkan",
    );
    /// Teks persetujuan pendaftaran perusahaan bukan versi berlaku (US-104 AC3, US-1901 AC1). Tidak berkaitan dengan
    /// keberadaan akun atau NIB (bukan pembeda anti-enumerasi).
    pub const REGISTRATION_CONSENT_OUTDATED: ResponseCode = ResponseCode::new(
        "3106",
        StatusCode::CONFLICT,
        "Teks persetujuan telah berubah. Muat ulang teks persetujuan lalu setujui kembali",
    );
    /// NIB dipakai perusahaan Aktif lain saat Verifikator membuat perusahaan (US-1903 AC4, CR-035). Pesan umum: tanpa
    /// nama atau data perusahaan lain.
    pub const NIB_ALREADY_REGISTERED: ResponseCode = ResponseCode::new(
        "3110",
        StatusCode::CONFLICT,
        "NIB sudah terdaftar. Hubungi Layanan Pelanggan bila perusahaan ini belum pernah didaftarkan",
    );
    /// Email HR pertama dipakai akun lain (US-1903 AC1). Hanya untuk Verifikator; undangan HR oleh HR memakai respons
    /// seragam (ADR-030 butir 7, P30-2).
    pub const HR_EMAIL_ALREADY_REGISTERED: ResponseCode = ResponseCode::new(
        "3111",
        StatusCode::CONFLICT,
        "Email HR sudah dipakai akun lain di realm korporat",
    );
    /// Dokumen hanya dikelola HR saat Menunggu verifikasi atau Ditolak (US-1901 AC6, F1-T102).
    pub const DOCUMENTS_NOT_MANAGEABLE: ResponseCode = ResponseCode::new(
        "3112",
        StatusCode::CONFLICT,
        "Dokumen perusahaan hanya dapat dikelola saat perusahaan menunggu verifikasi atau ditolak",
    );
    /// Disetujui sebelum NIB, NPWP, dan bukti kewenangan lengkap (F1-T102).
    pub const DOCUMENTS_INCOMPLETE: ResponseCode = ResponseCode::new(
        "3113",
        StatusCode::CONFLICT,
        "Dokumen perusahaan belum lengkap. NIB, NPWP, dan bukti kewenangan wajib ada sebelum disetujui",
    );
    /// Pengajuan berubah sejak detail dilihat Verifikator (KEPUTUSAN-415); muat ulang lalu putuskan kembali.
    pub const DOCUMENTS_CHANGED: ResponseCode = ResponseCode::new(
        "3114",
        StatusCode::CONFLICT,
        "Pengajuan perusahaan berubah sejak Anda membukanya. Muat ulang detail lalu putuskan kembali",
    );
    /// HR mengajukan ulang padahal dokumen belum lengkap (US-1902 AC3, F1-T102b).
    pub const RESUBMISSION_DOCUMENTS_INCOMPLETE: ResponseCode = ResponseCode::new(
        "3115",
        StatusCode::CONFLICT,
        "Lengkapi dokumen NIB, NPWP, dan bukti kewenangan sebelum mengajukan ulang",
    );
    /// Persetujuan pengajuan yang NIB-nya dipakai perusahaan Aktif lain (CR-035). Pesan umum tanpa data perusahaan lain.
    pub const NIB_IN_USE_BY_ACTIVE: ResponseCode = ResponseCode::new(
        "3116",
        StatusCode::CONFLICT,
        "NIB sudah dipakai perusahaan Aktif lain. Pengajuan ini tidak dapat disetujui",
    );
    /// Aksi berisiko menuntut autentikasi ulang: `auth_time` token tidak ada, lebih tua dari jendela, atau di masa
    /// depan melewati toleransi jam (A32-T13b, KEPUTUSAN-910; ADR-011 butir 9). BFF memicu login ulang `max_age=0`.
    pub const REAUTHENTICATION_REQUIRED: ResponseCode = ResponseCode::new(
        "2008",
        StatusCode::UNAUTHORIZED,
        "Autentikasi ulang diperlukan",
    );
    /// Notifikasi payment gateway ditolak tanpa rincian (ADR-033 butir 6; CR-057 Paket 2A, TD-126): header wajib
    /// tidak ada atau ganda, `Client-Id` asing, tanda tangan salah, stempel waktu rusak atau di luar jendela kesegaran,
    /// atau query string. Tidak ada yang disimpan.
    pub const PAYMENT_NOTIFICATION_REJECTED: ResponseCode = ResponseCode::new(
        "2009",
        StatusCode::UNAUTHORIZED,
        "Notifikasi tidak dapat diverifikasi",
    );
    /// Pemulihan akses HR: petugas tidak boleh memproses permintaan ini (pemisahan tugas atau staf terkait akun
    /// HR target; A32-T13b, KEPUTUSAN-906).
    pub const RECOVERY_SEPARATION_OF_DUTIES: ResponseCode = ResponseCode::new(
        "3117",
        StatusCode::CONFLICT,
        "Permintaan ini tidak dapat Anda proses (pemisahan tugas)",
    );
    /// Pemulihan akses HR: telepon balik (J3) ditolak karena nomor kantor baru dikoreksi (KEPUTUSAN-918).
    pub const RECOVERY_OFFICE_PHONE_CHANGED: ResponseCode = ResponseCode::new(
        "3118",
        StatusCode::CONFLICT,
        "Telepon balik tidak dapat dipakai karena nomor kantor baru diubah. Eskalasikan ke Verifikator",
    );
    /// Pemulihan akses HR: J3 hanya untuk pendaftar berkas perusahaan (P32-14, KEPUTUSAN-918).
    pub const RECOVERY_NOT_REGISTRANT: ResponseCode = ResponseCode::new(
        "3119",
        StatusCode::CONFLICT,
        "Pemulihan tanpa konfirmasi rekan hanya untuk pendaftar perusahaan",
    );
    /// Pemulihan akses HR: J3 dicatat sebelum jendela konfirmasi rekan berakhir padahal ada HR aktif lain.
    pub const RECOVERY_PEER_CONFIRMATION_PENDING: ResponseCode = ResponseCode::new(
        "3120",
        StatusCode::CONFLICT,
        "Konfirmasi rekan HR masih ditunggu",
    );
    /// Pesanan korporat: jumlah peserta melebihi maksimal paket (user Q2 = A, KEPUTUSAN-1143; TD-342). Aturan dapat
    /// dilonggarkan kelak atas keputusan user.
    pub const CORPORATE_ORDER_ABOVE_MAXIMUM: ResponseCode = ResponseCode::new(
        "3121",
        StatusCode::CONFLICT,
        "Jumlah peserta melebihi maksimal paket. Hubungi kami untuk pesanan dengan peserta lebih banyak",
    );
    /// Pesanan korporat: pengaturan pajak yang berlaku belum lengkap (tarif PPN, profil pajak klinik pelaksana, profil
    /// pajak Ruang Sehat, atau perlakuan PPN biaya platform), pesanan ditolak, juga untuk layanan bebas PPN
    /// (KEPUTUSAN-673 butir 5, KEPUTUSAN-1142; TD-342; CR-057 US-1906 AC1f, US-1926 AC3).
    pub const CORPORATE_ORDER_TAX_RATE_NOT_SET: ResponseCode = ResponseCode::new(
        "3122",
        StatusCode::CONFLICT,
        "Pesanan belum dapat dibuat karena pengaturan pajak belum lengkap. Hubungi kami",
    );
    /// Pesanan korporat: harga, tarif pajak, atau ketersediaan berubah antara ringkasan dan konfirmasi; HR meninjau
    /// ringkasan terbaru lalu menyetujui ulang (US-1906 AC4, pola AB-15; KEPUTUSAN-1221).
    pub const CORPORATE_ORDER_QUOTE_CHANGED: ResponseCode = ResponseCode::new(
        "3123",
        StatusCode::CONFLICT,
        "Harga atau ketersediaan paket berubah. Tinjau ringkasan terbaru lalu konfirmasi ulang",
    );
    /// Penagihan korporat belum aktif (rekening tujuan transfer manual belum dikonfigurasi): pencatatan mutasi bank
    /// US-1910 ditolak tanpa efek. Sejak US-1909 AC7 (CR-057 Paket 4A) invoice terbit atas nama klinik tanpa rekening,
    /// jadi konfirmasi pesanan dan invoice pengganti tidak lagi memakai kode ini (dulu KEPUTUSAN-1321).
    pub const CORPORATE_BILLING_INACTIVE: ResponseCode = ResponseCode::new(
        "3124",
        StatusCode::CONFLICT,
        "Penagihan korporat belum aktif sehingga mutasi bank belum dapat dicatat. Hubungi kami",
    );
    /// Invoice pengganti untuk perusahaan yang sudah dihapus lunak ditolak tanpa efek: invoice lama tidak dibatalkan
    /// dan tetap berlaku (CR-047 Paket 5b, TD-443; keputusan orkestrator Q3 = A, KEPUTUSAN-1373).
    pub const CORPORATE_INVOICE_COMPANY_DELETED: ResponseCode = ResponseCode::new(
        "3125",
        StatusCode::CONFLICT,
        "Perusahaan sudah dihapus sehingga invoice tidak dapat diganti. Invoice lama tetap berlaku",
    );
    /// Peserta perusahaan: email, nomor HP, atau nomor induk karyawan sudah dipakai peserta aktif lain di perusahaan
    /// yang sama; `errors` per field (kode `duplicate`) tanpa isi peserta lain (CR-051 US-1918 AC5, KEPUTUSAN-1420).
    pub const CORPORATE_PARTICIPANT_DUPLICATE: ResponseCode = ResponseCode::new(
        "3126",
        StatusCode::CONFLICT,
        "Data peserta sama dengan peserta lain di perusahaan Anda",
    );
    /// Peserta perusahaan sudah diubah sejak dibuka (versi berbeda; CR-051 US-1918 AC9, KEPUTUSAN-1426, KEPUTUSAN-1450).
    pub const CORPORATE_PARTICIPANT_VERSION_CONFLICT: ResponseCode = ResponseCode::new(
        "3127",
        StatusCode::CONFLICT,
        "Data peserta sudah diubah. Muat ulang lalu ulangi",
    );
    /// Grup peserta: nama sama (tanpa beda huruf besar/kecil) dengan grup lain yang belum dihapus di perusahaan yang
    /// sama; `errors` field `name` kode `duplicate` (CR-051 US-1919 AC3, KEPUTUSAN-1424).
    pub const CORPORATE_PARTICIPANT_GROUP_NAME_DUPLICATE: ResponseCode = ResponseCode::new(
        "3128",
        StatusCode::CONFLICT,
        "Nama grup sudah dipakai grup lain di perusahaan Anda",
    );
    /// Grup peserta sudah diubah sejak dibuka (versi berbeda; CR-051 US-1919 AC4, KEPUTUSAN-1504).
    pub const CORPORATE_PARTICIPANT_GROUP_VERSION_CONFLICT: ResponseCode = ResponseCode::new(
        "3129",
        StatusCode::CONFLICT,
        "Grup sudah diubah. Muat ulang lalu ulangi",
    );
    /// Tautan ubah email pasien tidak berlaku: kedaluwarsa, sudah dipakai, digantikan permintaan baru, milik akun lain,
    /// atau berbentuk salah; satu kode seragam (US-105 AC4c, KEPUTUSAN-187; F1-T57, ADR-030 amandemen 2026-12-07).
    pub const EMAIL_CHANGE_LINK_INVALID: ResponseCode = ResponseCode::new(
        "3130",
        StatusCode::CONFLICT,
        "Tautan ubah email tidak berlaku. Ajukan ulang perubahan email",
    );
    /// Pesanan korporat: daftar peserta (gabungan anggota grup terpilih atau semua peserta) berubah sejak pratinjau atau
    /// ringkasan yang disetujui HR (CR-051 US-1906 AC4, KEPUTUSAN-1423); tanpa efek.
    pub const CORPORATE_ORDER_PARTICIPANTS_CHANGED: ResponseCode = ResponseCode::new(
        "3131",
        StatusCode::CONFLICT,
        "Daftar peserta berubah sejak pratinjau. Tinjau daftar peserta terbaru lalu lanjutkan",
    );
    /// Impor peserta: hasil per baris berubah sejak pratinjau yang disetujui HR (peserta tersimpan atau keanggotaan grup
    /// tujuan berubah, atau berkas yang dikirim berbeda) (CR-051 P5, US-1907 AC1-AC2, AC5); tanpa efek.
    pub const CORPORATE_PARTICIPANT_IMPORT_CHANGED: ResponseCode = ResponseCode::new(
        "3132",
        StatusCode::CONFLICT,
        "Data peserta berubah sejak pratinjau impor. Tinjau pratinjau terbaru lalu konfirmasi lagi",
    );
    /// Pembatalan pesanan korporat oleh HR ditolak karena invoice berlakunya sudah punya alokasi pembayaran (menunggu
    /// persetujuan, Berlaku, atau pembalik menunggu; termasuk pembayaran sebagian), walaupun pesanan masih Menunggu
    /// pembayaran (CR-051 US-1920 AC4, KEPUTUSAN-1434); tanpa efek. Refund tidak ada di rilis ini (PT-63).
    pub const CORPORATE_ORDER_HAS_PAYMENT: ResponseCode = ResponseCode::new(
        "3133",
        StatusCode::CONFLICT,
        "Pesanan sudah menerima pembayaran sehingga tidak dapat dibatalkan. Hubungi Layanan Pelanggan",
    );
    /// Penonaktifan atau penurunan peran yang menyisakan nol Super Admin HR aktif di perusahaan itu (CR-054 P2, adendum
    /// ADR-028 2026-12-08, KEPUTUSAN-1587); diperiksa di transaksi berkunci, tanpa efek.
    pub const LAST_CORPORATE_SUPER_ADMIN: ResponseCode = ResponseCode::new(
        "3134",
        StatusCode::CONFLICT,
        "Super Admin HR aktif terakhir perusahaan tidak dapat diturunkan atau dinonaktifkan",
    );
    /// Super Admin HR mengajukan perubahan nama badan usaha, NIB, atau NPWP padahal perusahaannya masih punya pengajuan
    /// yang belum diputuskan Verifikator (CR-054 P2 Bagian B, Q4 KEPUTUSAN-1600); diperiksa di transaksi yang mengunci
    /// baris perusahaan, tanpa efek.
    pub const CORPORATE_LEGAL_CHANGE_OPEN: ResponseCode = ResponseCode::new(
        "3135",
        StatusCode::CONFLICT,
        "Masih ada pengajuan perubahan data perusahaan yang menunggu pemeriksaan",
    );
    /// Tautan undangan peserta korporat tidak berlaku: tidak dikenal, kedaluwarsa, sudah dipakai, dibatalkan (digantikan
    /// kirim ulang), atau pesanannya tidak lagi memenuhi syarat; satu kode seragam tanpa nama perusahaan atau pesanan
    /// (US-1908 AC5).
    pub const CORPORATE_INVITATION_INVALID: ResponseCode = ResponseCode::new(
        "3136",
        StatusCode::CONFLICT,
        "Undangan tidak berlaku. Minta HR perusahaan Anda mengirim ulang undangan",
    );
    /// Email terverifikasi akun pasien berbeda dari email undangan peserta korporat (US-1908 AC4, UP-83, KEPUTUSAN-267);
    /// pesan netral tanpa alamat undangan.
    pub const CORPORATE_INVITATION_EMAIL_MISMATCH: ResponseCode = ResponseCode::new(
        "3137",
        StatusCode::CONFLICT,
        "Undangan ini dikirim ke email lain. Minta HR perusahaan Anda mengirim ulang undangan ke email akun Anda",
    );
    /// Batas kirim ulang undangan per peserta atau per perusahaan per hari tercapai (US-1908 AC1b); tanpa efek.
    pub const CORPORATE_INVITATION_RESEND_LIMITED: ResponseCode = ResponseCode::new(
        "3138",
        StatusCode::TOO_MANY_REQUESTS,
        "Batas kirim ulang undangan tercapai. Coba lagi besok",
    );
    /// Undangan peserta tidak dapat dikirim ulang: sudah diterima, masih menunggu dikirim, peserta tanpa email, atau
    /// pesanan belum/tidak lagi memenuhi syarat pengiriman undangan (US-1908 AC1b); tanpa efek.
    pub const CORPORATE_INVITATION_NOT_RESENDABLE: ResponseCode = ResponseCode::new(
        "3139",
        StatusCode::CONFLICT,
        "Undangan peserta ini tidak dapat dikirim ulang saat ini",
    );
    /// Mutasi bank dengan kunci (rekening tujuan, tanggal valuta, referensi bank) yang sama sudah tercatat dan belum ditolak atau
    /// dibalik (US-1910 AC5, KEPUTUSAN-1542); tanpa efek.
    pub const BANK_STATEMENT_ENTRY_DUPLICATE: ResponseCode = ResponseCode::new(
        "3140",
        StatusCode::CONFLICT,
        "Mutasi dengan rekening tujuan, tanggal valuta, dan referensi ini sudah tercatat",
    );
    /// Total alokasi satu permintaan melebihi sisa mutasi yang belum dialokasikan (US-1910 AC1a); tanpa efek.
    pub const PAYMENT_ALLOCATION_EXCEEDS_ENTRY: ResponseCode = ResponseCode::new(
        "3141",
        StatusCode::CONFLICT,
        "Total alokasi melebihi sisa mutasi yang belum dialokasikan",
    );
    /// Nominal alokasi ke satu invoice melebihi sisa tagihannya (jawaban user Q2 = b, KEPUTUSAN-1547): kelebihan tetap di
    /// mutasi dan ditandai perlu tindak lanjut; tanpa efek.
    pub const PAYMENT_ALLOCATION_EXCEEDS_INVOICE: ResponseCode = ResponseCode::new(
        "3142",
        StatusCode::CONFLICT,
        "Nominal alokasi melebihi sisa tagihan invoice. Kelebihan tetap di mutasi",
    );
    /// Invoice tujuan alokasi tidak berstatus Terbit (sudah Lunas atau Dibatalkan, US-1910); tanpa efek.
    pub const INVOICE_NOT_ALLOCATABLE: ResponseCode = ResponseCode::new(
        "3143",
        StatusCode::CONFLICT,
        "Invoice ini tidak dapat menerima pembayaran karena sudah Lunas atau Dibatalkan",
    );
    /// Pembalik alokasi atas invoice Lunas ditolak karena pesanannya tidak lagi "Lunas, menunggu jadwal" (jawaban user Q3 = A,
    /// KEPUTUSAN-1549); tanpa efek.
    pub const PAYMENT_REVERSAL_REFUSED: ResponseCode = ResponseCode::new(
        "3144",
        StatusCode::CONFLICT,
        "Alokasi tidak dapat dibalik karena pesanan sudah terjadwal atau dilayani",
    );
    /// Mutasi atau invoice masih memiliki alokasi pembayaran yang belum ditolak atau dibalik, sehingga mutasi tidak dapat dibalik
    /// atau invoice tidak dapat dibatalkan (US-1910, KEPUTUSAN-1327); tanpa efek.
    pub const PAYMENT_LIVE_ALLOCATIONS: ResponseCode = ResponseCode::new(
        "3145",
        StatusCode::CONFLICT,
        "Masih ada alokasi pembayaran yang belum dibalik",
    );
    /// Alokasi lintas perusahaan tanpa konfirmasi admin (jawaban user Q5 = A, KEPUTUSAN-1550); tanpa efek.
    pub const PAYMENT_CROSS_COMPANY_UNACKNOWLEDGED: ResponseCode = ResponseCode::new(
        "3146",
        StatusCode::CONFLICT,
        "Pengirim tampak dari perusahaan lain. Centang konfirmasi lintas perusahaan lalu ulangi",
    );
    /// Penyetuju mutasi, alokasi, atau pembalik sama dengan pengajunya (US-1910 AC7, KEPUTUSAN-1540); tanpa efek.
    pub const PAYMENT_SEPARATION_OF_DUTIES: ResponseCode = ResponseCode::new(
        "3147",
        StatusCode::CONFLICT,
        "Catatan ini tidak dapat Anda putuskan karena Anda yang mengajukannya. Minta Keuangan lain memutuskan",
    );
    /// Tautan konfirmasi atur ulang faktor kedua pasien tidak berlaku: kedaluwarsa (60 menit), sudah dipakai,
    /// digantikan pengajuan baru, akun tidak aktif, email akun baru berganti, atau berbentuk salah; satu kode seragam
    /// (US-207 AC5, KEPUTUSAN-204 butir 2); tanpa efek.
    pub const PATIENT_FACTOR_RESET_LINK_INVALID: ResponseCode = ResponseCode::new(
        "3148",
        StatusCode::CONFLICT,
        "Tautan atur ulang verifikasi tidak berlaku. Hubungi Layanan Pelanggan Ruang Sehat",
    );
    /// Layanan Pelanggan memulai atur ulang faktor kedua pasien yang email akunnya berganti kurang dari 72 jam lalu
    /// (US-105 AC4g, US-207 AC5); tanpa efek.
    pub const PATIENT_FACTOR_RESET_EMAIL_RECENTLY_CHANGED: ResponseCode = ResponseCode::new(
        "3149",
        StatusCode::CONFLICT,
        "Email akun ini berganti kurang dari 72 jam lalu. Atur ulang lewat email belum dapat dimulai",
    );
    /// Metode pembayaran tidak tersedia untuk invoice ini: tarif tidak berlaku, perlakuan PPN biaya layanan pembayaran
    /// belum diatur, atau penjaga split menolak (US-1921 AC8, ADR-036 butir 2). Tanpa sebab internal ke HR; tanpa efek.
    pub const CORPORATE_PAYMENT_METHOD_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3150",
        StatusCode::CONFLICT,
        "Metode pembayaran ini tidak tersedia untuk invoice ini. Pilih metode lain",
    );
    /// Pembayaran belum dapat dibuat: rekening settlement klinik, perjanjian, atau konfigurasi pembayaran belum siap
    /// (gagal-tertutup ADR-036 butir 2, US-1921 AC8). Bergantung data, jadi 409; tanpa efek.
    pub const CORPORATE_PAYMENT_NOT_READY: ResponseCode = ResponseCode::new(
        "3151",
        StatusCode::CONFLICT,
        "Pembayaran belum dapat dibuat. Coba lagi nanti atau hubungi Layanan Pelanggan",
    );
    /// Invoice masih punya instruksi pembayaran aktif: membuat pembayaran tanpa menyebut percobaan aktif yang diganti
    /// (ganti metode, owner 2026-12-18), membatalkan pesanan, atau menerbitkan invoice pengganti ditolak sampai
    /// instruksi berakhir (US-1921 AC6, US-1920 AC10, US-1909 AC8); tanpa efek.
    pub const CORPORATE_PAYMENT_INSTRUCTION_ACTIVE: ResponseCode = ResponseCode::new(
        "3152",
        StatusCode::CONFLICT,
        "Masih ada instruksi pembayaran aktif untuk invoice ini. Lanjutkan instruksi tersebut atau tunggu sampai berakhir",
    );
    /// Invoice Lunas, Dibatalkan, lewat jatuh tempo, digantikan, atau pesanannya Dibatalkan (US-1921 AC4); tanpa efek.
    pub const CORPORATE_INVOICE_NOT_PAYABLE: ResponseCode = ResponseCode::new(
        "3153",
        StatusCode::CONFLICT,
        "Invoice ini tidak dapat dibayar",
    );
    /// Biaya metode berubah sejak ditampilkan (US-1921 AC9); tanpa efek, HR menyetujui ulang.
    pub const CORPORATE_PAYMENT_FEE_CHANGED: ResponseCode = ResponseCode::new(
        "3155",
        StatusCode::CONFLICT,
        "Biaya metode pembayaran berubah. Periksa rincian terbaru lalu bayar lagi",
    );
    /// Pesanan korporat tidak dapat ditutup manual pada statusnya saat ini: bukan Lunas, menunggu jadwal atau Terjadwal
    /// (Menunggu pembayaran, Selesai, Dibatalkan, sudah Ditutup manual), atau status berubah di antara pengajuan dan
    /// persetujuan (US-1925 AC8, KEPUTUSAN-1639); tanpa efek.
    pub const CORPORATE_ORDER_CLOSURE_NOT_ALLOWED: ResponseCode = ResponseCode::new(
        "3156",
        StatusCode::CONFLICT,
        "Pesanan ini tidak dapat ditutup manual pada statusnya saat ini",
    );
    /// Pesanan korporat sudah punya pengajuan penutupan manual yang menunggu persetujuan (US-1925 AC8,
    /// KEPUTUSAN-1639); tanpa efek.
    pub const CORPORATE_ORDER_CLOSURE_PENDING: ResponseCode = ResponseCode::new(
        "3157",
        StatusCode::CONFLICT,
        "Pesanan ini sudah punya pengajuan penutupan yang menunggu persetujuan",
    );
    /// Verifikator memutuskan rekening settlement klinik yang ia masukkan sendiri (US-1923 AC3; lapis DB
    /// `ck_pba_decision_four_eyes`); tanpa efek.
    pub const PARTNER_SETTLEMENT_SELF_DECISION: ResponseCode = ResponseCode::new(
        "3154",
        StatusCode::CONFLICT,
        "Rekening ini tidak dapat Anda putuskan karena Anda yang memasukkannya. Minta Verifikator lain memutuskan",
    );
    /// ID settlement DOKU sedang dipakai rekening Aktif klinik lain (DD A5.4 CR-057,
    /// `uqp_partner_bank_account_gateway_recipient_ref_active`); tanpa efek.
    pub const PARTNER_SETTLEMENT_REF_TAKEN: ResponseCode = ResponseCode::new(
        "3158",
        StatusCode::CONFLICT,
        "ID settlement ini sudah dipakai rekanan lain. Periksa kembali ID dari dashboard DOKU",
    );
    /// Klinik penaung pendaftaran tenaga kesehatan tidak ada, tidak aktif, terhapus, atau bukan klinik; jawaban sama
    /// untuk semua kasus (US-202 AC4, anti-enumerasi). Bergantung data, jadi 409 dan bukan 422 (pola TD-84).
    pub const HEALTH_WORKER_CLINIC_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3160",
        StatusCode::CONFLICT,
        "Klinik tidak ditemukan atau tidak aktif. Pilih klinik dari daftar",
    );
    /// Berkas dokumen izin tenaga kesehatan tidak dapat diganti: dokumen jenis itu sudah disetujui Verifikator atau
    /// tenaga kesehatan sudah terverifikasi (US-202 AC2: melengkapi dokumen hanya saat menunggu verifikasi atau
    /// ditolak; perpanjangan SIP US-204). Bergantung data, jadi 409 (pola TD-84); tanpa efek.
    pub const HEALTH_WORKER_LICENSE_LOCKED: ResponseCode = ResponseCode::new(
        "3161",
        StatusCode::CONFLICT,
        "Dokumen izin ini sudah disetujui dan tidak dapat diganti",
    );
    /// Persetujuan tenaga kesehatan tanpa konfirmasi afiliasi klinik yang dicatat untuk pengajuan ini (US-203 AC2);
    /// tanpa efek, tercatat E-10 hasil gagal.
    pub const HEALTH_WORKER_AFFILIATION_NOT_RECORDED: ResponseCode = ResponseCode::new(
        "3170",
        StatusCode::CONFLICT,
        "Catat konfirmasi afiliasi dari klinik sebelum menyetujui",
    );
    /// Persetujuan tenaga kesehatan dengan STR atau SIP yang tanggal berakhirnya sudah lewat (tanggal WIB; BR-102);
    /// tanpa efek, tercatat E-10 hasil gagal.
    pub const HEALTH_WORKER_LICENSE_EXPIRED: ResponseCode = ResponseCode::new(
        "3171",
        StatusCode::CONFLICT,
        "STR atau SIP sudah berakhir. Pengajuan tidak dapat disetujui",
    );
    /// Persetujuan tenaga kesehatan yang berkas STR atau SIP-nya belum diunggah (US-203 AC1 "pengajuan lengkap");
    /// tanpa efek, tercatat E-10 hasil gagal.
    pub const HEALTH_WORKER_DOCUMENTS_INCOMPLETE: ResponseCode = ResponseCode::new(
        "3172",
        StatusCode::CONFLICT,
        "Berkas STR dan SIP belum lengkap. Pengajuan tidak dapat disetujui",
    );
    /// Keputusan atau pencatatan konfirmasi afiliasi atas pengajuan tenaga kesehatan yang tidak lagi Menunggu
    /// verifikasi (keputusan pertama menang, TC-US-203-5); tanpa efek, keputusan kalah tercatat E-10 hasil gagal.
    pub const HEALTH_WORKER_ALREADY_DECIDED: ResponseCode = ResponseCode::new(
        "3173",
        StatusCode::CONFLICT,
        "Pengajuan tenaga kesehatan ini sudah diputuskan",
    );
    /// Keputusan atas pengajuan tenaga kesehatan yang dokumennya berubah sejak dibuka Verifikator (`documents_version`
    /// berbeda); tanpa efek, tercatat E-10 hasil gagal.
    pub const HEALTH_WORKER_APPLICATION_CHANGED: ResponseCode = ResponseCode::new(
        "3174",
        StatusCode::CONFLICT,
        "Dokumen pengajuan berubah sejak Anda membukanya. Muat ulang lalu periksa kembali",
    );
    /// Jadwal pesanan korporat ditetapkan sebelum invoice pesanan Lunas: pesanan masih Menunggu pembayaran (US-1911 AC2,
    /// AB-83). Bergantung data, jadi 409; tanpa efek. Status lain yang tidak dapat dijadwalkan memakai `3005`.
    pub const CORPORATE_ORDER_NOT_PAID: ResponseCode = ResponseCode::new(
        "3175",
        StatusCode::CONFLICT,
        "Pesanan belum lunas. Jadwal hanya dapat ditetapkan setelah invoice lunas",
    );
    pub const SUBMISSION_LOCKED: ResponseCode = ResponseCode::new(
        "3201",
        StatusCode::CONFLICT,
        "Foto KTP tidak dapat diganti sampai pengajuan diputuskan atau dibatalkan",
    );
    pub const NIK_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3202",
        StatusCode::CONFLICT,
        "NIK ini tidak dapat dipakai untuk akun Anda. Hubungi Layanan Pelanggan bila ini NIK Anda.",
    );
    pub const OWNER_NIK_TAKEN: ResponseCode = ResponseCode::new(
        "3203",
        StatusCode::CONFLICT,
        "NIK sudah disetujui sebagai pemilik akun lain. Tolak pengajuan dengan alasan nik_unavailable.",
    );
    pub const ALREADY_DECIDED: ResponseCode =
        ResponseCode::new("3204", StatusCode::CONFLICT, "Pengajuan sudah diputuskan");
    pub const SEPARATION_OF_DUTIES: ResponseCode = ResponseCode::new(
        "3205",
        StatusCode::CONFLICT,
        "Pengajuan ini tidak dapat Anda putuskan (pemisahan tugas). Pengajuan diputuskan Verifikator lain.",
    );
    pub const PROFILE_NOT_CONFIRMED: ResponseCode = ResponseCode::new(
        "3206",
        StatusCode::CONFLICT,
        "Konfirmasi data diri Anda terlebih dahulu sebelum melanjutkan",
    );
    /// Gerbang layanan berverifikasi (US-107 AC1, TD-720): penerima layanan yang identitasnya belum "Disetujui" tidak dapat
    /// dipesankan konsultasi, home visit, atau pendaftaran klinik/lab. Pertama dipakai US-402.
    pub const SERVICE_IDENTITY_NOT_APPROVED: ResponseCode = ResponseCode::new(
        "3207",
        StatusCode::CONFLICT,
        "Identitas penerima layanan belum disetujui",
    );
    /// Slot yang dipilih tidak lagi tersedia menurut sistem rekanan, atau bukan slot layanan yang dipesan (KU-09,
    /// US-402 AC1, KEPUTUSAN-2061).
    pub const ORDER_SLOT_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3208",
        StatusCode::CONFLICT,
        "Jadwal yang dipilih sudah tidak tersedia. Pilih jadwal lain",
    );
    /// Harga bayar berbeda dari harga yang ditampilkan ke pasien (AB-15, US-402 AC1).
    pub const ORDER_PRICE_CHANGED: ResponseCode = ResponseCode::new(
        "3209",
        StatusCode::CONFLICT,
        "Harga layanan berubah. Muat ulang harga terbaru sebelum memesan",
    );
    /// Pesanan pasien tidak dapat dibayar: bukan "Menunggu pembayaran" atau penahanan slot PB-07 sudah habis (US-802
    /// AC4); tanpa efek.
    pub const ORDER_NOT_PAYABLE: ResponseCode = ResponseCode::new(
        "3210",
        StatusCode::CONFLICT,
        "Pesanan ini tidak dapat dibayar lagi",
    );
    /// Metode pembayaran tidak ditawarkan untuk pesanan ini: tanpa tarif berlaku segmen pasien atau tarif tidak sah
    /// (AB-12, US-801 AC1); tanpa efek.
    pub const ORDER_PAYMENT_METHOD_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3211",
        StatusCode::CONFLICT,
        "Metode pembayaran ini tidak tersedia. Pilih metode lain",
    );
    /// Total pembayaran berubah sejak ringkasan ditampilkan (margin atau tarif berubah, US-801 AC5, AB-15, AB-17);
    /// tanpa efek, pasien menyetujui total baru.
    pub const ORDER_PAYMENT_TOTAL_CHANGED: ResponseCode = ResponseCode::new(
        "3212",
        StatusCode::CONFLICT,
        "Total pembayaran berubah. Periksa total terbaru lalu setujui untuk membayar",
    );
    /// Pembayaran pesanan pasien belum dapat dibuat: layanan pembayaran tidak terpasang, harga tidak tersedia, atau
    /// perlakuan PPN layanan belum didukung (gagal-tertutup); juga pemesanan layanan yang belum dapat dipesan
    /// (KEPUTUSAN-2062/2063), ditolak sebelum slot ditahan; tanpa efek.
    pub const ORDER_PAYMENT_NOT_READY: ResponseCode = ResponseCode::new(
        "3213",
        StatusCode::CONFLICT,
        "Layanan ini belum dapat dipesan atau dibayar saat ini. Coba lagi nanti atau hubungi Layanan Pelanggan",
    );
    /// Bukti pembayaran pesanan pasien diminta sebelum pesanan dibayar (belum ada tangkapan dana, US-804 AC1); tanpa
    /// efek.
    pub const ORDER_PAYMENT_RECEIPT_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3214",
        StatusCode::CONFLICT,
        "Bukti pembayaran tersedia setelah pesanan dibayar",
    );
    /// NIK yang diajukan untuk anggota keluarga (atau pemilik akun) sudah tercatat di penerima layanan aktif lain
    /// di akun yang sama: sama dengan NIK pemilik akun atau duplikat anggota keluarga (US-108 AC4, AC5; KU-05).
    pub const NIK_ALREADY_IN_ACCOUNT: ResponseCode = ResponseCode::new(
        "3216",
        StatusCode::CONFLICT,
        "NIK ini sudah tercatat untuk Anda atau anggota keluarga lain di akun ini",
    );
    /// Tanggal lahir baru anggota keluarga memindahkannya antara alur dewasa (KTP) dan anak (Kartu Keluarga)
    /// (US-108 AC6, AB-04); tanpa efek.
    pub const FAMILY_AGE_GROUP_CHANGED: ResponseCode = ResponseCode::new(
        "3217",
        StatusCode::CONFLICT,
        "Tanggal lahir baru mengubah dokumen verifikasi (KTP atau Kartu Keluarga). Hapus lalu tambahkan kembali anggota keluarga ini",
    );
    /// Jumlah anggota keluarga aktif di akun sudah mencapai batas teknis; tanpa efek.
    pub const FAMILY_MEMBER_LIMIT: ResponseCode = ResponseCode::new(
        "3218",
        StatusCode::CONFLICT,
        "Jumlah anggota keluarga sudah mencapai batas. Hapus anggota keluarga yang tidak dipakai lebih dulu",
    );
    /// Anggota keluarga yang masih punya pesanan terjadwal sudah dibayar dan belum selesai (Terkonfirmasi atau
    /// Check-in) tidak dapat dihapus sampai pesanan selesai atau dibatalkan (US-109 AC2, TD-734(a)); tanpa efek.
    pub const FAMILY_MEMBER_HAS_ACTIVE_ORDER: ResponseCode = ResponseCode::new(
        "3219",
        StatusCode::CONFLICT,
        "Anggota keluarga ini masih punya pesanan terjadwal yang sudah dibayar. Hapus setelah pesanan selesai atau dibatalkan",
    );
    /// Gerbang persetujuan pemesanan (US-104 AC4, AC5; TD-736): pasien belum menyetujui semua butir wajib versi teks
    /// persetujuan pemrosesan data yang berlaku; tanpa efek.
    pub const BOOKING_CONSENT_NOT_ACCEPTED: ResponseCode = ResponseCode::new(
        "3220",
        StatusCode::CONFLICT,
        "Setujui persetujuan pemrosesan data versi terbaru sebelum memesan layanan",
    );
    /// Gerbang status pemrosesan pemesanan (US-1601 AC2, TD-708): akun berstatus "Persetujuan ditarik"; tanpa efek.
    pub const BOOKING_CONSENT_WITHDRAWN: ResponseCode = ResponseCode::new(
        "3221",
        StatusCode::CONFLICT,
        "Persetujuan pemrosesan data Anda sudah ditarik. Berikan persetujuan kembali untuk memesan layanan",
    );
    /// Gerbang status pemrosesan pemesanan (US-1603 AC6, US-1601 AC2, TD-708): akun berstatus "Pemrosesan dibatasi";
    /// tanpa efek.
    pub const BOOKING_PROCESSING_RESTRICTED: ResponseCode = ResponseCode::new(
        "3222",
        StatusCode::CONFLICT,
        "Pemrosesan data Anda sedang dibatasi sehingga layanan belum dapat dipesan",
    );
    /// Check-in pendaftaran klinik/lab dari sistem rekanan di luar tanggal jadwal (zona waktu jadwal, AB-40; US-404 AC4
    /// "tanggal lain", KEPUTUSAN-1825). Bergantung tanggal dan data pesanan, jadi 409; tanpa perubahan status.
    pub const REGISTRATION_CHECK_IN_NOT_SERVICE_DAY: ResponseCode = ResponseCode::new(
        "3223",
        StatusCode::CONFLICT,
        "Check-in hanya dapat dicatat pada tanggal jadwal pendaftaran",
    );
    /// Status pendaftaran klinik/lab dari sistem rekanan yang tidak ada di tabel transisi PRD §3.6 untuk status terkini
    /// (US-404 AC4 "pendaftaran yang tidak berlaku", US-1404 AC2). Bergantung status, jadi 409; tanpa perubahan.
    pub const REGISTRATION_STATUS_NOT_ALLOWED: ResponseCode = ResponseCode::new(
        "3224",
        StatusCode::CONFLICT,
        "Status pendaftaran tidak mengizinkan perubahan ini",
    );
    /// Hasil lab dari sistem lab rekanan untuk pendaftaran lab yang belum atau tidak lagi menerima hasil: belum
    /// "Check-in"/"Selesai" (belum dibayar, kedaluwarsa, dibatalkan, pasien tidak hadir), atau wadah hasil sudah
    /// dimusnahkan (US-901). Bergantung status, jadi 409; tanpa efek.
    pub const LAB_RESULT_NOT_ACCEPTED: ResponseCode = ResponseCode::new(
        "3225",
        StatusCode::CONFLICT,
        "Pendaftaran ini belum atau tidak lagi menerima hasil lab",
    );
    /// Pasien memesan sesi konsultasi saat pesanan konsultasinya yang menunggu pembayaran dengan penahanan slot aktif
    /// sudah mencapai batas per akun atau per akun + tenaga kesehatan (ADR-038 butir 13, KEPUTUSAN-2294; nilai batas
    /// dari konfigurasi, Q6). Bergantung data, jadi 409; tanpa efek.
    pub const CONSULTATION_UNPAID_LIMIT: ResponseCode = ResponseCode::new(
        "3226",
        StatusCode::CONFLICT,
        "Selesaikan pembayaran atau batalkan pesanan konsultasi yang masih menunggu sebelum memesan lagi",
    );
    /// Pasien membatalkan pendaftaran klinik/lab "Menunggu pembayaran" saat instruksi pembayarannya masih berlaku
    /// (KEPUTUSAN-2240, pola US-1920 AC10): dana masih dapat masuk dan instruksi tidak dapat dibatalkan di penyedia.
    /// Bergantung data, jadi 409; tanpa efek.
    pub const ORDER_PAYMENT_IN_PROGRESS: ResponseCode = ResponseCode::new(
        "3227",
        StatusCode::CONFLICT,
        "Pembayaran pesanan ini masih berjalan. Selesaikan pembayaran atau tunggu sampai batas waktunya berakhir sebelum membatalkan",
    );
    /// Pasien membatalkan pesanan terjadwal yang sudah dibayar (US-805 AC1/AC3) dengan nominal refund yang dikonfirmasi
    /// berbeda dari perhitungan server saat ini (batas PB-01 terlewati sejak layar tampil, atau harga terkunci
    /// berbeda). Aplikasi memuat ulang syarat pembatalan dan meminta konfirmasi baru. Tanpa efek.
    pub const ORDER_REFUND_AMOUNT_CHANGED: ResponseCode = ResponseCode::new(
        "3230",
        StatusCode::CONFLICT,
        "Nominal pengembalian dana berubah. Periksa nominal terbaru lalu konfirmasi pembatalan",
    );
    /// Pasien membatalkan pesanan terjadwal yang sudah dibayar setelah jadwalnya dimulai (US-805; pasien tetap berhak
    /// atas RF-04 bila tenaga kesehatan tidak hadir, sehingga pembatalan sendiri ditutup saat jadwal mulai). Tanpa efek.
    pub const ORDER_SCHEDULE_STARTED: ResponseCode = ResponseCode::new(
        "3231",
        StatusCode::CONFLICT,
        "Jadwal layanan sudah dimulai sehingga pesanan tidak dapat dibatalkan",
    );
    /// Keuangan mencatat transfer manual atas refund "Perlu dicek" yang pernah dikirim ke payment gateway (TD-1942,
    /// AB-35: status penyedia harus diketahui lebih dulu supaya dana tidak dikembalikan dua kali). Tanpa efek.
    pub const REFUND_SENT_TO_PROVIDER: ResponseCode = ResponseCode::new(
        "3232",
        StatusCode::CONFLICT,
        "Refund ini sudah dikirim ke payment gateway sehingga tidak dapat dicatat sebagai transfer manual. Tunggu status dari payment gateway",
    );
    /// Keuangan membalik langsung kewajiban rekanan yang sudah "Selesai" (TD-2740; keputusan owner P1 2026-12-28): pembalikan
    /// kewajiban Selesai wajib lewat pengajuan yang disetujui Super Admin. Tanpa efek.
    pub const PARTNER_OBLIGATION_REVERSAL_NEEDS_APPROVAL: ResponseCode = ResponseCode::new(
        "3233",
        StatusCode::CONFLICT,
        "Kewajiban ini sudah Selesai. Ajukan pembalikan untuk disetujui Super Admin",
    );
    /// Keuangan mengajukan pembalikan kewajiban rekanan yang masih punya pengajuan menunggu keputusan (TD-2740). Tanpa efek.
    pub const PARTNER_OBLIGATION_REVERSAL_PENDING: ResponseCode = ResponseCode::new(
        "3234",
        StatusCode::CONFLICT,
        "Pengajuan pembalikan kewajiban ini masih menunggu keputusan Super Admin",
    );
    /// Super Admin memutuskan pengajuan pembalikan kewajiban rekanan yang ia ajukan sendiri (pemisahan tugas, keputusan owner P1
    /// 2026-12-28). Tanpa efek; tercatat di security log.
    pub const PARTNER_OBLIGATION_REVERSAL_SELF_DECISION: ResponseCode = ResponseCode::new(
        "3235",
        StatusCode::CONFLICT,
        "Pengajuan ini tidak dapat Anda putuskan karena Anda yang mengajukannya. Minta Super Admin lain memutuskan",
    );
    /// Keuangan menerbitkan kewajiban pengganti atas kewajiban rekanan yang belum dibalik, atau yang sudah punya pengganti dengan
    /// nominal lain (keputusan owner P2 2026-12-28). Tanpa efek.
    pub const PARTNER_OBLIGATION_REISSUE_NOT_ALLOWED: ResponseCode = ResponseCode::new(
        "3236",
        StatusCode::CONFLICT,
        "Kewajiban pengganti hanya dapat diterbitkan sekali, untuk kewajiban yang sudah dibalik",
    );
    /// Pasien mengajukan klaim refund (US-807 AC1) untuk pesanan yang tidak memenuhi syarat: jenis pesanan belum
    /// didukung, belum dibayar atau sudah punya refund, status tidak mengizinkan, jadwal belum mulai, atau batas pengajuan
    /// (PB-15 setelah jadwal berakhir) sudah lewat ("di luar batas pengajuan, tombol klaim tidak tersedia"). Tanpa efek.
    pub const REFUND_CLAIM_NOT_AVAILABLE: ResponseCode = ResponseCode::new(
        "3237",
        StatusCode::CONFLICT,
        "Klaim tidak dapat diajukan untuk pesanan ini. Klaim hanya tersedia untuk layanan yang sudah dibayar, sampai batas pengajuan setelah jadwal berakhir",
    );
    /// Pesanan sudah punya klaim (aktif, disetujui, atau ditolak; US-807 AC2 KU-05, AC4, KEPUTUSAN-50). Tanpa efek.
    pub const REFUND_CLAIM_EXISTS: ResponseCode = ResponseCode::new(
        "3238",
        StatusCode::CONFLICT,
        "Pesanan ini sudah punya klaim. Satu pesanan hanya dapat diklaim satu kali",
    );
    /// Layanan Pelanggan atau Super Admin menyetujui klaim refund (US-807 AC3) untuk pesanan yang sudah punya refund lain
    /// atas pembayarannya (misalnya refund otomatis yang tercatat sesudah klaim diajukan; satu refund per pesanan, AB-36).
    /// Diperiksa ulang di bawah kunci proyeksi pesanan (TD-2853). Klaim tetap Diajukan dan dapat ditolak. Tanpa efek.
    pub const REFUND_CLAIM_ORDER_REFUNDED: ResponseCode = ResponseCode::new(
        "3241",
        StatusCode::CONFLICT,
        "Pesanan ini sudah punya refund lain sehingga klaim tidak dapat disetujui. Tolak klaim dengan keterangan yang sesuai",
    );
    /// Admin memutuskan klaim refund di luar wewenangnya (US-807 AC3, AC5, AB-33): sebelum batas keputusan PB-05 klaim
    /// diputuskan Layanan Pelanggan; sesudahnya (tereskalasi) hanya Super Admin. Bergantung waktu, jadi 409; tanpa efek.
    pub const REFUND_CLAIM_DECIDER_NOT_PERMITTED: ResponseCode = ResponseCode::new(
        "3242",
        StatusCode::CONFLICT,
        "Klaim ini tidak dapat Anda putuskan. Sebelum batas keputusan klaim diputuskan Layanan Pelanggan; sesudahnya hanya Super Admin",
    );
    /// Pasien membuka ruang sesi konsultasi yang sudah dibayar sebelum waktu mulainya (US-305 AC1, US-306 AC1; PRD §3.5:
    /// bergabung dicatat sesudah waktu mulai tiba). Bergantung waktu, jadi 409; tanpa efek.
    pub const CONSULTATION_ROOM_NOT_OPEN: ResponseCode = ResponseCode::new(
        "3239",
        StatusCode::CONFLICT,
        "Ruang sesi belum dibuka. Silakan kembali saat jadwal sesi dimulai",
    );
    /// Pasien membuka ruang sesi konsultasi sesudah durasi sesinya habis (US-305 AC4, US-306 AC3: sesi tidak diperpanjang).
    /// Tanpa efek.
    pub const CONSULTATION_SESSION_ENDED: ResponseCode =
        ResponseCode::new("3240", StatusCode::CONFLICT, "Waktu sesi sudah berakhir");
    /// Gerbang status pemrosesan perubahan data pasien (US-1601 AC2, TD-708): akun berstatus "Persetujuan ditarik"
    /// mengubah data diri, alamat, identitas, atau anggota keluarga; tanpa efek.
    pub const PROFILE_CHANGE_CONSENT_WITHDRAWN: ResponseCode = ResponseCode::new(
        "3228",
        StatusCode::CONFLICT,
        "Persetujuan pemrosesan data Anda sudah ditarik. Berikan persetujuan kembali untuk mengubah data",
    );
    /// Gerbang status pemrosesan perubahan data pasien (US-1603 AC6, US-1601 AC2, TD-708): akun berstatus "Pemrosesan
    /// dibatasi"; tanpa efek.
    pub const PROFILE_CHANGE_PROCESSING_RESTRICTED: ResponseCode = ResponseCode::new(
        "3229",
        StatusCode::CONFLICT,
        "Pemrosesan data Anda sedang dibatasi sehingga data belum dapat diubah",
    );
    /// Nomor faktur pajak klinik dicatat saat invoice sudah punya nomor berlaku (US-1926 AC4, CR-057 Paket 4A): satu
    /// nomor berlaku per invoice; nomor lama dibatalkan lewat baris pembalik dulu. Bergantung data, jadi 409; tanpa efek.
    pub const CORPORATE_TAX_INVOICE_REF_ACTIVE: ResponseCode = ResponseCode::new(
        "3260",
        StatusCode::CONFLICT,
        "Invoice ini sudah punya nomor faktur pajak yang berlaku. Batalkan nomor itu dulu sebelum mencatat nomor baru",
    );
    /// Rekap atau pencatatan kehadiran peserta untuk pesanan korporat yang belum Terjadwal atau Selesai (US-1912 AC1,
    /// US-1917 AC4, KEPUTUSAN-1788). Bergantung status pesanan, jadi 409; tanpa efek.
    pub const CORPORATE_ATTENDANCE_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3290",
        StatusCode::CONFLICT,
        "Kehadiran peserta tersedia setelah pesanan terjadwal",
    );
    /// Kehadiran peserta dicatat sebelum hari layanan (tanggal jadwal di zona waktu klinik pelaksana; KEPUTUSAN-1788
    /// "Hadir" = datang dan pemeriksaan dimulai pada hari layanan). Tanpa efek.
    pub const CORPORATE_ATTENDANCE_BEFORE_SERVICE_DAY: ResponseCode = ResponseCode::new(
        "3291",
        StatusCode::CONFLICT,
        "Kehadiran baru dapat dicatat mulai hari pelaksanaan",
    );
    /// Ringkasan hasil peserta untuk pesanan korporat yang belum Terjadwal atau Selesai (US-1914, KEPUTUSAN-1789):
    /// HR membuka atau Layanan Pelanggan mencatat. Bergantung status pesanan, jadi 409; tanpa efek.
    pub const CORPORATE_RESULT_SUMMARY_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "3292",
        StatusCode::CONFLICT,
        "Ringkasan hasil tersedia setelah pesanan terjadwal",
    );
    /// Ringkasan hasil peserta dicatat sebelum hari layanan (tanggal jadwal di zona waktu klinik pelaksana). Tanpa efek.
    pub const CORPORATE_RESULT_SUMMARY_BEFORE_SERVICE_DAY: ResponseCode = ResponseCode::new(
        "3293",
        StatusCode::CONFLICT,
        "Ringkasan hasil baru dapat dicatat mulai hari pelaksanaan",
    );
    pub const SERVICE_CODE_TAKEN: ResponseCode = ResponseCode::new(
        "3501",
        StatusCode::CONFLICT,
        "Kode jenis layanan sudah dipakai",
    );
    pub const PRICE_CHANGED_CONCURRENTLY: ResponseCode = ResponseCode::new(
        "3502",
        StatusCode::CONFLICT,
        "Harga rekanan untuk layanan ini baru saja berubah. Muat ulang lalu ulangi",
    );
    pub const SERVICE_TYPE_IN_USE: ResponseCode = ResponseCode::new(
        "3503",
        StatusCode::CONFLICT,
        "Jenis layanan masih dipilih rekanan. Cabut pilihan layanan di rekanan lebih dulu",
    );
    /// Verifikator mengubah data pendaftaran rekanan dengan `data_version` yang berbeda dari data tersimpan (sudah
    /// diubah Verifikator lain sejak dibuka; TD-656). Tanpa efek.
    pub const PARTNER_DATA_CHANGED: ResponseCode = ResponseCode::new(
        "3504",
        StatusCode::CONFLICT,
        "Data rekanan sudah diubah sejak Anda membukanya. Muat ulang lalu ulangi",
    );
    /// Balasan pasien atas tiket Selesai lebih dari 7 hari (US-1104 AC3).
    pub const COMPLAINT_REOPEN_WINDOW_ELAPSED: ResponseCode = ResponseCode::new(
        "3701",
        StatusCode::CONFLICT,
        "Tiket sudah selesai lebih dari 7 hari dan tidak dapat dibuka kembali. Ajukan tiket baru",
    );
    /// Penerusan tiket dimatikan lewat konfigurasi (US-1104 AC2, KEPUTUSAN-567).
    pub const COMPLAINT_FORWARDING_DISABLED: ResponseCode = ResponseCode::new(
        "3702",
        StatusCode::FORBIDDEN,
        "Penerusan tiket ke rekanan belum diaktifkan",
    );

    /// Semua kode umum; test registry mencocokkannya dengan §3 dokumen (dua arah).
    pub const ALL: [ResponseCode; 19] = [
        OK,
        CREATED,
        ACCEPTED,
        BAD_REQUEST,
        UNAUTHENTICATED,
        ACCOUNT_INACTIVE,
        ACCOUNT_PENDING_ACTIVATION,
        FORBIDDEN,
        NOT_FOUND,
        STATUS_CONFLICT,
        IDEMPOTENCY_KEY_REUSED,
        PAYLOAD_TOO_LARGE,
        UNSUPPORTED_MEDIA_TYPE,
        INVALID,
        RATE_LIMITED,
        INTERNAL,
        UPSTREAM_BAD_GATEWAY,
        UNAVAILABLE,
        UPSTREAM_TIMEOUT,
    ];

    /// Semua kode modul; test registry mencocokkannya dengan §4 dokumen (dua arah).
    pub const MODULE: [ResponseCode; 119] = [
        CSRF_REJECTED,
        REAUTHENTICATION_REQUIRED,
        PAYMENT_NOTIFICATION_REJECTED,
        SERVICE_MASTER_FORBIDDEN,
        SELF_ACTION_REJECTED,
        LAST_SUPER_ADMIN,
        LAST_AUDITOR,
        CONSENT_OUTDATED,
        LAST_ACTIVE_CORPORATE_HR,
        REGISTRATION_CONSENT_OUTDATED,
        NIB_ALREADY_REGISTERED,
        HR_EMAIL_ALREADY_REGISTERED,
        DOCUMENTS_NOT_MANAGEABLE,
        DOCUMENTS_INCOMPLETE,
        DOCUMENTS_CHANGED,
        RESUBMISSION_DOCUMENTS_INCOMPLETE,
        NIB_IN_USE_BY_ACTIVE,
        RECOVERY_SEPARATION_OF_DUTIES,
        RECOVERY_OFFICE_PHONE_CHANGED,
        RECOVERY_NOT_REGISTRANT,
        RECOVERY_PEER_CONFIRMATION_PENDING,
        CORPORATE_ORDER_ABOVE_MAXIMUM,
        CORPORATE_ORDER_TAX_RATE_NOT_SET,
        CORPORATE_ORDER_QUOTE_CHANGED,
        CORPORATE_BILLING_INACTIVE,
        CORPORATE_INVOICE_COMPANY_DELETED,
        CORPORATE_PARTICIPANT_DUPLICATE,
        CORPORATE_PARTICIPANT_VERSION_CONFLICT,
        CORPORATE_PARTICIPANT_GROUP_NAME_DUPLICATE,
        CORPORATE_PARTICIPANT_GROUP_VERSION_CONFLICT,
        EMAIL_CHANGE_LINK_INVALID,
        CORPORATE_ORDER_PARTICIPANTS_CHANGED,
        CORPORATE_PARTICIPANT_IMPORT_CHANGED,
        CORPORATE_ORDER_HAS_PAYMENT,
        LAST_CORPORATE_SUPER_ADMIN,
        CORPORATE_LEGAL_CHANGE_OPEN,
        CORPORATE_INVITATION_INVALID,
        CORPORATE_INVITATION_EMAIL_MISMATCH,
        CORPORATE_INVITATION_RESEND_LIMITED,
        CORPORATE_INVITATION_NOT_RESENDABLE,
        BANK_STATEMENT_ENTRY_DUPLICATE,
        PAYMENT_ALLOCATION_EXCEEDS_ENTRY,
        PAYMENT_ALLOCATION_EXCEEDS_INVOICE,
        INVOICE_NOT_ALLOCATABLE,
        PAYMENT_REVERSAL_REFUSED,
        PAYMENT_LIVE_ALLOCATIONS,
        PAYMENT_CROSS_COMPANY_UNACKNOWLEDGED,
        PAYMENT_SEPARATION_OF_DUTIES,
        PATIENT_FACTOR_RESET_LINK_INVALID,
        PATIENT_FACTOR_RESET_EMAIL_RECENTLY_CHANGED,
        CORPORATE_PAYMENT_METHOD_UNAVAILABLE,
        CORPORATE_PAYMENT_NOT_READY,
        CORPORATE_PAYMENT_INSTRUCTION_ACTIVE,
        CORPORATE_INVOICE_NOT_PAYABLE,
        CORPORATE_PAYMENT_FEE_CHANGED,
        CORPORATE_ORDER_CLOSURE_NOT_ALLOWED,
        CORPORATE_ORDER_CLOSURE_PENDING,
        PARTNER_SETTLEMENT_SELF_DECISION,
        PARTNER_SETTLEMENT_REF_TAKEN,
        HEALTH_WORKER_CLINIC_UNAVAILABLE,
        HEALTH_WORKER_LICENSE_LOCKED,
        HEALTH_WORKER_AFFILIATION_NOT_RECORDED,
        HEALTH_WORKER_LICENSE_EXPIRED,
        HEALTH_WORKER_DOCUMENTS_INCOMPLETE,
        HEALTH_WORKER_ALREADY_DECIDED,
        HEALTH_WORKER_APPLICATION_CHANGED,
        CORPORATE_ORDER_NOT_PAID,
        SUBMISSION_LOCKED,
        NIK_UNAVAILABLE,
        OWNER_NIK_TAKEN,
        ALREADY_DECIDED,
        SEPARATION_OF_DUTIES,
        PROFILE_NOT_CONFIRMED,
        SERVICE_IDENTITY_NOT_APPROVED,
        ORDER_SLOT_UNAVAILABLE,
        ORDER_PRICE_CHANGED,
        ORDER_NOT_PAYABLE,
        ORDER_PAYMENT_METHOD_UNAVAILABLE,
        ORDER_PAYMENT_TOTAL_CHANGED,
        ORDER_PAYMENT_NOT_READY,
        ORDER_PAYMENT_RECEIPT_UNAVAILABLE,
        NIK_ALREADY_IN_ACCOUNT,
        FAMILY_AGE_GROUP_CHANGED,
        FAMILY_MEMBER_LIMIT,
        FAMILY_MEMBER_HAS_ACTIVE_ORDER,
        BOOKING_CONSENT_NOT_ACCEPTED,
        BOOKING_CONSENT_WITHDRAWN,
        BOOKING_PROCESSING_RESTRICTED,
        REGISTRATION_CHECK_IN_NOT_SERVICE_DAY,
        REGISTRATION_STATUS_NOT_ALLOWED,
        LAB_RESULT_NOT_ACCEPTED,
        CONSULTATION_UNPAID_LIMIT,
        ORDER_PAYMENT_IN_PROGRESS,
        ORDER_REFUND_AMOUNT_CHANGED,
        ORDER_SCHEDULE_STARTED,
        REFUND_SENT_TO_PROVIDER,
        PARTNER_OBLIGATION_REVERSAL_NEEDS_APPROVAL,
        PARTNER_OBLIGATION_REVERSAL_PENDING,
        PARTNER_OBLIGATION_REVERSAL_SELF_DECISION,
        PARTNER_OBLIGATION_REISSUE_NOT_ALLOWED,
        REFUND_CLAIM_NOT_AVAILABLE,
        REFUND_CLAIM_EXISTS,
        REFUND_CLAIM_ORDER_REFUNDED,
        REFUND_CLAIM_DECIDER_NOT_PERMITTED,
        CONSULTATION_ROOM_NOT_OPEN,
        CONSULTATION_SESSION_ENDED,
        PROFILE_CHANGE_CONSENT_WITHDRAWN,
        PROFILE_CHANGE_PROCESSING_RESTRICTED,
        CORPORATE_TAX_INVOICE_REF_ACTIVE,
        CORPORATE_ATTENDANCE_UNAVAILABLE,
        CORPORATE_ATTENDANCE_BEFORE_SERVICE_DAY,
        CORPORATE_RESULT_SUMMARY_UNAVAILABLE,
        CORPORATE_RESULT_SUMMARY_BEFORE_SERVICE_DAY,
        SERVICE_CODE_TAKEN,
        PRICE_CHANGED_CONCURRENTLY,
        SERVICE_TYPE_IN_USE,
        PARTNER_DATA_CHANGED,
        COMPLAINT_REOPEN_WINDOW_ELAPSED,
        COMPLAINT_FORWARDING_DISABLED,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_validation() {
        for good in ["0000", "1001", "9999"] {
            assert!(is_valid_shape(good), "{good:?}");
        }
        for bad in [
            "", "000", "00000", "00a0", " 000", "000\n", "-001", "٠٠00", "4040001",
        ] {
            assert!(!is_valid_shape(bad), "{bad:?}");
        }
    }

    #[test]
    #[should_panic(expected = "rc harus 4 digit")]
    fn seven_digit_codes_are_rejected() {
        let _ = ResponseCode::new("4040001", StatusCode::NOT_FOUND, "x");
    }

    #[test]
    #[should_panic(expected = "0000 hanya")]
    fn success_rc_with_error_status_is_rejected() {
        let _ = ResponseCode::new("0000", StatusCode::NOT_FOUND, "x");
    }

    #[test]
    #[should_panic(expected = "0000 hanya")]
    fn error_rc_with_success_status_is_rejected() {
        let _ = ResponseCode::new("3001", StatusCode::OK, "x");
    }

    #[test]
    #[should_panic(expected = "status HTTP")]
    fn redirect_status_is_rejected() {
        let _ = ResponseCode::new("3001", StatusCode::FOUND, "x");
    }

    #[test]
    fn parts_and_status() {
        let c = codes::UPSTREAM_TIMEOUT;
        assert_eq!(c.as_str(), "4001");
        assert_eq!(c.http_status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(c.message(), "Layanan pihak ketiga melewati batas waktu");
        assert!(!c.is_success());
        assert!(codes::CREATED.is_success());
        assert_eq!(codes::CREATED.http_status(), StatusCode::CREATED);
    }

    #[test]
    fn codes_are_unique_and_success_shares_one_rc_and_message() {
        let all: Vec<_> = codes::ALL.iter().chain(&codes::MODULE).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(is_valid_shape(a.as_str()), "{}", a.as_str());
            assert_eq!(a.as_str() == "0000", a.http_status().is_success());
            if a.is_success() {
                assert_eq!(a.message(), codes::OK.message());
            }
            for b in all.iter().skip(i + 1) {
                assert!(a.as_str() != b.as_str() || a.is_success(), "{}", a.as_str());
            }
        }
    }

    #[test]
    fn serializes_as_string() {
        let s = serde_json::to_string(&codes::OK).unwrap();
        assert_eq!(s, "\"0000\"");
    }
}
