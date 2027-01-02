//! Aturan murni berkas unggahan (ADR-018, NFR-SEC-08, DD A19.5/A19.6), tanpa I/O.
//!
//! - Jenis berkas ditentukan dari isi (magic bytes), bukan ekstensi, nama berkas, atau `Content-Type` klien
//!   (ADR-018 butir 2, OWASP File Upload [SRC-50]); isi lalu wajib berhasil didekode sebagai jenis itu.
//! - Foto didekode lalu dikode ulang ke jenis yang sama, sehingga metadata (EXIF termasuk lokasi, XMP,
//!   IPTC, ICC, chunk teks PNG) dan data apa pun di luar gambar (misalnya muatan polyglot setelah penanda
//!   akhir) terbuang. Orientasi EXIF diterapkan ke piksel lebih dulu supaya foto tidak terputar.
//! - Batas ukuran foto 5 MiB = 5.242.880 byte untuk berkas seperti diunggah, sebelum dikode ulang
//!   (NFR-SEC-08, KEPUTUSAN-191).
//! - PDF (F1-T102): jenis dari magic bytes `%PDF-` di awal berkas; batas 10 MiB = 10.485.760 byte (NFR-SEC-08,
//!   PRD v1.3). Pemeriksaan konten aktif dilakukan `pdf.rs` (qpdf, KEPUTUSAN-86); PDF yang lolos disimpan
//!   apa adanya (tanpa CDR/render ulang, ADR-018 butir 6 jalur penolakan).

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// Batas ukuran foto JPG/PNG seperti diunggah (NFR-SEC-08: 5 MiB, KEPUTUSAN-191).
pub const MAX_PHOTO_BYTES: u64 = 5_242_880;

/// Batas ukuran dokumen PDF seperti diunggah (NFR-SEC-08, PRD v1.3: 10 MiB = 10.485.760 byte).
pub const MAX_PDF_BYTES: u64 = 10_485_760;

/// Batas lebar/tinggi gambar yang didekode (pelindung bom dekompresi). Usulan teknis F1-T29: cukup untuk
/// foto kamera ponsel 108 MP (±12.000 × 9.000 piksel).
pub(crate) const MAX_IMAGE_DIMENSION: u32 = 12_000;

/// Batas ukuran gambar hasil dekode (byte, lebar × tinggi × byte per piksel), diperiksa dari header sebelum
/// piksel didekode dan juga dipasang sebagai `max_alloc` dekoder. Usulan teknis TD-17 (menggantikan 512 MiB
/// F1-T29): 256 MiB masih memuat foto RGB 8-bit ±89 MP atau RGBA 8-bit ±67 MP.
pub(crate) const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;

/// Anggaran memori puncak satu validasi foto: hasil dekode ditambah satu salinan seukuran (putaran
/// orientasi `rotate90`/`rotate270` dan konversi warna `to_rgb8` membuat buffer baru) [SRC-560].
/// Isi berkas (≤ 5 MiB) dan hasil kode ulang kecil dibanding anggaran ini.
pub const PEAK_VALIDATION_MEMORY_BYTES: u64 = 2 * MAX_DECODED_BYTES;

/// Prefiks kunci objek unggahan mentah dari URL bertanda tangan (belum divalidasi, TD-17).
pub(crate) const INCOMING_PREFIX: &str = "incoming/";
/// Prefiks kunci objek berkas yang lolos validasi dan sudah dikode ulang (TD-17).
pub(crate) const FILES_PREFIX: &str = "files/";

/// Kualitas JPEG hasil kode ulang (1–100). Usulan teknis F1-T29.
pub(crate) const JPEG_REENCODE_QUALITY: u8 = 90;

/// Jenis berkas yang dikenal: foto (JPEG, PNG) dan dokumen PDF (F1-T102).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    /// JPEG.
    Jpeg,
    /// PNG.
    Png,
    /// PDF (hanya untuk tujuan yang mengizinkannya, [`UploadPurpose::allows`]).
    Pdf,
}

impl FileFormat {
    /// Nilai `mime_type` (`stored_file`, CHECK DD A19.6) dan `Content-Type` URL unggah.
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Pdf => "application/pdf",
        }
    }

    /// Mengurai tipe MIME yang dinyatakan klien saat meminta slot.
    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "image/jpeg" => Some(Self::Jpeg),
            "image/png" => Some(Self::Png),
            "application/pdf" => Some(Self::Pdf),
            _ => None,
        }
    }

    /// Batas ukuran berkas jenis ini seperti diunggah (NFR-SEC-08).
    pub const fn max_size_bytes(self) -> u64 {
        match self {
            Self::Jpeg | Self::Png => MAX_PHOTO_BYTES,
            Self::Pdf => MAX_PDF_BYTES,
        }
    }

    fn image_format(self) -> Option<ImageFormat> {
        match self {
            Self::Jpeg => Some(ImageFormat::Jpeg),
            Self::Png => Some(ImageFormat::Png),
            Self::Pdf => None,
        }
    }
}

