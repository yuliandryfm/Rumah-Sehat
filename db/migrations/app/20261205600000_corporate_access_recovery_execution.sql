-- db/migrations/app/20261205600000_corporate_access_recovery_execution.sql
-- A32-T14 bagian B2 (rancangan A32-T14 Revisi 1 §2.1, §2.2, §2.2a, §2.5; review keamanan S-1, S-4):
-- 1. Tabel app.corporate_access_recovery_execution (T, alias car_execution, KEPUTUSAN-985): tautan satu permintaan
--    pemulihan `executed` ke satu niat reset faktor dan persetujuan yang mendasarinya. FK komposit memastikan akun
--    niat = akun HR permintaan dan persetujuan milik permintaan yang sama; UNIQUE request_id dan intent_id membuat
--    satu permintaan paling banyak satu niat baru dan satu niat terikat ke satu permintaan. created_at selalu jam
--    server (pola fn_car_approval_server_time, KEPUTUSAN-931) dan menjadi acuan batas umur eksekusi KEPUTUSAN-1024.
--    Untuk FK persetujuan ditambah UNIQUE (id, request_id) di app.corporate_access_recovery_approval.
-- 2. Perluasan (expand §11.3) CHECK idp_provisioning_intent (KEPUTUSAN-990): operasi `send_wa_reenroll` hanya dengan
--    tujuan `hr_access_recovery` (realm korporat lewat ck_..._purpose_realm yang sudah ada) dan WAJIB punya niat asal.
--    FK komposit fk_idp_intent_origin_intent_id_account_id yang sudah ada memastikan niat asal milik akun yang sama.
--    Syarat "niat asal = reset_wa_factor" tidak dapat dinyatakan CHECK satu baris; ditegakkan worker (rancangan §2.2,
--    §3.3, bagian B6).
-- 3. Status niat terminal final (KEPUTUSAN-1024, review keamanan S-1): trigger BEFORE INSERT pada
--    app.idp_provisioning_intent_status_event menolak (23514, ck_idp_intent_event_terminal_final) baris dengan
--    from_status terminal, dan baris baru untuk niat yang riwayatnya sudah memuat to_status terminal (from_status
--    yang "berbohong"). Kode aplikasi hanya membuat status pending saat niat dibuat lalu satu hasil terminal
--    (idp_domain.rs IntentRules), sehingga tidak ada jalur sah yang terputus. Batas: dua transaksi bersamaan yang
--    menyisipkan versi berbeda tidak saling melihat (tanpa kunci); UQ (niat, versi) dan pemeriksaan riwayat oleh
--    handler (bagian B5a) menutup sisanya.
-- 4. ck_session_revocation_reason_code ditambah `factor_reset` (KEPUTUSAN-1023, review keamanan S-4): worker mencatat
--    pencabutan per sesi Keycloak sebelum logout sesudah reset faktor WhatsApp (bagian B5b).
--
-- Modul kritis T1 (file migrasi skema dan hak role; pemulihan akses = autentikasi): review DBA + keamanan. Maju saja
-- (ADR-019); tidak mengubah data. Hak baru hanya rs_app SELECT, INSERT pada tabel baru (kelas T, DD §0.6). Kode versi
-- sebelumnya tetap berjalan: semua CHECK hanya diperluas, tabel baru belum ditulis kode lama, dan trigger hanya
-- menolak transisi yang tidak pernah dibuat kode lama. Kunci (§11.3): ALTER TABLE idp_provisioning_intent,
-- session_revocation, dan corporate_access_recovery_approval mengambil ACCESS EXCLUSIVE dan memindai tabel untuk
-- validasi CHECK/UNIQUE di bawah lock_timeout 5 detik (tabel kecil; fitur pemulihan belum hidup di production,
-- TD-241); CREATE TRIGGER pada riwayat niat mengambil SHARE ROW EXCLUSIVE sesaat.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205600000) THEN
    RAISE EXCEPTION 'migration order: version 20261205600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1a. Sasaran FK persetujuan milik permintaan (UNIQUE pendukung).
ALTER TABLE app.corporate_access_recovery_approval
  ADD CONSTRAINT uq_car_approval_id_request_id UNIQUE (id, request_id);

