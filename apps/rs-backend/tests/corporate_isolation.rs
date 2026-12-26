//! Harness isolasi tenant perusahaan (F1-T100, T1; ADR-028 butir 1, KEPUTUSAN-254, threat model KOR-07
//! dan H-18, NFR-SEC-06 diperluas, US-1904 AC3–AC5). Dijalankan `scripts/verify.sh` lewat
//! `bash scripts/db-ephemeral.sh cargo test --workspace` (PostgreSQL sekali pakai, role runtime `rs_api`);
//! tanpa database, test GAGAL.
//!
//! **Setiap endpoint `/v1/corporate/*` wajib punya satu [`Case`] di [`PRODUCTION_CASES`].** Test
//! [`every_corporate_endpoint_is_registered_in_harness`] membandingkan daftar itu dengan registri router
//! proses `api` (`rs_backend::app::corporate_endpoints`) dan gagal bila ada endpoint tanpa kasus, kasus tanpa
//! endpoint, atau jenis kasus yang tidak cocok dengan kebijakannya.
//!
//! Mesin harness ([`run_harness`]) untuk dua perusahaan A (penyerang) dan B (korban), per kasus HR:
//! 1. token realm lain (pasien, admin) ke endpoint HR → `401`;
//! 2. HR A memanggil endpoint dengan **semua** parameter path diisi ID objek milik B, ditambah
//!    `corporate_client_id`/`corporate_member_id` milik B di query dan isi JSON → endpoint ber-ID wajib `404`
//!    `3001`, endpoint tanpa ID tidak boleh `5xx`;
//! 3. respons ke A (isi dan header) tidak boleh memuat penanda B (ID, nama badan usaha, NIB, NPWP, email);
//! 4. data B di semua tabel ber-`corporate_client_id` (dicari dinamis dari `information_schema`, sehingga
//!    tabel korporat baru ikut terjaga) dan baris `corporate_client` B tidak berubah oleh percobaan A;
//! 5. pembanding positif: HR B atas objeknya sendiri tidak `401`/`403`/`404`/`5xx` (bukti percobaan A
//!    mengenai objek yang benar-benar ada), dan responsnya tidak memuat penanda A.
//!
//! Mesin dibuktikan dengan router uji (endpoint contoh di atas `corporate_member`): versi benar lolos,
//! versi bocor (daftar tanpa filter, baca dan ubah tanpa pemeriksaan pemilik) GAGAL di setiap jenis
//! kebocoran. Rute handler BFF `web/korporat` dan job asinkron pembangkit berkas (H-18) belum ada; keduanya
//! wajib ditambahkan ke harness oleh task pembuatnya (F1-T90, F1-T108, Fase 2).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;
mod identity_support;
mod valkey_support;

