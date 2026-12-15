-- db/migrations/app/20261215300000_identity_patient_factor_reset.sql
-- US-207 AC5 (CR-018; KEPUTUSAN-204 butir 2, KEPUTUSAN-665 `[USER]` Q48-3 = A; CR-048 B48-T7; usulan amandemen
-- ADR-030 2026-12-14b, **Diusulkan**): Layanan Pelanggan memulai atur ulang faktor kedua (nomor WhatsApp) pasien yang
-- kehilangan nomor dan kode pemulihannya. Tautan konfirmasi sekali pakai berlaku 60 menit dikirim ke email akun; faktor
-- lama tetap berlaku sampai tautan itu dibuka. Sesudah tautan dibuka, worker IdP menjalankan `reset_wa_factor` lalu
-- `send_wa_reenroll` (tujuan `patient_factor_reset`, realm `pasien`): nomor dan kode pemulihan dihapus, semua sesi
-- dicabut, dan tautan `rs-wa-enroll` mode pemulihan (password saat ini wajib sebelum nomor baru diikat) dikirim
-- Keycloak ke email akun.
--
-- Tiga tabel kelas O (Operasional), modul identitas. Retensi: usulan TD (penyapu bersama pola email_change, 96 jam);
-- baris kecil, paling banyak beberapa per akun per hari (batas 3 pengajuan per akun per 24 jam ditegakkan `api`).
-- 1. patient_factor_reset_request: satu pengajuan oleh Layanan Pelanggan. `created_at` SELALU jam server (trigger),
--    acuan masa berlaku 60 menit. `reason` alasan petugas (1-500 karakter, dapat memuat data pribadi: audit hanya
--    mencatat nama field-nya). Pengajuan terbaru per akun adalah satu-satunya yang berlaku.
-- 2. patient_factor_reset_token: hash SHA-256 token tautan (token tidak pernah disimpan), dibuat pekerja email saat
--    tautan dikirim.
-- 3. patient_factor_reset_confirmation: tautan dibuka. UNIQUE (request_id) = sekali pakai; UNIQUE (intent_id) = satu
--    niat `reset_wa_factor` per konfirmasi. `created_at` jam server (acuan umur eksekusi 48 jam di worker IdP).
--
-- Hak: rs_app SELECT, INSERT, DELETE, tanpa UPDATE (baris tidak pernah diubah; pola email_change). api dan worker
-- berbagi rs_app (KEPUTUSAN-305), jadi prasyarat database di worker tidak berdiri sendiri terhadap `api` yang diretas;
-- kontrol utama tetap di Keycloak (`rs_wa_reset_pending` + tautan ke email pemilik + password saat ini, ADR-032 butir
-- 7.3), batas harian per realm, dan peringatan.
--
-- Ditambah:
-- 4. idp_provisioning_intent: tujuan `patient_factor_reset` untuk operasi `reset_wa_factor` dan `send_wa_reenroll`,
--    realm `pasien` saja. Daftar operasi dan nilai lain disalin dari definisi terakhir (CHECK operasi dan tujuan:
--    migrasi 20261215100000 termasuk `health_worker_self_registration` US-202 B1; realm tujuan: migrasi 20261215100000), tanpa mengurangi nilai mana pun. CHECK niat asal
--    tidak berubah (send_wa_reenroll selalu punya niat asal).
--
-- Modul kritis T1 (file migrasi skema dan hak role; autentikasi/pemulihan MFA): review DBA + keamanan. Maju saja
-- (ADR-019); tidak mengubah data. Kode versi sebelumnya tetap berjalan (tabel baru tidak dibaca kode lama; CHECK hanya
-- menambah nilai). Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS EXCLUSIVE dan memvalidasi CHECK
-- dengan memindai tabel di bawah lock_timeout 5 detik (tabel kecil); REFERENCES ke account dan idp_provisioning_intent
-- mengambil SHARE ROW EXCLUSIVE sesaat.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215300000) THEN
    RAISE EXCEPTION 'migration order: version 20261215300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Jam server untuk created_at (pola KEPUTUSAN-931, -1191): nilai dari kode diabaikan.
CREATE FUNCTION app.fn_patient_factor_reset_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_patient_factor_reset_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_patient_factor_reset_server_time() IS
  'created_at pengajuan dan konfirmasi atur ulang faktor pasien selalu jam server saat INSERT; acuan masa berlaku tautan 60 menit dan umur eksekusi 48 jam (US-207 AC5)';