/// Bucket logis (CHECK `ck_upload_slot_bucket` / `ck_stored_file_bucket`, DD A19.6). Nama bucket fisik per
/// lingkungan dibentuk dari konfigurasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalBucket {
    /// Dokumen identitas (foto KTP/KK).
    IdentityDocument,
    /// Berkas klinis.
    Clinical,
    /// Bukti klaim.
    ClaimEvidence,
    /// Dokumen izin.
    LicenseDocument,
    /// Export dan salinan data.
    Export,
    /// Konten CMS.
    PublicContent,
    /// Foto katalog rekanan.
    PublicCatalog,
}

impl LogicalBucket {
    /// Semua nilai, urut sesuai CHECK di migrasi.
    pub const ALL: [Self; 7] = [
        Self::IdentityDocument,
        Self::Clinical,
        Self::ClaimEvidence,
        Self::LicenseDocument,
        Self::Export,
        Self::PublicContent,
        Self::PublicCatalog,
    ];

    /// Nilai kolom `bucket`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IdentityDocument => "identity_document",
            Self::Clinical => "clinical",
            Self::ClaimEvidence => "claim_evidence",
            Self::LicenseDocument => "license_document",
            Self::Export => "export",
            Self::PublicContent => "public_content",
            Self::PublicCatalog => "public_catalog",
        }
    }

    /// Mengurai nilai kolom `bucket`.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == value)
    }
}

