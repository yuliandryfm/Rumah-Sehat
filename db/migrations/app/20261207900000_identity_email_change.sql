-- db/migrations/app/20261207900000_identity_email_change.sql
-- F1-T57, US-105 AC4/AC4a-AC4e (KEPUTUSAN-187, -192, -195, -198 butir 3, -200; UP-73 butir 7; opsi A `[USER]`
-- 2026-12-07 10:09 UTC, KEPUTUSAN-1530): ubah email pasien lewat tautan sekali pakai ke email baru, ditukar pemilik
-- akun yang sedang masuk, lalu job worker `idp_update_email` (ADR-030 amandemen 2026-12-07, **Diusulkan**, menunggu
-- review keamanan T1). Rincian kolom: DD A1.10-A1.13.
--
-- Empat tabel kelas O (Operasional), modul identitas, berisi data pribadi (alamat email). Retensi (review DBA US-105
-- B1 b, DD A1.10-A1.13): penyapu worker IdP menghapus bertahap (500 baris per putaran, pola A1.9 idp_phone_pending)
-- pengajuan beserta token, konfirmasi, dan pemberitahuannya yang lebih tua dari 96 jam (24 jam tautan + 48 jam umur
-- konfirmasi + margin 24 jam), kecuali konfirmasi yang niatnya masih `pending`; baris pemberitahuan dihapus begitu
-- job pemberitahuannya selesai atau habis percobaan.
-- 1. email_change_request: satu pengajuan. `created_at` SELALU jam server (trigger), karena worker memakainya sebagai
--    acuan jendela event LOGIN Keycloak (bukti A4) dan masa berlaku 24 jam (KEPUTUSAN-187). `delivery` = `link`
--    (tautan dikirim ke alamat baru) atau `address_taken` (alamat dipakai akun lain: pemberitahuan ke pemegang alamat,
--    AC4e; alamat TIDAK disimpan, `new_email` NULL, review DBA US-105 B1 a). Pengajuan terbaru per akun adalah
--    satu-satunya yang berlaku.
-- 2. email_change_token: hash SHA-256 token tautan (token tidak pernah disimpan). Dibuat pekerja email saat tautan
--    dikirim; satu pengajuan dapat punya beberapa token bila pengiriman dicoba ulang.
-- 3. email_change_confirmation: penukaran token oleh pemilik akun. UNIQUE (request_id) = sekali pakai; UNIQUE
--    (intent_id) = satu niat `update_email` per konfirmasi. `keep_session_id` = sesi Keycloak yang menukar token
--    (tidak diakhiri, KEPUTUSAN-198 butir 3). `created_at` jam server.
-- 4. email_change_notice: alamat lama yang diberi tahu sesudah email berganti (AC4d), ditulis worker IdP di
--    transaksi hasil.
--
-- Hak: rs_app SELECT, INSERT, DELETE, tanpa UPDATE (baris tidak pernah diubah; pengecualian kelas O seperti
-- idp_phone_pending, db/test/lib.sql). api dan worker berbagi rs_app (KEPUTUSAN-305), sehingga database tidak dapat
-- memisahkan siapa menulis apa; karena itu worker memeriksa bukti di Keycloak (ADR-030 amandemen 2026-12-07, A4).
--
-- Ditambah:
-- 5. idp_provisioning_intent: operasi `update_email` (tanpa niat asal) dan lanjutannya `end_other_sessions` (niat asal
--    = niat `update_email`; mengakhiri sesi lain sesudah email berganti), tujuan `email_change`, realm `pasien` saja.
--    Index unik parsial uqp_idp_intent_origin_intent_id_end_other_sessions: satu lanjutan per niat asal.
-- 6. session_revocation: alasan `email_changed` (sesi lain diakhiri sesudah email berganti).
--
-- Modul kritis T1 (file migrasi skema dan hak role): review DBA. Maju saja (ADR-019); tidak mengubah data. Kode versi
-- sebelumnya tetap berjalan (tabel baru tidak dibaca kode lama; CHECK hanya menambah nilai). Kunci (§11.3): ALTER
-- TABLE idp_provisioning_intent dan session_revocation mengambil ACCESS EXCLUSIVE dan memvalidasi CHECK dengan memindai
-- tabel di bawah lock_timeout 5 detik (keduanya kecil); REFERENCES ke account dan idp_provisioning_intent mengambil
-- SHARE ROW EXCLUSIVE sesaat.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261207900000) THEN
    RAISE EXCEPTION 'migration order: version 20261207900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Jam server untuk created_at (pola KEPUTUSAN-931, -1191): nilai dari kode diabaikan.
