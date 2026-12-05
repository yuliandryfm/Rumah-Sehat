-- db/migrations/app/20261205500000_corporate_access_recovery_flag_state.sql
-- A32-T13b bagian 3e (rancangan A32-T13 R3.1; KEPUTUSAN-914, -968): status flag `CORPORATE_RECOVERY_ENABLED` yang
-- terlihat worker, supaya eksekusi pemulihan menunggu satu masa tunggu penuh sejak flag DINYALAKAN ULANG:
-- syarat eksekusi `now() >= max(approval.created_at, enabled_at) + masa tunggu` (semua jam server).
-- - corporate_access_recovery_flag_state (O): tepat satu baris (`singleton` UNIQUE + CHECK true). Worker menulis
--   `enabled` saat start (upsert). `enabled_at` TIDAK dapat diisi pemanggil: trigger BEFORE INSERT/UPDATE mengisinya
--   `now()` pada transisi mati->hidup (atau sisipan pertama dengan hidup), mempertahankannya selama tetap hidup, dan
--   mengosongkannya saat mati. Dengan begitu `rs_app` tidak dapat memundurkan waktu penyalaan untuk memperpendek
--   masa tunggu (pola jam server KEPUTUSAN-931/966). Baris tidak ada atau `enabled_at` NULL = eksekusi ditolak
--   (gagal-tertutup, R3.1 (c)).
-- - Keputusan penyimpanan: orkestrator (KEPUTUSAN-968; usulan "tabel O satu baris" rancangan R3.1, review DBA).
--
-- Modul kritis T1 (file migrasi skema dan hak role): review DBA + keamanan. Maju saja (ADR-019). Tabel baru kecil;
-- kunci (§11.3) hanya pada tabel baru. Hak: standar kelas O (rs_app S, I, U, D; T-06). Pengamannya trigger: nilai
-- `enabled_at` dari pemanggil selalu ditimpa, jadi UPDATE/DELETE+INSERT oleh rs_app hanya dapat MEMAJUKAN waktu
-- penyalaan (masa tunggu makin panjang) atau menghapus baris (eksekusi ditolak, gagal-tertutup).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205500000) THEN
    RAISE EXCEPTION 'migration order: version 20261205500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.corporate_access_recovery_flag_state (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  singleton  boolean     NOT NULL DEFAULT true,
  enabled    boolean     NOT NULL,
  enabled_at timestamptz NULL,
  updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_access_recovery_flag_state PRIMARY KEY (id),
  CONSTRAINT uq_car_flag_state_singleton UNIQUE (singleton),
  CONSTRAINT ck_car_flag_state_singleton CHECK (singleton),
  CONSTRAINT ck_car_flag_state_enabled_at CHECK (enabled = (enabled_at IS NOT NULL))
);
COMMENT ON TABLE app.corporate_access_recovery_flag_state IS 'class:O module:korporat alias:car_flag_state';

REVOKE ALL ON app.corporate_access_recovery_flag_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.corporate_access_recovery_flag_state TO rs_app;

CREATE FUNCTION app.fn_car_flag_state_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF TG_OP = 'UPDATE' THEN
    NEW.id := OLD.id;
    NEW.created_at := OLD.created_at;
    NEW.singleton := OLD.singleton;
  ELSE
    NEW.created_at := now();
  END IF;
  IF NEW.enabled THEN
    IF TG_OP = 'INSERT' OR NOT OLD.enabled THEN
      NEW.enabled_at := now();
    ELSE
      NEW.enabled_at := OLD.enabled_at;
    END IF;
  ELSE
    NEW.enabled_at := NULL;
  END IF;
  NEW.updated_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_car_flag_state_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_car_flag_state_server_time() IS
  'enabled_at = jam server saat flag pemulihan berpindah mati->hidup, tetap selama hidup, NULL saat mati; nilai pemanggil diabaikan (KEPUTUSAN-968)';
CREATE TRIGGER tg_car_flag_state_server_time
  BEFORE INSERT OR UPDATE ON app.corporate_access_recovery_flag_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_car_flag_state_server_time();
