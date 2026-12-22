//! Galat modul `profile` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md §3 dan §6 modul `02`). Kode khusus modul `02` didaftarkan bersama endpoint
//! pengajuan identitas (F1-T61, US-106), keputusan Verifikator (F1-T62, US-201), anggota keluarga
//! (US-108/US-109: `3216`-`3219`), dan gerbang status pemrosesan untuk perubahan data (TD-708: `3228`-`3229`);
//! arti lain memakai kode umum modul `00`.

use crate::modules::platform::api::FileError;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case profil dan verifikasi identitas.
#[derive(Debug)]
pub enum ProfileError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400, F1-T61).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415, F1-T61).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`, KEPUTUSAN-789).
    PayloadTooLarge,
    /// Penerima layanan atau pengajuan tidak ada **atau** tidak boleh diakses (404, KU-03).
    NotFound,
    /// Masukan tidak valid (422), misalnya NIK bukan 16 digit (US-106 AC2).
    Validation(Vec<FieldError>),
    /// Pengajuan masih menunggu verifikasi: foto tidak dapat diganti sampai diputuskan atau dibatalkan
    /// (US-106 AC5).
    SubmissionLocked,
    /// NIK tidak dapat dipakai (pesan umum US-106 AC4: registri pemilik akun bentrok atau batas berlapis
    /// tercapai). Isi respons sama untuk semua sebab.
    NikUnavailable,
    /// NIK sama dengan NIK penerima layanan lain di akun yang sama (US-108 AC4-AC5).
    DuplicateNikInAccount,
    /// Ubah tanggal lahir anggota keluarga yang memindahkannya antara alur dewasa (KTP + pernyataan) dan anak
    /// (Kartu Keluarga + persetujuan orang tua/wali) (US-108 AC6, AB-04): persetujuan yang tersimpan tidak lagi
    /// sesuai, jadi ditolak tanpa efek.
    FamilyAgeGroupChanged,
    /// Jumlah anggota keluarga aktif sudah mencapai batas teknis (`family_rules::MAX_FAMILY_MEMBERS`).
    FamilyMemberLimit,
    /// Anggota keluarga masih punya pesanan terjadwal yang sudah dibayar dan belum selesai (US-109 AC2): penghapusan
    /// ditolak tanpa efek sampai pesanan selesai atau dibatalkan.
    FamilyMemberHasActiveOrder,
    /// Versi teks persetujuan yang dikirim bukan versi berlaku, atau butirnya bukan milik versi itu (US-108 AC1-AC2
    /// bersama US-104 AC3): klien memuat ulang teks.
    ConsentOutdated,
    /// Transisi status tidak sah atau kalah oleh transisi yang tersimpan lebih dulu (AB-36, US-106 AC5,
    /// US-201 AC5).
    TransitionConflict,
    /// Keputusan Verifikator atas pengajuan yang sudah diputuskan atau dibatalkan (US-201 AC5).
    AlreadyDecided,
    /// Persetujuan pemilik akun ditolak: NIK sudah disetujui sebagai pemilik akun lain (US-201 AC7).
    OwnerNikTaken,
    /// Pemisahan tugas Verifikator (US-201 AC8, KEPUTUSAN-294).
    SeparationOfDuties,
    /// Data diri pendaftaran belum dikonfirmasi pasien (US-101 AC1d, KEPUTUSAN-536): aksi yang bergantung pada
    /// data itu (pengajuan identitas, unggah foto KTP) ditolak tanpa efek.
    ProfileNotConfirmed,
    /// Akun berstatus "Persetujuan ditarik" (US-1601 AC2, TD-708): perubahan data diri, alamat, identitas, dan anggota
    /// keluarga ditolak tanpa efek sampai pasien memberi persetujuan kembali.
    ConsentWithdrawn,
    /// Akun berstatus "Pemrosesan dibatasi" (US-1603 AC6, efek sama dengan US-1601 AC2; TD-708): perubahan yang sama
    /// ditolak tanpa efek sampai Petugas PDP mencabut pembatasan.
    ProcessingRestricted,
    /// Proyeksi status menyimpang dari riwayat (ADR-008 butir 4); transaksi dibatalkan (500).
    ProjectionMismatch,
    /// Galat berkas dari modul `platform` (404/413/415/422/503).
    File(FileError),
    /// Kuota slot unggah foto KTP per akun terlampaui (429, review F1-T61 N3).
    RateLimited,
    /// PostgreSQL, Valkey, atau OpenBao tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::SubmissionLocked => f.write_str("pengajuan masih menunggu verifikasi"),
            Self::NikUnavailable => f.write_str("NIK tidak dapat dipakai"),
            Self::DuplicateNikInAccount => f.write_str("NIK sudah dipakai di akun yang sama"),
            Self::FamilyAgeGroupChanged => f.write_str("kelompok usia anggota keluarga berubah"),
            Self::FamilyMemberLimit => f.write_str("batas anggota keluarga tercapai"),
            Self::FamilyMemberHasActiveOrder => {
                f.write_str("anggota keluarga punya pesanan terjadwal terbayar")
            }
            Self::ConsentOutdated => f.write_str("versi teks persetujuan berganti"),
            Self::TransitionConflict => f.write_str("konflik status"),
            Self::AlreadyDecided => f.write_str("pengajuan sudah diputuskan"),
            Self::OwnerNikTaken => f.write_str("NIK sudah dipegang pemilik akun lain"),
            Self::SeparationOfDuties => f.write_str("pemisahan tugas Verifikator"),
            Self::ProfileNotConfirmed => f.write_str("data diri belum dikonfirmasi"),
            Self::ConsentWithdrawn => f.write_str("persetujuan pemrosesan data ditarik"),
            Self::ProcessingRestricted => f.write_str("pemrosesan data dibatasi"),
            Self::ProjectionMismatch => f.write_str("proyeksi status menyimpang"),
            Self::File(e) => write!(f, "berkas: {e}"),
            Self::RateLimited => f.write_str("terlalu banyak permintaan"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ProfileError {}

impl ApiError for ProfileError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::SubmissionLocked => codes::SUBMISSION_LOCKED,
            Self::NikUnavailable => codes::NIK_UNAVAILABLE,
            Self::DuplicateNikInAccount => codes::NIK_ALREADY_IN_ACCOUNT,
            Self::FamilyAgeGroupChanged => codes::FAMILY_AGE_GROUP_CHANGED,
            Self::FamilyMemberLimit => codes::FAMILY_MEMBER_LIMIT,
            Self::FamilyMemberHasActiveOrder => codes::FAMILY_MEMBER_HAS_ACTIVE_ORDER,
            Self::ConsentOutdated => codes::CONSENT_OUTDATED,
            Self::TransitionConflict => codes::STATUS_CONFLICT,
            Self::AlreadyDecided => codes::ALREADY_DECIDED,
            Self::OwnerNikTaken => codes::OWNER_NIK_TAKEN,
            Self::SeparationOfDuties => codes::SEPARATION_OF_DUTIES,
            Self::ProfileNotConfirmed => codes::PROFILE_NOT_CONFIRMED,
            Self::ConsentWithdrawn => codes::PROFILE_CHANGE_CONSENT_WITHDRAWN,
            Self::ProcessingRestricted => codes::PROFILE_CHANGE_PROCESSING_RESTRICTED,
            Self::ProjectionMismatch | Self::Internal(_) => codes::INTERNAL,
            Self::File(e) => e.response_code(),
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Database => codes::UNAVAILABLE,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            Self::File(e) => e.field_errors(),
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (ProfileError::BadRequest, "1003"),
            (ProfileError::UnsupportedMediaType, "1004"),
            (ProfileError::PayloadTooLarge, "1005"),
            (ProfileError::NotFound, "3001"),
            (ProfileError::Validation(vec![]), "1001"),
            (ProfileError::SubmissionLocked, "3201"),
            (ProfileError::NikUnavailable, "3202"),
            (ProfileError::DuplicateNikInAccount, "3216"),
            (ProfileError::FamilyAgeGroupChanged, "3217"),
            (ProfileError::FamilyMemberLimit, "3218"),
            (ProfileError::FamilyMemberHasActiveOrder, "3219"),
            (ProfileError::ConsentOutdated, "3104"),
            (ProfileError::TransitionConflict, "3005"),
            (ProfileError::OwnerNikTaken, "3203"),
            (ProfileError::AlreadyDecided, "3204"),
            (ProfileError::SeparationOfDuties, "3205"),
            (ProfileError::ProfileNotConfirmed, "3206"),
            (ProfileError::ConsentWithdrawn, "3228"),
            (ProfileError::ProcessingRestricted, "3229"),
            (ProfileError::ProjectionMismatch, "9001"),
            (ProfileError::File(FileError::TooLarge), "1005"),
            (ProfileError::File(FileError::UnsupportedType), "1004"),
            (ProfileError::RateLimited, "1006"),
            (ProfileError::Database, "9003"),
            (ProfileError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
