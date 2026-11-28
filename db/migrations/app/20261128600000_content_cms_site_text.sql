-- db/migrations/app/20261128600000_content_cms_site_text.sql
-- CR-043 (keputusan user, Telegram 2026-11-28 "A ya pindahkan"): teks pemasaran situs yang tadinya tetap di kode
-- (kartu mengambang hero, teks pita unduh bawaan dan per halaman, banner keamanan Kontak, nama tab layanan)
-- dipindah ke CMS supaya dapat diedit dari backoffice dengan alur yang sama (draf, pratinjau, jadwal, arsip, E-16).
--
-- Modul kritis T1 (file migrasi skema dan hak role database; ADR-003, ADR-008, ADR-021 butir 4): review DBA.
-- Sumber: migrasi 20261121100000_content_cms_content.sql (tabel dan pola halaman tetap); docs/04-data-dictionary.md
-- A15.4; docs/05-physical-schema.md §1, §4.1, §11.2, §11.3; PRD US-1101, US-1802; KEPUTUSAN-494 (teks mockup yang
-- disetujui user dipakai apa adanya); KEPUTUSAN-500 s.d. KEPUTUSAN-504.
-- Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Model (memperluas model CMS yang ada, bukan subsistem baru):
-- - content_type baru `site_text`: satu baris = satu slot teks situs. text_slot memilih slot (tujuh slot tetap),
--   text_fields = objek JSON datar berisi isian teks polos slot itu. Kunci dan batas panjang per slot divalidasi
--   aplikasi (domain.rs); DB menjaga bentuk (objek, nilai string, ukuran) sebagai pertahanan terakhir.
-- - Siklus hidup sama dengan halaman tetap: draf -> terjadwal -> berakhir/arsip; paling banyak satu versi terjadwal
--   tanpa batas akhir per slot (uqp_cms_content_text_slot_open), versi lama diberi batas akhir oleh service.
-- - Slot memetakan ke satu halaman situs (site_page) dan kanalnya selalu `site`; DB memaksa pemetaan itu.
-- - Hak tabel tidak berubah: GRANT tingkat tabel mencakup kolom baru; tanpa hak per kolom, tanpa DELETE.
-- - Expand murni (§11.3): dua kolom NULL baru dan CHECK diperlonggar; kode versi lama tidak membaca/menulisnya.
--   Kode lama yang menampilkan daftar konten harus mengabaikan jenis baru (jalur publik lama memakai `info_page`
--   per halaman; daftar publik umum disaring oleh kode baru).
-- - Data awal: tujuh baris tayang berisi teks persis yang selama ini ada di kode (teks mockup yang disetujui user,
--   KEPUTUSAN-494), supaya situs tampak sama sesudah perubahan dan editor memulai dari teks yang berlaku. Dibuat
--   oleh migrasi (bukan aksi admin), sehingga tanpa created_by dan tanpa event audit; perubahan berikutnya lewat
--   CMS tercatat E-16/E-... seperti konten lain. Waktu mulai tetap di masa lalu supaya langsung tayang.

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261128600000) THEN
    RAISE EXCEPTION 'migration order: version 20261128600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.cms_content
  ADD COLUMN text_slot   text  NULL,
  ADD COLUMN text_fields jsonb NULL;

ALTER TABLE app.cms_content DROP CONSTRAINT ck_cms_content_content_type;
ALTER TABLE app.cms_content ADD CONSTRAINT ck_cms_content_content_type
  CHECK (content_type IN ('banner','info_page','article','promo','site_text'));

ALTER TABLE app.cms_content
  ADD CONSTRAINT ck_cms_content_text_slot CHECK (text_slot IN
    ('hero_cards','download_band_default','download_band_services','download_band_contact',
     'download_band_for_business','security_banner','service_tabs')),
  -- Slot dan isiannya hanya untuk jenis site_text, dan wajib ada untuk jenis itu.
  ADD CONSTRAINT ck_cms_content_site_text_shape CHECK (
    (content_type = 'site_text') = (text_slot IS NOT NULL)
    AND (content_type = 'site_text') = (text_fields IS NOT NULL)),
  -- Teks situs: kanal situs saja, tanpa gambar, tautan, isi Markdown, atau kategori.
  ADD CONSTRAINT ck_cms_content_site_text_channel CHECK (
    content_type <> 'site_text'
    OR (channel = 'site' AND body IS NULL AND category IS NULL AND image_file_id IS NULL
        AND link_target_type IS NULL)),
  -- Pemetaan slot -> halaman situs (satu sumber kebenaran: domain.rs TextSlot::page, diuji sama).
  ADD CONSTRAINT ck_cms_content_site_text_page CHECK (
    text_slot IS NULL OR site_page IS NOT DISTINCT FROM CASE text_slot
      WHEN 'hero_cards' THEN 'home'
      WHEN 'download_band_default' THEN 'download_app'
      WHEN 'download_band_services' THEN 'services'
      WHEN 'download_band_contact' THEN 'contact'
      WHEN 'download_band_for_business' THEN 'for_business'
      WHEN 'security_banner' THEN 'contact'
      WHEN 'service_tabs' THEN 'services' END),
  -- Bentuk isian: objek JSON, ukuran terbatas (pertahanan terakhir; batas per kunci di aplikasi).
  ADD CONSTRAINT ck_cms_content_text_fields_shape CHECK (
    text_fields IS NULL
    OR (jsonb_typeof(text_fields) = 'object' AND octet_length(text_fields::text) <= 4000
        AND NOT jsonb_path_exists(text_fields, 'strict $.* ? (@.type() != "string")')));

