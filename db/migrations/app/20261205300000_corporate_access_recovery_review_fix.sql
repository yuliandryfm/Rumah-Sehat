-- db/migrations/app/20261205300000_corporate_access_recovery_review_fix.sql
-- A32-T13b bagian 3d, perbaikan review DBA 16e605c..73186d5 (cadangan/review/a32t13b3-dba-73186d5.md; KEPUTUSAN-962,
-- -963): menutup jalan pintas `rs_app` atas trigger masa keanggotaan saksi (KEPUTUSAN-951).
-- 1. corporate_member (M): trigger BEFORE UPDATE menolak perubahan `id`, `created_at`, `created_by`, `account_id`,
--    dan `corporate_client_id` untuk semua role (pola penjaga kolom util.fn_data_key_one_way), sehingga satu UPDATE
--    tidak dapat memundurkan masa keanggotaan saksi atau memindahkan keanggotaan (review DBA butir 1a). Hak UPDATE
--    tingkat tabel rs_app tetap: `LOCK TABLE ... IN SHARE ROW EXCLUSIVE MODE` (KEPUTUSAN-290, repo.rs lock_members)
--    mensyaratkan UPDATE/DELETE/TRUNCATE/MAINTAIN tingkat tabel, bukan per kolom (SRC-1710), sehingga pencabutan
--    UPDATE tabel akan mematikan penonaktifan HR (KEPUTUSAN-962).
-- 2. corporate_access_recovery_request (T): `created_at` diisi Clock aplikasi; trigger BEFORE INSERT menolak nilai lebih
--    dari 5 menit di depan jam server, sehingga waktu permintaan tidak dapat dimajukan untuk meloloskan saksi baru
--    (review DBA butir 1b). Toleransi 5 menit = selisih jam aplikasi-DB yang diterima; test memakai jam tetap di
--    masa lalu (KEPUTUSAN-131 tetap berlaku).
-- 3. fn_car_peer_response_witness_tenure: keanggotaan saksi yang dihapus lunak tidak dihitung (gagal-tertutup, review
--    DBA butir 2).
--
-- Modul kritis T1 (file migrasi skema dan hak role): review DBA + keamanan. Maju saja (ADR-019); tanpa perubahan data.
-- Kunci (§11.3): CREATE TRIGGER mengambil kunci sesaat; CREATE OR REPLACE FUNCTION tidak mengunci
-- tabel.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205300000) THEN
    RAISE EXCEPTION 'migration order: version 20261205300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Kolom identitas dan masa keanggotaan tidak dapat diubah.
CREATE FUNCTION app.fn_corporate_member_identity_immutable()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.account_id IS DISTINCT FROM OLD.account_id
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id THEN
    RAISE EXCEPTION 'immutable_violation: corporate_member id=% identity column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corporate_member_identity_immutable() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corporate_member_identity_immutable() IS
  'Kolom id, created_at, created_by, account_id, corporate_client_id keanggotaan HR tidak dapat diubah (KEPUTUSAN-962)';
CREATE TRIGGER tg_corporate_member_identity_immutable
  BEFORE UPDATE ON app.corporate_member
  FOR EACH ROW EXECUTE FUNCTION app.fn_corporate_member_identity_immutable();

-- 2. Waktu permintaan tidak di masa depan.
CREATE FUNCTION app.fn_car_request_created_at_not_future()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.created_at > now() + interval '5 minutes' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_car_request_created_at_not_future',
      MESSAGE = 'ck_car_request_created_at_not_future: created_at is more than 5 minutes ahead of the server clock';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_car_request_created_at_not_future() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_car_request_created_at_not_future() IS
  'Permintaan pemulihan akses HR tidak dapat bertanggal lebih dari 5 menit di depan jam server (KEPUTUSAN-963)';
CREATE TRIGGER tg_car_request_created_at_not_future
  BEFORE INSERT ON app.corporate_access_recovery_request
  FOR EACH ROW EXECUTE FUNCTION app.fn_car_request_created_at_not_future();

-- 3. Saksi: keanggotaan terhapus lunak tidak dihitung.
CREATE OR REPLACE FUNCTION app.fn_car_peer_response_witness_tenure()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_member_created_at  timestamptz;
  v_request_created_at timestamptz;
BEGIN
  -- Hanya konfirmasi; penolakan tidak dibatasi. (Syarat di fungsi, bukan klausa WHEN trigger: allowlist EXECUTE
  -- templat §6.2 hanya menerima FOR EACH ROW EXECUTE FUNCTION.)
  IF NEW.response IS DISTINCT FROM 'confirm' THEN
    RETURN NEW;
  END IF;
  SELECT m.created_at INTO v_member_created_at
    FROM app.corporate_member m WHERE m.id = NEW.corporate_member_id AND m.deleted_at IS NULL;
  SELECT r.created_at INTO v_request_created_at
    FROM app.corporate_access_recovery_request r WHERE r.id = NEW.request_id;
  IF v_member_created_at IS NULL OR v_request_created_at IS NULL
     OR v_member_created_at >= v_request_created_at THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_car_peer_response_witness_tenure',
      MESSAGE = 'ck_car_peer_response_witness_tenure: confirming membership must be active and predate the request';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_car_peer_response_witness_tenure() FROM PUBLIC;
