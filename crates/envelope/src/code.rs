//! Tipe `ResponseCode`: string 7 digit `HHHMMCC` (ADR-023 butir 1, registry §1).

use http::StatusCode;
use serde::{Serialize, Serializer};

/// Kode respons terdaftar beserta deskripsinya. Deskripsi sama untuk setiap kemunculan kode
/// (registry §1), sehingga keduanya disimpan bersama. `HHH` adalah kode HTTP yang dikirim di
/// header; konsistensinya dijamin karena status HTTP diturunkan dari kode ini.
///
/// Konstruksi hanya lewat [`ResponseCode::new`] (konstanta, divalidasi saat compile). Kode
/// baru wajib ditambahkan ke `docs/05-response-codes.md` pada commit yang sama; test
/// `tests/registry.rs` memeriksanya.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResponseCode {
    code: &'static str,
    description: &'static str,
    rc: &'static str,
}

/// Benar bila `s` terdiri dari tepat 7 digit ASCII dan digit pertamanya 2 sampai 5
/// (kategori HTTP 2xx sampai 5xx).
pub(crate) const fn is_valid_shape(s: &str) -> bool {
    let mut rest = s.as_bytes();
    let mut count = 0;
    while let [b, tail @ ..] = rest {
        if !b.is_ascii_digit() || (count == 0 && (*b < b'2' || *b > b'5')) {
            return false;
        }
        count += 1;
        rest = tail;
    }
    count == 7
}

/// Benar bila `s` tepat 4 digit ASCII (`^[0-9]{4}$`, ADR-034).
pub(crate) const fn is_rc_shape(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [b'0'..=b'9', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
    )
}

impl ResponseCode {
    /// Membuat kode dari literal. Bentuk salah menggagalkan compile bila dipakai di `const`.
    pub const fn new(code: &'static str, description: &'static str) -> Self {
        // Invarian yang terbukti saat compile bila dipakai di const/static (coding-standards §3.4).
        assert!(
            is_valid_shape(code),
            "response_code harus 7 digit, HTTP 2xx-5xx"
        );
        assert!(!description.is_empty(), "deskripsi tidak boleh kosong");
        Self {
            code,
            description,
            rc: "",
        }
    }

    /// Menetapkan `metadata.rc` (ADR-034 butir 8): tepat 4 digit. Bentuk salah menggagalkan compile di `const`.
    pub const fn with_rc(self, rc: &'static str) -> Self {
        assert!(is_rc_shape(rc), "rc harus 4 digit");
        Self { rc, ..self }
    }

    /// `metadata.rc` 4 digit (ADR-034); kosong untuk konstanta yang belum dipindahkan ke [`codes`].
    pub const fn rc(&self) -> &'static str {
        self.rc
    }

    /// Kode 7 digit sebagai teks.
    pub const fn as_str(&self) -> &'static str {
        self.code
    }

    /// Deskripsi Bahasa Indonesia (`response_description`).
    pub const fn description(&self) -> &'static str {
        self.description
    }

    /// Kode HTTP dari tiga digit pertama.
    pub fn http_status(&self) -> StatusCode {
        let b = self.code.as_bytes();
        let digit = |i: usize| u16::from(b.get(i).copied().unwrap_or(b'0').wrapping_sub(b'0'));
        let n = digit(0) * 100 + digit(1) * 10 + digit(2);
        StatusCode::from_u16(n).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// Kode modul 2 digit (`MM`).
    pub fn module(&self) -> &'static str {
        self.code.get(3..5).unwrap_or_default()
    }

    /// Kode kasus 2 digit (`CC`).
    pub fn case(&self) -> &'static str {
        self.code.get(5..7).unwrap_or_default()
    }

    /// Benar bila kode ini sukses (HTTP 2xx).
    pub fn is_success(&self) -> bool {
        self.http_status().is_success()
    }
}

impl Serialize for ResponseCode {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code)
    }
}

/// Seluruh kode respons, didefinisikan satu kali di sini (ADR-034 butir 8). Kode umum registry §3, kode modul §6.
pub mod codes {
    use super::ResponseCode;