CREATE FUNCTION app.fn_email_change_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_email_change_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_email_change_server_time() IS
  'created_at pengajuan dan konfirmasi ubah email selalu jam server saat INSERT; acuan jendela bukti LOGIN dan masa berlaku 24 jam (F1-T57, ADR-030 amandemen 2026-12-07)';

-- 1. A1.10 email_change_request (O).
CREATE TABLE app.email_change_request (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  account_id     uuid        NOT NULL,
  new_email      text        NULL,
  delivery       text        NOT NULL,
  correlation_id uuid        NOT NULL,
  CONSTRAINT pk_email_change_request PRIMARY KEY (id),
  CONSTRAINT uq_email_change_request_id_account_id UNIQUE (id, account_id),   -- sasaran FK komposit konfirmasi
  CONSTRAINT fk_email_change_request_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT ck_email_change_request_new_email CHECK (
    new_email = lower(new_email) AND length(new_email) BETWEEN 3 AND 254 AND new_email ~ '^[^@\s]+@[^@\s]+$'),
  CONSTRAINT ck_email_change_request_delivery CHECK (delivery IN ('link','address_taken')),
  -- Alamat milik orang lain tidak disimpan (review DBA US-105 B1 a): `address_taken` tanpa alamat.
  CONSTRAINT ck_email_change_request_delivery_new_email CHECK ((delivery = 'link') = (new_email IS NOT NULL))
);
CREATE INDEX ix_email_change_request_account_id_created_at
  ON app.email_change_request (account_id, created_at);
CREATE INDEX ix_email_change_request_created_at ON app.email_change_request (created_at);   -- penyapu retensi
COMMENT ON TABLE app.email_change_request IS 'class:O module:identitas';

REVOKE ALL ON app.email_change_request FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.email_change_request TO rs_app;   -- tanpa UPDATE

CREATE TRIGGER tg_email_change_request_server_time
  BEFORE INSERT ON app.email_change_request
  FOR EACH ROW EXECUTE FUNCTION app.fn_email_change_server_time();

-- 2. A1.11 email_change_token (O).
CREATE TABLE app.email_change_token (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  request_id uuid        NOT NULL,
  token_hash bytea       NOT NULL,
  CONSTRAINT pk_email_change_token PRIMARY KEY (id),
  CONSTRAINT uq_email_change_token_token_hash UNIQUE (token_hash),
  CONSTRAINT fk_email_change_token_request_id FOREIGN KEY (request_id) REFERENCES app.email_change_request (id),
  CONSTRAINT ck_email_change_token_token_hash CHECK (octet_length(token_hash) = 32)
);
CREATE INDEX ix_email_change_token_request_id ON app.email_change_token (request_id);
COMMENT ON TABLE app.email_change_token IS 'class:O module:identitas';

REVOKE ALL ON app.email_change_token FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.email_change_token TO rs_app;   -- tanpa UPDATE

