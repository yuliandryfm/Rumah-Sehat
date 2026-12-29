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
        (name = "lab-result", description = "Hasil lab milik akun dan anggota keluarganya: daftar beserta versi koreksi dan URL unduh PDF berumur pendek (US-902, US-901 AC3)"),
        (name = "refund-claim", description = "Klaim refund pasien: penanda kelayakan per pesanan, ajukan dalam batas pengajuan PB-15, daftar dan detail beserta batas keputusan PB-05 (US-807)")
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
        description = "Kontrak integrasi sistem rekanan (klinik, lab, home visit, outlet) dengan Ruang Sehat (ADR-014). Autentikasi: token akses OAuth 2.0 client credentials dari realm Keycloak `integrasi` di header `Authorization: Bearer`; satu klien per rekanan, dan rekanan selalu ditentukan dari klien, tidak pernah dari isi pesan. Pesan yang mengubah data bisnis wajib membawa header `Idempotency-Key` (disimpan 7 hari; pengecualian: permintaan slot unggah berkas, yang jawabannya memuat URL bertanda tangan dan tidak disimpan, sehingga kiriman ulang menghasilkan slot baru): kiriman ulang dengan kunci dan isi yang sama mendapat jawaban yang sama tanpa efek kedua, kunci yang sama dengan isi berbeda dijawab 409 `3006`. Setiap pesan divalidasi utuh dan diterapkan dalam satu transaksi: satu isian salah menolak seluruh pesan (422 `1001`, `errors` per isian). Batas: badan 524.288 byte, batas laju per klien (429 `1006`). Waktu RFC 3339 dengan offset zona. Format respons: ADR-034. Pesan keluar dari Ruang Sehat ke endpoint webhook terdaftar rekanan (badan `PartnerWebhookEnvelope`, tanda tangan HMAC-SHA256, percobaan ulang) didokumentasikan per jenis pesan di bagian `webhooks`.",
        version = env!("CARGO_PKG_VERSION")
    ),
    components(schemas(
        crate::modules::integration_gateway::api::PartnerWebhookEnvelope,
        crate::modules::ordering::api::PatientRegistrationPaidData,
        crate::modules::ordering::api::PatientRegistrationSchedule,
        crate::modules::corporate::api::CorporateOrderPaidData,
        crate::modules::corporate::api::CorporateOrderScheduledData,
        crate::modules::corporate::api::CorporateOrderSchedule,
        crate::modules::corporate::api::CorporateOrderLocation,
        crate::modules::corporate::api::CorporateOrderParticipant,
        crate::modules::corporate::api::CorporateOrderCancelledData
    )),
    tags(
        (name = "partner-slots", description = "Slot dan kuota dari sistem rekanan: perubahan, snapshot per layanan, dan baca slot (US-1402)"),
        (name = "partner-corporate-orders", description = "Kehadiran peserta pesanan korporat dari klinik pelaksana (US-1917 AC4, US-1912)"),
        (name = "partner-registrations", description = "Status check-in dan selesai pendaftaran klinik/lab pasien dari sistem rekanan (US-404, US-1404)"),
        (name = "partner-lab-results", description = "Hasil lab berupa PDF dari sistem lab rekanan: slot unggah bertanda tangan lalu pesan hasil, koreksi sebagai versi baru (US-901)"),
        (name = "partner-webhooks", description = "Pesan keluar dari Ruang Sehat ke endpoint webhook terdaftar rekanan (ADR-014 butir 2-4; TD-1321)")
    ),
    modifiers(&BearerAuth, &PartnerWebhooks)
)]
pub struct PartnerApiDoc;

/// Satu webhook partner-v1: kunci di bagian `webhooks` = nilai `message_type`.
struct PartnerWebhook {
    message_type: &'static str,
    summary: &'static str,
    description: &'static str,
    /// Skema `data`: satu komponen, atau beberapa dengan pembeda `order_kind` (nilai, komponen).
    data: &'static [(&'static [&'static str], &'static str)],
}

