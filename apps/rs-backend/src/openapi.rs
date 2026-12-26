//! Pembangkitan spesifikasi OpenAPI 3.1 dengan utoipa (ADR-022, docs/05-stack.md §1.1 [SRC-168]).
//!
//! Spesifikasi dibangun dari anotasi `#[utoipa::path]` pada handler lewat `utoipa-axum`, yang juga
//! memasang rute di router axum dari anotasi yang sama; endpoint di kode dan di spesifikasi karena itu
//! tidak dapat berbeda. Berkas hasilnya di-commit di `openapi/` dan harus sama dengan hasil generate
//! (test `tests/openapi_sync.rs`, langkah `openapi-sinkron` di `scripts/verify.sh`).
//!
//! Berkas yang dihasilkan: `ops.json` (endpoint operasional tanpa audiens: kesehatan) dan `backoffice.json`
//! (F1-T92, `/backoffice/v1`), `pasien.json` (F1-T61, `/patient/v1`), `public.json` (F1-T94,
//! `/v1/public/content`), `korporat.json` (F1-T107, `/v1/corporate/`), `webhook.json` (CR-057 Paket 2, `/webhook/doku`),
//! `nakes.json` (US-202 B1, `/practitioner/v1`). Berkas audiens lain (`portal`, `partner-v1`,
//! `rme`; docs/05-stack.md §7) ditambahkan task yang memperkenalkan endpoint audiens itu.

use serde::Serialize;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};

/// Satu galat per isian (`errors[]`), sama dengan `envelope::FieldError`.
#[derive(Debug, Serialize, ToSchema)]
pub struct FieldErrorSchema {
    /// Path isian.
    #[schema(example = "email")]
    pub field: String,
    /// Kode galat isian, snake_case Inggris.
    #[schema(example = "invalid_format")]
    pub code: String,
    /// Pesan Bahasa Indonesia untuk pengguna.
    #[schema(example = "Format email tidak valid")]
    pub message: String,
}

/// Bentuk dokumentasi respons galat (ADR-034). Isi sebenarnya dibangun `envelope::ErrorBody`; test
/// `tests/openapi_schema_drift.rs` menjaga keduanya sama.
#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorEnvelope {
    pub metadata: ErrorMetadata,
    pub data: EmptyData,
}

/// `metadata` respons galat.
#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorMetadata {
    /// Kode respons 4 digit (docs/05-response-codes.md).
    #[schema(example = "3001", pattern = "^[0-9]{4}$")]
    pub rc: String,
    /// Pesan Bahasa Indonesia untuk kode itu.
    #[schema(example = "Data tidak ditemukan")]
    pub message: String,
    /// Galat per isian; hanya pada galat validasi.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldErrorSchema>,
}

/// Objek kosong: `data` pada respons galat.
#[derive(Debug, Serialize, ToSchema)]
pub struct EmptyData {}

/// `metadata` respons sukses.
#[derive(Debug, Serialize, ToSchema)]
pub struct SuccessMetadata {
    /// Selalu `0000` pada respons sukses; beda 200/201/202 hanya di status HTTP.
    #[schema(example = "0000", pattern = "^[0-9]{4}$")]
    pub rc: String,
    /// Pesan Bahasa Indonesia.
    #[schema(example = "Berhasil")]
    pub message: String,
}