    pub const OK: ResponseCode = ResponseCode::new("2000000", "Berhasil").with_rc("0000");
    pub const CREATED: ResponseCode =
        ResponseCode::new("2010000", "Berhasil dibuat").with_rc("0000");
    pub const ACCEPTED: ResponseCode =
        ResponseCode::new("2020000", "Diterima untuk diproses").with_rc("0000");
    pub const BAD_REQUEST: ResponseCode =
        ResponseCode::new("4000001", "Permintaan tidak dapat dibaca").with_rc("1003");
    pub const UNAUTHENTICATED: ResponseCode =
        ResponseCode::new("4010001", "Belum login atau sesi berakhir").with_rc("2001");
    pub const ACCOUNT_INACTIVE: ResponseCode =
        ResponseCode::new("4010002", "Akun nonaktif").with_rc("2004");
    pub const FORBIDDEN: ResponseCode =
        ResponseCode::new("4030001", "Tidak diizinkan").with_rc("2003");
    pub const NOT_FOUND: ResponseCode =
        ResponseCode::new("4040001", "Data tidak ditemukan").with_rc("3001");
    pub const STATUS_CONFLICT: ResponseCode =
        ResponseCode::new("4090001", "Konflik status").with_rc("3005");
    pub const IDEMPOTENCY_KEY_REUSED: ResponseCode = ResponseCode::new(
        "4090002",
        "Kunci idempotensi sudah dipakai dengan isi berbeda",
    )
    .with_rc("3006");
    pub const PAYLOAD_TOO_LARGE: ResponseCode =
        ResponseCode::new("4130001", "Berkas terlalu besar").with_rc("1005");
    pub const UNSUPPORTED_MEDIA_TYPE: ResponseCode =
        ResponseCode::new("4150001", "Jenis berkas tidak didukung").with_rc("1004");
    pub const INVALID: ResponseCode =
        ResponseCode::new("4220001", "Data tidak valid").with_rc("1001");
    pub const RATE_LIMITED: ResponseCode =
        ResponseCode::new("4290001", "Terlalu banyak permintaan").with_rc("1006");
    pub const INTERNAL: ResponseCode =
        ResponseCode::new("5000001", "Terjadi kesalahan pada sistem").with_rc("9001");
    pub const UPSTREAM_BAD_GATEWAY: ResponseCode = ResponseCode::new(
        "5020001",
        "Layanan pihak ketiga tidak merespons dengan benar",
    )
    .with_rc("4002");
    pub const UNAVAILABLE: ResponseCode =
        ResponseCode::new("5030001", "Layanan sedang tidak tersedia").with_rc("9003");
    pub const UPSTREAM_TIMEOUT: ResponseCode =
        ResponseCode::new("5040001", "Layanan pihak ketiga melewati batas waktu").with_rc("4001");