/// Webhook partner-v1, satu per [`crate::modules::integration_gateway::api::OutboundMessageType`] (test
/// `every_outbound_message_type_is_documented_as_a_webhook`).
const PARTNER_WEBHOOKS: [PartnerWebhook; 4] = [
    PartnerWebhook {
        message_type: "order_paid",
        summary: "Pesanan terbayar",
        description: "Dikirim ke rekanan pelaksana saat pesanan lunas. Isi `data` menurut `order_kind`: pendaftaran klinik/lab pasien (`clinic_registration`/`lab_registration`, US-402 AC2) saat pesanan menjadi Terkonfirmasi, dicoba ulang sampai diterima atau sampai jadwal mulai; pesanan korporat (`corporate`, US-1911 AC4) saat invoice Lunas, dicoba ulang sampai diterima. Tanpa data pribadi.",
        data: &[
            (
                &["clinic_registration", "lab_registration"],
                "PatientRegistrationPaidData",
            ),
            (&["corporate"], "CorporateOrderPaidData"),
        ],
    },
    PartnerWebhook {
        message_type: "order_scheduled",
        summary: "Pesanan korporat terjadwal",
        description: "Dikirim ke klinik pelaksana saat pesanan korporat menjadi Terjadwal (US-1917 AC1): jadwal, lokasi, dan data peserta minimal. `participants[].participant_ref` adalah rujukan peserta untuk `POST /partner/v1/corporate-attendance` dan `POST /partner/v1/corporate-lab-results`. Memuat data pribadi (nama dan tanggal lahir peserta); himpunan data peserta minimal masih menunggu keputusan legal `[TIDAK DIKETAHUI]` (L-17). Dicoba ulang sampai diterima atau sampai jadwal mulai.",
        data: &[(&["corporate"], "CorporateOrderScheduledData")],
    },
    PartnerWebhook {
        message_type: "order_rescheduled",
        summary: "Jadwal pesanan korporat diubah",
        description: "Dikirim ke klinik pelaksana saat Layanan Pelanggan mengubah jadwal pesanan korporat Terjadwal (KEPUTUSAN-1791). Isi sama dengan `order_scheduled` untuk jadwal berlaku ditambah `schedule.revision` (naik per perubahan; pakai revisi terbesar bila pesan tiba tidak berurutan), sehingga satu pesan cukup walau pesan jadwal sebelumnya tidak sampai. Memuat data pribadi peserta seperti `order_scheduled`. Dicoba ulang sampai diterima atau sampai jadwal mulai.",
        data: &[(&["corporate"], "CorporateOrderScheduledData")],
    },
    PartnerWebhook {
        message_type: "order_cancelled",
        summary: "Pesanan korporat dihentikan",
        description: "Dikirim ke klinik pelaksana saat pesanan korporat Ditutup manual (US-1925 AC6, `reason_code` `closed_manually`): rekanan menghentikan pelaksanaan dan melepas slot. Hanya rujukan pesanan; tanpa nominal, alasan internal, atau data peserta. Dicoba ulang sampai diterima. Pembatalan pesanan pasien tidak mengirim pesan ini (pesanan pasien baru dikirim ke rekanan setelah lunas).",
        data: &[(&["corporate"], "CorporateOrderCancelledData")],
    },
];

/// Bagian `webhooks` OpenAPI 3.1 Partner Integration API v1 (TD-1321; ADR-014 butir 2-4): pesan keluar yang dikirim
/// pekerja outbox `integration_gateway` ke endpoint webhook terdaftar rekanan. Nama header, jendela tanda tangan, batas
/// waktu, dan jeda percobaan ulang di sini mengikuti konstanta modul itu.
struct PartnerWebhooks;

impl PartnerWebhooks {
    fn header(name: &str, description: &str) -> utoipa::openapi::path::Parameter {
        use utoipa::openapi::Required;
        use utoipa::openapi::path::{ParameterBuilder, ParameterIn};
        use utoipa::openapi::schema::{ObjectBuilder, Type};
        ParameterBuilder::new()
            .name(name)
            .parameter_in(ParameterIn::Header)
            .required(Required::True)
            .description(Some(description))
            .schema(Some(ObjectBuilder::new().schema_type(Type::String)))
            .build()
    }

    fn body(w: &PartnerWebhook) -> utoipa::openapi::schema::Schema {
        use utoipa::openapi::schema::{
            AllOfBuilder, Discriminator, ObjectBuilder, OneOfBuilder, Ref, Schema, Type,
        };
        let data: utoipa::openapi::RefOr<Schema> = match w.data {
            [(_, one)] => Ref::from_schema_name(*one).into(),
            many => {
                let mut one_of = OneOfBuilder::new();
                for (_, name) in many {
                    one_of = one_of.item(Ref::from_schema_name(*name));
                }
                let mapping = many.iter().flat_map(|(kinds, name)| {
                    kinds
                        .iter()
                        .map(move |k| (*k, format!("#/components/schemas/{name}")))
                });
                Schema::OneOf(
                    one_of
                        .discriminator(Some(Discriminator::with_mapping("order_kind", mapping)))
                        .build(),
                )
                .into()
            }
        };
        let specific = ObjectBuilder::new()
            .schema_type(Type::Object)
            .property(
                "message_type",
                ObjectBuilder::new()
                    .schema_type(Type::String)
                    .enum_values(Some([w.message_type])),
            )
            .property("data", data);
        Schema::AllOf(
            AllOfBuilder::new()
                .item(Ref::from_schema_name("PartnerWebhookEnvelope"))
                .item(specific)
                .build(),
        )
    }