/// Skema dokumentasi envelope sukses; satu-satunya tempat bentuknya ditulis (ADR-034). Isi sebenarnya dibangun
/// `envelope::Success`. Bentuk: `nama { data: T }`, `nama { data: T, created|accepted }`, `nama { items: T, NamaData }` (daftar),
/// `nama { page: T, NamaData }` (daftar berkursor). `NamaData` adalah skema objek `data`; bukan struct generik karena
/// utoipa menyalin skema butir ke dalamnya alih-alih merujuk `T`, sehingga `T` hilang dari klien hasil generate.
macro_rules! envelope_schema {
    ($(#[$m:meta])* $name:ident { data: $data:ty }) => {
        $crate::openapi::envelope_schema!(@body [$(#[$m])*] $name, $data);
    };
    ($(#[$m:meta])* $name:ident { data: $data:ty, created }) => {
        $crate::openapi::envelope_schema!(@body [$(#[$m])*] $name, $data);
    };
    ($(#[$m:meta])* $name:ident { data: $data:ty, accepted }) => {
        $crate::openapi::envelope_schema!(@body [$(#[$m])*] $name, $data);
    };
    ($(#[$m:meta])* $name:ident { items: $item:ty, $list:ident }) => {
        $crate::openapi::envelope_schema!(@body [$(#[$m])*] $name, $list);
        /// `data` daftar tanpa paginasi, sama dengan `envelope::ItemList`.
        #[derive(utoipa::ToSchema)]
        #[allow(dead_code)] // hanya untuk pembangkitan skema
        pub(super) struct $list {
            items: Vec<$item>,
        }
    };
    ($(#[$m:meta])* $name:ident { page: $item:ty, $list:ident }) => {
        $crate::openapi::envelope_schema!(@body [$(#[$m])*] $name, $list);
        /// `data` daftar berpaginasi kursor, sama dengan `envelope::ItemPage`.
        #[derive(utoipa::ToSchema)]
        #[allow(dead_code)] // hanya untuk pembangkitan skema
        pub(super) struct $list {
            items: Vec<$item>,
            /// Cursor halaman berikutnya; `null` bila tidak ada.
            #[schema(required)]
            next_cursor: Option<String>,
            /// Apakah masih ada data setelah halaman ini.
            has_more: bool,
        }
    };
    (@body [$(#[$m:meta])*] $name:ident, $data:ty) => {
        $(#[$m])*
        #[derive(utoipa::ToSchema)]
        #[allow(dead_code)] // hanya untuk pembangkitan skema
        pub(super) struct $name {
            metadata: $crate::openapi::SuccessMetadata,
            data: $data,
        }
    };
}
pub(crate) use envelope_schema;

/// Skema keamanan `bearer`: token akses Keycloak di header `Authorization` (diteruskan BFF backoffice,
/// ADR-011 butir 7; token tidak pernah sampai ke browser).
struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    }
}

/// Dasar spesifikasi operasional; path dan skema ditambahkan dari anotasi handler.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: API operasional",
        description = "Endpoint operasional tanpa autentikasi (kesehatan). Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags((name = "ops", description = "Operasional"))
)]
pub struct OpsApiDoc;

/// Dasar spesifikasi backoffice (admin Ruang Sehat, realm `admin`); path dari anotasi handler modul.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: API backoffice",
        description = "Endpoint backoffice admin Ruang Sehat (realm admin, sub-peran per endpoint, UP-18). Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags(
        (name = "cms", description = "Konten (CMS) aplikasi dan situs"),
        (name = "identity-verification", description = "Verifikasi identitas oleh Verifikator (US-201)"),
        (name = "corporate-verification", description = "Verifikasi perusahaan oleh Verifikator (US-1902)"),
        (name = "health-worker-verification", description = "Verifikasi tenaga kesehatan oleh Verifikator: dokumen izin, konfirmasi afiliasi klinik, setuju/tolak (US-203)"),
        (name = "corporate-access-recovery", description = "Pemulihan akses HR oleh Layanan Pelanggan dan Verifikator (ADR-032 butir 7.3)"),
        (name = "corporate-invoices", description = "Invoice B2B korporat: pembatalan dan invoice pengganti oleh Keuangan (US-1909 AC2, CR-047 Paket 5a)"),
        (name = "corporate-order-schedule", description = "Penetapan jadwal pesanan korporat setelah invoice lunas (US-1911) dan pencatatan kehadiran peserta dari laporan klinik (US-1912), serta perubahan jadwal oleh Layanan Pelanggan (KEPUTUSAN-1791)"),
        (name = "manual-settlement", description = "Catatan penyelesaian kasus khusus dan penutupan manual pesanan korporat oleh Keuangan, empat mata (US-1925)"),
        (name = "service-catalog", description = "Master jenis layanan, layanan dan harga rekanan saat onboarding (CR-047 C8, KEPUTUSAN-547)"),
        (name = "complaint", description = "Tiket keluhan oleh Layanan Pelanggan (US-1104)"),
        (name = "data-subject-request", description = "Permintaan hak subjek data UU PDP oleh Petugas PDP: antrean menurut batas waktu, detail, mulai proses, dan keputusan dengan tanggapan (US-1603)"),
        (name = "audit-log", description = "Halaman Audit Log, hanya baca, untuk Auditor dan Super Admin (US-1502)"),
        (name = "admin-accounts", description = "Kelola akun admin dan sub-peran, hanya Super Admin (US-208)"),
        (name = "session", description = "Profil sesi admin untuk menu sesuai sub-peran (TD-89) serta perangkat dan sesi aktif akun sendiri (US-110)"),
        (name = "staff-home", description = "Beranda staf: angka antrean kerja dan keputusan Anda 7 hari per sub-peran (CR-055)"),
        (name = "payment-fee", description = "Tarif biaya layanan pembayaran per metode untuk segmen korporat dan pasien, diatur Keuangan (US-1927, ADR-036 butir 5; TD-749(g), AB-12)"),
        (name = "payment-refund", description = "Refund pasien untuk Keuangan: antrean dana yang perlu dikembalikan secara manual (RF-12, RF-13, RF-14; TD-1205, KEPUTUSAN-2029), refund Gagal dan Perlu dicek, proses ulang, pencatatan transfer manual, dan kewajiban rekanan (TD-1942, US-808)"),
        (name = "payment-report", description = "Laporan transaksi pasien untuk Keuangan: daftar, ringkasan, dan ekspor CSV beraudit E-12 (US-811 AC1, AC3)"),
        (name = "business-parameter", description = "Parameter bisnis PB-01-PB-10 dan PB-15-PB-20 berlaku-mulai, diatur Super Admin (US-812)"),
        (name = "partner-integrations", description = "Pemantauan dan status integrasi per rekanan oleh Super Admin dan Verifikator (US-1405)")
    ),
    modifiers(&BearerAuth)
)]
pub struct BackofficeApiDoc;

/// Dasar spesifikasi aplikasi tenaga kesehatan (realm `nakes`, `/practitioner/v1`, KEPUTUSAN-120); path dari anotasi
/// handler modul. Kontrak antar-repo untuk repositori mobile (CR-019).
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: API aplikasi tenaga kesehatan",
        description = "Endpoint aplikasi mobile tenaga kesehatan (realm nakes). Pendaftaran mandiri dan daftar klinik penaung tanpa login (US-202). Endpoint lain wajib token akses klien publik `rs-nakes-mobile` realm `nakes` (Authorization Code + PKCE S256, audience `rs-health-worker-api`) sesudah password lalu kode WhatsApp atau kode pemulihan; token tanpa bukti faktor kedua di klaim `amr` (`pwd` + `wa_otp`/`rcode`) ditolak `401` `2001` seperti token tidak sah lain. Kontrak antar-repo untuk repositori mobile (CR-019). Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags(
        (name = "registration", description = "Pendaftaran tenaga kesehatan dan pilihan klinik penaung (US-202)"),
        (name = "verification", description = "Status verifikasi dan unggah berkas STR/SIP oleh tenaga kesehatan sendiri (US-202 AC2)"),
        (name = "notification", description = "Kotak notifikasi tenaga kesehatan di dalam aplikasi: daftar urut terbaru, belum dibaca, tandai dibaca (US-1003, TD-1003)")
    ),
    modifiers(&BearerAuth)
)]
pub struct PractitionerApiDoc;

/// Dasar spesifikasi aplikasi pasien (realm `pasien`, `/patient/v1`); path dari anotasi handler modul.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: API aplikasi pasien",
        description = "Endpoint aplikasi mobile pasien (realm pasien, akun berjenis pasien; relasi ke penerima layanan diperiksa per objek, KU-03). Kontrak antar-repo untuk repositori mobile (CR-019). Token akses: klien publik `rs-pasien-mobile` realm `pasien` lewat Authorization Code + PKCE S256 di browser sistem (password lalu kode WhatsApp atau kode pemulihan); token tanpa bukti faktor kedua di klaim `amr` (`pwd` + `wa_otp`/`rcode`) ditolak `401` `2001` seperti token tidak sah lain (TD-454). Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags(
        (name = "identity", description = "NIK dan foto KTP (US-106)"),
        (name = "profile", description = "Profil data diri dan alamat (US-105)"),
        (name = "consent", description = "Teks persetujuan pemrosesan data tanpa login (US-104)"),
        (name = "complaint", description = "Tiket keluhan pasien (US-1103)"),
        (name = "data-subject-request", description = "Permintaan hak subjek data UU PDP: ajukan setelah autentikasi ulang, daftar, dan tahap penanganan (US-1602)"),
        (name = "corporate-invitation", description = "Undangan peserta korporat: pratinjau, terima (penautan akun), tolak (US-1908)"),
        (name = "corporate-service", description = "Layanan korporat yang ditautkan peserta beserta jadwalnya (US-1911 AC3)"),
        (name = "session", description = "Perangkat dan sesi aktif: daftar sesi, akhiri satu sesi, akhiri semua sesi lain (US-110)"),
        (name = "notification", description = "Kotak notifikasi di dalam aplikasi: daftar urut terbaru, belum dibaca, tandai dibaca (US-1001 AC4, CR-007)"),
        (name = "partner-catalog", description = "Cari klinik dan lab rekanan yang aktif dan terintegrasi beserta layanannya (US-401)"),
        (name = "consultation", description = "Cari dan pilih tenaga kesehatan yang siap melayani: kartu dengan harga, durasi, dan slot terdekat, serta slot kosong (US-303)"),
        (name = "price-info", description = "Informasi biaya MCU dan pemeriksaan lab per rekanan tanpa login (US-601, US-602)"),
        (name = "clinic-lab-registration", description = "Pesan pendaftaran klinik atau lab: slot ditahan selama PB-07 dan pesanan menunggu pembayaran (US-402), detail dan riwayat (dasar US-403, US-406)"),
        (name = "consultation-booking", description = "Pesan sesi konsultasi online: slot ditahan sampai batas bayar dan pesanan menunggu pembayaran (US-304, ADR-038); detail pesanan tanpa isi keluhan"),
        (name = "payment", description = "Ringkasan pembayaran, bayar pesanan lewat payment gateway, dan bukti pembayaran; halaman bayar simulasi hanya di mode simulasi (US-801 AC1/AC5, US-802, US-804)"),
        (name = "lab-result", description = "Hasil lab milik akun dan anggota keluarganya: daftar beserta versi koreksi dan URL unduh PDF berumur pendek (US-902, US-901 AC3)")
    ),
    modifiers(&BearerAuth)
)]
pub struct PatientApiDoc;

/// Dasar spesifikasi konten publik tanpa login (situs, ADR-027 butir 2 dan 5).
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: API konten publik",
        description = "Konten situs yang sedang tayang tanpa login (ADR-012 butir 3, ADR-027 butir 5), dengan batas laju. Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags(
        (name = "public-content", description = "Konten situs yang sedang tayang"),
        (name = "corporate-registration", description = "Pendaftaran perusahaan mandiri oleh calon HR (US-1901)"),
        (name = "corporate-access-recovery", description = "Pemulihan akses HR yang kehilangan faktor kedua (ADR-032 butir 7.3)")
    )
)]
pub struct PublicApiDoc;

/// Dasar spesifikasi notifikasi payment gateway (`/webhook/<penyedia>`, KEPUTUSAN-120; ADR-033). Dipanggil server
/// penyedia, bukan aplikasi Ruang Sehat; keaslian dari tanda tangan HMAC, tanpa token.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: notifikasi payment gateway",
        description = "Endpoint notifikasi dari payment gateway tanpa token Keycloak (ADR-033, amandemen ADR-012 butir 3). Keaslian ditentukan tanda tangan HMAC penyedia; jawaban seragam tanpa data. Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags(
        (name = "payment-gateway-notifications", description = "Notifikasi pembayaran DOKU (HTTP Notification non-SNAP; CR-057 Paket 2, TD-126)")
    )
)]
pub struct WebhookApiDoc;

/// Dasar spesifikasi Partner Integration API v1 (`/partner/v1`, KEPUTUSAN-120; ADR-014). Dipanggil sistem rekanan
/// dengan token akses OAuth 2.0 client credentials dari realm Keycloak `integrasi`.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: Partner Integration API v1",
        description = "Kontrak integrasi sistem rekanan (klinik, lab, home visit, outlet) dengan Ruang Sehat (ADR-014). Autentikasi: token akses OAuth 2.0 client credentials dari realm Keycloak `integrasi` di header `Authorization: Bearer`; satu klien per rekanan, dan rekanan selalu ditentukan dari klien, tidak pernah dari isi pesan. Pesan yang mengubah data bisnis wajib membawa header `Idempotency-Key` (disimpan 7 hari; pengecualian: permintaan slot unggah berkas, yang jawabannya memuat URL bertanda tangan dan tidak disimpan, sehingga kiriman ulang menghasilkan slot baru): kiriman ulang dengan kunci dan isi yang sama mendapat jawaban yang sama tanpa efek kedua, kunci yang sama dengan isi berbeda dijawab 409 `3006`. Setiap pesan divalidasi utuh dan diterapkan dalam satu transaksi: satu isian salah menolak seluruh pesan (422 `1001`, `errors` per isian). Batas: badan 524.288 byte, batas laju per klien (429 `1006`). Waktu RFC 3339 dengan offset zona. Format respons: ADR-034. Pesan keluar (webhook dari Ruang Sehat ke endpoint terdaftar rekanan): badan `{event_id, message_type, occurred_at, data}` dengan header `idempotency-key` (= `event_id`), `x-rs-timestamp` (detik Unix), dan `x-rs-signature` (`v1=` + HMAC-SHA256 heksadesimal atas `<x-rs-timestamp>.<badan>` dengan rahasia per rekanan; tolak pesan lebih tua dari 5 menit dan `event_id` yang sudah diterima); dicoba ulang dengan jeda membesar sampai jawaban 2xx atau jadwal mulai. Isi `data` per jenis pesan didokumentasikan sebagai skema komponen: `order_paid` pendaftaran klinik/lab pasien = `PatientRegistrationPaidData`.",
        version = env!("CARGO_PKG_VERSION")
    ),
    components(schemas(
        crate::modules::ordering::api::PatientRegistrationPaidData,
        crate::modules::ordering::api::PatientRegistrationSchedule
    )),
    tags(
        (name = "partner-slots", description = "Slot dan kuota dari sistem rekanan: perubahan, snapshot per layanan, dan baca slot (US-1402)"),
        (name = "partner-corporate-orders", description = "Kehadiran peserta pesanan korporat dari klinik pelaksana (US-1917 AC4, US-1912)"),
        (name = "partner-registrations", description = "Status check-in dan selesai pendaftaran klinik/lab pasien dari sistem rekanan (US-404, US-1404)"),
        (name = "partner-lab-results", description = "Hasil lab berupa PDF dari sistem lab rekanan: slot unggah bertanda tangan lalu pesan hasil, koreksi sebagai versi baru (US-901)")
    ),
    modifiers(&BearerAuth)
)]
pub struct PartnerApiDoc;

/// Dasar spesifikasi API korporat (HR perusahaan, realm `korporat`, `/v1/corporate/`); path dari anotasi
/// handler modul. Dipanggil server BFF `web/korporat` (ADR-027 butir 3).
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ruang Sehat: API korporat",
        description = "Endpoint member area HR perusahaan (realm korporat, akun HR dengan keanggotaan aktif; data perusahaan lain dijawab 404, ADR-028 butir 1). Format respons: ADR-034.",
        version = env!("CARGO_PKG_VERSION")
    ),
    tags(
        (name = "corporate-hr", description = "Anggota HR perusahaan (US-1904)"),
        (name = "corporate-home", description = "Kerangka member area HR dan ringkasan Beranda (TD-500, KEPUTUSAN-1439)"),
        (name = "corporate-company-profile", description = "Profil perusahaan HR, hanya baca (CR-054)"),
        (name = "corporate-documents", description = "Dokumen NIB, NPWP, dan bukti kewenangan perusahaan (US-1901 AC2)"),
        (name = "corporate-catalog", description = "Katalog paket korporat (US-1905)"),
        (name = "corporate-orders", description = "Pesanan korporat: daftar dan detail (US-1906, CR-047 Paket 2)"),
        (name = "corporate-participants", description = "Peserta perusahaan: daftar, tambah, detail, ubah, hapus (US-1918, CR-051)"),
        (name = "corporate-participant-groups", description = "Grup peserta perusahaan: daftar, buat, ganti nama, hapus, anggota (US-1919, CR-051)"),
        (name = "corporate-invitations", description = "Undangan peserta pesanan: kirim ulang (US-1908)")
    ),
    modifiers(&BearerAuth)
)]
pub struct CorporateApiDoc;