/// Tujuan unggahan: menentukan bucket, kategori, jenis, dan batas ukuran. F1-T29 foto KTP (US-106); F1-T93
/// gambar konten CMS (US-1802); F1-T104 dokumen perusahaan (US-1902).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadPurpose {
    /// Foto KTP pemilik akun dan anggota keluarga dewasa (US-106 AC3, US-108 AC1).
    KtpPhoto,
    /// Foto Kartu Keluarga untuk anggota keluarga anak (US-108 AC2, AB-03). Bucket dan batas sama dengan foto KTP
    /// (`identity_document`, JPG/PNG ≤ 5 MiB, ADR-018); kategori `kk_photo`. Slot unggah memakai endpoint foto
    /// identitas yang sama (bucket sama); tujuan ini dipakai saat pengajuan divalidasi.
    KkPhoto,
    /// Swafoto pemilik akun memegang KTP-nya (KEPUTUSAN-4007: wajib untuk akun yang terhubung ke perusahaan; gerbang
    /// rilis hasil lab peserta korporat, TD-2849). Bucket dan batas sama dengan foto KTP (`identity_document`, JPG/PNG
    /// ≤ 5 MiB, ADR-018), dikode ulang tanpa metadata; kategori `ktp_selfie`. Slot unggah memakai endpoint foto
    /// identitas yang sama (bucket sama); tujuan ini dipakai saat pengajuan divalidasi.
    KtpSelfie,
    /// Gambar konten CMS (US-1802, F1-T93): bucket `public_content` yang tetap privat; disajikan endpoint
    /// gambar publik backend hanya untuk konten yang sedang tayang (ADR-027 butir 5).
    ContentImage,
    /// Dokumen perusahaan: NIB, NPWP, dan bukti kewenangan pendaftar (A20 `corporate_client_document`,
    /// US-1901 AC1, US-1902 AC1). Bucket `license_document` mengikuti preseden dokumen izin usaha rekanan
    /// (DD A5.3 `partner_license_document`); usulan teknis F1-T104, belum ada keputusan bucket khusus dokumen
    /// perusahaan di ADR-018. F1-T102: satu-satunya tujuan yang menerima PDF (foto JPG/PNG ≤ 5 MiB atau PDF
    /// ≤ 10 MiB), dengan pemeriksaan konten aktif PDF ([`super::pdf`], ADR-018 butir 6).
    CorporateDocument,
    /// Bukti transfer mutasi bank yang dicatat Keuangan (US-1910 AC1, AC8). Bucket `claim_evidence` (bukti
    /// keuangan; sensitivitas setara bukti klaim, preseden lampiran pengaduan; KEPUTUSAN-1548), kategori
    /// `bank_transfer_proof`. Foto JPG/PNG atau PDF seperti dokumen perusahaan, dengan pemeriksaan konten aktif PDF.
    BankTransferProof,
    /// Dokumen kepemilikan rekening settlement klinik (buku tabungan, surat keterangan bank) yang dimasukkan Keuangan
    /// (US-1923 AC1, DD A5.4 CR-057; berkas identitas/dokumen ADR-018). Bucket `license_document` seperti dokumen
    /// rekanan dan perusahaan, kategori `partner_bank_document`. Foto JPG/PNG atau PDF dengan pemeriksaan konten aktif.
    /// Jenis dokumen yang diterima klinik `[TIDAK DIKETAHUI]` sampai perjanjian klinik (PT-82).
    PartnerBankDocument,
    /// Dokumen izin usaha rekanan yang dilampirkan Verifikator saat pendaftaran rekanan (US-205 AC1, DD A5.3
    /// `partner_license_document`; ADR-018). Bucket `license_document`, kategori `partner_license_document`. Foto
    /// JPG/PNG atau PDF dengan pemeriksaan konten aktif. Jenis dokumen wajib per jenis rekanan `[TIDAK DIKETAHUI]`
    /// (L-02, L-03; US-205 AC4).
    PartnerLicenseDocument,
    /// Berkas dokumen izin tenaga kesehatan (STR, SIP) yang diunggah tenaga kesehatan sendiri setelah login pertama
    /// (US-202 AC1/AC2 bagian B2, DD A4.2 `health_worker_license.file_id`, KEPUTUSAN-1742; ADR-018 butir 1 "dokumen
    /// izin"). Bucket `license_document`, kategori `health_worker_license_document`. Foto JPG/PNG atau PDF dengan
    /// pemeriksaan konten aktif (TC-US-202-3). Daftar dokumen wajib final `[TIDAK DIKETAHUI]` (L-07).
    HealthWorkerLicenseDocument,
    /// Foto lampiran tiket keluhan yang diunggah pasien (US-1103 AC1, DD A16.5 `complaint_ticket_attachment`). Bucket
    /// `claim_evidence` (DD A16.5: "sensitivitas setara" bukti klaim), kategori `complaint_photo`, wadah retensi
    /// `complaint_ticket`. Hanya foto JPG/PNG (PRD US-1103 AC1 "lampiran foto"), dikode ulang tanpa metadata.
    ComplaintPhoto,
    /// Foto bukti klaim refund yang diunggah pasien saat atau sesudah pengajuan (US-807 AC1 "alasan dan bukti", DD A14.9
    /// `claim_evidence`; TD-2892). Bucket `claim_evidence` (ADR-018 butir 1 "foto bukti klaim"), kategori
    /// `claim_evidence_photo`, wadah retensi `claim` (foto ikut dimusnahkan bersama wadah, DD §0.7). Hanya foto JPG/PNG
    /// (PRD US-807 AC1 "foto"), dikode ulang tanpa metadata.
    ClaimEvidencePhoto,
    /// Salinan data pribadi buatan sistem (US-1604 AC1, DD A17.5 `data_export_package`): bucket `export`, kategori
    /// `data_export`. Tidak pernah diunggah klien (slot unggah ditolak, [`Self::allows`] selalu `false`); berkas ditulis
    /// lewat `api::upload_generated_file` dan dibuka pemiliknya lewat `api::issue_download_url`.
    DataExport,
    /// Berkas bukti pengerjaan permintaan hak subjek data yang diunggah Petugas PDP saat memutuskan (US-1603 AC7, DD
    /// A17.4 `data_subject_request_response.evidence_file_id`, "Bucket `export`"), kategori
    /// `data_subject_request_evidence`, wadah retensi `data_subject_request`. Foto JPG/PNG atau PDF dengan pemeriksaan
    /// konten aktif (seperti bukti lain yang diunggah admin).
    DataSubjectRequestEvidence,
    /// PDF hasil lab yang diunggah sistem lab rekanan lewat Partner Integration API (US-901 AC1; ADR-014 butir 2 "hasil
    /// lab ... PDF lewat URL unggah bertanda tangan"; DD A10.8 `lab_result_version.pdf_file_id`). Bucket `clinical`
    /// (ADR-018 butir 1 "dokumen klinis"), kategori `lab_result_pdf`, wadah retensi `lab_result`. Hanya PDF dengan
    /// pemeriksaan konten aktif (ADR-018 butir 6). Satu-satunya tujuan unggahan rekanan ([`Self::partner_upload`]):
    /// slot milik rekanan (`upload_slot.owner_partner_id`, DD A19.5), bukan milik akun.
    LabResultPdf,
    /// Gambar paket per jenis layanan yang diunggah Super Admin di Master jenis layanan (KEPUTUSAN-1471, TD-580; kolom
    /// `service_type.image_file_id`). Bucket `public_catalog` (ADR-018 butir 1: foto layanan katalog, tanpa data
    /// pribadi; bucket tetap privat, disajikan backend), kategori `service_type_image`. Hanya foto JPG/PNG, dikode ulang
    /// tanpa metadata.
    ServiceTypeImage,
}

impl UploadPurpose {
    /// Tujuan unggahan sistem rekanan (slot milik rekanan); tujuan lain milik akun. Jalur akun menolak tujuan rekanan
    /// dan sebaliknya.
    pub const fn partner_upload(self) -> bool {
        matches!(self, Self::LabResultPdf)
    }

