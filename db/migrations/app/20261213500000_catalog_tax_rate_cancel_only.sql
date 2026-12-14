-- db/migrations/app/20261213500000_catalog_tax_rate_cancel_only.sql
-- US-812 AC4 (PB-21, CR-013): syarat K-2 review keamanan EN-24 sebelum endpoint tulis tarif PPN (TD-123 butir (2)):
-- baris tarif mendatang tidak dapat diubah kecuali dibatalkan satu arah, aktor pembatal wajib, dan baris yang sudah
-- dibatalkan tidak dapat diaktifkan kembali atau diubah lagi. Sebelumnya `util.fn_effective_row_lock` saja yang menjaga
-- `tax_rate`, sehingga baris mendatang masih dapat diubah nilainya (kasus positif lama "tarif mendatang boleh diubah" di
-- db/test/tabel-app-a6.sql, kini negatif).
--
-- Modul kritis T1 (harga dan pajak ADR-015; file migrasi dan hak role ADR-008): review DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md §0.8 butir 2 (pembatalan baris mendatang = hapus lunak), A6.8;
-- docs/05-physical-schema.md §4.2 (3), §4.11, §11.2, §11.3; PRD US-812 AC4, AB-17; backlog TD-123 (K-2). Maju saja
-- (ADR-019).
--
-- Ketentuan:
-- - Trigger khusus tabel ini (app.fn_tax_rate_cancel_only), bukan perubahan fungsi util bersama: perubahan pola util untuk
--   semua tabel berlaku-mulai adalah task terpisah dengan review DBA dan keamanan (TD-123 butir (1), K-1).
-- - Hanya UPDATE yang mengubah deleted_at dari NULL menjadi terisi, dengan deleted_by dan delete_reason terisi, yang
--   diterima; id, created_at, created_by, tax_code, rate_bp, dan effective_from tidak boleh berubah. Baris terhapus
--   lunak tidak dapat di-UPDATE sama sekali (tanpa pengaktifan kembali). Baris yang sudah berlaku tetap ditolak
--   util.fn_effective_row_lock (trigger yang sudah ada, tidak diubah).
-- - Penjaga waktu "belum berlaku" saat membatalkan memakai clock_timestamp() di aplikasi (pola KEPUTUSAN-1727) dan
--   trigger util sebagai lapis terakhir; trigger ini tidak menilai waktu.
-- - Nama tg_tax_rate_update_cancel_only sengaja diurutkan sesudah tg_tax_rate_effective_lock (trigger BEFORE berjalan
--   menurut urutan nama), sehingga baris yang sudah berlaku tetap ditolak dengan galat effective_row_locked.
-- - Kunci (§11.3): CREATE FUNCTION baru + CREATE TRIGGER pada tabel kecil (ShareRowExclusiveLock singkat), tanpa
--   perubahan data.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261213500000) THEN
    RAISE EXCEPTION 'migration order: version 20261213500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE FUNCTION app.fn_tax_rate_cancel_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF OLD.deleted_at IS NOT NULL THEN
    RAISE EXCEPTION 'tax_rate_cancelled: id=% already cancelled', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF NEW.deleted_at IS NULL OR NEW.deleted_by IS NULL OR NEW.delete_reason IS NULL THEN
    RAISE EXCEPTION 'tax_rate_cancel_only: id=% only cancellation with actor and reason is allowed', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.tax_code IS DISTINCT FROM OLD.tax_code
     OR NEW.rate_bp IS DISTINCT FROM OLD.rate_bp
     OR NEW.effective_from IS DISTINCT FROM OLD.effective_from THEN
    RAISE EXCEPTION 'tax_rate_cancel_only: id=% value columns are immutable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_tax_rate_cancel_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_tax_rate_cancel_only() IS
  'Tarif PPN: UPDATE hanya pembatalan satu arah dengan aktor dan alasan; nilai tidak dapat diubah (US-812 AC4, TD-123 K-2)';

CREATE TRIGGER tg_tax_rate_update_cancel_only
  BEFORE UPDATE ON app.tax_rate
  FOR EACH ROW EXECUTE FUNCTION app.fn_tax_rate_cancel_only();