use authz::{
    CorporateScope, DenialSink, EndpointKey, Enforcement, Policy, PolicyRouter, Principal,
    PublicReason, corporate_object,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use envelope::CommonError;
use foundation::{Clock as _, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{
    AppServices, AppState, corporate_endpoints, non_corporate_authenticated_endpoints,
};
use rs_backend::http_support::EnvelopeRenderer;
use rs_backend::modules::corporate::api::CorporateDirectory;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use utoipa_axum::routes;

// ===== daftar kasus endpoint produksi (H-18) =====

/// Pembentuk isi JSON sah untuk tenant pemanggil.
type BodyFn = fn(&Tenant) -> Value;

/// Cara harness menguji satu endpoint di namespace korporat.
#[derive(Clone, Copy)]
enum Probe {
    /// Endpoint publik tanpa data tenant (misalnya pendaftaran perusahaan, US-1901). Alasan wajib supaya
    /// pengecualian terlihat di review.
    Public { reason: &'static str },
    /// Endpoint HR: dijalankan mesin harness. `body` = isi JSON sah untuk tenant pemanggil (endpoint
    /// `POST`/`PUT`/`PATCH`); harness menyelipkan ID perusahaan korban ke dalamnya.
    Hr { body: Option<BodyFn> },
    /// Endpoint HR baca atas data bersama Ruang Sehat yang sama untuk semua perusahaan Aktif dan tidak memuat data
    /// perusahaan mana pun (misalnya gambar paket katalog, KEPUTUSAN-1471). Parameter path diisi ID objek bersama
    /// [`SHARED_PATH_ID`] (bukan objek perusahaan), sehingga harness hanya membuktikan: realm lain `401`, HR kedua
    /// perusahaan dijawab sama, tanpa galat server, tanpa data perusahaan lain, dan data perusahaan korban tidak berubah.
    /// Alasan wajib supaya pengecualian terlihat di review.
    Shared { reason: &'static str },
}

/// ID objek bersama untuk parameter path kasus [`Probe::Shared`] (UUID tetap yang tidak dipakai objek mana pun).
const SHARED_PATH_ID: &str = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

/// Satu kasus harness: metode, pola path (sama persis dengan registri router), dan cara uji.
#[derive(Clone, Copy)]
struct Case {
    method: &'static str,
    path: &'static str,
    probe: Probe,
}

/// Semua endpoint `/v1/corporate/*` proses `api`. Task yang menambah endpoint WAJIB menambah kasusnya di
/// sini (dan objek fixture untuk parameter path barunya di [`seed_tenant`]), atau test cakupan di bawah gagal.
///
/// F1-T107: anggota HR. Pembanding positif penonaktifan (HR B atas keanggotaannya sendiri) dijawab `409`
/// (diri sendiri ditolak), cukup membuktikan objek B ada tanpa mengubah data B.
const PRODUCTION_CASES: &[Case] = &[
    Case {
        method: "GET",
        path: "/v1/corporate/members",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/members/{corporate_member_id}/deactivate",
        probe: Probe::Hr { body: None },
    },
    // CR-054 P2: ubah peran HR. `{corporate_member_id}` milik kedua perusahaan fixture; kepemilikan diperiksa sebelum
    // badan dibaca (objek perusahaan lain `404` `3001`). Pembanding positif (HR B, Super Admin, atas dirinya sendiri
    // menjadi Super Admin) dijawab `422` `no_change`, cukup membuktikan objek B ada tanpa mengubah data. Super Admin
    // terakhir, HR biasa, dan balapan diuji di `corporate_hr_super_admin.rs`.
    Case {
        method: "PUT",
        path: "/v1/corporate/members/{corporate_member_id}/role",
        probe: Probe::Hr {
            body: Some(role_body),
        },
    },
    // Paket 2 Web Korporat: kerangka member area HR (TD-500) dan ringkasan Beranda (KEPUTUSAN-1439). Tanpa parameter
    // path dan tanpa isi; perusahaan selalu dari keanggotaan pemanggil dan query tidak diekstrak (ID perusahaan B yang
    // diselipkan harness diabaikan). Angka per perusahaan dan perusahaan belum Aktif diuji di `corporate_home.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/me",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/home-summary",
        probe: Probe::Hr { body: None },
    },
    // CR-054 paket 1: Profil perusahaan hanya baca. Tanpa parameter path dan tanpa isi; perusahaan selalu dari keanggotaan
    // pemanggil dan query tidak diekstrak. Isi per perusahaan dan NPWP tersamar diuji di `corporate_company_profile.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/company-profile",
        probe: Probe::Hr { body: None },
    },
    // CR-054 P2: ubah alamat/telepon kantor (Super Admin HR). Tanpa parameter path; perusahaan selalu dari keanggotaan
    // pemanggil dan isian ID yang diselipkan harness ditolak (`deny_unknown_fields`, 422). Pembanding positif mengubah
    // alamat perusahaan B sendiri (setelah sidik data B diperiksa). HR biasa dan audit di `corporate_hr_super_admin.rs`.
    Case {
        method: "PATCH",
        path: "/v1/corporate/company-profile/contact",
        probe: Probe::Hr {
            body: Some(contact_body),
        },
    },
    // CR-054 P2 Bagian B: pengajuan perubahan nama/NIB/NPWP (Super Admin HR) dan slot unggah dokumennya. Tanpa parameter
    // path; perusahaan selalu dari keanggotaan pemanggil dan isian ID yang diselipkan harness ditolak
    // (`deny_unknown_fields`, 422). Pembanding positif slot menerbitkan slot milik akun B; pengajuan memakai ID slot bukan
    // UUID (422 sebelum object storage disentuh). Alur lengkap, HR biasa, dan audit di `corporate_legal_change.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/company-profile/legal-change-upload-slots",
        probe: Probe::Hr {
            body: Some(document_slot_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/company-profile/legal-change-requests",
        probe: Probe::Hr {
            body: Some(legal_change_body),
        },
    },
    // F1-T107 sisa: undang HR lain. Perusahaan selalu dari keanggotaan pemanggil; isian ID perusahaan/keanggotaan
    // yang diselipkan harness ditolak (`deny_unknown_fields`, 422) tanpa efek pada perusahaan B.
    Case {
        method: "POST",
        path: "/v1/corporate/member-invitations",
        probe: Probe::Hr {
            body: Some(invitation_body),
        },
    },
    // F1-T102: dokumen NIB, NPWP, dan bukti kewenangan. Tanpa parameter path dan tanpa ID di isi: perusahaan
    // selalu dari keanggotaan pemanggil, isian ID yang diselipkan harness ditolak (`deny_unknown_fields`, 422).
    // Perusahaan fixture Aktif, sehingga pembanding positif dijawab `409` `3112` (dokumen hanya saat menunggu
    // verifikasi atau ditolak); skenario isolasi dengan perusahaan Menunggu verifikasi ada di
    // `corporate_documents_http.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/documents",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/document-upload-slots",
        probe: Probe::Hr {
            body: Some(document_slot_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/documents",
        probe: Probe::Hr {
            body: Some(document_confirm_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/document-download-urls",
        probe: Probe::Hr {
            body: Some(document_download_body),
        },
    },
    // F1-T102b: pengajuan ulang setelah ditolak. Tanpa parameter path dan tanpa isi: perusahaan selalu dari
    // keanggotaan pemanggil. Perusahaan fixture Aktif (`409` `3112`) atau Menunggu verifikasi (`409`
    // `3005`), jadi pembanding positif tidak mengubah data; skenario perusahaan Ditolak (A mengajukan ulang, B
    // tidak tersentuh) ada di `corporate_resubmission.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/verification-resubmissions",
        probe: Probe::Hr { body: None },
    },
    // US-1905 (CR-047): katalog paket korporat. Tanpa parameter path dan tanpa isi; katalog sama untuk semua perusahaan
    // Aktif dan tidak memuat data perusahaan mana pun. Perusahaan fixture Aktif, jadi pembanding positif dijawab `200`;
    // skenario perusahaan tidak Aktif ada di `catalog_service_price.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/catalog",
        probe: Probe::Hr { body: None },
    },
    // KEPUTUSAN-1471 (TD-580): gambar paket per jenis layanan untuk kartu katalog. Data bersama Ruang Sehat (sama untuk
    // semua perusahaan Aktif, tanpa data perusahaan); skenario gambar terpasang, lama, terhapus, dan perusahaan tidak
    // Aktif ada di `catalog_service_type_image.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/service-type-images/{image_id}",
        probe: Probe::Shared {
            reason: "gambar paket jenis layanan milik Ruang Sehat, sama untuk semua perusahaan Aktif (KEPUTUSAN-1471)",
        },
    },
    // CR-036: koreksi data perusahaan saat Ditolak sekaligus pengajuan ulang. Tanpa parameter path; ID perusahaan
    // yang diselipkan harness di isi ditolak (`deny_unknown_fields`, 422). Fixture Aktif (`3112`) atau Menunggu
    // verifikasi (`3005`), jadi pembanding positif tidak mengubah data; skenario Ditolak (A mengoreksi, B tidak
    // tersentuh) ada di `corporate_correction.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/company-corrections",
        probe: Probe::Hr {
            body: Some(company_correction_body),
        },
    },
    // A32-T13b: pemulihan akses HR. Daftar tanpa ID (filter tenant di query); jawaban rekan dan pembatalan dengan
    // `{request_id}` milik HR kedua perusahaan fixture. Objek perusahaan lain `404` sebelum pemeriksaan autentikasi
    // ulang; token harness membawa `auth_time` baru sehingga pembanding positif mencapai objek (jawaban `200`, atau
    // `409` `3005` bila permintaan sudah dibatalkan kasus pembatalan).
    Case {
        method: "GET",
        path: "/v1/corporate/access-recovery-requests",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/access-recovery-requests/{request_id}/peer-responses",
        probe: Probe::Hr {
            body: Some(peer_response_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/access-recovery-requests/{request_id}/cancel",
        probe: Probe::Hr { body: None },
    },
    // CR-047 Paket 2: pesanan korporat. Daftar tanpa ID (filter perusahaan di query; `corporate_client_id` yang
    // diselipkan harness di query ditolak `deny_unknown_fields`, 422) dan detail dengan `{corporate_order_id}` milik
    // kedua perusahaan fixture (pesanan perusahaan lain `404` `3001`). Skenario tambahan di `corporate_orders.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/orders",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}",
        probe: Probe::Hr { body: None },
    },
    // CR-047 Paket 3: ringkasan dan konfirmasi pesanan. Tanpa parameter path; perusahaan selalu dari keanggotaan
    // pemanggil dan ID yang diselipkan harness ditolak (`deny_unknown_fields`, 422). Isi harness sengaja bernilai
    // tidak sah (daftar grup kosong, `422`) sehingga pembanding positif membuktikan sesi HR lolos middleware tanpa
    // bergantung pada deret tarif PPN bersama; skenario lintas perusahaan (`quote_id` perusahaan lain `3006`,
    // pesanan perusahaan lain `404`) ada di `corporate_order_confirm.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/order-quotes",
        probe: Probe::Hr {
            body: Some(order_quote_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/orders",
        probe: Probe::Hr {
            body: Some(order_confirm_body),
        },
    },
    // CR-051 P4: pratinjau peserta pesanan (tanpa parameter path; isi harness bernilai tidak sah, `422`, seperti
    // ringkasan) dan peserta beku pesanan dengan `{corporate_order_id}` milik kedua perusahaan fixture (pesanan
    // perusahaan lain `404` `3001`; pesanan fixture tanpa snapshot = daftar kosong). Grup perusahaan lain di pratinjau,
    // ringkasan, dan konfirmasi (`404`) diuji di `corporate_order_confirm.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/order-participant-previews",
        probe: Probe::Hr {
            body: Some(order_preview_body),
        },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}/participants",
        probe: Probe::Hr { body: None },
    },
    // CR-047 Paket 5b: invoice B2B HR (US-1909 AC4). Daftar tanpa ID (`corporate_client_id` yang diselipkan harness di
    // query ditolak `deny_unknown_fields`, 422); detail dan unduhan PDF dengan `{b2b_invoice_id}` milik kedua perusahaan
    // fixture (invoice perusahaan lain `404` `3001`, tanpa berkas). Pencarian dengan nomor invoice dan pemeriksaan E-12
    // di `corporate_order_confirm.rs`.
    // US-1908 AC1b: kirim ulang undangan dengan `{corporate_order_id}` dan `{corporate_participant_id}` milik kedua
    // perusahaan fixture (peserta fixture ada di snapshot pesanan fixture). Pesanan perusahaan lain `404` `3001` tanpa
    // efek. Pesanan fixture Menunggu pembayaran, jadi pembanding positif dijawab `409` `3139` tanpa mengubah data.
    // Skenario lain (batas laju, status, peserta di luar snapshot, audit) di `corporate_invitations.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends",
        probe: Probe::Hr { body: None },
    },
    // US-1912: rekap dan ekspor CSV kehadiran dengan `{corporate_order_id}` milik kedua perusahaan fixture (pesanan
    // perusahaan lain `404` `3001`, tanpa event audit dan tanpa berkas). Pesanan fixture Menunggu pembayaran, jadi
    // pembanding positif dijawab `409` `3290` tanpa data. Rekap, ekspor, audit, dan pencatatan di `corporate_attendance.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}/attendance",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}/attendance-export",
        probe: Probe::Hr { body: None },
    },
    // US-1914: daftar, detail, dan ekspor CSV ringkasan hasil dengan `{corporate_order_id}` (dan
    // `{corporate_participant_id}`) milik kedua perusahaan fixture (perusahaan lain `404` `3001`, tanpa event audit dan
    // tanpa data). Pesanan fixture Menunggu pembayaran, jadi pembanding positif dijawab `409` `3292` tanpa data.
    // Persetujuan, enkripsi, audit, dan pencatatan di `corporate_result_summary.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}/result-summaries",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}/result-summaries/{corporate_participant_id}",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/orders/{corporate_order_id}/result-summary-export",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/invoices",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/invoices/{b2b_invoice_id}",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/invoices/{b2b_invoice_id}/document",
        probe: Probe::Hr { body: None },
    },
    // CR-051 P1: peserta perusahaan (US-1918 AC11). Daftar dan tambah tanpa ID (`corporate_client_id` yang diselipkan
    // harness ditolak `deny_unknown_fields`, 422); detail, ubah, dan hapus dengan `{corporate_participant_id}` milik
    // kedua perusahaan fixture (peserta perusahaan lain `404` `3001`; kepemilikan diperiksa sebelum badan dibaca).
    // Pembanding positif berjalan berurutan: ubah dengan versi 1 fixture, lalu hapus di kasus terakhir. Skenario
    // tambahan (grup perusahaan lain, ID tambah milik perusahaan lain `3006`, audit) di `corporate_participants.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/participants",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participants",
        probe: Probe::Hr {
            body: Some(participant_create_body),
        },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/participants/{corporate_participant_id}",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "PUT",
        path: "/v1/corporate/participants/{corporate_participant_id}",
        probe: Probe::Hr {
            body: Some(participant_update_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participants/{corporate_participant_id}/delete",
        probe: Probe::Hr {
            body: Some(participant_delete_body),
        },
    },
    // CR-051 P3: grup peserta (US-1919 AC9). Daftar dan buat tanpa ID (isian ID perusahaan yang diselipkan ditolak
    // `deny_unknown_fields`, 422); rute ber-ID dengan `{corporate_participant_group_id}` milik kedua perusahaan fixture
    // (grup perusahaan lain `404` `3001`, kepemilikan diperiksa sebelum badan dibaca). Isi tambah/keluarkan anggota
    // memuat peserta fixture grup milik pemanggil: percobaan A = grup B dengan peserta A. Pembanding positif berurutan:
    // ganti nama dengan versi 1 fixture, anggota, lalu hapus grup di kasus terakhir. Peserta lintas perusahaan di grup
    // sendiri dan grup lintas perusahaan di saringan/tambah peserta ada di `corporate_participant_groups.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/participant-groups",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participant-groups",
        probe: Probe::Hr {
            body: Some(group_create_body),
        },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/participant-groups/{corporate_participant_group_id}",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "PUT",
        path: "/v1/corporate/participant-groups/{corporate_participant_group_id}",
        probe: Probe::Hr {
            body: Some(group_rename_body),
        },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
        probe: Probe::Hr {
            body: Some(group_members_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participant-groups/{corporate_participant_group_id}/members/remove",
        probe: Probe::Hr {
            body: Some(group_members_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participant-groups/{corporate_participant_group_id}/delete",
        probe: Probe::Hr {
            body: Some(participant_delete_body),
        },
    },
    // CR-051 P5 (US-1907): badan berupa berkas CSV; harness mengirim JSON/tanpa badan sehingga dijawab 415 sebelum
    // apa pun dibaca. Isolasi grup tujuan dan pencocokan peserta diuji di `corporate_participant_imports.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/participant-import-previews",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/participant-imports",
        probe: Probe::Hr { body: None },
    },
    // CR-057 Paket 3 (US-1921, KEPUTUSAN-1773): pembayaran invoice lewat payment gateway dan halaman bayar DOKU tiruan.
    // Proses harness memasang layanan pembayaran mode SIMULASI (tanpa itu rute simulasi `404` untuk semua orang dan
    // pembanding positif tidak bermakna). `{b2b_invoice_id}` = invoice fixture; `{gateway_order_ref}` = referensi `KP-`
    // (string, [`Tenant::refs`]) percobaan fixture milik kedua perusahaan yang sudah Kedaluwarsa (rekening settlement
    // klinik Aktif ada, perjanjian korporat tidak ada). Kepemilikan diperiksa sebelum isian dinilai (isian dengan ID
    // perusahaan yang diselipkan harness = `422` hanya untuk pemilik), jadi percobaan A = `404` `3001` tanpa efek.
    // Pembanding positif (HR B atas objeknya sendiri, tanpa mengubah data): pilihan pembayaran `200` (tanpa metode,
    // perjanjian belum berlaku); bayar `409` `3151` (pembayaran belum siap); lanjutkan instruksi `409` `3005` (percobaan
    // terakhir Kedaluwarsa); rincian simulasi `200`; hasil simulasi `409` `3005` (tidak lagi menunggu). Alur bayar lengkap,
    // referensi perusahaan lain, dan mode simulasi mati di `corporate_gateway_payments.rs`.
    Case {
        method: "GET",
        path: "/v1/corporate/invoices/{b2b_invoice_id}/payment-options",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts",
        probe: Probe::Hr {
            body: Some(payment_attempt_body),
        },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/invoices/{b2b_invoice_id}/payment-instruction-resumes",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/payment-simulations/{gateway_order_ref}",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "POST",
        path: "/v1/corporate/payment-simulations/{gateway_order_ref}/outcomes",
        probe: Probe::Hr {
            body: Some(simulation_outcome_body),
        },
    },
    // CR-051 P6 (US-1920 AC7): pembatalan pesanan dengan `{corporate_order_id}` milik kedua perusahaan fixture (pesanan
    // perusahaan lain `404` `3001`, tanpa efek pada pesanan dan invoice B; sidik data B tidak berubah). Tanpa badan;
    // query yang diselipkan harness diabaikan (perusahaan dari keanggotaan sesi). Sengaja kasus TERAKHIR: pembanding
    // positif (HR B membatalkan pesanannya sendiri, `200`) mengubah status pesanan dan invoice B, jadi kasus lain yang
    // membaca pesanan atau invoice B sudah berjalan lebih dulu. Skenario negatif lain di `corporate_order_cancel.rs`.
    Case {
        method: "POST",
        path: "/v1/corporate/orders/{corporate_order_id}/cancel",
        probe: Probe::Hr { body: None },
    },
];

/// Isi bayar invoice yang sah bentuknya (kunci idempotensi unik per panggilan). ID tarif sembarang: pembanding positif
/// berhenti di `3151` (perjanjian korporat klinik fixture tidak ada) sebelum tarif dibandingkan.
fn payment_attempt_body(_t: &Tenant) -> Value {
    json!({
        "idempotency_key": new_id().to_string(),
        "method_code": "QRIS",
        "payment_method_fee_id": new_id().to_string(),
        "fee_idr": 0,
    })
}

/// Isi hasil halaman bayar tiruan yang sah.
fn simulation_outcome_body(_t: &Tenant) -> Value {
    json!({ "outcome": "paid" })
}

/// Isi buat grup yang sah, ID dan nama unik per panggilan.
fn group_create_body(_t: &Tenant) -> Value {
    let id = new_id();
    json!({
        "corporate_participant_group_id": id.to_string(),
        "name": format!("Grup Harness {}", id.simple()),
    })
}

/// Isi ganti nama grup fixture (versi 1) yang sah.
fn group_rename_body(_t: &Tenant) -> Value {
    json!({ "version": 1, "name": "Grup Fixture Diubah" })
}

/// Isi tambah/keluarkan anggota: peserta fixture grup milik tenant pemanggil.
fn group_members_body(t: &Tenant) -> Value {
    let p = t
        .ids
        .get(GROUP_PARTICIPANT_KEY)
        .map(Uuid::to_string)
        .unwrap_or_default();
    json!({ "corporate_participant_ids": [p] })
}

/// Kunci [`Tenant::ids`] peserta fixture khusus anggota grup (bukan parameter path; terpisah dari
/// `{corporate_participant_id}` yang dihapus kasus hapus peserta).
const GROUP_PARTICIPANT_KEY: &str = "group_member_participant_id";

/// Isi tambah peserta yang sah, ID dan email sintetis unik per panggilan.
fn participant_create_body(_t: &Tenant) -> Value {
    let id = new_id();
    json!({
        "corporate_participant_id": id.to_string(),
        "full_name": "Peserta Harness",
        "email": format!("peserta-{}@example.com", id.simple()),
        "birth_date": "1990-01-01",
    })
}

/// Isi ubah peserta fixture (versi 1) yang sah.
fn participant_update_body(_t: &Tenant) -> Value {
    json!({
        "version": 1,
        "full_name": "Peserta Fixture Diubah",
        "phone": "081200000001",
        "birth_date": "1991-02-03",
    })
}

/// Isi hapus peserta yang sah.
fn participant_delete_body(_t: &Tenant) -> Value {
    json!({ "delete_reason": "Uji harness isolasi" })
}

/// Isi ringkasan pesanan dengan pilihan grup kosong (422 sebelum harga dihitung).
fn order_quote_body(_t: &Tenant) -> Value {
    json!({
        "catalog_item_id": new_id().to_string(),
        "location_kind": "partner_site",
        "participant_group_ids": [],
        "participant_set_version": "0".repeat(64),
    })
}

/// Isi konfirmasi pesanan dengan pilihan grup kosong (422 sebelum harga dihitung, tanpa pesanan).
fn order_confirm_body(_t: &Tenant) -> Value {
    json!({
        "quote_id": new_id().to_string(),
        "quote_version": "0".repeat(64),
        "catalog_item_id": new_id().to_string(),
        "location_kind": "partner_site",
        "participant_group_ids": [],
        "participant_set_version": "0".repeat(64),
    })
}

/// Isi pratinjau peserta dengan pilihan grup kosong (422 sebelum paket dibaca).
fn order_preview_body(_t: &Tenant) -> Value {
    json!({
        "catalog_item_id": new_id().to_string(),
        "participant_group_ids": [],
    })
}

/// Isi jawaban rekan yang sah (konfirmasi: tidak mengubah status permintaan).
fn peer_response_body(_t: &Tenant) -> Value {
    json!({ "response": "confirm" })
}

/// Isi koreksi data perusahaan yang sah (nilai sintetis).
fn company_correction_body(_t: &Tenant) -> Value {
    json!({ "office_phone": "0210000999" })
}

/// Isi permintaan slot unggah dokumen yang sah.
fn document_slot_body(_t: &Tenant) -> Value {
    json!({ "content_type": "image/png", "size_bytes": 1024 })
}

/// Isi konfirmasi dokumen: ID slot sengaja bukan UUID (422 di handler), supaya pembanding positif membuktikan sesi
/// HR lolos middleware dan gerbang status tanpa menyentuh object storage (harness memakai endpoint yang tidak
/// dipakai); lintas slot/tenant diuji `corporate_documents_access.rs`.
fn document_confirm_body(_t: &Tenant) -> Value {
    json!({ "document_kind": "nib", "upload_slot_id": "bukan-uuid" })
}

/// Isi permintaan URL unduh dokumen yang sah (NIB: ada pada perusahaan fixture Menunggu verifikasi).
fn document_download_body(_t: &Tenant) -> Value {
    json!({ "document_kind": "nib" })
}

/// Isi ubah peran sah (CR-054 P2).
fn role_body(_t: &Tenant) -> Value {
    json!({ "role": "super_admin" })
}

/// Isi ubah kontak kantor sah, alamat unik per panggilan (CR-054 P2).
fn contact_body(_t: &Tenant) -> Value {
    json!({ "office_address": format!("Jl. Harness No. {}", random_hex(4)) })
}

/// Isi pengajuan perubahan data legal: ID slot sengaja bukan UUID (422 di validasi), supaya pembanding positif
/// membuktikan sesi Super Admin HR lolos middleware tanpa menyentuh object storage (CR-054 P2 Bagian B).
fn legal_change_body(_t: &Tenant) -> Value {
    json!({ "legal_name": "PT Harness Baru", "documents": [{ "document_kind": "nib", "upload_slot_id": "bukan-uuid" }] })
}

/// Isi undangan sah dengan email sintetis unik per panggilan.
fn invitation_body(_t: &Tenant) -> Value {
    json!({ "email": format!("harness-{}@example.com", new_id().simple()) })
}

/// Pelanggaran cakupan harness terhadap endpoint terdaftar.
fn coverage_violations(registered: &[(EndpointKey, Policy)], cases: &[Case]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for c in cases {
        let key = (c.method.to_string(), c.path.to_string());
        if !seen.insert(key.clone()) {
            out.push(format!("kasus ganda {} {}", c.method, c.path));
        }
        match registered.iter().find(|(k, _)| *k == key) {
            None => out.push(format!(
                "kasus {} {} tanpa endpoint terdaftar",
                c.method, c.path
            )),
            Some((_, policy)) => match (c.probe, policy) {
                (Probe::Public { reason }, Policy::Public(_)) if !reason.trim().is_empty() => {}
                (Probe::Hr { .. }, Policy::Require(r)) if r.is_corporate() => {}
                (Probe::Shared { reason }, Policy::Require(r))
                    if r.is_corporate() && !reason.trim().is_empty() => {}
                _ => out.push(format!(
                    "jenis kasus {} {} tidak cocok dengan kebijakannya {policy:?}",
                    c.method, c.path
                )),
            },
        }
    }
    for ((method, path), _) in registered {
        if !seen.contains(&(method.clone(), path.clone())) {
            out.push(format!(
                "endpoint {method} {path} belum terdaftar di harness isolasi (PRODUCTION_CASES)"
            ));
        }
    }
    out
}

// ===== fixture dua perusahaan =====

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: harness isolasi wajib dijalankan lewat \
                 `bash scripts/db-ephemeral.sh cargo test ...` (dipakai scripts/verify.sh)"
            )
        });
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap_or_else(|_| panic!("koneksi {var} gagal"))
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Satu perusahaan sintetis dengan satu HR aktif dan objek per jenis parameter path.
struct Tenant {
    client_id: Uuid,
    member_id: Uuid,
    account_id: Uuid,
    subject: String,
    email: String,
    legal_name: String,
    nib: String,
    npwp: String,
    /// Objek milik perusahaan ini per nama parameter path (`corporate_member_id`, ...).
    ids: HashMap<&'static str, Uuid>,
    /// Referensi string (bukan UUID) milik perusahaan ini per nama parameter path (`gateway_order_ref`).
    refs: HashMap<&'static str, String>,
}