    /// Bucket logis.
    pub const fn bucket(self) -> LogicalBucket {
        match self {
            Self::KtpPhoto | Self::KkPhoto | Self::KtpSelfie => LogicalBucket::IdentityDocument,
            Self::ContentImage => LogicalBucket::PublicContent,
            Self::CorporateDocument => LogicalBucket::LicenseDocument,
            Self::BankTransferProof => LogicalBucket::ClaimEvidence,
            Self::PartnerBankDocument => LogicalBucket::LicenseDocument,
            Self::PartnerLicenseDocument => LogicalBucket::LicenseDocument,
            Self::HealthWorkerLicenseDocument => LogicalBucket::LicenseDocument,
            Self::ComplaintPhoto | Self::ClaimEvidencePhoto => LogicalBucket::ClaimEvidence,
            Self::DataExport | Self::DataSubjectRequestEvidence => LogicalBucket::Export,
            Self::LabResultPdf => LogicalBucket::Clinical,
            Self::ServiceTypeImage => LogicalBucket::PublicCatalog,
        }
    }

    /// Nilai kolom `stored_file.category` (DD A19.6).
    pub const fn category(self) -> &'static str {
        match self {
            Self::KtpPhoto => "ktp_photo",
            Self::KkPhoto => "kk_photo",
            Self::KtpSelfie => "ktp_selfie",
            Self::ContentImage => "cms_image",
            Self::CorporateDocument => "corporate_document",
            Self::BankTransferProof => "bank_transfer_proof",
            Self::PartnerBankDocument => "partner_bank_document",
            Self::PartnerLicenseDocument => "partner_license_document",
            Self::HealthWorkerLicenseDocument => "health_worker_license_document",
            Self::ComplaintPhoto => "complaint_photo",
            Self::ClaimEvidencePhoto => "claim_evidence_photo",
            Self::DataExport => "data_export",
            Self::DataSubjectRequestEvidence => "data_subject_request_evidence",
            Self::LabResultPdf => "lab_result_pdf",
            Self::ServiceTypeImage => "service_type_image",
        }
    }

    /// Batas ukuran berkas jenis `format` seperti diunggah (foto 5 MiB, PDF 10 MiB, NFR-SEC-08).
    pub const fn max_size_for(self, format: FileFormat) -> u64 {
        format.max_size_bytes()
    }

    /// Apakah jenis berkas diizinkan untuk tujuan ini: foto untuk semua tujuan, PDF hanya untuk dokumen
    /// perusahaan (F1-T102).
    pub fn allows(self, format: FileFormat) -> bool {
        match self {
            Self::KtpPhoto
            | Self::KkPhoto
            | Self::KtpSelfie
            | Self::ContentImage
            | Self::ComplaintPhoto
            | Self::ClaimEvidencePhoto
            | Self::ServiceTypeImage => {
                matches!(format, FileFormat::Jpeg | FileFormat::Png)
            }
            Self::CorporateDocument
            | Self::BankTransferProof
            | Self::PartnerBankDocument
            | Self::PartnerLicenseDocument
            | Self::HealthWorkerLicenseDocument
            | Self::DataSubjectRequestEvidence => true,
            Self::LabResultPdf => matches!(format, FileFormat::Pdf),
            // Berkas buatan sistem: tidak ada jalur unggah klien.
            Self::DataExport => false,
        }
    }
}

/// Pemilik slot unggah: akun pengguna (`upload_slot.owner_account_id`) atau sistem rekanan
/// (`upload_slot.owner_partner_id`, DD A19.5). Dari konteks autentikasi, bukan isi permintaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotOwner {
    /// Akun pengguna.
    Account(foundation::Uuid),
    /// Rekanan (klien integrasi).
    Partner(foundation::Uuid),
}

impl SlotOwner {
    /// `(owner_account_id, owner_partner_id)`.
    pub(crate) const fn columns(self) -> (Option<foundation::Uuid>, Option<foundation::Uuid>) {
        match self {
            Self::Account(a) => (Some(a), None),
            Self::Partner(p) => (None, Some(p)),
        }
    }

    /// Tujuan `purpose` boleh dipakai pemilik jenis ini.
    pub(crate) const fn may_use(self, purpose: UploadPurpose) -> bool {
        match self {
            Self::Account(_) => !purpose.partner_upload(),
            Self::Partner(_) => purpose.partner_upload(),
        }
    }
}

/// Alasan penolakan isi (dipetakan ke `1005` / `1004`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContentRejection {
    /// Ukuran melebihi batas.
    TooLarge,
    /// Jenis menurut isi tidak diizinkan, tidak cocok dengan yang dinyatakan, atau isi tidak dapat didekode.
    UnsupportedType,
    /// PDF memuat konten aktif (JavaScript, OpenAction, Launch, EmbeddedFile, AcroForm/XFA, dst.), terenkripsi,
    /// atau tidak dapat diperiksa (ADR-018 butir 6, KEPUTUSAN-86). Dijawab seperti jenis tidak didukung.
    ActiveContent,
}

impl ContentRejection {
    /// Kode alasan untuk log (daftar tertutup, tanpa isi berkas).
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::UnsupportedType => "unsupported_type",
            Self::ActiveContent => "pdf_not_safe",
        }
    }
}

