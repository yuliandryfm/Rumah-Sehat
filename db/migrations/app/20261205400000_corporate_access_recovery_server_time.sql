-- db/migrations/app/20261205400000_corporate_access_recovery_server_time.sql
-- A32-T13b bagian 3e, perbaikan review keamanan dan DBA putaran 2 atas 44b9a51 (cadangan/review/a32t13b4-keamanan-44b9a51.md
-- M-1, a32t13b4-dba-44b9a51.md; keputusan orkestrator atas instruksi user 2026-12-04, KEPUTUSAN-966): syarat masa
-- keanggotaan saksi (KEPUTUSAN-951) dibandingkan dengan JAM SERVER di kedua sisi, bukan `created_at` yang diisi Clock
-- aplikasi (KEPUTUSAN-131). Sebelum migrasi ini `rs_app` masih dapat (a) menyisipkan akun + keanggotaan dengan
-- `created_at` mundur, (b) menghapus lunak keanggotaan lalu menyisipkannya ulang bertanggal mundur, atau (c) memulihkan
-- keanggotaan yang dihapus lunak (`deleted_at` -> NULL) untuk meloloskan trigger saksi.
-- 1. Kolom `recorded_at timestamptz NOT NULL` di app.corporate_member (M) dan app.corporate_access_recovery_request (T),
--    diisi trigger BEFORE INSERT dengan `now()` (pola tg_car_approval_server_time, KEPUTUSAN-931): nilai dari pemanggil
--    diabaikan. Keanggotaan lama diisi dari `created_at` (sama dengan perilaku sebelumnya). Permintaan (kelas T) tidak
--    dapat diisi ulang: UPDATE ditolak trigger penjaga dan penonaktifan trigger dilarang di migrasi (T-23, §11.4).
--    Karena itu kolom permintaan NULL untuk baris lama (fitur belum hidup di production, flag dilarang di sana) dan
--    `CHECK (recorded_at IS NOT NULL) NOT VALID` berlaku untuk setiap baris baru; permintaan lama tanpa recorded_at
--    tidak dapat menerima konfirmasi rekan (trigger dan aplikasi gagal-tertutup pada NULL).
-- 2. fn_corporate_member_identity_immutable juga menolak perubahan `recorded_at` dan pemulihan hapus lunak
--    (`deleted_at` tidak NULL -> NULL). Tidak ada jalur sah yang memulihkan keanggotaan (grep kode, review DBA 44b9a51).
-- 3. fn_car_peer_response_witness_tenure membandingkan `member.recorded_at < request.recorded_at`.
-- `now()` = awal transaksi: keanggotaan dan permintaan yang disisipkan dalam satu transaksi bernilai sama dan saksi
-- ditolak (gagal-tertutup, perbandingan ketat).
--
-- Modul kritis T1 (file migrasi skema dan hak role): review DBA + keamanan. Maju saja (ADR-019). Hak tidak berubah:
-- rs_app punya SELECT/INSERT tingkat tabel di kedua tabel (kolom baru ikut), rs_privacy_worker tidak memerlukan kolom ini.
-- Kunci (§11.3): ADD COLUMN tanpa default (dan UPDATE pengisian keanggotaan) mengambil ACCESS EXCLUSIVE / ROW EXCLUSIVE pada dua tabel
-- kecil (keanggotaan HR dan permintaan pemulihan; fitur pemulihan belum hidup di production, TD-241).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205400000) THEN
    RAISE EXCEPTION 'migration order: version 20261205400000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1a. corporate_member.recorded_at. Pengisian sebelum fungsi penjaga diganti (fungsi lama tidak memeriksa kolom ini).
ALTER TABLE app.corporate_member ADD COLUMN recorded_at timestamptz NULL;
UPDATE app.corporate_member SET recorded_at = created_at WHERE recorded_at IS NULL;
ALTER TABLE app.corporate_member ALTER COLUMN recorded_at SET NOT NULL;
COMMENT ON COLUMN app.corporate_member.recorded_at IS
  'Jam server saat baris disisipkan (trigger tg_corporate_member_server_time); dasar syarat masa keanggotaan saksi (KEPUTUSAN-966)';