    fn operation(w: &PartnerWebhook) -> utoipa::openapi::path::Operation {
        use crate::modules::integration_gateway::api::{
            HEADER_CORRELATION_ID, HEADER_IDEMPOTENCY_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP,
            SIGNATURE_MAX_AGE, WEBHOOK_TIMEOUT,
        };
        use utoipa::openapi::Required;
        use utoipa::openapi::content::ContentBuilder;
        use utoipa::openapi::path::OperationBuilder;
        use utoipa::openapi::request_body::RequestBodyBuilder;
        use utoipa::openapi::response::Response;
        let max_age = SIGNATURE_MAX_AGE.whole_minutes();
        OperationBuilder::new()
            .tag("partner-webhooks")
            .operation_id(Some(format!("partner_webhook_{}", w.message_type)))
            .summary(Some(w.summary))
            .description(Some(w.description))
            .parameter(Self::header(
                HEADER_IDEMPOTENCY_KEY,
                "Sama dengan `event_id`; sama di setiap percobaan ulang. Jangan memproses ulang nilai yang sudah diterima; jawaban selain 2xx membuat pesan dicoba ulang.",
            ))
            .parameter(Self::header(
                HEADER_TIMESTAMP,
                &format!("Waktu penandatanganan, detik Unix (dibuat ulang setiap percobaan). Tolak bila selisihnya dengan jam penerima lebih dari {max_age} menit."),
            ))
            .parameter(Self::header(
                HEADER_SIGNATURE,
                &format!("`v1=` + HMAC-SHA256 heksadesimal huruf kecil atas `<{HEADER_TIMESTAMP}>.<badan mentah>` dengan rahasia tanda tangan per rekanan. Bandingkan dengan perbandingan waktu-konstan; tolak bila tidak cocok."),
            ))
            .parameter(Self::header(
                HEADER_CORRELATION_ID,
                "ID korelasi untuk penelusuran dukungan; tidak bermakna bisnis.",
            ))
            .request_body(Some(
                RequestBodyBuilder::new()
                    .required(Some(Required::True))
                    .description(Some("`application/json`. Isi `data` disusun dari data terkini saat dikirim, jadi kiriman ulang dengan `event_id` yang sama dapat memuat data yang lebih baru (mis. peserta yang dihapus tidak ikut)."))
                    .content(
                        "application/json",
                        ContentBuilder::new().schema(Some(Self::body(w))).build(),
                    )
                    .build(),
            ))
            .response("2XX", Response::new("Pesan diterima; tidak dikirim lagi. Isi jawaban tidak dipakai."))
            .response(
                "default",
                Response::new(format!(
                    "Status lain (termasuk 3xx: pengalihan tidak diikuti), koneksi gagal, atau tanpa jawaban dalam {} detik = gagal: pesan dicoba ulang dengan `event_id` yang sama, jeda 1, 2, 4, ... menit maksimal 30 menit, sampai diterima atau batas pesan (lihat deskripsi webhook); setelah batas, pesan dihentikan.",
                    WEBHOOK_TIMEOUT.as_secs()
                )),
            )
            .build()
    }
}

impl Modify for PartnerWebhooks {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::path::{HttpMethod, PathItem, PathsBuilder};
        let mut webhooks = PathsBuilder::new();
        for w in &PARTNER_WEBHOOKS {
            webhooks = webhooks.path(
                w.message_type,
                PathItem::new(HttpMethod::Post, Self::operation(w)),
            );
        }
        openapi.webhooks = Some(webhooks.build());
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::integration_gateway::api::OutboundMessageType;
    use serde_json::Value;

    // trace: TD-1321 (setiap jenis pesan keluar punya entri `webhooks` dengan skema `data` yang terbit)
    #[test]
    fn every_outbound_message_type_is_documented_as_a_webhook() {
        // Varian baru tanpa entri di PARTNER_WEBHOOKS menggagalkan kompilasi di sini.
        let all = |t: OutboundMessageType| match t {
            OutboundMessageType::OrderPaid
            | OutboundMessageType::OrderCancelled
            | OutboundMessageType::OrderScheduled
            | OutboundMessageType::OrderRescheduled => t.as_str(),
        };
        let mut expected = [
            OutboundMessageType::OrderPaid,
            OutboundMessageType::OrderCancelled,
            OutboundMessageType::OrderScheduled,
            OutboundMessageType::OrderRescheduled,
        ]
        .map(all)
        .to_vec();
        let mut documented: Vec<&str> = PARTNER_WEBHOOKS.iter().map(|w| w.message_type).collect();
        documented.sort_unstable();
        expected.sort_unstable();
        assert_eq!(documented, expected);

        let (_, json) = generate()
            .unwrap()
            .into_iter()
            .find(|(n, _)| *n == "partner-v1.json")
            .unwrap();
        let spec: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(spec["openapi"], "3.1.0");
        let webhooks = spec["webhooks"].as_object().unwrap();
        assert_eq!(webhooks.len(), PARTNER_WEBHOOKS.len());
        let schemas = spec["components"]["schemas"].as_object().unwrap();
        assert!(schemas.contains_key("PartnerWebhookEnvelope"));
        for w in &PARTNER_WEBHOOKS {
            assert!(
                webhooks[w.message_type]["post"].is_object(),
                "{}",
                w.message_type
            );
            for (_, name) in w.data {
                assert!(schemas.contains_key(*name), "{name}");
            }
        }
    }
}