-- 1. patient_factor_reset_request (O).
CREATE TABLE app.patient_factor_reset_request (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  account_id     uuid        NOT NULL,
  requested_by   uuid        NOT NULL,
  reason         text        NOT NULL,
  correlation_id uuid        NOT NULL,
  CONSTRAINT pk_patient_factor_reset_request PRIMARY KEY (id),
  CONSTRAINT uq_patient_factor_reset_request_id_account_id UNIQUE (id, account_id),   -- sasaran FK komposit konfirmasi
  CONSTRAINT fk_patient_factor_reset_request_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT fk_patient_factor_reset_request_requested_by FOREIGN KEY (requested_by) REFERENCES app.account (id),
  CONSTRAINT ck_patient_factor_reset_request_reason CHECK (
    length(btrim(reason)) BETWEEN 1 AND 500 AND reason = btrim(reason)),
  -- Petugas tidak dapat mengajukan atas akunnya sendiri (akun pasien dan akun admin selalu berbeda baris).
  CONSTRAINT ck_patient_factor_reset_request_not_self CHECK (requested_by <> account_id)
);
CREATE INDEX ix_patient_factor_reset_request_account_id_created_at
  ON app.patient_factor_reset_request (account_id, created_at);
CREATE INDEX ix_patient_factor_reset_request_requested_by ON app.patient_factor_reset_request (requested_by);
COMMENT ON TABLE app.patient_factor_reset_request IS 'class:O module:identitas';

REVOKE ALL ON app.patient_factor_reset_request FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.patient_factor_reset_request TO rs_app;   -- tanpa UPDATE

CREATE TRIGGER tg_patient_factor_reset_request_server_time
  BEFORE INSERT ON app.patient_factor_reset_request
  FOR EACH ROW EXECUTE FUNCTION app.fn_patient_factor_reset_server_time();

-- 2. patient_factor_reset_token (O).
CREATE TABLE app.patient_factor_reset_token (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  request_id uuid        NOT NULL,
  token_hash bytea       NOT NULL,
  CONSTRAINT pk_patient_factor_reset_token PRIMARY KEY (id),
  CONSTRAINT uq_patient_factor_reset_token_token_hash UNIQUE (token_hash),
  CONSTRAINT fk_patient_factor_reset_token_request_id FOREIGN KEY (request_id)
    REFERENCES app.patient_factor_reset_request (id),
  CONSTRAINT ck_patient_factor_reset_token_token_hash CHECK (octet_length(token_hash) = 32)
);
CREATE INDEX ix_patient_factor_reset_token_request_id ON app.patient_factor_reset_token (request_id);
COMMENT ON TABLE app.patient_factor_reset_token IS 'class:O module:identitas';

REVOKE ALL ON app.patient_factor_reset_token FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.patient_factor_reset_token TO rs_app;   -- tanpa UPDATE

-- 3. patient_factor_reset_confirmation (O).
CREATE TABLE app.patient_factor_reset_confirmation (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  request_id     uuid        NOT NULL,
  account_id     uuid        NOT NULL,
  intent_id      uuid        NOT NULL,
  correlation_id uuid        NOT NULL,
  CONSTRAINT pk_patient_factor_reset_confirmation PRIMARY KEY (id),
  CONSTRAINT uq_patient_factor_reset_confirmation_request_id UNIQUE (request_id),
  CONSTRAINT uq_patient_factor_reset_confirmation_intent_id UNIQUE (intent_id),
  CONSTRAINT fk_patient_factor_reset_confirmation_request_id_account_id FOREIGN KEY (request_id, account_id)
    REFERENCES app.patient_factor_reset_request (id, account_id),
  CONSTRAINT fk_patient_factor_reset_confirmation_intent_id_account_id FOREIGN KEY (intent_id, account_id)
    REFERENCES app.idp_provisioning_intent (id, account_id)
);
COMMENT ON TABLE app.patient_factor_reset_confirmation IS 'class:O module:identitas';

REVOKE ALL ON app.patient_factor_reset_confirmation FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.patient_factor_reset_confirmation TO rs_app;   -- tanpa UPDATE

CREATE TRIGGER tg_patient_factor_reset_confirmation_server_time
  BEFORE INSERT ON app.patient_factor_reset_confirmation
  FOR EACH ROW EXECUTE FUNCTION app.fn_patient_factor_reset_server_time();

-- 4. A1.5 idp_provisioning_intent: tujuan patient_factor_reset (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration','admin_invitation',
                       'health_worker_self_registration'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'enable_user' AND purpose = 'account_reactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan'
          AND purpose IN ('provisioning_compensation','registration_expiry','admin_invitation_cancellation'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose IN ('hr_access_recovery','patient_factor_reset'))
    OR (operation = 'update_email' AND purpose = 'email_change')
    OR (operation = 'end_other_sessions' AND purpose IN ('email_change','user_request'))
    OR (operation IN ('list_sessions','end_session') AND purpose = 'user_request')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change','user_request',
                         'patient_factor_reset')
         OR idp_realm = 'pasien')
    AND (purpose NOT IN ('admin_invitation','admin_invitation_cancellation') OR idp_realm = 'admin')
    AND (purpose <> 'health_worker_self_registration' OR idp_realm = 'nakes'));
