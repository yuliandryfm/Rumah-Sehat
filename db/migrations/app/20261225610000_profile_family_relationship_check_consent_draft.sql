-- db/migrations/app/20261225610000_profile_family_relationship_check_consent_draft.sql
-- US-108 (profil anggota keluarga), keputusan owner 2026-12-24. Dua perubahan:
-- 1. TD-1904, KEPUTUSAN-2806: daftar hubungan anggota keluarga final = child, spouse, parent, other (Anak, Suami/Istri,
--    Orang tua, Lainnya; usulan wireframe A04 dikukuhkan). CHECK `ck_care_recipient_relationship_code` mengunci daftar
--    itu (DD A2.2). NULL tetap untuk pemilik akun (CHECK lama `ck_care_recipient_relationship` tidak berubah). Kode
--    yang sama di `apps/rs-backend/src/modules/profile/family_rules.rs` (`Relationship`).
-- 2. TD-1903, KEPUTUSAN-2805: versi teks DRAF 0.2 pernyataan pemilik akun untuk anggota keluarga dewasa
--    (`family_adult_statement`) dan persetujuan orang tua/wali untuk anak (`guardian_consent`), masing-masing satu
--    butir wajib (pola seed 20261216410000 dan 20261217600000, KEPUTUSAN-289). Disusun Claude dari PRD (US-108 AC1-AC3,
--    AB-03, AB-04, US-109 AC3, BR-104) dan UU 27/2022 sebatas kutipan yang tercatat di docs/sources.md SRC-15 (Pasal 4
--    ayat (2), Pasal 5-13, Pasal 20, Pasal 25). Tetap bertanda DRAF (`draft_notice` dan awalan [DRAF]) sampai disetujui
--    tim legal (L-08), Petugas PDP, dan owner: production menolak menyajikan dan menerima persetujuan atas versi draf
--    (DraftPolicy::Reject). Retensi dan jangka waktu pemrosesan menunggu PT-24 [TIDAK DIKETAHUI]; kontak Ruang Sehat
--    menunggu penetapan. Versi 0.1-draf tetap ada (bukti lama merujuknya); 0.2 menjadi versi berlaku karena
--    effective_from lebih baru.
--
-- Modul kritis T1 (persetujuan dan hak subjek data EP-16, data identitas, file migrasi ADR-008): review DBA + legal.
-- Kunci (§11.3): ALTER care_recipient mengambil ACCESS EXCLUSIVE sesaat untuk ADD CONSTRAINT NOT VALID, lalu VALIDATE
-- (SHARE UPDATE EXCLUSIVE, pola 20261225200000) di bawah lock_timeout 5 detik; sisanya INSERT data rujukan.
-- effective_from = now() + 1 detik supaya penerbitan di transaksi yang sama lolos effective_lock (alasan di seed
-- 20261126200000). ID tetap (UUIDv7 literal); tanpa data pribadi. Maju saja (ADR-019).
-- Sumber: DD A2.2, A3.1, A3.2; PRD US-108, AB-03, AB-04, L-08; docs/decision-log.md KEPUTUSAN-2804..2806.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225610000) THEN
    RAISE EXCEPTION 'migration order: version 20261225610000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. TD-1904: daftar hubungan final (KEPUTUSAN-2806).
ALTER TABLE app.care_recipient
  ADD CONSTRAINT ck_care_recipient_relationship_code
    CHECK (relationship IN ('child','spouse','parent','other')) NOT VALID;
ALTER TABLE app.care_recipient VALIDATE CONSTRAINT ck_care_recipient_relationship_code;