/// Foto yang sudah dikode ulang.
pub(crate) struct SanitizedPhoto {
    pub(crate) bytes: Vec<u8>,
    pub(crate) format: FileFormat,
}

/// Jenis berkas menurut magic bytes: JPEG `FF D8 FF`, PNG `89 50 4E 47 0D 0A 1A 0A` [SRC-555], PDF `%PDF-`
/// tepat di awal berkas (PDF dengan awalan sampah sebelum penanda ditolak: penampil yang menoleransinya
/// dapat mengurai berkas berbeda dari pemeriksa).
pub(crate) fn sniff_photo_format(bytes: &[u8]) -> Option<FileFormat> {
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(FileFormat::Jpeg)
    } else if bytes.starts_with(&PNG) {
        Some(FileFormat::Png)
    } else if bytes.starts_with(b"%PDF-") {
        Some(FileFormat::Pdf)
    } else {
        None
    }
}

/// Pemeriksaan awal PDF sebelum diserahkan ke pemeriksa: ukuran dan magic bytes. Isi tidak diubah.
pub(crate) fn precheck_pdf(bytes: &[u8], max_size_bytes: u64) -> Result<(), ContentRejection> {
    let len = u64::try_from(bytes.len()).map_err(|_| ContentRejection::TooLarge)?;
    if len > max_size_bytes {
        return Err(ContentRejection::TooLarge);
    }
    match sniff_photo_format(bytes) {
        Some(FileFormat::Pdf) => Ok(()),
        _ => Err(ContentRejection::UnsupportedType),
    }
}

fn decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits
}

/// Apakah ukuran hasil dekode (dari header) masih dalam [`MAX_DECODED_BYTES`].
pub(crate) fn decoded_size_allowed(total_bytes: u64) -> bool {
    total_bytes <= MAX_DECODED_BYTES
}

