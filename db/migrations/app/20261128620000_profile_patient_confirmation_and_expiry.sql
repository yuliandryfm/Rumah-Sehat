-- db/migrations/app/20261128620000_profile_patient_confirmation_and_expiry.sql
-- F1-T50 keputusan user S1 (`[USER]` Telegram 2026-11-28 15:55 "A", KEPUTUSAN-524 s.d. KEPUTUSAN-526): data pendaftaran pasien (nama,
-- tanggal lahir, jenis kelamin, penerima layanan pemilik) dan persetujuan berstatus "belum terkonfirmasi" sampai
-- pasien mengonfirmasinya sekali pada login pertama setelah aktivasi; pendaftaran yang tidak diaktivasi dalam 7 hari
-- dibersihkan otomatis, termasuk pengguna Keycloak lewat niat IdP.
--
-- Modul kritis T1 (persetujuan, autentikasi, file migrasi skema; ADR-003, ADR-004, ADR-008, ADR-013, ADR-030): review
-- DBA + keamanan. Maju saja (ADR-019).
--
-- Ketentuan:
-- - A2.1 patient: kolom `profile_confirmed_at timestamptz NULL` (NULL = belum terkonfirmasi; bukan boolean, supaya
--   waktunya tercatat, mengikuti pola `*_at` tabel ini). Baris yang sudah ada diberi `created_at` (data sebelum
--   aturan ini tidak melewati konfirmasi; belum ada data produksi). Trigger satu arah menolak mengosongkan atau
--   mengubah nilai yang sudah terisi: konfirmasi tidak dapat dicabut atau dimundurkan oleh role aplikasi. Bukti
--   persetujuan `consent_record` (T, ADR-004) TIDAK diubah: persetujuan "ditautkan" ke konfirmasi lewat kolom ini
--   (berlaku efektif sejak `profile_confirmed_at`), bukan dicatat ulang (KEPUTUSAN-525).
-- - A1.1 account: indeks parsial pencarian akun pasien yang belum diaktivasi untuk penyapu kedaluwarsa (worker,
--   FOR UPDATE SKIP LOCKED), tanpa kolom baru: batas waktu dihitung dari `created_at`.
-- - A1.5 idp_provisioning_intent: tujuan baru `registration_expiry` untuk operasi `delete_orphan` (hanya realm
--   `pasien`): menghapus pengguna Keycloak milik pendaftaran yang kedaluwarsa. Hak tabel tidak berubah.

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261128620000) THEN
    RAISE EXCEPTION 'migration order: version 20261128620000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A2.1 patient: penanda konfirmasi data diri.
ALTER TABLE app.patient ADD COLUMN profile_confirmed_at timestamptz NULL;
UPDATE app.patient SET profile_confirmed_at = created_at WHERE profile_confirmed_at IS NULL;
-- Konfirmasi tidak mungkin mendahului pembuatan baris (review DBA F1-T50 putaran 2).
ALTER TABLE app.patient
  ADD CONSTRAINT ck_patient_profile_confirmed_after_created
  CHECK (profile_confirmed_at IS NULL OR profile_confirmed_at >= created_at);

CREATE FUNCTION app.fn_patient_profile_confirmed_once()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF OLD.profile_confirmed_at IS NOT NULL
     AND NEW.profile_confirmed_at IS DISTINCT FROM OLD.profile_confirmed_at THEN
    RAISE EXCEPTION 'profile_confirmed_at tidak dapat diubah setelah terisi'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_patient_profile_confirmed_once';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_patient_profile_confirmed_once() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_patient_profile_confirmed_once() IS
  'Konfirmasi data diri pasien satu arah (KEPUTUSAN-525)';
CREATE TRIGGER tg_patient_profile_confirmed_once
  BEFORE UPDATE OF profile_confirmed_at ON app.patient
  FOR EACH ROW EXECUTE FUNCTION app.fn_patient_profile_confirmed_once();
COMMENT ON COLUMN app.patient.profile_confirmed_at IS
  'NULL = data diri dan persetujuan pendaftaran belum dikonfirmasi pasien (US-101, KEPUTUSAN-524); satu arah';

-- A1.1 account: penyapu pendaftaran pasien yang belum diaktivasi (KEPUTUSAN-526).
CREATE INDEX ix_account_patient_unactivated_created_at
  ON app.account (created_at)
  WHERE account_type = 'patient' AND status IN ('pending_provisioning', 'pending_activation')
    AND deleted_at IS NULL;

-- A1.5 idp_provisioning_intent: tujuan registration_expiry.
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan' AND purpose IN ('provisioning_compensation','registration_expiry'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry') OR idp_realm = 'pasien'));