-- 1b. A21.10 corporate_access_recovery_execution (T): STD-T.
CREATE TABLE app.corporate_access_recovery_execution (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  request_id    uuid        NOT NULL,
  hr_account_id uuid        NOT NULL,
  intent_id     uuid        NOT NULL,
  approval_id   uuid        NOT NULL,
  CONSTRAINT pk_corporate_access_recovery_execution PRIMARY KEY (id),
  CONSTRAINT uq_car_execution_request_id UNIQUE (request_id),
  CONSTRAINT uq_car_execution_intent_id UNIQUE (intent_id),
  CONSTRAINT fk_car_execution_request_id_hr_account_id FOREIGN KEY (request_id, hr_account_id)
    REFERENCES app.corporate_access_recovery_request (id, hr_account_id),
  CONSTRAINT fk_car_execution_intent_id_hr_account_id FOREIGN KEY (intent_id, hr_account_id)
    REFERENCES app.idp_provisioning_intent (id, account_id),
  CONSTRAINT fk_car_execution_approval_id_request_id FOREIGN KEY (approval_id, request_id)
    REFERENCES app.corporate_access_recovery_approval (id, request_id)
);
COMMENT ON TABLE app.corporate_access_recovery_execution IS 'class:T module:korporat alias:car_execution';

REVOKE ALL ON app.corporate_access_recovery_execution FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_execution TO rs_app;

CREATE TRIGGER tg_car_execution_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_execution
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_execution_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_execution
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 1c. Jam server untuk acuan batas umur eksekusi (KEPUTUSAN-1024): pemanggil dengan hak INSERT tidak dapat memajukan
-- created_at untuk memperpanjang umur tautan.
CREATE FUNCTION app.fn_car_execution_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_car_execution_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_car_execution_server_time() IS
  'Waktu tautan eksekusi pemulihan akses HR selalu jam server saat INSERT; acuan batas umur KEPUTUSAN-1024 (pola KEPUTUSAN-931)';
CREATE TRIGGER tg_car_execution_server_time
  BEFORE INSERT ON app.corporate_access_recovery_execution
  FOR EACH ROW EXECUTE FUNCTION app.fn_car_execution_server_time();

-- 2. A1.5 idp_provisioning_intent: operasi kirim email daftar ulang WhatsApp (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_operation,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_origin,
  ADD CONSTRAINT ck_idp_provisioning_intent_operation CHECK (operation IN
    ('create_user','send_activation','disable_user','logout_user','delete_orphan','reconcile','reset_wa_factor',
     'send_wa_reenroll')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan' AND purpose IN ('provisioning_compensation','registration_expiry'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')),
  ADD CONSTRAINT ck_idp_provisioning_intent_origin CHECK (
    (operation IN ('send_activation','delete_orphan','reconcile','send_wa_reenroll')) = (origin_intent_id IS NOT NULL));

-- 3. A1.6 idp_provisioning_intent_status_event: status terminal final.
CREATE FUNCTION app.fn_idp_intent_event_terminal_final()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.from_status IN ('succeeded','rejected','failed')
     OR EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e
                 WHERE e.idp_provisioning_intent_id = NEW.idp_provisioning_intent_id
                   AND e.to_status IN ('succeeded','rejected','failed')) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_idp_intent_event_terminal_final',
      MESSAGE = 'ck_idp_intent_event_terminal_final: provisioning intent already reached a terminal status';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_idp_intent_event_terminal_final() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_idp_intent_event_terminal_final() IS
  'Status niat penyediaan identitas yang terminal (succeeded, rejected, failed) final: tanpa transisi lanjutan (KEPUTUSAN-1024)';
CREATE TRIGGER tg_idp_intent_event_terminal_final
  BEFORE INSERT ON app.idp_provisioning_intent_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_idp_intent_event_terminal_final();

-- 4. A1.4 session_revocation: alasan pencabutan sesudah reset faktor WhatsApp (hanya menambah nilai).
ALTER TABLE app.session_revocation
  DROP CONSTRAINT ck_session_revocation_reason_code,
  ADD CONSTRAINT ck_session_revocation_reason_code CHECK (reason_code IN
    ('logout','admin_revoke','account_deactivated','role_changed','factor_reset'));
