//! Modul Ruang Sehat (coding-standards §1.3): `platform` (kode modul 17; endpoint kesehatan F1-T11,
//! berkas F1-T29), `identity` (kode modul 01; pengambil event Keycloak F1-T34, resolver akun dan
//! pencabutan sesi F1-T33), `profile` (kode modul 02; pemilik penerima layanan untuk relasi
//! kepemilikan F1-T38), `privacy` (kode modul 15; teks persetujuan F1-T49), `content_support` (kode modul 11; CMS dan konten publik
//! F1-T92-T94, F1-T111), `audit_log` (kode modul 14; halaman Audit Log US-1502), `corporate` (modul Korporat; cakupan
//! tenant perusahaan F1-T100), dan `catalog` (kode modul 05; master jenis layanan, harga rekanan, katalog korporat,
//! CR-047 C8 dan US-1905), `payment` (kode modul 08; port adaptor payment gateway dan verifikasi notifikasi
//! DOKU, US-802 slice 1), `notification` (kode modul 10; email notifikasi pasien US-1001), `practitioner` (kode modul 03;
//! profil dan nomor izin tenaga kesehatan, US-202 bagian B1), dan `integration_gateway` (kode modul 13; Partner
//! Integration API v1, US-1401 dan US-1402), `ordering` (kode modul 06 Pemesanan; pendaftaran klinik/lab US-402), dan
//! `lab_result` (kode modul 09 Hasil lab; PDF hasil lab dari rekanan dan unduhan pasien, US-901 slice 1 dan US-902), dan
//! `consultation` (kode modul 07 Konsultasi; sesi konsultasi per pesanan, US-304 paket 1, ADR-038).
//! Modul bisnis lain menyusul di task masing-masing.

pub mod audit_log;
pub mod catalog;
pub mod consultation;
pub mod content_support;
pub mod corporate;
pub mod identity;
pub mod integration_gateway;
pub mod lab_result;
pub mod notification;
pub mod ordering;
pub mod payment;
pub mod platform;
pub mod practitioner;
pub mod privacy;
pub mod profile;