/// Memvalidasi dan mengode ulang foto. `declared` adalah jenis yang dinyatakan saat slot diminta (dan
/// ditandatangani di URL unggah); isi wajib berjenis sama.
pub(crate) fn sanitize_photo(
    bytes: &[u8],
    declared: FileFormat,
    max_size_bytes: u64,
) -> Result<SanitizedPhoto, ContentRejection> {
    let len = u64::try_from(bytes.len()).map_err(|_| ContentRejection::TooLarge)?;
    if len > max_size_bytes {
        return Err(ContentRejection::TooLarge);
    }
    match sniff_photo_format(bytes) {
        Some(f) if f == declared => {}
        _ => return Err(ContentRejection::UnsupportedType),
    }
    let Some(image_format) = declared.image_format() else {
        // PDF bukan foto: jalurnya `precheck_pdf` + pemeriksa PDF.
        return Err(ContentRejection::UnsupportedType);
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), image_format);
    reader.limits(decode_limits());
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| ContentRejection::UnsupportedType)?;
    // Anggaran memori (TD-17): ukuran hasil dekode dihitung dari header, sebelum piksel dialokasikan.
    if !decoded_size_allowed(decoder.total_bytes()) {
        return Err(ContentRejection::UnsupportedType);
    }
    // EXIF rusak tidak menggagalkan: orientasi dianggap normal (EXIF tetap dibuang).
    let orientation = decoder.orientation().ok();
    let mut image =
        DynamicImage::from_decoder(decoder).map_err(|_| ContentRejection::UnsupportedType)?;
    if let Some(o) = orientation {
        image.apply_orientation(o);
    }
    let mut out = Vec::new();
    let encoded = match declared {
        FileFormat::Jpeg => {
            // JPEG tanpa kanal alfa; warna dikonversi bila perlu (L8 tetap L8).
            let image = match image {
                DynamicImage::ImageLuma8(_) | DynamicImage::ImageRgb8(_) => image,
                other => DynamicImage::ImageRgb8(other.to_rgb8()),
            };
            image.write_with_encoder(JpegEncoder::new_with_quality(
                &mut out,
                JPEG_REENCODE_QUALITY,
            ))
        }
        FileFormat::Png => image.write_with_encoder(PngEncoder::new(&mut out)),
        FileFormat::Pdf => return Err(ContentRejection::UnsupportedType),
    };
    encoded.map_err(|_| ContentRejection::UnsupportedType)?;
    Ok(SanitizedPhoto {
        bytes: out,
        format: declared,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, y| Rgb([(x * 40) as u8, (y * 40) as u8, 128]));
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 90))
            .unwrap();
        out
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 40) as u8, (y * 40) as u8, 7, 200]));
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_with_encoder(PngEncoder::new(&mut out))
            .unwrap();
        out
    }

    #[test]
    fn sniffing_uses_magic_bytes_only() {
        assert_eq!(sniff_photo_format(&jpeg(2, 2)), Some(FileFormat::Jpeg));
        assert_eq!(sniff_photo_format(&png(2, 2)), Some(FileFormat::Png));
        assert_eq!(
            sniff_photo_format(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            None
        );
        assert_eq!(sniff_photo_format(b"GIF89a"), None);
        assert_eq!(sniff_photo_format(&[0xFF, 0xD8]), None);
        assert_eq!(sniff_photo_format(&[]), None);
    }

    #[test]
    fn valid_photos_are_reencoded_as_declared_type() {
        let out = sanitize_photo(&jpeg(4, 3), FileFormat::Jpeg, MAX_PHOTO_BYTES).unwrap();
        assert_eq!(sniff_photo_format(&out.bytes), Some(FileFormat::Jpeg));
        let out = sanitize_photo(&png(4, 3), FileFormat::Png, MAX_PHOTO_BYTES).unwrap();
        assert_eq!(sniff_photo_format(&out.bytes), Some(FileFormat::Png));
        assert_eq!(out.format, FileFormat::Png);
    }

    #[test]
    fn declared_type_mismatch_is_rejected() {
        assert!(matches!(
            sanitize_photo(&png(2, 2), FileFormat::Jpeg, MAX_PHOTO_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        assert!(matches!(
            sanitize_photo(&jpeg(2, 2), FileFormat::Png, MAX_PHOTO_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
    }

    #[test]
    fn magic_bytes_without_decodable_image_are_rejected() {
        let mut fake = vec![0xFF, 0xD8, 0xFF, 0xE0];
        fake.extend_from_slice(b"<html><script>alert(1)</script></html>");
        assert!(matches!(
            sanitize_photo(&fake, FileFormat::Jpeg, MAX_PHOTO_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        let mut fake = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        fake.extend_from_slice(b"<svg onload=alert(1)>");
        assert!(matches!(
            sanitize_photo(&fake, FileFormat::Png, MAX_PHOTO_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        // PNG terpotong (dekoder JPEG mode tidak ketat dapat mengisi sisa JPEG terpotong; hasilnya tetap
        // dikode ulang sebagai gambar baru).
        let full = png(64, 64);
        assert!(sanitize_photo(&full[..full.len() / 2], FileFormat::Png, MAX_PHOTO_BYTES).is_err());
    }

    #[test]
    fn size_limit_is_checked_before_decoding() {
        let img = jpeg(2, 2);
        let len = img.len() as u64;
        assert!(sanitize_photo(&img, FileFormat::Jpeg, len).is_ok());
        assert!(matches!(
            sanitize_photo(&img, FileFormat::Jpeg, len - 1),
            Err(ContentRejection::TooLarge)
        ));
    }

    #[test]
    fn oversized_dimensions_are_rejected() {
        // Header PNG mengklaim 20.000 × 1 piksel (di atas MAX_IMAGE_DIMENSION).
        let img = RgbImage::from_pixel(MAX_IMAGE_DIMENSION + 1, 1, Rgb([1, 2, 3]));
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_with_encoder(PngEncoder::new(&mut out))
            .unwrap();
        assert!(matches!(
            sanitize_photo(&out, FileFormat::Png, MAX_PHOTO_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
    }

    /// PNG berisi header saja: IHDR `w` × `h` RGBA 8-bit dan IDAT pendek (bukan zlib sah).
    fn png_header_only(w: u32, h: u32) -> Vec<u8> {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in kind.iter().chain(data) {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&(!crc).to_be_bytes());
        }
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &[0x78, 0x9C, 0x00]);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    // trace: TD-17 (anggaran memori dekoder: piksel × 2)
    #[test]
    fn decoded_size_budget_is_checked_from_header() {
        // 11.000 × 11.000 lolos batas dimensi tetapi RGBA 8-bit = 484 MB > 256 MiB: ditolak tanpa dekode.
        const { assert!(11_000 <= MAX_IMAGE_DIMENSION) };
        let header_only = png_header_only(11_000, 11_000);
        assert!(header_only.len() < 100);
        assert!(matches!(
            sanitize_photo(&header_only, FileFormat::Png, MAX_PHOTO_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        assert!(decoded_size_allowed(MAX_DECODED_BYTES));
        assert!(!decoded_size_allowed(MAX_DECODED_BYTES + 1));
        assert_eq!(PEAK_VALIDATION_MEMORY_BYTES, 2 * MAX_DECODED_BYTES);
    }

    #[test]
    fn purpose_and_bucket_values_match_schema() {
        assert_eq!(
            UploadPurpose::KtpPhoto.bucket().as_str(),
            "identity_document"
        );
        assert_eq!(UploadPurpose::KtpPhoto.category(), "ktp_photo");
        // trace: US-108 AC2 (foto KK anak): bucket identitas yang sama, kategori sendiri, hanya foto.
        assert_eq!(
            UploadPurpose::KkPhoto.bucket(),
            UploadPurpose::KtpPhoto.bucket()
        );
        assert_eq!(UploadPurpose::KkPhoto.category(), "kk_photo");
        assert!(UploadPurpose::KkPhoto.allows(FileFormat::Jpeg));
        assert!(!UploadPurpose::KkPhoto.allows(FileFormat::Pdf));
        // trace: KEPUTUSAN-4007 (swafoto memegang KTP): bucket identitas yang sama, kategori sendiri, hanya foto.
        assert_eq!(
            UploadPurpose::KtpSelfie.bucket(),
            UploadPurpose::KtpPhoto.bucket()
        );
        assert_eq!(UploadPurpose::KtpSelfie.category(), "ktp_selfie");
        assert!(UploadPurpose::KtpSelfie.allows(FileFormat::Png));
        assert!(!UploadPurpose::KtpSelfie.allows(FileFormat::Pdf));
        assert!(!UploadPurpose::KtpSelfie.partner_upload());
        assert_eq!(
            UploadPurpose::ContentImage.bucket(),
            LogicalBucket::PublicContent
        );
        assert_eq!(UploadPurpose::ContentImage.category(), "cms_image");
        assert_eq!(
            UploadPurpose::ContentImage.max_size_for(FileFormat::Jpeg),
            5_242_880
        );
        assert_eq!(
            UploadPurpose::KtpPhoto.max_size_for(FileFormat::Png),
            5_242_880
        );
        assert!(UploadPurpose::KtpPhoto.allows(FileFormat::Png));
        assert_eq!(
            UploadPurpose::CorporateDocument.bucket().as_str(),
            "license_document"
        );
        assert_eq!(
            UploadPurpose::CorporateDocument.category(),
            "corporate_document"
        );
        // trace: US-205 AC1 (dokumen izin usaha rekanan, ADR-018): bucket dokumen, kategori sendiri, PDF diterima.
        assert_eq!(
            UploadPurpose::PartnerLicenseDocument.bucket(),
            LogicalBucket::LicenseDocument
        );
        assert_eq!(
            UploadPurpose::PartnerLicenseDocument.category(),
            "partner_license_document"
        );
        assert!(UploadPurpose::PartnerLicenseDocument.allows(FileFormat::Pdf));
        assert!(UploadPurpose::PartnerLicenseDocument.allows(FileFormat::Jpeg));
        // trace: US-202 AC1 B2 (berkas STR/SIP tenaga kesehatan, ADR-018 "dokumen izin"), TC-US-202-3.
        assert_eq!(
            UploadPurpose::HealthWorkerLicenseDocument.bucket(),
            LogicalBucket::LicenseDocument
        );
        assert_eq!(
            UploadPurpose::HealthWorkerLicenseDocument.category(),
            "health_worker_license_document"
        );
        for f in [FileFormat::Jpeg, FileFormat::Png, FileFormat::Pdf] {
            assert!(UploadPurpose::HealthWorkerLicenseDocument.allows(f));
        }
        // trace: KEPUTUSAN-1471 (gambar paket per jenis layanan: bucket katalog publik, hanya foto, slot milik akun).
        assert_eq!(
            UploadPurpose::ServiceTypeImage.bucket(),
            LogicalBucket::PublicCatalog
        );
        assert_eq!(
            UploadPurpose::ServiceTypeImage.category(),
            "service_type_image"
        );
        assert!(UploadPurpose::ServiceTypeImage.allows(FileFormat::Jpeg));
        assert!(UploadPurpose::ServiceTypeImage.allows(FileFormat::Png));
        assert!(!UploadPurpose::ServiceTypeImage.allows(FileFormat::Pdf));
        assert!(!UploadPurpose::ServiceTypeImage.partner_upload());
        // trace: US-1103 AC1 (foto lampiran keluhan: bucket bukti klaim, kategori sendiri, hanya foto).
        assert_eq!(
            UploadPurpose::ComplaintPhoto.bucket(),
            LogicalBucket::ClaimEvidence
        );
        assert_eq!(UploadPurpose::ComplaintPhoto.category(), "complaint_photo");
        assert!(UploadPurpose::ComplaintPhoto.allows(FileFormat::Jpeg));
        assert!(UploadPurpose::ComplaintPhoto.allows(FileFormat::Png));
        assert!(!UploadPurpose::ComplaintPhoto.allows(FileFormat::Pdf));
        // trace: US-807 AC1, DD A14.9 (foto bukti klaim: bucket claim_evidence, hanya JPG/PNG)
        assert_eq!(
            UploadPurpose::ClaimEvidencePhoto.bucket(),
            LogicalBucket::ClaimEvidence
        );
        assert_eq!(
            UploadPurpose::ClaimEvidencePhoto.category(),
            "claim_evidence_photo"
        );
        assert!(UploadPurpose::ClaimEvidencePhoto.allows(FileFormat::Jpeg));
        assert!(UploadPurpose::ClaimEvidencePhoto.allows(FileFormat::Png));
        assert!(!UploadPurpose::ClaimEvidencePhoto.allows(FileFormat::Pdf));
        assert!(!UploadPurpose::ClaimEvidencePhoto.partner_upload());
        // trace: US-1603 AC7 (bukti pengerjaan hak subjek data: bucket export DD A17.4, kategori sendiri, foto atau PDF;
        // berbeda kategori dengan salinan data US-1604 sehingga endpoint unduh salinan tidak dapat membukanya).
        assert_eq!(
            UploadPurpose::DataSubjectRequestEvidence.bucket(),
            LogicalBucket::Export
        );
        assert_eq!(
            UploadPurpose::DataSubjectRequestEvidence.category(),
            "data_subject_request_evidence"
        );
        assert_ne!(
            UploadPurpose::DataSubjectRequestEvidence.category(),
            UploadPurpose::DataExport.category()
        );
        for f in [FileFormat::Jpeg, FileFormat::Png, FileFormat::Pdf] {
            assert!(UploadPurpose::DataSubjectRequestEvidence.allows(f));
        }
        for b in LogicalBucket::ALL {
            assert_eq!(LogicalBucket::parse(b.as_str()), Some(b));
        }
        assert_eq!(FileFormat::from_mime("image/svg+xml"), None);
        assert_eq!(FileFormat::from_mime("image/png"), Some(FileFormat::Png));
    }
    // trace: US-1901 AC2, NFR-SEC-08 (PDF ≤ 10 MiB, jenis dari magic bytes, hanya dokumen perusahaan)
    #[test]
    fn pdf_is_allowed_only_for_corporate_documents_with_its_own_limit() {
        assert_eq!(MAX_PDF_BYTES, 10_485_760);
        assert_eq!(FileFormat::Pdf.mime(), "application/pdf");
        assert_eq!(
            FileFormat::from_mime("application/pdf"),
            Some(FileFormat::Pdf)
        );
        assert_eq!(
            UploadPurpose::CorporateDocument.max_size_for(FileFormat::Pdf),
            10_485_760
        );
        assert_eq!(
            UploadPurpose::CorporateDocument.max_size_for(FileFormat::Jpeg),
            5_242_880
        );
        assert!(UploadPurpose::CorporateDocument.allows(FileFormat::Pdf));
        assert!(UploadPurpose::CorporateDocument.allows(FileFormat::Png));
        assert!(!UploadPurpose::KtpPhoto.allows(FileFormat::Pdf));
        assert!(!UploadPurpose::ContentImage.allows(FileFormat::Pdf));
        // trace: US-901 AC1 (PDF hasil lab dari rekanan: bucket klinis, hanya PDF, hanya slot rekanan; ADR-018 butir 1)
        assert_eq!(
            UploadPurpose::LabResultPdf.bucket(),
            LogicalBucket::Clinical
        );
        assert_eq!(UploadPurpose::LabResultPdf.category(), "lab_result_pdf");
        assert!(UploadPurpose::LabResultPdf.allows(FileFormat::Pdf));
        assert!(!UploadPurpose::LabResultPdf.allows(FileFormat::Jpeg));
        assert!(!UploadPurpose::LabResultPdf.allows(FileFormat::Png));
        let (a, p) = (
            foundation::Uuid::from_u128(1),
            foundation::Uuid::from_u128(2),
        );
        assert!(SlotOwner::Partner(p).may_use(UploadPurpose::LabResultPdf));
        assert!(!SlotOwner::Account(a).may_use(UploadPurpose::LabResultPdf));
        assert!(!SlotOwner::Partner(p).may_use(UploadPurpose::CorporateDocument));
        assert_eq!(SlotOwner::Partner(p).columns(), (None, Some(p)));
        assert_eq!(SlotOwner::Account(a).columns(), (Some(a), None));
    }

    #[test]
    fn pdf_precheck_requires_magic_at_offset_zero_and_size_limit() {
        let ok = b"%PDF-1.7\n%%EOF\n".to_vec();
        assert_eq!(sniff_photo_format(&ok), Some(FileFormat::Pdf));
        assert!(precheck_pdf(&ok, MAX_PDF_BYTES).is_ok());
        // Ekstensi .pdf tetapi isi bukan PDF.
        assert!(matches!(
            precheck_pdf(b"<html><script>alert(1)</script></html>", MAX_PDF_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        // Awalan sampah sebelum penanda ditolak.
        assert!(matches!(
            precheck_pdf(b"\n%PDF-1.7\n", MAX_PDF_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        // Magic JPEG tidak dianggap PDF.
        assert!(matches!(
            precheck_pdf(&jpeg(2, 2), MAX_PDF_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
        let len = ok.len() as u64;
        assert!(precheck_pdf(&ok, len).is_ok());
        assert!(matches!(
            precheck_pdf(&ok, len - 1),
            Err(ContentRejection::TooLarge)
        ));
        // PDF tidak pernah lewat jalur foto.
        assert!(matches!(
            sanitize_photo(&ok, FileFormat::Pdf, MAX_PDF_BYTES),
            Err(ContentRejection::UnsupportedType)
        ));
    }
}