-- US-1802 AC2 untuk slot: satu versi terjadwal tanpa batas akhir per slot.
CREATE UNIQUE INDEX uqp_cms_content_text_slot_open
  ON app.cms_content (text_slot)
  WHERE deleted_at IS NULL AND content_type = 'site_text' AND editorial_status = 'scheduled'
    AND publish_end_at IS NULL AND text_slot IS NOT NULL;
-- Jalur publik teks situs (satu query atas seluruh slot yang tayang).
CREATE INDEX ix_cms_content_text_slot_status_start
  ON app.cms_content (text_slot, editorial_status, publish_start_at)
  WHERE deleted_at IS NULL AND text_slot IS NOT NULL;

-- Data awal: teks persis dari kode situs sebelum CR-043 (KEPUTUSAN-494).
INSERT INTO app.cms_content
  (id, title, content_type, editorial_status, channel, site_page, text_slot, text_fields, publish_start_at)
VALUES
  ('0193a3d0-0000-7000-8000-000000000001', 'Kartu mengambang hero Beranda', 'site_text', 'scheduled', 'site', 'home', 'hero_cards',
   jsonb_build_object('card1_label', 'Chat & Video Privat', 'card1_value', 'Resep digital resmi',
                      'card2_label', 'Biaya MCU terlihat awal', 'card2_value', '100% Transparan'),
   '2026-11-28 00:00:00+07'),
  ('0193a3d0-0000-7000-8000-000000000002', 'Pita unduh bawaan', 'site_text', 'scheduled', 'site', 'download_app', 'download_band_default',
   jsonb_build_object('title', 'Mulai hidup lebih sehat bersama Ruang Sehat',
                      'text', 'Tersedia gratis untuk perangkat Android dan iOS. Semua layanan kesehatan terpadu dalam genggaman.'),
   '2026-11-28 00:00:00+07'),
  ('0193a3d0-0000-7000-8000-000000000003', 'Pita unduh halaman Layanan', 'site_text', 'scheduled', 'site', 'services', 'download_band_services',
   jsonb_build_object('title', 'Semua layanan dipesan dan dipakai di aplikasi Ruang Sehat',
                      'text', 'Unduh aplikasi untuk mulai. Tersedia gratis untuk perangkat Android dan iOS.'),
   '2026-11-28 00:00:00+07'),
  ('0193a3d0-0000-7000-8000-000000000004', 'Pita unduh halaman Kontak', 'site_text', 'scheduled', 'site', 'contact', 'download_band_contact',
   jsonb_build_object('title', 'Ajukan keluhan lebih cepat lewat aplikasi',
                      'text', 'Pantau status penanganan keluhan langsung dari aplikasi Ruang Sehat di Android dan iOS.'),
   '2026-11-28 00:00:00+07'),
  ('0193a3d0-0000-7000-8000-000000000005', 'Pita unduh halaman Untuk Perusahaan', 'site_text', 'scheduled', 'site', 'for_business', 'download_band_for_business',
   jsonb_build_object('title', 'Aplikasi Ruang Sehat untuk peserta',
                      'text', 'Karyawan menerima undangan lewat email dan memakai aplikasi Ruang Sehat untuk jadwal serta hasil pemeriksaan.'),
   '2026-11-28 00:00:00+07'),
  ('0193a3d0-0000-7000-8000-000000000006', 'Banner keamanan halaman Kontak', 'site_text', 'scheduled', 'site', 'contact', 'security_banner',
   jsonb_build_object('title', 'Jaga keamanan akun Anda',
                      'text', 'Demi keamanan, jangan pernah mengirim password, kode OTP, atau nomor kartu Anda kepada siapa pun, termasuk kepada tim Ruang Sehat.'),
   '2026-11-28 00:00:00+07'),
  ('0193a3d0-0000-7000-8000-000000000007', 'Nama tab layanan', 'site_text', 'scheduled', 'site', 'services', 'service_tabs',
   jsonb_build_object('all', 'Semua', 'all_services', 'Semua layanan', 'consultation', 'Konsultasi',
                      'clinic_lab', 'Klinik & Lab', 'home_shopping', 'Home & Belanja'),
   '2026-11-28 00:00:00+07');