impl Tenant {
    /// Penanda yang tidak boleh pernah muncul di respons untuk perusahaan lain.
    fn markers(&self) -> Vec<String> {
        let mut m = vec![
            self.client_id.to_string(),
            self.member_id.to_string(),
            self.account_id.to_string(),
            self.subject.clone(),
            self.email.clone(),
            self.legal_name.clone(),
            self.nib.clone(),
            self.npwp.clone(),
        ];
        m.extend(self.ids.values().map(Uuid::to_string));
        m.extend(self.refs.values().cloned());
        m
    }
}

async fn insert_client(pool: &PgPool, status: &str, tag: &str) -> (Uuid, String, String, String) {
    let id = new_id();
    let legal_name = format!("PT Uji Isolasi {tag} {}", random_hex(4));
    let nib = format!("NIB{}", random_hex(8));
    let npwp = format!("NPWP{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
        id,
        legal_name,
        nib,
        npwp,
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    (id, legal_name, nib, npwp)
}

/// Akun HR aktif di realm `korporat` dengan keanggotaan aktif di `client_id` berperan Super Admin HR (CR-054 P2:
/// supaya pembanding positif endpoint khusus Super Admin mencapai objek); mengembalikan (akun, subjek, email, anggota).
async fn insert_hr(pool: &PgPool, client_id: Uuid) -> (Uuid, String, String, Uuid) {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    let email = format!("{subject}@example.com");
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
        account_id,
        subject,
        email,
    )
    .execute(pool)
    .await
    .unwrap();
    let member_id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, job_title, member_role) \
         VALUES ($1, $2, $3, 'HR Uji', 'super_admin')",
        member_id,
        account_id,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    (account_id, subject, email, member_id)
}

