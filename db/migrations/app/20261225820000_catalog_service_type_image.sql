-- db/migrations/app/20261225820000_catalog_service_type_image.sql
-- KEPUTUSAN-1471 (`[USER]` Telegram 2026-12-07 01:55 UTC, Q-IMG = A), TD-580: gambar paket per jenis layanan diunggah
-- Super Admin di Back Office dan berlaku untuk semua rekanan yang menyediakan layanan itu (kartu katalog korporat
-- gaya OTA). Kolom baru `service_type.image_file_id` (uuid NULL, FK -> stored_file) = gambar yang sedang dipakai;
-- NULL = belum ada gambar, kartu memakai ilustrasi bawaan (KEPUTUSAN-1575).
--
-- Ketentuan:
-- - Expand (docs/05-physical-schema.md §11.3): kolom NULL tanpa nilai bawaan (tanpa penulisan ulang tabel); baris lama
--   tetap NULL. Tabel kelas M (ADR-003): mengganti atau melepas gambar = UPDATE kolom ini (dicatat E-14 oleh
--   aplikasi); berkas lama dihapus lunak di `stored_file` pada transaksi yang sama.
-- - Berkas ada di bucket `public_catalog` (ADR-018 butir 1: foto layanan katalog, tanpa data pribadi), kategori
--   `service_type_image`, JPG/PNG hasil kode ulang tanpa metadata. Bucket tetap privat; gambar disajikan backend hanya
--   untuk jenis layanan yang belum terhapus (pola ADR-027 butir 5).
-- - FK tanpa CASCADE (§4.1 butir 4). Index unik parsial: satu berkas hanya dipakai satu jenis layanan (setiap unggahan
--   menghasilkan `stored_file` baru) sekaligus melayani pencarian "berkas ini gambar jenis layanan mana" saat gambar
--   disajikan. Tabel master kecil (puluhan baris saat go-live), jadi CREATE INDEX biasa di dalam transaksi (§11.3).
-- - Hak tidak berubah: rs_app sudah SELECT, INSERT, UPDATE seluruh kolom `service_type`; rs_privacy_worker SELECT
--   (kolom ini bukan data pribadi).
-- - Kunci: ADD COLUMN NULL + ADD CONSTRAINT FK mengambil ACCESS EXCLUSIVE singkat pada service_type dan SHARE ROW
--   EXCLUSIVE pada stored_file; FK divalidasi atas kolom yang seluruhnya NULL.
--
-- Modul kritis T1 (file migrasi ADR-008): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225820000) THEN
    RAISE EXCEPTION 'migration order: version 20261225820000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.service_type
  ADD COLUMN image_file_id uuid NULL;

ALTER TABLE app.service_type
  ADD CONSTRAINT fk_service_type_image_file_id
    FOREIGN KEY (image_file_id) REFERENCES app.stored_file (id);

CREATE UNIQUE INDEX uqp_service_type_image_file_id
  ON app.service_type (image_file_id) WHERE image_file_id IS NOT NULL;   -- [SRC-33]