    // Kode modul (registry §6).
    /// CSRF/Origin ditolak; dipancarkan BFF, bukan API Rust.
    pub const CSRF_REJECTED: ResponseCode =
        ResponseCode::new("4030101", "Permintaan tidak dapat diverifikasi").with_rc("2005");
    /// Dihentikan (KEPUTUSAN-577); nomor tidak dipakai ulang.
    pub const SERVICE_MASTER_FORBIDDEN: ResponseCode = ResponseCode::new(
        "4030501",
        "Akun ini belum diizinkan mengelola master jenis layanan",
    )
    .with_rc("2006");
    pub const SELF_ACTION_REJECTED: ResponseCode =
        ResponseCode::new("4090101", "Aksi atas akun sendiri tidak diizinkan").with_rc("3101");
    pub const LAST_SUPER_ADMIN: ResponseCode =
        ResponseCode::new("4090102", "Super Admin aktif terakhir tidak dapat dicabut")
            .with_rc("3102");
    pub const LAST_AUDITOR: ResponseCode =
        ResponseCode::new("4090103", "Auditor aktif terakhir tidak dapat dicabut").with_rc("3103");
    pub const CONSENT_OUTDATED: ResponseCode =
        ResponseCode::new("4090104", "Versi teks persetujuan sudah berganti").with_rc("3104");
    pub const LAST_ACTIVE_CORPORATE_HR: ResponseCode = ResponseCode::new(
        "4090105",
        "HR aktif terakhir perusahaan tidak dapat dinonaktifkan",
    )
    .with_rc("3105");
    pub const REGISTRATION_CONSENT_OUTDATED: ResponseCode = ResponseCode::new(
        "4090106",
        "Teks persetujuan telah berubah. Muat ulang teks persetujuan lalu setujui kembali",
    )
    .with_rc("3106");
    pub const NIB_ALREADY_REGISTERED: ResponseCode = ResponseCode::new("4090110", "NIB sudah terdaftar. Hubungi Layanan Pelanggan bila perusahaan ini belum pernah didaftarkan").with_rc("3110");
    pub const HR_EMAIL_ALREADY_REGISTERED: ResponseCode = ResponseCode::new(
        "4090111",
        "Email HR sudah dipakai akun lain di realm korporat",
    )
    .with_rc("3111");
    pub const DOCUMENTS_NOT_MANAGEABLE: ResponseCode = ResponseCode::new(
        "4090112",
        "Dokumen perusahaan hanya dapat dikelola saat perusahaan menunggu verifikasi atau ditolak",
    )
    .with_rc("3112");
    pub const DOCUMENTS_INCOMPLETE: ResponseCode = ResponseCode::new("4090113", "Dokumen perusahaan belum lengkap. NIB, NPWP, dan bukti kewenangan wajib ada sebelum disetujui").with_rc("3113");
    pub const DOCUMENTS_CHANGED: ResponseCode = ResponseCode::new("4090114", "Pengajuan perusahaan berubah sejak Anda membukanya. Muat ulang detail lalu putuskan kembali").with_rc("3114");
    pub const RESUBMISSION_DOCUMENTS_INCOMPLETE: ResponseCode = ResponseCode::new(
        "4090115",
        "Lengkapi dokumen NIB, NPWP, dan bukti kewenangan sebelum mengajukan ulang",
    )
    .with_rc("3115");
    pub const NIB_IN_USE_BY_ACTIVE: ResponseCode = ResponseCode::new(
        "4090116",
        "NIB sudah dipakai perusahaan Aktif lain. Pengajuan ini tidak dapat disetujui",
    )
    .with_rc("3116");
    pub const SUBMISSION_LOCKED: ResponseCode = ResponseCode::new(
        "4090201",
        "Foto KTP tidak dapat diganti sampai pengajuan diputuskan atau dibatalkan",
    )
    .with_rc("3201");
    pub const NIK_UNAVAILABLE: ResponseCode = ResponseCode::new(
        "4090202",
        "NIK ini tidak dapat dipakai untuk akun Anda. Hubungi Layanan Pelanggan bila ini NIK Anda.",
    )
    .with_rc("3202");
    pub const OWNER_NIK_TAKEN: ResponseCode = ResponseCode::new("4090203", "NIK sudah disetujui sebagai pemilik akun lain. Tolak pengajuan dengan alasan nik_unavailable.").with_rc("3203");
    pub const ALREADY_DECIDED: ResponseCode =
        ResponseCode::new("4090204", "Pengajuan sudah diputuskan").with_rc("3204");
    pub const SEPARATION_OF_DUTIES: ResponseCode = ResponseCode::new("4090205", "Pengajuan ini tidak dapat Anda putuskan (pemisahan tugas). Pengajuan diputuskan Verifikator lain.").with_rc("3205");
    pub const PROFILE_NOT_CONFIRMED: ResponseCode = ResponseCode::new(
        "4090206",
        "Konfirmasi data diri Anda terlebih dahulu sebelum melanjutkan",
    )
    .with_rc("3206");
    pub const SERVICE_CODE_TAKEN: ResponseCode =
        ResponseCode::new("4090501", "Kode jenis layanan sudah dipakai").with_rc("3501");
    pub const PRICE_CHANGED_CONCURRENTLY: ResponseCode = ResponseCode::new(
        "4090502",
        "Harga rekanan untuk layanan ini baru saja berubah. Muat ulang lalu ulangi",
    )
    .with_rc("3502");
    pub const SERVICE_TYPE_IN_USE: ResponseCode = ResponseCode::new(
        "4090503",
        "Jenis layanan masih dipilih rekanan. Cabut pilihan layanan di rekanan lebih dulu",
    )
    .with_rc("3503");
    pub const COMPLAINT_REOPEN_WINDOW_ELAPSED: ResponseCode = ResponseCode::new(
        "4091101",
        "Tiket sudah selesai lebih dari 7 hari dan tidak dapat dibuka kembali. Ajukan tiket baru",
    )
    .with_rc("3701");
    pub const COMPLAINT_FORWARDING_DISABLED: ResponseCode =
        ResponseCode::new("4031101", "Penerusan tiket ke rekanan belum diaktifkan").with_rc("3702");