/// Seluruh spesifikasi yang dihasilkan sebagai pasangan (nama berkas, isi JSON). Isi diakhiri satu
/// baris baru; urutan kunci deterministik (utoipa memakai BTreeMap tanpa fitur `preserve_order`).
/// `ops.json` selalu pertama (dipakai test `openapi_schema_drift`).
pub fn generate() -> Result<Vec<(&'static str, String)>, serde_json::Error> {
    let specs = [
        ("ops.json", crate::app::ops_router().into_openapi()),
        (
            "backoffice.json",
            crate::app::backoffice_router().into_openapi(),
        ),
        ("pasien.json", crate::app::patient_router().into_openapi()),
        (
            "nakes.json",
            crate::app::practitioner_router().into_openapi(),
        ),
        ("public.json", crate::app::public_router().into_openapi()),
        (
            "korporat.json",
            crate::app::corporate_router().into_openapi(),
        ),
        ("webhook.json", crate::app::webhook_router().into_openapi()),
        (
            "partner-v1.json",
            crate::app::partner_router().into_openapi(),
        ),
    ];
    let mut out = Vec::with_capacity(specs.len());
    for (name, mut spec) in specs {
        // utoipa mengisi lisensi kosong bawaan; lisensi proyek [TIDAK DIKETAHUI], jadi tidak diklaim.
        spec.info.license = None;
        let mut json = spec.to_pretty_json()?;
        json.push('\n');
        out.push((name, json));
    }
    Ok(out)
}