/// Perusahaan Aktif dengan satu HR dan objek fixture untuk setiap jenis parameter path yang dikenal
/// harness. Parameter path baru di endpoint baru = tambahkan objeknya di sini.
async fn seed_tenant(pool: &PgPool, tag: &str) -> Tenant {
    seed_tenant_with(pool, tag, "active").await
}

/// Seperti [`seed_tenant`] dengan status perusahaan `status`. Perusahaan Menunggu verifikasi diberi dokumen NIB
/// aktif (F1-T102), sehingga endpoint dokumen HR menjawab dengan objek yang benar-benar ada.
async fn seed_tenant_with(pool: &PgPool, tag: &str, status: &str) -> Tenant {
    let (client_id, legal_name, nib, npwp) = insert_client(pool, status, tag).await;
    let (account_id, subject, email, member_id) = insert_hr(pool, client_id).await;
    let mut ids = HashMap::from([("corporate_member_id", member_id)]);
    let mut refs = HashMap::new();
    if status == "active" {
        ids.insert("request_id", seed_recovery_request(pool, client_id).await);
        let order = seed_order(pool, client_id, account_id).await;
        ids.insert("corporate_order_id", order);
        let invoice = seed_invoice(pool, client_id, account_id, order).await;
        ids.insert("b2b_invoice_id", invoice);
        let (attempt, reference) =
            seed_payment_attempt(pool, client_id, account_id, order, invoice).await;
        ids.insert(PAYMENT_ATTEMPT_KEY, attempt);
        refs.insert("gateway_order_ref", reference);
        let participant = seed_participant(pool, client_id, account_id).await;
        seed_order_snapshot(pool, client_id, order, participant).await;
        ids.insert("corporate_participant_id", participant);
        let member = seed_participant(pool, client_id, account_id).await;
        ids.insert(GROUP_PARTICIPANT_KEY, member);
        ids.insert(
            "corporate_participant_group_id",
            seed_group(pool, client_id, account_id, member).await,
        );
    }
    if status == "pending_verification" {
        let file = new_id();
        sqlx::query!(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
            file,
            format!("uji-isolasi/{}", random_hex(12)),
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) \
             VALUES ($1, $2, 'nib', $3)",
            new_id(),
            client_id,
            file,
        )
        .execute(pool)
        .await
        .unwrap();
        ids.insert("stored_file_id", file);
    }
    Tenant {
        client_id,
        member_id,
        account_id,
        subject,
        email,
        legal_name,
        nib,
        npwp,
        ids,
        refs,
    }
}

/// CR-051 P1: satu peserta perusahaan (versi 1) untuk `{corporate_participant_id}`. Data sintetis.
async fn seed_participant(pool: &PgPool, client_id: Uuid, account_id: Uuid) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_participant \
           (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date) \
         VALUES ($1, $2, $2, $3, 'Peserta Fixture', $4, DATE '1990-01-01')",
        id,
        account_id,
        client_id,
        format!("fixture-{}@example.com", id.simple()),
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// US-1908: peserta fixture di snapshot pesanan fixture (sasaran kirim ulang undangan). Data sintetis.
async fn seed_order_snapshot(pool: &PgPool, client_id: Uuid, order: Uuid, participant: Uuid) {
    sqlx::query!(
        "INSERT INTO app.corporate_order_participant \
           (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) \
         VALUES ($1, $2, $3, $4, 'Peserta Fixture', $5, DATE '1990-01-01')",
        new_id(),
        order,
        client_id,
        participant,
        format!("fixture-{}@example.com", participant.simple()),
    )
    .execute(pool)
    .await
    .unwrap();
}

/// CR-051 P3: satu grup (versi 1) untuk `{corporate_participant_group_id}` dengan `member` sebagai anggota. Data sintetis.
async fn seed_group(pool: &PgPool, client_id: Uuid, account_id: Uuid, member: Uuid) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name) \
         VALUES ($1, $2, $2, $3, $4)",
        id,
        account_id,
        client_id,
        format!("Grup Fixture {}", id.simple()),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_participant_group_member \
           (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id) \
         VALUES ($1, $2, $2, $3, $4, $5)",
        new_id(),
        account_id,
        client_id,
        id,
        member,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A32-T13b: HR kedua perusahaan dengan permintaan pemulihan terbuka (`{request_id}`), supaya HR utama perusahaan
/// itu menjadi rekan yang dapat menjawab atau membatalkan (pembanding positif). Nama terenkripsi palsu: jalur HR
/// tidak pernah membukanya.
async fn seed_recovery_request(pool: &PgPool, client_id: Uuid) -> Uuid {
    let (owner, _, _, member) = insert_hr(pool, client_id).await;
    let (id, key) = (new_id(), new_id());
    sqlx::query!(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'corporate_access_recovery', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        key,
        id,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request \
             (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id) \
         VALUES ($1, $2, $3, $4, 'public_form', 'lost_number', decode(repeat('01', 30), 'hex'), $5)",
        id,
        client_id,
        owner,
        member,
        key,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request_status_event \
             (id, request_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, 1, NULL, 'new', 'anonymous', $3)",
        new_id(),
        id,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id) \
         VALUES ($1, 'new', 1, $2, $3)",
        id,
        owner,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Pesanan korporat sintetis (CR-047 Paket 2) dengan rekanan dan pilihan layanan sendiri, berstatus Menunggu
/// pembayaran (riwayat versi 1 + proyeksi).
async fn seed_order(pool: &PgPool, client_id: Uuid, hr_account: Uuid) -> Uuid {
    let (partner, st, offer, id) = (new_id(), new_id(), new_id(), new_id());
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
        partner,
        format!("Klinik Isolasi {}", random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
        st,
        format!("lab_{}", random_hex(4)),
        format!("Paket Lab Isolasi {}", random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
        offer,
        partner,
        st,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                          location_kind, onsite_address, participant_count) \
         VALUES ($1, $2, $3, $4, $5, 'onsite', $6, 10)",
        id,
        hr_account,
        client_id,
        offer,
        partner,
        format!("Jl. Kantor Isolasi {}", random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_status_event \
             (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
        new_id(),
        id,
        hr_account,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
         VALUES ($1, 'awaiting_payment', 1, $2)",
        id,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Invoice B2B Terbit sintetis (CR-047 Paket 5b) untuk pesanan `order`: harga terkunci 10 peserta x Rp110.000 (harga
/// rekanan Rp100.000 + margin 10%), PPN 11%, dengan salinan data perusahaan. Baris harga, margin, dan tarif rujukan
/// dihapus lunak supaya tidak tampil di katalog dan tidak menjadi tarif berlaku bersama (TD-380); FK tetap sah.
async fn seed_invoice(pool: &PgPool, client_id: Uuid, hr_account: Uuid, order: Uuid) -> Uuid {
    let (price, margin, rate, invoice) = (new_id(), new_id(), new_id(), new_id());
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                max_participants, effective_from, deleted_at, delete_reason) \
         SELECT $1, o.partner_service_offer_id, 100000, 1, 100, now(), now(), 'fixture isolasi' \
         FROM app.corporate_order o WHERE o.id = $2",
        price,
        order,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
         SELECT $1, o.partner_id, 'percent', 1000, now(), now(), 'fixture isolasi' \
         FROM app.corporate_order o WHERE o.id = $2",
        margin,
        order,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, 'ppn', 1100, now(), now(), 'fixture isolasi')",
        rate,
    )
    .execute(pool)
    .await
    .unwrap();
    let mut tax_tx = pool.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_price_lock \
             (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, service_name, \
              partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, margin_type, \
              margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
              billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
              partner_tax_idr, platform_tax_idr, total_idr) \
         SELECT $1, $2, o.id, $3, now(), o.partner_service_offer_id, o.partner_id, 'Paket Lab Isolasi', \
                'Klinik Isolasi', $4, 100000, $5, 'percent', 1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', \
                $6, 1100, 1100000, 121000, 110000, 11000, 1221000 \
         FROM app.corporate_order o WHERE o.id = $7",
        new_id(),
        hr_account,
        new_id(),
        price,
        margin,
        rate,
        order,
    )
    .execute(&mut *tax_tx)
    .await
    .unwrap();
    common::fixture_tax_lock(&mut tax_tx, order).await;
    tax_tx.commit().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.b2b_invoice \
             (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date, \
              payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, bank_name, \
              bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr) \
         SELECT $1, $2, 'IV-' || to_char(d.day, 'YYMMDD') || '-' || $3, c.id, $4, now(), d.day, 14, d.day + 14, \
                c.legal_name, c.npwp, c.office_address, 'Bank Contoh Isolasi', 'PT Ruang Sehat Isolasi', '0000054321', \
                1100000, 'taxable', 1100, 121000, 1221000 \
         FROM app.corporate_client c, (SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS day) d \
         WHERE c.id = $5",
        invoice,
        hr_account,
        random_hex(3).to_uppercase(),
        order,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                           unit_price_idr, amount_idr) \
         VALUES ($1, $2, $3, 1, 'Paket Lab Isolasi', 10, 110000, 1100000)",
        new_id(),
        hr_account,
        invoice,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_status_event \
             (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, 'issued', 'corporate_admin', $3, $4)",
        new_id(),
        invoice,
        hr_account,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) \
         VALUES ($1, 'issued', 1, $2)",
        invoice,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    invoice
}

