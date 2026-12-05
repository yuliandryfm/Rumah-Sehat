-- db/migrations/app/20261205200000_corporate_access_recovery_peer_witness.sql
-- A32-T13b bagian 3 (review keamanan 16e605c H-1; `[USER]` Q-06 = A, KEPUTUSAN-905, -920; KEPUTUSAN-951): konfirmasi
-- rekan (J1) hanya sah dari keanggotaan yang dibuat SEBELUM permintaan dibuat. Menutup skenario "akun yang diretas
-- mengundang HR baru lalu menjadikannya saksi". Aplikasi memeriksa hal yang sama di transaksi berkunci
-- (recovery_corporate.rs, 409 3117); trigger ini lapis DB yang menaikkan biaya serangan `api` yang diretas (rs_app
-- dapat menyisipkan baris), tidak berdiri sendiri (rancangan §1 "Catatan jujur").
--
-- Modul kritis T1 (file migrasi skema): review DBA + keamanan. Maju saja (ADR-019); tidak mengubah data, kolom, atau
-- hak. Kunci (§11.3): CREATE TRIGGER mengambil SHARE ROW EXCLUSIVE sesaat pada tabel jawaban rekan (kelas T, kecil).
-- Penolakan (`reject`) tidak dibatasi: menolak hanya menghentikan permintaan (arah aman, rancangan R2.1).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205200000) THEN
    RAISE EXCEPTION 'migration order: version 20261205200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE FUNCTION app.fn_car_peer_response_witness_tenure()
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
    FROM app.corporate_member m WHERE m.id = NEW.corporate_member_id;
  SELECT r.created_at INTO v_request_created_at
    FROM app.corporate_access_recovery_request r WHERE r.id = NEW.request_id;
  IF v_member_created_at IS NULL OR v_request_created_at IS NULL
     OR v_member_created_at >= v_request_created_at THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_car_peer_response_witness_tenure',
      MESSAGE = 'ck_car_peer_response_witness_tenure: confirming membership must predate the request';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_car_peer_response_witness_tenure() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_car_peer_response_witness_tenure() IS
  'Konfirmasi rekan pemulihan akses HR hanya dari keanggotaan yang dibuat sebelum permintaan (Q-06, KEPUTUSAN-951)';
CREATE TRIGGER tg_car_peer_response_witness_tenure
  BEFORE INSERT ON app.corporate_access_recovery_peer_response
  FOR EACH ROW EXECUTE FUNCTION app.fn_car_peer_response_witness_tenure();
