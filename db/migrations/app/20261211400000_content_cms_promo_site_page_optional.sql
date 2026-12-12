-- db/migrations/app/20261211400000_content_cms_promo_site_page_optional.sql
-- TD-668 Q2 (jawaban pemilik, Telegram 2026-12-11, opsi A): halaman situs tujuan tidak lagi wajib untuk promo.
-- Promo kanal situs tampil di Beranda dan /promo tanpa melihat site_page (CR-058, KEPUTUSAN-1705), sehingga
-- isian itu disembunyikan di form CMS untuk promo dan validasi backend (domain.rs) menjadikannya opsional.
--
-- Modul kritis T1 (file migrasi skema dan hak role database; ADR-003, ADR-008, ADR-021 butir 4): review DBA.
-- Sumber: migrasi 20261121100000_content_cms_content.sql (ck_cms_content_channel_site_page); docs/05-physical-schema.md
-- §11.2, §11.3; PRD US-1802 AC1.
-- Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Perubahan (expand murni, §11.3: CHECK diperlonggar hanya untuk promo, kode versi lama tetap menulis baris sah):
-- - Kanal aplikasi saja: site_page tetap wajib kosong (semua jenis).
-- - Kanal memuat situs: site_page tetap wajib terisi untuk semua jenis selain promo; promo boleh kosong atau terisi.
-- - Hak tabel, indeks, dan data tidak berubah. Baris yang ada sudah memenuhi aturan baru (aturan lama lebih ketat),
--   sehingga ADD CONSTRAINT memvalidasi tanpa perlu perbaikan data.

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261211400000) THEN
    RAISE EXCEPTION 'migration order: version 20261211400000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.cms_content DROP CONSTRAINT ck_cms_content_channel_site_page;
ALTER TABLE app.cms_content ADD CONSTRAINT ck_cms_content_channel_site_page CHECK (
  (channel <> 'app' OR site_page IS NULL)
  AND (channel = 'app' OR site_page IS NOT NULL OR content_type = 'promo'));