    /// Semua kode umum; test registry mencocokkannya dengan §3 dokumen (dua arah).
    pub const ALL: [ResponseCode; 18] = [
        OK,
        CREATED,
        ACCEPTED,
        BAD_REQUEST,
        UNAUTHENTICATED,
        ACCOUNT_INACTIVE,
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

    /// Semua kode modul; test registry mencocokkannya dengan §6 dokumen (dua arah).
    pub const MODULE: [ResponseCode; 26] = [
        CSRF_REJECTED,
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
        SUBMISSION_LOCKED,
        NIK_UNAVAILABLE,
        OWNER_NIK_TAKEN,
        ALREADY_DECIDED,
        SEPARATION_OF_DUTIES,
        PROFILE_NOT_CONFIRMED,
        SERVICE_CODE_TAKEN,
        PRICE_CHANGED_CONCURRENTLY,
        SERVICE_TYPE_IN_USE,
        COMPLAINT_REOPEN_WINDOW_ELAPSED,
        COMPLAINT_FORWARDING_DISABLED,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_validation() {
        assert!(is_valid_shape("2000000"));
        assert!(is_valid_shape("5040001"));
        for bad in [
            "",
            "200000",
            "20000000",
            "1000000",
            "6000000",
            "2O00000",
            "200000a",
            " 2000000",
            "2000000\n",
            "４０４0001",
        ] {
            assert!(!is_valid_shape(bad), "{bad:?}");
        }
    }

    #[test]
    fn parts_and_status() {
        let c = codes::UPSTREAM_TIMEOUT;
        assert_eq!(c.as_str(), "5040001");
        assert_eq!(c.http_status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(c.module(), "00");
        assert_eq!(c.case(), "01");
        assert!(!c.is_success());
        assert!(codes::CREATED.is_success());
        assert_eq!(codes::CREATED.http_status(), StatusCode::CREATED);
    }

    #[test]
    fn all_codes_unique_and_consistent() {
        for (i, a) in codes::ALL.iter().enumerate() {
            assert!(is_valid_shape(a.as_str()));
            assert_eq!(a.module(), "00");
            for b in codes::ALL.iter().skip(i + 1) {
                assert_ne!(a.as_str(), b.as_str());
            }
        }
    }

    #[test]
    fn every_code_has_a_unique_four_digit_rc() {
        let all: Vec<_> = codes::ALL.iter().chain(&codes::MODULE).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(is_rc_shape(a.rc()), "{}", a.as_str());
            assert_eq!(a.rc() == "0000", a.is_success(), "{}", a.as_str());
            for b in all.iter().skip(i + 1) {
                assert!(a.rc() != b.rc() || a.is_success(), "{}", a.rc());
            }
        }
        for bad in ["", "000", "00000", "00a0", " 000", "٠٠00"] {
            assert!(!is_rc_shape(bad), "{bad:?}");
        }
    }

    #[test]
    fn serializes_as_string() {
        let s = serde_json::to_string(&codes::OK).unwrap();
        assert_eq!(s, "\"2000000\"");
    }
}
