-- db/migrations/app/20261205100000_corporate_access_recovery_execute.sql
-- A32-T13b (ADR-032 butir 7.3 dan 12; KEPUTUSAN-908, -931, -942): eksekusi pemulihan akses HR korporat.
-- 1. Perluasan (expand §11.3) CHECK idp_provisioning_intent: operasi `reset_wa_factor` dengan tujuan
--    `hr_access_recovery`, hanya realm `korporat`, tanpa niat asal. Dicatat handler `corporate_recovery_execute` di
--    transaksi yang sama dengan transisi `executed` (KEPUTUSAN-908); pelaksana job `idp_reset_wa_factor` di A32-T14.
-- 2. Lantai masa tunggu di DB (review DBA putaran 2 butir 2, KEPUTUSAN-942): proyeksi tidak dapat berpindah ke
--    `executed` bila persetujuan yang diikat dibuat kurang dari 24 jam lalu menurut jam server. 24 jam = batas
--    bawah konstanta masa tunggu (KEPUTUSAN-916, `[USER]` Q-03 A KEPUTUSAN-920); nilai konfigurasi yang lebih
--    panjang tetap ditegakkan aplikasi. Menaikkan biaya serangan `api`/`worker` yang diretas (rs_app dapat
--    menulis proyeksi) tanpa berdiri sendiri (rancangan §1 "Catatan jujur").
--
-- Modul kritis T1 (file migrasi skema; pemulihan akses = autentikasi): review DBA + keamanan. Maju saja (ADR-019);
-- tidak mengubah data, kolom, atau hak. Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS
-- EXCLUSIVE dan memindai tabel untuk validasi CHECK di bawah lock_timeout 5 detik (tabel kecil, kelas T);
-- CREATE TRIGGER pada proyeksi mengambil SHARE ROW EXCLUSIVE sesaat. Trigger BEFORE INSERT juga, supaya proyeksi
-- tidak dapat langsung dibuat berstatus `executed` melewati pemeriksaan UPDATE.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205100000) THEN
    RAISE EXCEPTION 'migration order: version 20261205100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A1.5 idp_provisioning_intent: operasi reset faktor WhatsApp (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_operation,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_operation CHECK (operation IN
    ('create_user','send_activation','disable_user','logout_user','delete_orphan','reconcile','reset_wa_factor')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan' AND purpose IN ('provisioning_compensation','registration_expiry'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation = 'reset_wa_factor' AND purpose = 'hr_access_recovery')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry') OR idp_realm = 'pasien'));
-- ck_idp_provisioning_intent_origin tidak berubah: reset_wa_factor bukan operasi bernilai asal, jadi
-- origin_intent_id wajib NULL.

-- 2. Lantai masa tunggu eksekusi di proyeksi pemulihan.
CREATE FUNCTION app.fn_car_state_execute_waiting()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_approved_at timestamptz;
BEGIN
  IF NEW.status = 'executed' AND (TG_OP = 'INSERT' OR OLD.status IS DISTINCT FROM 'executed') THEN
    SELECT a.created_at INTO v_approved_at
      FROM app.corporate_access_recovery_approval a
     WHERE a.id = NEW.approval_id AND a.request_id = NEW.request_id;
    IF v_approved_at IS NULL OR v_approved_at > now() - interval '24 hours' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_car_state_execute_waiting',
        MESSAGE = 'ck_car_state_execute_waiting: executed before the 24 hour waiting period since approval';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_car_state_execute_waiting() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_car_state_execute_waiting() IS
  'Proyeksi pemulihan akses HR tidak dapat menjadi executed sebelum 24 jam sejak approval.created_at jam server (KEPUTUSAN-942)';
CREATE TRIGGER tg_car_state_execute_waiting
  BEFORE INSERT OR UPDATE OF status ON app.corporate_access_recovery_request_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_car_state_execute_waiting();
