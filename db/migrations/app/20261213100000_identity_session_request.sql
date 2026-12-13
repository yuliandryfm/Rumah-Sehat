-- db/migrations/app/20261213100000_identity_session_request.sql
-- US-110 bagian pasien (realm `pasien`, `/patient/v1`; UP-78 a, ASVS 7.5.2; KEPUTUSAN-195, -205; ADR-030 amandemen
-- 2026-12-13): daftar dan pengakhiran sesi aktif oleh pemilik akun. Proses `api` tidak memanggil Keycloak (ADR-030
-- butir 1): daftar sesi dibuat worker IdP dari `GET users/{id}/sessions` (niat `list_sessions`) sebagai potret
-- berumur pendek, dan sesi diakhiri worker lewat `DELETE sessions/{id}` (niat `end_session`) atau `end_other_sessions`
-- bertujuan `user_request`. Pencabutan di `session_revocation` dicatat `api` lebih dulu sehingga API menolak sesi itu
-- seketika.
--
-- 1. idp_provisioning_intent: operasi `list_sessions` dan `end_session`, tujuan `user_request` (realm `pasien` saja);
--    `end_other_sessions` bertujuan `user_request` tanpa niat asal (bertujuan `email_change` tetap wajib niat asal).
-- 2. idp_session_request (O): satu permintaan daftar atau pengakhiran sesi per niat; `current_session_id` = sesi
--    pemanggil (penanda "Sesi ini" pada daftar, sesi yang dipertahankan pada "akhiri semua sesi lain");
--    `target_session_id` = sesi yang diakhiri (`end_session` saja). `created_at` SELALU jam server (trigger): acuan
--    umur potret (tampil 2 menit, bukti kepemilikan 10 menit) dan retensi.
-- 3. idp_session_list_entry (O, data pribadi: alamat IP): isi potret daftar sesi, ditulis worker IdP di transaksi
--    hasil. Retensi: penyapu worker IdP menghapus entri lebih tua dari 10 menit dan permintaan lebih tua dari 24 jam
--    yang niatnya tidak lagi `pending` (500 baris per putaran, pola A1.9).
-- 4. session_revocation: alasan `user_revoke` (sesi diakhiri pemilik akun dari layar sesi aktif) agar pencabutan oleh
--    admin (`admin_revoke`) tetap terbedakan (review DBA US-110).
--
-- Hak: rs_app SELECT, INSERT, DELETE tanpa UPDATE (pengecualian kelas O, preseden F1-T57 email_change_*; review DBA
-- US-110): `created_at` hanya dipaksa jam server saat INSERT, jadi UPDATE dapat memajukannya (bukti kepemilikan tidak
-- pernah kedaluwarsa, alamat IP lolos penyapu) atau memindahkan entri lewat `request_id`. Kode tidak pernah mengubah
-- baris. api dan worker berbagi rs_app (KEPUTUSAN-305), karena itu worker memeriksa ulang kepemilikan sesi di Keycloak
-- sebelum DELETE.
--
-- Modul kritis T1 (file migrasi skema; autentikasi dan sesi): review DBA + keamanan. Maju saja (ADR-019); tidak
-- mengubah data. Kode versi sebelumnya tetap berjalan (tabel baru tidak dibaca kode lama; CHECK niat hanya menambah
-- nilai, baris lama lolos). Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS EXCLUSIVE dan memindai
-- tabel untuk validasi CHECK di bawah lock_timeout 5 detik (tabel kecil); REFERENCES ke account dan
-- idp_provisioning_intent mengambil SHARE ROW EXCLUSIVE sesaat; ALTER TABLE session_revocation mengambil ACCESS EXCLUSIVE dan
-- memindai tabel untuk validasi CHECK (baris berumur pendek, tabel kecil).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261213100000) THEN
    RAISE EXCEPTION 'migration order: version 20261213100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A1.5 idp_provisioning_intent: operasi dan tujuan sesi aktif (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_operation,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  DROP CONSTRAINT ck_idp_provisioning_intent_origin,
  ADD CONSTRAINT ck_idp_provisioning_intent_operation CHECK (operation IN
    ('create_user','send_activation','disable_user','logout_user','delete_orphan','reconcile','reset_wa_factor',
     'send_wa_reenroll','update_email','end_other_sessions','list_sessions','end_session')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration','admin_invitation'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan'
          AND purpose IN ('provisioning_compensation','registration_expiry','admin_invitation_cancellation'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')
    OR (operation = 'update_email' AND purpose = 'email_change')
    OR (operation = 'end_other_sessions' AND purpose IN ('email_change','user_request'))
    OR (operation IN ('list_sessions','end_session') AND purpose = 'user_request')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change','user_request')
         OR idp_realm = 'pasien')
    AND (purpose NOT IN ('admin_invitation','admin_invitation_cancellation') OR idp_realm = 'admin')),
  ADD CONSTRAINT ck_idp_provisioning_intent_origin CHECK (
    (operation IN ('send_activation','delete_orphan','reconcile','send_wa_reenroll')
       OR (operation = 'end_other_sessions' AND purpose = 'email_change'))
      = (origin_intent_id IS NOT NULL));