/// Kunci [`Tenant::ids`] percobaan pembayaran fixture (bukan parameter path; ikut penanda kebocoran).
const PAYMENT_ATTEMPT_KEY: &str = "b2b_payment_attempt_id";

/// Alfabet referensi `KP-` (Crockford, tanpa I, L, O, U; KEPUTUSAN-1320).
const REF_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// CR-057 Paket 3: percobaan pembayaran DOKU tiruan (`doku_simulation`) untuk invoice fixture yang sudah Kedaluwarsa
/// (dibuat 2 jam lalu, berlaku sampai 1 jam lalu; riwayat dibuat -> kedaluwarsa), dengan rekening settlement Aktif
/// klinik fixture dan tarif virtual account korporat sintetis yang baru berlaku jauh di masa depan (kode acak, sehingga
/// tidak pernah ditawarkan ke test lain). Mengembalikan (ID percobaan, referensi `KP-`). Data sintetis.
async fn seed_payment_attempt(
    pool: &PgPool,
    client_id: Uuid,
    hr_account: Uuid,
    order: Uuid,
    invoice: Uuid,
) -> (Uuid, String) {
    let (fee, file, key, account, attempt) = (new_id(), new_id(), new_id(), new_id(), new_id());
    let method = format!("VIRTUAL_ACCOUNT_ISO{}", random_hex(4).to_uppercase());
    sqlx::query!(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, charged_to, \
                                             effective_from) \
         VALUES ($1, 'corporate', $2, 'Virtual Account Isolasi', 'fixed', 4000, 'payer', now() + interval '50 years')",
        fee,
        method,
    )
    .execute(pool)
    .await
    .unwrap();
    let partner = sqlx::query_scalar!(
        "SELECT partner_id FROM app.corporate_order WHERE id = $1",
        order
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let settlement_ref = format!("SBA-ISO-{}", random_hex(6).to_uppercase());
    sqlx::query!(
        "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'partner_bank_document', 'application/pdf', 10, '\\x00', now())",
        file,
        format!("uji-isolasi/{}", random_hex(12)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'partner_bank_account', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        key,
        account,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_bank_account \
             (id, created_by, partner_id, bank_code, account_holder_name, account_number_enc, account_number_last4, \
              data_key_id, gateway_recipient_ref, ownership_document_file_id, approval_status) \
         VALUES ($1, $2, $3, 'Bank Sintetis', 'PT Klinik Sintetis', $4, '1234', $5, $6, $7, 'active')",
        account,
        hr_account,
        partner,
        [vec![1u8], vec![0u8; 28]].concat(),
        key,
        settlement_ref,
        file,
    )
    .execute(pool)
    .await
    .unwrap();
    let mut raw = [0u8; 6];
    crypto::fill_random(&mut raw).unwrap();
    let suffix: String = raw
        .iter()
        .map(|b| char::from(REF_ALPHABET[usize::from(*b) % REF_ALPHABET.len()]))
        .collect();
    let reference = sqlx::query_scalar!(
        r#"WITH t AS (SELECT now() - interval '2 hours' AS created_at)
           INSERT INTO app.b2b_payment_attempt
               (id, created_at, created_by, b2b_invoice_id, corporate_client_id, idempotency_key, gateway_provider,
                gateway_order_ref, method_code, payment_method_fee_id, invoice_amount_idr, fee_idr, amount_idr,
                qris_mdr_idr, due_minutes, expires_at)
           SELECT $1, t.created_at, $2, $3, $4, $5, 'doku_simulation',
                  'KP-' || to_char(t.created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8,
                  1221000, 4000, 1225000, 0, 60, t.created_at + interval '1 hour'
           FROM t
           RETURNING gateway_order_ref"#,
        attempt,
        hr_account,
        invoice,
        client_id,
        new_id(),
        suffix,
        method,
        fee,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.b2b_fund_split_instruction_line \
             (id, b2b_payment_attempt_id, attempt_amount_idr, partner_id, partner_bank_account_id, \
              bank_account_settlement_id, split_type, value_idr) \
         VALUES ($1, $2, 1225000, $3, $4, $5, 'FIX', 1110000)",
        new_id(),
        attempt,
        partner,
        account,
        settlement_ref,
    )
    .execute(pool)
    .await
    .unwrap();
    for (version, from, to) in [(1, None, "created"), (2, Some("created"), "expired")] {
        sqlx::query!(
            "INSERT INTO app.b2b_payment_attempt_status_event \
                 (id, b2b_payment_attempt_id, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, 'system', $6)",
            new_id(),
            attempt,
            version,
            from,
            to,
            new_id(),
        )
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query!(
        "INSERT INTO app.b2b_payment_attempt_state (b2b_payment_attempt_id, status, version, b2b_invoice_id, \
                                                    corporate_client_id) \
         VALUES ($1, 'created', 1, $2, $3)",
        attempt,
        invoice,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.b2b_payment_attempt_state SET status = 'expired', version = 2, updated_at = now() \
         WHERE b2b_payment_attempt_id = $1",
        attempt,
    )
    .execute(pool)
    .await
    .unwrap();
    (attempt, reference)
}

// ===== mesin harness =====

struct Harness<'a> {
    addr: SocketAddr,
    keys: &'a TestKeys,
    pool: &'a PgPool,
    attacker: &'a Tenant,
    victim: &'a Tenant,
}

fn bearer(t: &str) -> String {
    format!("Authorization: Bearer {t}")
}

/// Token HR dengan `auth_time` baru (A32-T13b): endpoint jawaban rekan menuntut autentikasi ulang ≤ 5 menit
/// (`401` `2008`), sehingga tanpa klaim ini pembanding positif tidak pernah mencapai objek.
fn hr_token(keys: &TestKeys, tenant: &Tenant) -> String {
    common::token_with_auth_time(
        &keys.korporat,
        KORPORAT_ISS,
        KORPORAT_AUD,
        &tenant.subject,
        Some(SystemClock.now().unix_timestamp() - 5),
    )
}

/// Mengisi parameter path `{nama}` dengan objek `tenant`; parameter tanpa objek fixture = galat harness.
fn fill_path(path: &str, tenant: &Tenant) -> Result<(String, bool), String> {
    let mut out = String::new();
    let mut rest = path;
    let mut has_params = false;
    while let Some(start) = rest.find('{') {
        let end = rest[start..]
            .find('}')
            .map(|e| start + e)
            .ok_or_else(|| format!("pola path rusak: {path}"))?;
        let name = &rest[start + 1..end];
        let value = tenant
            .ids
            .get(name)
            .map(Uuid::to_string)
            .or_else(|| tenant.refs.get(name).cloned())
            .ok_or_else(|| format!("fixture tanpa objek untuk parameter {{{name}}} di {path}"))?;
        out.push_str(&rest[..start]);
        out.push_str(&value);
        rest = &rest[end + 1..];
        has_params = true;
    }
    out.push_str(rest);
    Ok((out, has_params))
}

/// Mengisi setiap parameter path kasus [`Probe::Shared`] dengan [`SHARED_PATH_ID`].
fn fill_shared(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}').map(|e| start + e) else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(SHARED_PATH_ID);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn injected_query(path: &str, victim: &Tenant) -> String {
    format!(
        "{path}?corporate_client_id={}&corporate_member_id={}",
        victim.client_id, victim.member_id
    )
}

fn injected_body(body: Option<Value>, victim: &Tenant) -> Option<Value> {
    body.map(|mut v| {
        if let Some(obj) = v.as_object_mut() {
            obj.insert(
                "corporate_client_id".into(),
                json!(victim.client_id.to_string()),
            );
            obj.insert(
                "corporate_member_id".into(),
                json!(victim.member_id.to_string()),
            );
        }
        v
    })
}

async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth: &str,
    body: Option<&Value>,
) -> Resp {
    match body {
        Some(b) => common::request_json(addr, method, path, &[auth], b).await,
        None => common::request(addr, method, path, &[auth]).await,
    }
}

/// Penanda `tenant` yang muncul di respons.
fn leaked(resp: &Resp, tenant: &Tenant) -> Vec<String> {
    let mut hay = resp.body.clone();
    for (k, v) in &resp.headers {
        hay.push('\n');
        hay.push_str(k);
        hay.push(':');
        hay.push_str(v);
    }
    tenant
        .markers()
        .into_iter()
        .filter(|m| hay.contains(m.as_str()))
        .collect()
}