-- 3. A1.12 email_change_confirmation (O).
CREATE TABLE app.email_change_confirmation (
  id              uuid        NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  request_id      uuid        NOT NULL,
  account_id      uuid        NOT NULL,
  intent_id       uuid        NOT NULL,
  keep_session_id text        NULL,
  correlation_id  uuid        NOT NULL,
  CONSTRAINT pk_email_change_confirmation PRIMARY KEY (id),
  CONSTRAINT uq_email_change_confirmation_request_id UNIQUE (request_id),
  CONSTRAINT uq_email_change_confirmation_intent_id UNIQUE (intent_id),
  CONSTRAINT fk_email_change_confirmation_request_id_account_id FOREIGN KEY (request_id, account_id)
    REFERENCES app.email_change_request (id, account_id),
  CONSTRAINT fk_email_change_confirmation_intent_id_account_id FOREIGN KEY (intent_id, account_id)
    REFERENCES app.idp_provisioning_intent (id, account_id),
  CONSTRAINT ck_email_change_confirmation_keep_session_id CHECK (
    keep_session_id IS NULL OR keep_session_id ~ '^[A-Za-z0-9._:-]{1,128}$')
);
COMMENT ON TABLE app.email_change_confirmation IS 'class:O module:identitas';

REVOKE ALL ON app.email_change_confirmation FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.email_change_confirmation TO rs_app;   -- tanpa UPDATE

CREATE TRIGGER tg_email_change_confirmation_server_time
  BEFORE INSERT ON app.email_change_confirmation
  FOR EACH ROW EXECUTE FUNCTION app.fn_email_change_server_time();

-- 4. A1.13 email_change_notice (O).
CREATE TABLE app.email_change_notice (
  id              uuid        NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  confirmation_id uuid        NOT NULL,
  previous_email  text        NOT NULL,
  CONSTRAINT pk_email_change_notice PRIMARY KEY (id),
  CONSTRAINT uq_email_change_notice_confirmation_id UNIQUE (confirmation_id),
  CONSTRAINT fk_email_change_notice_confirmation_id FOREIGN KEY (confirmation_id)
    REFERENCES app.email_change_confirmation (id),
  CONSTRAINT ck_email_change_notice_previous_email CHECK (
    previous_email = lower(previous_email) AND length(previous_email) BETWEEN 3 AND 254
    AND previous_email ~ '^[^@\s]+@[^@\s]+$')
);
COMMENT ON TABLE app.email_change_notice IS 'class:O module:identitas';

REVOKE ALL ON app.email_change_notice FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.email_change_notice TO rs_app;   -- tanpa UPDATE

-- 5. A1.5 idp_provisioning_intent: operasi update_email (perluasan; daftar lain sama dengan migrasi 20261205600000).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_operation,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  DROP CONSTRAINT ck_idp_provisioning_intent_origin,
  ADD CONSTRAINT ck_idp_provisioning_intent_operation CHECK (operation IN
    ('create_user','send_activation','disable_user','logout_user','delete_orphan','reconcile','reset_wa_factor',
     'send_wa_reenroll','update_email','end_other_sessions')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan' AND purpose IN ('provisioning_compensation','registration_expiry'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')
    OR (operation IN ('update_email','end_other_sessions') AND purpose = 'email_change')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change') OR idp_realm = 'pasien')),
  ADD CONSTRAINT ck_idp_provisioning_intent_origin CHECK (
    (operation IN ('send_activation','delete_orphan','reconcile','send_wa_reenroll','end_other_sessions'))
      = (origin_intent_id IS NOT NULL));

-- Satu niat end_other_sessions per niat asal (review DBA US-105 N1); juga dipakai penyapu retensi (EXISTS niat lanjutan
-- yang masih pending).
CREATE UNIQUE INDEX uqp_idp_intent_origin_intent_id_end_other_sessions
  ON app.idp_provisioning_intent (origin_intent_id) WHERE operation = 'end_other_sessions';

-- 6. A1.4 session_revocation: alasan sesudah ubah email (hanya menambah nilai).
ALTER TABLE app.session_revocation
  DROP CONSTRAINT ck_session_revocation_reason_code,
  ADD CONSTRAINT ck_session_revocation_reason_code CHECK (reason_code IN
    ('logout','admin_revoke','account_deactivated','role_changed','factor_reset','email_changed'));