-- Jam server untuk created_at (pola KEPUTUSAN-931, -1191): nilai dari kode diabaikan.
CREATE FUNCTION app.fn_idp_session_request_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_idp_session_request_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_idp_session_request_server_time() IS
  'created_at permintaan sesi aktif selalu jam server saat INSERT; acuan umur potret dan retensi (US-110, ADR-030 amandemen 2026-12-13)';

-- 2. A1.14 idp_session_request (O).
CREATE TABLE app.idp_session_request (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  account_id         uuid        NOT NULL,
  intent_id          uuid        NOT NULL,
  current_session_id text        NOT NULL,
  target_session_id  text        NULL,
  CONSTRAINT pk_idp_session_request PRIMARY KEY (id),
  CONSTRAINT uq_idp_session_request_intent_id UNIQUE (intent_id),
  CONSTRAINT fk_idp_session_request_intent_id_account_id FOREIGN KEY (intent_id, account_id)
    REFERENCES app.idp_provisioning_intent (id, account_id),
  CONSTRAINT ck_idp_session_request_current_session_id CHECK (
    current_session_id ~ '^[A-Za-z0-9._:-]{1,128}$'),
  CONSTRAINT ck_idp_session_request_target_session_id CHECK (
    target_session_id IS NULL
    OR (target_session_id ~ '^[A-Za-z0-9._:-]{1,128}$' AND target_session_id <> current_session_id))
);
COMMENT ON TABLE app.idp_session_request IS 'class:O module:identitas';
CREATE INDEX ix_idp_session_request_account_id_created_at
  ON app.idp_session_request (account_id, created_at);
CREATE INDEX ix_idp_session_request_created_at ON app.idp_session_request (created_at);

REVOKE ALL ON app.idp_session_request FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.idp_session_request TO rs_app;

CREATE TRIGGER tg_idp_session_request_server_time
  BEFORE INSERT ON app.idp_session_request
  FOR EACH ROW EXECUTE FUNCTION app.fn_idp_session_request_server_time();

-- 3. A1.15 idp_session_list_entry (O).
CREATE TABLE app.idp_session_list_entry (
  id             uuid        NOT NULL,
  request_id     uuid        NOT NULL,
  idp_session_id text        NOT NULL,
  ip_address     text        NULL,
  started_at     timestamptz NULL,
  last_access_at timestamptz NULL,
  client_ids     text[]      NOT NULL DEFAULT '{}',
  CONSTRAINT pk_idp_session_list_entry PRIMARY KEY (id),
  CONSTRAINT uq_idp_session_list_entry_request_id_idp_session_id UNIQUE (request_id, idp_session_id),
  CONSTRAINT fk_idp_session_list_entry_request_id FOREIGN KEY (request_id)
    REFERENCES app.idp_session_request (id),
  CONSTRAINT ck_idp_session_list_entry_idp_session_id CHECK (idp_session_id ~ '^[A-Za-z0-9._:-]{1,128}$'),
  CONSTRAINT ck_idp_session_list_entry_ip_address CHECK (ip_address IS NULL OR length(ip_address) BETWEEN 1 AND 64),
  CONSTRAINT ck_idp_session_list_entry_client_ids CHECK (cardinality(client_ids) <= 20)
);
COMMENT ON TABLE app.idp_session_list_entry IS 'class:O module:identitas';

REVOKE ALL ON app.idp_session_list_entry FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.idp_session_list_entry TO rs_app;

-- 4. A1.4 session_revocation: alasan sesi diakhiri pemilik akun (hanya menambah nilai).
ALTER TABLE app.session_revocation
  DROP CONSTRAINT ck_session_revocation_reason_code,
  ADD CONSTRAINT ck_session_revocation_reason_code CHECK (reason_code IN
    ('logout','admin_revoke','account_deactivated','role_changed','factor_reset','email_changed','user_revoke'));