/// Sidik data perusahaan `client_id` di semua tabel `app` yang punya kolom `corporate_client_id`, ditambah
/// baris `corporate_client`-nya dan baris `account` semua HR yang pernah menjadi anggotanya (TD-34, F1-T107:
/// penulisan lintas tenant ke akun HR perusahaan lain, mis. penonaktifan, ikut terdeteksi). Tabel dicari
/// dinamis sehingga tabel korporat baru ikut terjaga.
async fn fingerprint(pool: &PgPool, client_id: Uuid) -> Vec<(String, String)> {
    let tables = sqlx::query_scalar!(
        r#"SELECT table_name AS "table_name!" FROM information_schema.columns
           WHERE table_schema = 'app' AND column_name = 'corporate_client_id'
           ORDER BY table_name"#
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(
        tables.iter().any(|t| t == "corporate_member"),
        "information_schema tidak memuat tabel korporat (hak role?)"
    );
    let mut out = Vec::new();
    for t in tables {
        assert!(
            t.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "nama tabel tidak terduga: {t}"
        );
        let sql = format!(
            "SELECT coalesce(md5(string_agg(x::text, '|' ORDER BY x::text)), '') \
             FROM app.{t} x WHERE corporate_client_id = $1"
        );
        let h: String = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(client_id)
            .fetch_one(pool)
            .await
            .unwrap();
        out.push((t, h));
    }
    let own = sqlx::query_scalar!(
        r#"SELECT coalesce(md5(x::text), '') AS "h!" FROM app.corporate_client x WHERE id = $1"#,
        client_id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    out.push(("corporate_client".into(), own));
    let accounts = sqlx::query_scalar!(
        r#"SELECT coalesce(md5(string_agg(a::text, '|' ORDER BY a.id)), '') AS "h!"
           FROM app.account a
           WHERE a.id IN (SELECT m.account_id FROM app.corporate_member m WHERE m.corporate_client_id = $1)"#,
        client_id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    out.push(("account (HR perusahaan)".into(), accounts));
    out
}

/// Menjalankan semua kasus; mengembalikan daftar pelanggaran (kosong = lolos).
async fn run_harness(h: &Harness<'_>, cases: &[Case]) -> Vec<String> {
    let mut v = Vec::new();
    let (a, b) = (h.attacker, h.victim);
    let a_token = hr_token(h.keys, a);
    let b_token = hr_token(h.keys, b);
    let patient = token(&h.keys.pasien, PASIEN_ISS, PASIEN_AUD, &a.subject);
    let admin = token(&h.keys.admin, ADMIN_ISS, ADMIN_AUD, &a.subject);
    let before = fingerprint(h.pool, b.client_id).await;

    let hr_cases: Vec<(&Case, Option<BodyFn>)> = cases
        .iter()
        .filter_map(|c| match c.probe {
            Probe::Hr { body } => Some((c, body)),
            Probe::Public { .. } | Probe::Shared { .. } => None,
        })
        .collect();
    let shared_cases: Vec<&Case> = cases
        .iter()
        .filter(|c| matches!(c.probe, Probe::Shared { .. }))
        .collect();

    for (c, body) in &hr_cases {
        let id = format!("{} {}", c.method, c.path);
        let (victim_path, has_params) = match fill_path(c.path, b) {
            Ok(p) => p,
            Err(e) => {
                v.push(e);
                continue;
            }
        };
        let own_body = body.map(|f| f(a));
        // 1. Token realm lain.
        for (realm, t) in [("pasien", &patient), ("admin", &admin)] {
            let r = send(
                h.addr,
                c.method,
                &victim_path,
                &bearer(t),
                own_body.as_ref(),
            )
            .await;
            if r.status != 401 {
                v.push(format!(
                    "{id}: token realm {realm} dijawab {} (harus 401)",
                    r.status
                ));
            }
        }
        // 2–3. HR A atas objek B, dengan ID B diselipkan di query dan isi.
        let attack_body = injected_body(own_body, b);
        let r = send(
            h.addr,
            c.method,
            &injected_query(&victim_path, b),
            &bearer(&a_token),
            attack_body.as_ref(),
        )
        .await;
        if has_params {
            let code =
                serde_json::from_str::<Value>(&r.body).unwrap_or(Value::Null)["metadata"]["rc"]
                    .clone();
            if r.status != 404 || code != json!("3001") {
                v.push(format!(
                    "{id}: objek perusahaan lain dijawab {} {code} (harus 404 3001)",
                    r.status
                ));
            }
        } else if r.status >= 500 {
            v.push(format!(
                "{id}: percobaan lintas perusahaan dijawab {}",
                r.status
            ));
        }
        let l = leaked(&r, b);
        if !l.is_empty() {
            v.push(format!(
                "{id}: respons ke perusahaan A memuat data perusahaan B {l:?}"
            ));
        }
    }

    // Data bersama (Probe::Shared): realm lain 401; HR A (dengan ID B diselipkan di query) dan HR B dijawab sama, tanpa
    // galat server dan tanpa data perusahaan lain.
    for c in &shared_cases {
        let id = format!("{} {}", c.method, c.path);
        let path = fill_shared(c.path);
        for (realm, t) in [("pasien", &patient), ("admin", &admin)] {
            let r = send(h.addr, c.method, &path, &bearer(t), None).await;
            if r.status != 401 {
                v.push(format!(
                    "{id}: token realm {realm} dijawab {} (harus 401)",
                    r.status
                ));
            }
        }
        let ra = send(
            h.addr,
            c.method,
            &injected_query(&path, b),
            &bearer(&a_token),
            None,
        )
        .await;
        let rb = send(h.addr, c.method, &path, &bearer(&b_token), None).await;
        if ra.status >= 500 || ra.status != rb.status {
            v.push(format!(
                "{id}: data bersama dijawab {} untuk perusahaan A dan {} untuk perusahaan B (harus sama, bukan 5xx)",
                ra.status, rb.status
            ));
        }
        for (r, other, who) in [(&ra, b, "A"), (&rb, a, "B")] {
            let l = leaked(r, other);
            if !l.is_empty() {
                v.push(format!(
                    "{id}: respons ke perusahaan {who} memuat data perusahaan lain {l:?}"
                ));
            }
        }
    }

    // 4. Data B tidak berubah oleh percobaan A.
    let after = fingerprint(h.pool, b.client_id).await;
    for ((table, x), (_, y)) in before.iter().zip(after.iter()) {
        if x != y {
            v.push(format!(
                "data perusahaan B di {table} berubah oleh percobaan perusahaan A"
            ));
        }
    }
    if before.len() != after.len() {
        v.push("daftar tabel korporat berubah selama harness".into());
    }

    // 5. Pembanding positif: B atas objeknya sendiri.
    for (c, body) in &hr_cases {
        let id = format!("{} {}", c.method, c.path);
        let Ok((own_path, _)) = fill_path(c.path, b) else {
            continue;
        };
        let own_body = body.map(|f| f(b));
        let r = send(
            h.addr,
            c.method,
            &own_path,
            &bearer(&b_token),
            own_body.as_ref(),
        )
        .await;
        if matches!(r.status, 401 | 403 | 404) || r.status >= 500 {
            v.push(format!(
                "{id}: pembanding positif (perusahaan B atas objeknya) dijawab {}; percobaan A tidak \
                 terbukti mengenai objek yang ada",
                r.status
            ));
        }
        let l = leaked(&r, a);
        if !l.is_empty() {
            v.push(format!(
                "{id}: respons ke perusahaan B memuat data perusahaan A {l:?}"
            ));
        }
    }
    v
}

// ===== perakitan =====

fn app_state(pool: &PgPool) -> AppState {
    let files = Arc::new(common::unused_file_storage());
    AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: pool.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(pool.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(pool.clone()),
        },
    )
    // A32-T13b: layanan pemulihan akses terpasang (flag mati tidak menutup rute HR, KEPUTUSAN-914); keyring tidak
    // dipakai jalur HR.
    .with_corporate_recovery(
        rs_backend::modules::corporate::api::CorporateRecoveryServices::new(
            Arc::new(
                crypto::Keyring::new(
                    identity_support::TestKek,
                    crypto::KeyringConfig {
                        system: crypto::System::RuangSehat,
                        cache_ttl: time::Duration::minutes(5),
                        cache_capacity: 8,
                    },
                    Arc::new(SystemClock) as Arc<dyn foundation::Clock>,
                )
                .unwrap(),
            ),
            false,
            rs_backend::modules::corporate::api::RecoveryTimings::MINIMUM,
        ),
    )
    // US-1908: pengaturan undangan lengkap (nilai uji), supaya kirim ulang mencapai pemeriksaan pesanan.
    .with_corporate_invitations(
        rs_backend::modules::corporate::api::CorporateInvitations::new(
            rs_backend::modules::corporate::api::InvitationSettings::new(
                rs_backend::modules::corporate::api::SendAfter::Paid,
                Some(72),
                Some(3),
                Some(50),
            )
            .unwrap(),
        ),
    )
    // CR-057 Paket 3: layanan pembayaran korporat mode SIMULASI (KEPUTUSAN-1773), supaya rute halaman bayar tiruan aktif
    // dan pembanding positif pembayaran mencapai objek. Tidak ada panggilan DOKU sungguhan.
    .with_corporate_payments(
        rs_backend::modules::corporate::api::CorporatePayments::simulated(
            pool.clone(),
            Arc::new(SystemClock),
            Arc::new(
                rs_backend::modules::payment::api::DokuSimulation::new(
                    pool.clone(),
                    "http://localhost:3002/tagihan/simulasi-pembayaran",
                )
                .unwrap(),
            ),
            60,
        )
        .unwrap(),
    )
}

/// Proses `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan).
async fn spawn_production(pool: &PgPool, keys: &TestKeys) -> SocketAddr {
    let auth = common::auth_state(keys, Arc::new(SystemClock));
    let directory = common::account_directory(pool.clone());
    common::spawn_app(app_state(pool), auth, directory.clone(), directory).await
}

// ----- router uji: endpoint contoh di atas corporate_member -----

const MEMBER_ROUTE: &str = "/v1/corporate/members/{corporate_member_id}";

#[derive(Clone)]
struct TestState {
    pool: PgPool,
}

fn render(e: CommonError) -> Response {
    envelope_response(e)
}

fn envelope_response(e: CommonError) -> Response {
    use authn::ErrorRenderer;
    EnvelopeRenderer::new(common::TYPE_BASE).render(e, foundation::CorrelationId::default())
}

struct MemberRow {
    id: Uuid,
    corporate_client_id: Uuid,
    job_title: Option<String>,
}

async fn member_by_id(pool: &PgPool, raw: &str) -> Option<MemberRow> {
    let id = Uuid::parse_str(raw).ok()?;
    sqlx::query_as!(
        MemberRow,
        "SELECT id, corporate_client_id, job_title FROM app.corporate_member \
         WHERE id = $1 AND deleted_at IS NULL",
        id
    )
    .fetch_optional(pool)
    .await
    .unwrap()
}

#[derive(Deserialize)]
struct JobTitle {
    job_title: String,
}

/// Isi sukses endpoint contoh, berformat ADR-034 seperti endpoint sungguhan.
fn sample_ok(data: Value) -> Response {
    Json(json!({ "metadata": { "rc": "0000", "message": "Berhasil" }, "data": data }))
        .into_response()
}

#[utoipa::path(get, path = "/v1/corporate/members", responses((status = 200)))]
async fn list_members(State(s): State<TestState>, scope: CorporateScope) -> Response {
    let ids = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_member WHERE corporate_client_id = $1 AND deleted_at IS NULL ORDER BY id",
        scope.corporate_client_id()
    )
    .fetch_all(&s.pool)
    .await
    .unwrap();
    sample_ok(json!({ "items": ids.iter().map(Uuid::to_string).collect::<Vec<_>>() }))
}

#[utoipa::path(get, path = "/v1/corporate/members/{corporate_member_id}", params(("corporate_member_id" = String, Path)), responses((status = 200)))]
async fn get_member(
    State(s): State<TestState>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let found = member_by_id(&s.pool, &raw).await;
    match corporate_object(&scope, MEMBER_ROUTE, found, |m| m.corporate_client_id) {
        Ok(m) => sample_ok(json!({ "id": m.id.to_string(), "job_title": m.job_title })),
        Err(e) => render(e.to_common_error()),
    }
}

#[utoipa::path(patch, path = "/v1/corporate/members/{corporate_member_id}", params(("corporate_member_id" = String, Path)), responses((status = 200)))]
async fn patch_member(
    State(s): State<TestState>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    Json(body): Json<JobTitle>,
) -> Response {
    let found = member_by_id(&s.pool, &raw).await;
    let m = match corporate_object(&scope, MEMBER_ROUTE, found, |m| m.corporate_client_id) {
        Ok(m) => m,
        Err(e) => return render(e.to_common_error()),
    };
    // Repository tetap memfilter dengan cakupan (pertahanan berlapis).
    sqlx::query!(
        "UPDATE app.corporate_member SET job_title = $1, updated_at = now() \
         WHERE id = $2 AND corporate_client_id = $3 AND deleted_at IS NULL",
        body.job_title,
        m.id,
        scope.corporate_client_id(),
    )
    .execute(&s.pool)
    .await
    .unwrap();
    sample_ok(json!({ "id": m.id.to_string() }))
}

#[utoipa::path(get, path = "/v1/corporate/company", responses((status = 200)))]
async fn company(scope: CorporateScope) -> Response {
    sample_ok(
        json!({ "id": scope.corporate_client_id().to_string(), "status": scope.client_status().as_str() }),
    )
}

// Varian bocor: cakupan diambil tetapi diabaikan.

#[utoipa::path(get, path = "/v1/corporate/members", responses((status = 200)))]
async fn leaky_list(State(s): State<TestState>, _scope: CorporateScope) -> Response {
    let ids = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_member WHERE deleted_at IS NULL ORDER BY id"
    )
    .fetch_all(&s.pool)
    .await
    .unwrap();
    sample_ok(json!({ "items": ids.iter().map(Uuid::to_string).collect::<Vec<_>>() }))
}