-- 2. TD-1903: teks DRAF 0.2 (KEPUTUSAN-2805).
INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from)
VALUES
(
  '01a2008d-7400-7000-8000-000000000c05',
  'family_adult_statement',
  '0.2-draf',
  $json${
  "format": "rs-consent-text/1",
  "draft_notice": "DRAF 0.2: disusun dari PRD US-108 dan AB-04, belum ditinjau. Wajib disetujui tim legal (L-08), Petugas PDP, dan owner sebelum go-live; retensi dan jangka waktu pemrosesan menunggu PT-24. Versi final terbit sebagai versi baru.",
  "sections": [
    {"code": "legal_basis", "title": "(a) Dasar hukum pemrosesan", "body": "[DRAF] Data pribadi anggota keluarga Anda diproses berdasarkan persetujuan yang sah secara eksplisit (Undang-Undang Nomor 27 Tahun 2022 tentang Pelindungan Data Pribadi, Pasal 20). Sebagai pemilik akun, Anda menyatakan telah mendapat persetujuan itu dari anggota keluarga yang bersangkutan, dan pernyataan Anda disimpan sebagai bukti. Kecukupan cara ini menunggu konfirmasi tim legal."},
    {"code": "purpose", "title": "(b) Tujuan pemrosesan", "body": "[DRAF] Memverifikasi identitas anggota keluarga Anda dan memungkinkan Anda memesankan layanan Ruang Sehat untuknya, seperti konsultasi online, pendaftaran klinik dan lab, serta home visit."},
    {"code": "data_types", "title": "(c) Jenis dan relevansi data yang diproses", "body": "[DRAF] Nama lengkap, hubungan dengan Anda, tanggal lahir, jenis kelamin, NIK, dan foto KTP anggota keluarga. Data ini diperlukan untuk memastikan layanan diberikan kepada orang yang benar. Data kesehatan dari layanan yang Anda pesankan termasuk data pribadi yang bersifat spesifik (UU 27/2022 Pasal 4 ayat (2))."},
    {"code": "document_retention", "title": "(d) Jangka waktu retensi dokumen yang memuat data pribadi", "body": "[DRAF] Teks bagian ini menunggu PT-24."},
    {"code": "collected_information", "title": "(e) Rincian informasi yang dikumpulkan", "body": "[DRAF] Isian formulir anggota keluarga, foto KTP yang Anda unggah, serta catatan pernyataan ini (versi teks, waktu, dan akun Anda) yang disimpan sebagai bukti persetujuan."},
    {"code": "processing_period", "title": "(f) Jangka waktu pemrosesan", "body": "[DRAF] Teks bagian ini menunggu PT-24."},
    {"code": "subject_rights", "title": "(g) Hak subjek data", "body": "[DRAF] Anggota keluarga Anda memiliki hak sebagai subjek data pribadi sesuai UU 27/2022 Pasal 5 sampai Pasal 13. Anda dapat menghapus anggota keluarga ini dari akun Anda kapan saja; riwayat layanan yang sudah ada tetap disimpan sesuai ketentuan retensi. Cara anggota keluarga dewasa mengajukan haknya sendiri menunggu konfirmasi tim legal."}
  ],
  "contact": {"title": "Kontak Ruang Sehat", "body": "[DRAF] Kontak Ruang Sehat menunggu penetapan sebelum go-live."}
}$json$,
  now() + interval '1 second'
),
(
  '01a2008d-7400-7000-8000-000000000c07',
  'guardian_consent',
  '0.2-draf',
  $json${
  "format": "rs-consent-text/1",
  "draft_notice": "DRAF 0.2: disusun dari PRD US-108, AB-03, AB-04, dan BR-104, belum ditinjau. Wajib disetujui tim legal (L-08), Petugas PDP, dan owner sebelum go-live; retensi dan jangka waktu pemrosesan menunggu PT-24. Versi final terbit sebagai versi baru.",
  "sections": [
    {"code": "legal_basis", "title": "(a) Dasar hukum pemrosesan", "body": "[DRAF] Data pribadi anak diproses dengan persetujuan orang tua anak dan/atau wali anak (Undang-Undang Nomor 27 Tahun 2022 tentang Pelindungan Data Pribadi, Pasal 25). Dengan mencentang persetujuan di bawah, Anda memberikan persetujuan itu sebagai orang tua/wali, dan persetujuan Anda disimpan sebagai bukti. Kecukupan cara ini menunggu konfirmasi tim legal."},
    {"code": "purpose", "title": "(b) Tujuan pemrosesan", "body": "[DRAF] Memverifikasi identitas anak Anda dan memungkinkan Anda memesankan layanan Ruang Sehat untuknya, seperti konsultasi online, pendaftaran klinik dan lab, serta home visit."},
    {"code": "data_types", "title": "(c) Jenis dan relevansi data yang diproses", "body": "[DRAF] Nama lengkap, hubungan dengan Anda, tanggal lahir, jenis kelamin, NIK anak, dan foto Kartu Keluarga yang memuat Anda sebagai orang tua/wali. Data ini diperlukan untuk memastikan layanan diberikan kepada anak yang benar dan bahwa Anda orang tua/walinya. Data anak dan data kesehatan termasuk data pribadi yang bersifat spesifik (UU 27/2022 Pasal 4 ayat (2))."},
    {"code": "document_retention", "title": "(d) Jangka waktu retensi dokumen yang memuat data pribadi", "body": "[DRAF] Teks bagian ini menunggu PT-24."},
    {"code": "collected_information", "title": "(e) Rincian informasi yang dikumpulkan", "body": "[DRAF] Isian formulir anggota keluarga, foto Kartu Keluarga yang Anda unggah, serta catatan persetujuan ini (versi teks, waktu, dan akun Anda) yang disimpan sebagai bukti persetujuan."},
    {"code": "processing_period", "title": "(f) Jangka waktu pemrosesan", "body": "[DRAF] Teks bagian ini menunggu PT-24."},
    {"code": "subject_rights", "title": "(g) Hak subjek data", "body": "[DRAF] Anak memiliki hak sebagai subjek data pribadi sesuai UU 27/2022 Pasal 5 sampai Pasal 13. Anda dapat menghapus anak dari akun Anda kapan saja; riwayat layanan yang sudah ada tetap disimpan sesuai ketentuan retensi. Saat anak genap 17 tahun, Ruang Sehat meminta Anda mengajukan KTP-nya, dan layanan tetap dapat dipesan. Pelaksanaan hak atas nama anak dan perlakuan saat anak menjadi dewasa menunggu konfirmasi tim legal."}
  ],
  "contact": {"title": "Kontak Ruang Sehat", "body": "[DRAF] Kontak Ruang Sehat menunggu penetapan sebelum go-live."}
}$json$,
  now() + interval '1 second'
);

INSERT INTO app.consent_item (id, consent_text_version_id, item_code, label, is_primary, is_required, sort_order)
VALUES
(
  '01a2008d-7400-7000-8000-000000000c06',
  '01a2008d-7400-7000-8000-000000000c05',
  'family_adult_statement',
  '[DRAF] Saya menyatakan bahwa anggota keluarga ini telah memberikan persetujuan kepada saya untuk mendaftarkan dan memproses data pribadinya di Ruang Sehat sesuai penjelasan di atas.',
  true,
  true,
  1
),
(
  '01a2008d-7400-7000-8000-000000000c08',
  '01a2008d-7400-7000-8000-000000000c07',
  'guardian_consent',
  '[DRAF] Saya orang tua/wali anak ini sebagaimana tercantum di Kartu Keluarga yang saya unggah, dan saya memberikan persetujuan pemrosesan data pribadi anak ini di Ruang Sehat sesuai penjelasan di atas.',
  true,
  true,
  1
);

UPDATE app.consent_text_version
   SET published_at = now(), updated_at = now()
 WHERE id IN ('01a2008d-7400-7000-8000-000000000c05', '01a2008d-7400-7000-8000-000000000c07');
