-- db/migrations/app/20261206100000_catalog_service_type_tax_treatment.sql
-- CR-047 Paket 1 (harga pesanan korporat): tanda kena/bebas PPN per jenis layanan (KEPUTUSAN-674), keputusan D2
-- (KEPUTUSAN-1140): kolom service_type.tax_treatment NULL/taxable/exempt. NULL = belum ditandai Keuangan, layanan
-- tidak dapat dipesan (gagal-tertutup); "bebas" berbeda dari tarif 0% (TD-120).
--
-- Modul kritis T1 (harga dan margin, file migrasi skema dan hak role database; ADR-003, ADR-008, ADR-015): review
-- DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md A7.8 (v1.7); docs/05-physical-schema.md §1, §11.2, §11.3; PRD AB-10a;
-- KEPUTUSAN-673, KEPUTUSAN-674, KEPUTUSAN-738, KEPUTUSAN-1140. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Expand murni (§11.3): satu kolom NULL tanpa nilai bawaan dan satu CHECK; baris lama tetap NULL (belum ditandai),
--   tidak ada pengisian otomatis karena tanda adalah keputusan Keuangan, bukan fakta yang boleh ditebak.
-- - Hak tidak berubah: rs_app sudah S,I,U tabel utuh (kelas M, T-06/T-07 menuntut hak tabel utuh); penulisan kolom ini
--   dibatasi ke sub-peran Keuangan di kebijakan endpoint dan use case (ADR-012 butir 1). Database Ruang Sehat tidak
--   memakai RLS (ADR-012, Alternatif "RLS juga di database Ruang Sehat" ditolak).
-- - Tanpa trigger: kembali ke NULL hanya membuat layanan tidak dapat dipesan (gagal-tertutup); API tidak menyediakannya.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206100000) THEN
    RAISE EXCEPTION 'migration order: version 20261206100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.service_type ADD COLUMN tax_treatment text NULL;
ALTER TABLE app.service_type ADD CONSTRAINT ck_service_type_tax_treatment
  CHECK (tax_treatment IS NULL OR tax_treatment IN ('taxable', 'exempt'));