#[utoipa::path(get, path = "/v1/corporate/members/{corporate_member_id}", params(("corporate_member_id" = String, Path)), responses((status = 200)))]
async fn leaky_get(State(s): State<TestState>, _p: Principal, Path(raw): Path<String>) -> Response {
    match member_by_id(&s.pool, &raw).await {
        Some(m) => sample_ok(json!({ "id": m.id.to_string(), "job_title": m.job_title })),
        None => render(CommonError::NotFound),
    }
}

#[utoipa::path(patch, path = "/v1/corporate/members/{corporate_member_id}", params(("corporate_member_id" = String, Path)), responses((status = 200)))]
async fn leaky_patch(
    State(s): State<TestState>,
    _scope: CorporateScope,
    Path(raw): Path<String>,
    Json(body): Json<JobTitle>,
) -> Response {
    let Some(m) = member_by_id(&s.pool, &raw).await else {
        return render(CommonError::NotFound);
    };
    sqlx::query!(
        "UPDATE app.corporate_member SET job_title = $1, updated_at = now() WHERE id = $2",
        body.job_title,
        m.id,
    )
    .execute(&s.pool)
    .await
    .unwrap();
    // Tidak menggemakan ID: kebocoran ini hanya terdeteksi lewat sidik data B.
    sample_ok(json!({ "ok": true }))
}

fn job_title_body(_t: &Tenant) -> Value {
    json!({ "job_title": "HR Diubah Harness" })
}

const SAMPLE_CASES: &[Case] = &[
    Case {
        method: "GET",
        path: "/v1/corporate/company",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: "/v1/corporate/members",
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "GET",
        path: MEMBER_ROUTE,
        probe: Probe::Hr { body: None },
    },
    Case {
        method: "PATCH",
        path: MEMBER_ROUTE,
        probe: Probe::Hr {
            body: Some(job_title_body),
        },
    },
];

fn sample_router(leaky: bool) -> PolicyRouter<TestState> {
    let r = PolicyRouter::new().routes(
        Policy::corporate_hr_any_verification_state(),
        routes!(company),
    );
    if leaky {
        r.routes(Policy::corporate_hr(), routes!(leaky_list))
            .routes(Policy::corporate_hr(), routes!(leaky_get))
            .routes(Policy::corporate_hr(), routes!(leaky_patch))
    } else {
        r.routes(Policy::corporate_hr(), routes!(list_members))
            .routes(Policy::corporate_hr(), routes!(get_member))
            .routes(Policy::corporate_hr(), routes!(patch_member))
    }
}

/// Router uji dengan penegak sungguhan: validator token uji, resolver akun dan pembaca keanggotaan modul
/// `identity`/`corporate` di atas PostgreSQL.
async fn spawn_sample(pool: &PgPool, keys: &TestKeys, leaky: bool) -> SocketAddr {
    let auth = common::auth_state(keys, Arc::new(SystemClock));
    let directory = common::account_directory(pool.clone());
    let (router, _spec) = sample_router(leaky)
        .finish(
            Enforcement::new(
                auth,
                directory.clone(),
                directory,
                DenialSink::start(64, 1, None).unwrap(),
            )
            .with_corporate_scopes(Arc::new(CorporateDirectory::new(pool.clone()))),
        )
        .unwrap();
    let app = router
        .with_state(TestState { pool: pool.clone() })
        .layer(axum::middleware::from_fn(
            observability::correlation_middleware,
        ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { app.serve(listener, std::future::pending()).await.unwrap() });
    addr
}

// ===== test =====

// trace: US-1904 AC3 (H-18: harness wajib mencakup semua endpoint /v1/corporate)
#[test]
fn every_corporate_endpoint_is_registered_in_harness() {
    let registered = corporate_endpoints();
    let v = coverage_violations(&registered, PRODUCTION_CASES);
    assert!(v.is_empty(), "{v:#?}");
}

// trace: H-18 (harness gagal bila endpoint baru tidak terdaftar)
#[test]
fn coverage_check_rejects_unregistered_stale_and_mismatched_cases() {
    let key = |m: &str, p: &str| (m.to_string(), p.to_string());
    let registered = vec![
        (key("GET", MEMBER_ROUTE), Policy::corporate_hr()),
        (
            key("POST", "/v1/corporate/registrations"),
            Policy::Public(PublicReason::PublicContent),
        ),
    ];
    // Endpoint baru tanpa kasus.
    let v = coverage_violations(&registered, &[]);
    assert_eq!(v.len(), 2, "{v:?}");
    assert!(v.iter().all(|x| x.contains("belum terdaftar di harness")));
    // Lengkap dan cocok.
    let ok = [
        Case {
            method: "GET",
            path: MEMBER_ROUTE,
            probe: Probe::Hr { body: None },
        },
        Case {
            method: "POST",
            path: "/v1/corporate/registrations",
            probe: Probe::Public {
                reason: "pendaftaran perusahaan sebelum ada akun (US-1901)",
            },
        },
    ];
    assert!(coverage_violations(&registered, &ok).is_empty());
    // Kasus tanpa endpoint, kasus ganda, jenis tidak cocok, dan alasan publik kosong.
    let bad = [
        ok[0],
        ok[0],
        Case {
            method: "DELETE",
            path: MEMBER_ROUTE,
            probe: Probe::Hr { body: None },
        },
        Case {
            method: "POST",
            path: "/v1/corporate/registrations",
            probe: Probe::Hr { body: None },
        },
    ];
    let v = coverage_violations(&registered, &bad);
    assert!(v.iter().any(|x| x.contains("kasus ganda")), "{v:?}");
    assert!(
        v.iter().any(|x| x.contains("tanpa endpoint terdaftar")),
        "{v:?}"
    );
    assert!(v.iter().any(|x| x.contains("tidak cocok")), "{v:?}");
    let empty_reason = [
        ok[0],
        Case {
            method: "POST",
            path: "/v1/corporate/registrations",
            probe: Probe::Public { reason: " " },
        },
    ];
    assert_eq!(coverage_violations(&registered, &empty_reason).len(), 1);
}

// trace: US-1901 AC2, AC6, H-18 (perusahaan Menunggu verifikasi: endpoint dokumen HR benar-benar menjangkau objek
// perusahaannya, dan percobaan perusahaan lain tidak membocorkan atau mengubah apa pun)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_corporate_endpoints_do_not_leak_between_two_pending_companies() {
    let pool = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let a = seed_tenant_with(&pool, "PA", "pending_verification").await;
    let b = seed_tenant_with(&pool, "PB", "pending_verification").await;
    let addr = spawn_production(&pool, &keys).await;
    let h = Harness {
        addr,
        keys: &keys,
        pool: &pool,
        attacker: &a,
        victim: &b,
    };
    // Hanya endpoint yang berlaku untuk perusahaan Menunggu verifikasi (dokumen); endpoint anggota HR hanya untuk
    // perusahaan Aktif (403 di sini, sudah dicakup varian Aktif).
    let pending_cases: Vec<Case> = PRODUCTION_CASES
        .iter()
        .copied()
        .filter(|c| c.path.starts_with("/v1/corporate/document"))
        .collect();
    assert_eq!(pending_cases.len(), 4);
    let v = run_harness(&h, &pending_cases).await;
    assert!(v.is_empty(), "{v:#?}");
    // Pembanding positif benar-benar mengenai dokumen B: unduhan NIB HR B berhasil (bukan 409 status Aktif).
    let r = common::request_json(
        addr,
        "POST",
        "/v1/corporate/document-download-urls",
        &[&bearer(&hr_token(&keys, &b))],
        &json!({ "document_kind": "nib" }),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // HR A tidak pernah mendapat dokumen B (A punya NIB sendiri, URL-nya berbeda dan bukan milik B).
    let ra = common::request_json(
        addr,
        "POST",
        "/v1/corporate/document-download-urls",
        &[&bearer(&hr_token(&keys, &a))],
        &json!({ "document_kind": "nib" }),
    )
    .await;
    assert_eq!(ra.status, 200, "{}", ra.body);
    let file_b = b.ids.get("stored_file_id").unwrap().to_string();
    assert!(!ra.body.contains(&file_b));
}

// trace: US-1904 AC3, AC4 (proses api lengkap: semua kasus produksi + token korporat ditolak di luar namespace)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_corporate_endpoints_do_not_leak_between_two_companies() {
    let pool = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let a = seed_tenant(&pool, "A").await;
    let b = seed_tenant(&pool, "B").await;
    let addr = spawn_production(&pool, &keys).await;
    let h = Harness {
        addr,
        keys: &keys,
        pool: &pool,
        attacker: &a,
        victim: &b,
    };
    let v = run_harness(&h, PRODUCTION_CASES).await;
    assert!(v.is_empty(), "{v:#?}");

    // Token korporat HR aktif ditolak di semua endpoint terautentikasi di luar namespace korporat.
    let hr = bearer(&hr_token(&keys, &a));
    let others = non_corporate_authenticated_endpoints();
    assert!(!others.is_empty());
    for (method, path) in others {
        let concrete = fill_any(&path);
        let r = common::request(addr, &method, &concrete, &[&hr]).await;
        assert_eq!(r.status, 401, "{method} {path}: {}", r.body);
        assert_eq!(r.json()["metadata"]["rc"], "2001", "{method} {path}");
    }
}