-- 1b. corporate_access_recovery_request.recorded_at (tabel T, tanpa pengisian baris lama; lihat header butir 1).
ALTER TABLE app.corporate_access_recovery_request
  ADD COLUMN recorded_at timestamptz NULL,
  ADD CONSTRAINT ck_car_request_recorded_at_not_null CHECK (recorded_at IS NOT NULL) NOT VALID;
COMMENT ON COLUMN app.corporate_access_recovery_request.recorded_at IS
  'Jam server saat permintaan disisipkan (trigger tg_car_request_server_time); dasar syarat masa keanggotaan saksi (KEPUTUSAN-966)';

-- 1c. Trigger jam server (satu fungsi untuk kedua tabel; hanya kolom recorded_at yang ditulis).
CREATE FUNCTION app.fn_recorded_at_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.recorded_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_recorded_at_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_recorded_at_server_time() IS
  'recorded_at selalu jam server saat INSERT; nilai pemanggil diabaikan (KEPUTUSAN-966, pola KEPUTUSAN-931)';
CREATE TRIGGER tg_corporate_member_server_time
  BEFORE INSERT ON app.corporate_member
  FOR EACH ROW EXECUTE FUNCTION app.fn_recorded_at_server_time();
CREATE TRIGGER tg_car_request_server_time
  BEFORE INSERT ON app.corporate_access_recovery_request
  FOR EACH ROW EXECUTE FUNCTION app.fn_recorded_at_server_time();

-- 2. Penjaga keanggotaan: recorded_at tetap, dan hapus lunak tidak dapat dibalik.
CREATE OR REPLACE FUNCTION app.fn_corporate_member_identity_immutable()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.recorded_at IS DISTINCT FROM OLD.recorded_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.account_id IS DISTINCT FROM OLD.account_id
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id THEN
    RAISE EXCEPTION 'immutable_violation: corporate_member id=% identity column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
    RAISE EXCEPTION 'immutable_violation: corporate_member id=% soft delete cannot be reversed', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_corporate_member_identity_immutable() IS
  'Kolom id, created_at, recorded_at, created_by, account_id, corporate_client_id keanggotaan HR tidak dapat diubah dan hapus lunak tidak dapat dibalik (KEPUTUSAN-962, -966)';

-- 3. Saksi: jam server di kedua sisi.
CREATE OR REPLACE FUNCTION app.fn_car_peer_response_witness_tenure()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_member_recorded_at  timestamptz;
  v_request_recorded_at timestamptz;
BEGIN
  -- Hanya konfirmasi; penolakan tidak dibatasi. (Syarat di fungsi, bukan klausa WHEN trigger: allowlist EXECUTE
  -- templat §6.2 hanya menerima FOR EACH ROW EXECUTE FUNCTION.)
  IF NEW.response IS DISTINCT FROM 'confirm' THEN
    RETURN NEW;
  END IF;
  SELECT m.recorded_at INTO v_member_recorded_at
    FROM app.corporate_member m WHERE m.id = NEW.corporate_member_id AND m.deleted_at IS NULL;
  SELECT r.recorded_at INTO v_request_recorded_at
    FROM app.corporate_access_recovery_request r WHERE r.id = NEW.request_id;
  IF v_member_recorded_at IS NULL OR v_request_recorded_at IS NULL
     OR v_member_recorded_at >= v_request_recorded_at THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_car_peer_response_witness_tenure',
      MESSAGE = 'ck_car_peer_response_witness_tenure: confirming membership must be active and predate the request';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_car_peer_response_witness_tenure() IS
  'Konfirmasi rekan hanya dari keanggotaan aktif yang tercatat (jam server) sebelum permintaan tercatat (KEPUTUSAN-951, -966)';