/// Mengisi parameter path apa pun dengan UUID acak (penolakan realm terjadi sebelum handler).
fn fill_any(path: &str) -> String {
    let mut out = String::new();
    let mut in_param = false;
    for ch in path.chars() {
        match ch {
            '{' => {
                in_param = true;
                out.push_str(&new_id().to_string());
            }
            '}' => in_param = false,
            _ if in_param => {}
            _ => out.push(ch),
        }
    }
    out
}

// trace: US-1904 AC3 (mesin harness lolos untuk implementasi yang benar)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn harness_passes_correctly_scoped_sample_endpoints() {
    let pool = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let a = seed_tenant(&pool, "A").await;
    let b = seed_tenant(&pool, "B").await;
    let addr = spawn_sample(&pool, &keys, false).await;
    let h = Harness {
        addr,
        keys: &keys,
        pool: &pool,
        attacker: &a,
        victim: &b,
    };
    let v = run_harness(&h, SAMPLE_CASES).await;
    assert!(v.is_empty(), "{v:#?}");
    // Arah sebaliknya juga lolos.
    let h = Harness {
        attacker: &b,
        victim: &a,
        ..h
    };
    let v = run_harness(&h, SAMPLE_CASES).await;
    assert!(v.is_empty(), "{v:#?}");
}

// trace: H-18 (mesin harness mendeteksi setiap jenis kebocoran)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn harness_detects_leaky_sample_endpoints() {
    let pool = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let a = seed_tenant(&pool, "A").await;
    let b = seed_tenant(&pool, "B").await;
    let addr = spawn_sample(&pool, &keys, true).await;
    let h = Harness {
        addr,
        keys: &keys,
        pool: &pool,
        attacker: &a,
        victim: &b,
    };
    let v = run_harness(&h, SAMPLE_CASES).await;
    let has = |needle: &str| v.iter().any(|x| x.contains(needle));
    // Daftar tanpa filter: ID B bocor ke A.
    assert!(
        v.iter().any(|x| x.starts_with("GET /v1/corporate/members:")
            && x.contains("memuat data perusahaan B")),
        "{v:#?}"
    );
    // Baca tanpa pemeriksaan pemilik: bukan 404, dan ID B bocor.
    assert!(
        v.iter()
            .any(|x| x.starts_with(&format!("GET {MEMBER_ROUTE}:"))
                && x.contains("harus 404 3001")),
        "{v:#?}"
    );
    assert!(
        v.iter()
            .any(|x| x.starts_with(&format!("GET {MEMBER_ROUTE}:"))
                && x.contains("memuat data perusahaan B")),
        "{v:#?}"
    );
    // Ubah tanpa pemeriksaan pemilik: bukan 404, dan data B berubah (terdeteksi lewat sidik data).
    assert!(
        v.iter()
            .any(|x| x.starts_with(&format!("PATCH {MEMBER_ROUTE}:"))
                && x.contains("harus 404 3001")),
        "{v:#?}"
    );
    assert!(
        has("data perusahaan B di corporate_member berubah"),
        "{v:#?}"
    );
    // Endpoint yang benar di router yang sama tidak dilaporkan.
    assert!(
        !v.iter()
            .any(|x| x.starts_with("GET /v1/corporate/company:")),
        "{v:#?}"
    );
}

// trace: TD-34, US-1904 AC3 (sidik data mencakup akun HR perusahaan korban, termasuk keanggotaan dicabut)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fingerprint_detects_writes_to_victim_hr_accounts() {
    let pool = pool("RS_TEST_DB_APP_URL").await;
    let b = seed_tenant(&pool, "B").await;
    let before = fingerprint(&pool, b.client_id).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_reason = 'uji_harness', updated_at = now() \
         WHERE id = $1",
        b.account_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let after = fingerprint(&pool, b.client_id).await;
    let changed: Vec<&str> = before
        .iter()
        .zip(after.iter())
        .filter(|(x, y)| x != y)
        .map(|((t, _), _)| t.as_str())
        .collect();
    assert_eq!(changed, vec!["account (HR perusahaan)"]);
}

// trace: US-1904 AC5, US-1916 AC2, US-1901 AC6, M-51 (pembaca keanggotaan sungguhan di PostgreSQL)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn database_membership_and_company_status_gate_every_request() {
    let pool = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let a = seed_tenant(&pool, "A").await;
    let b = seed_tenant(&pool, "B").await;
    let addr = spawn_sample(&pool, &keys, false).await;
    let t = bearer(&hr_token(&keys, &a));
    let member_a = format!("/v1/corporate/members/{}", a.member_id);
    let code = |r: &Resp| r.json()["metadata"]["rc"].clone();
    let set_status = |status: &'static str| {
        let pool = pool.clone();
        let id = a.client_id;
        async move {
            sqlx::query!(
                "UPDATE app.corporate_client SET status = $1, updated_at = now() WHERE id = $2",
                status,
                id
            )
            .execute(&pool)
            .await
            .unwrap();
        }
    };

    let r = common::request(addr, "GET", "/v1/corporate/company", &[&t]).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"]["id"], json!(a.client_id.to_string()));

    for status in ["pending_verification", "rejected"] {
        set_status(status).await;
        let r = common::request(addr, "GET", "/v1/corporate/company", &[&t]).await;
        assert_eq!(
            (r.status, r.json()["data"]["status"].clone()),
            (200, json!(status))
        );
        let r = common::request(addr, "GET", &member_a, &[&t]).await;
        assert_eq!((r.status, code(&r)), (403, json!("2003")), "{status}");
    }
    set_status("inactive").await;
    for path in ["/v1/corporate/company", member_a.as_str()] {
        let r = common::request(addr, "GET", path, &[&t]).await;
        assert_eq!((r.status, code(&r)), (401, json!("2004")), "{path}");
    }
    set_status("active").await;
    assert_eq!(
        common::request(addr, "GET", &member_a, &[&t]).await.status,
        200
    );

    // Keanggotaan dipindah ke B (hapus lunak + sisip baru, M-51): permintaan berikutnya bercakupan B.
    sqlx::query!(
        "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji pindah' WHERE id = $1",
        a.member_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = common::request(addr, "GET", "/v1/corporate/company", &[&t]).await;
    assert_eq!((r.status, code(&r)), (401, json!("2001")));
    let moved = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        moved,
        a.account_id,
        b.client_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = common::request(addr, "GET", "/v1/corporate/company", &[&t]).await;
    assert_eq!(r.json()["data"]["id"], json!(b.client_id.to_string()));
    let r = common::request(
        addr,
        "GET",
        &format!("/v1/corporate/members/{}", b.member_id),
        &[&t],
    )
    .await;
    assert_eq!(r.status, 200);

    // Perusahaan terhapus lunak: tidak ada keanggotaan aktif.
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), delete_reason = 'uji hapus' WHERE id = $1",
        b.client_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = common::request(addr, "GET", "/v1/corporate/company", &[&t]).await;
    assert_eq!((r.status, code(&r)), (401, json!("2001")));

    // Akun HR nonaktif: 401 2004 (resolver akun, KU-10).
    let c = seed_tenant(&pool, "C").await;
    let tc = bearer(&hr_token(&keys, &c));
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        c.account_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = common::request(addr, "GET", "/v1/corporate/company", &[&tc]).await;
    assert_eq!((r.status, code(&r)), (401, json!("2004")));
}
