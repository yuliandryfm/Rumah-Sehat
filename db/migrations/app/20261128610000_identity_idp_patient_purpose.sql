-- db/migrations/app/20261128610000_identity_idp_patient_purpose.sql
-- ADR-030 langkah 1 untuk realm `pasien` (F1-T50/F1-T51, KEPUTUSAN-302, KEPUTUSAN-303, KEPUTUSAN-495): tujuan niat
-- baru `patient_self_registration` (pendaftaran mandiri pasien US-101 dan kirim ulang tautan verifikasi AC2b)
-- untuk operasi `create_user` dan `send_activation`, hanya di realm `pasien`.
--
-- Modul kritis T1 (autentikasi; file migrasi skema; ADR-008, ADR-030): review DBA + keamanan.
-- Ketentuan: hanya melonggarkan CHECK dengan menambah satu nilai tujuan dan mengikatnya ke satu realm; tidak ada
-- kolom, tabel, atau hak baru (hak tabel niat tidak berubah, 20261125100000). Maju saja (ADR-019).
--
-- Dua CHECK diganti dalam satu transaksi (DROP lalu ADD), sehingga tidak ada celah tanpa pembatasan. Baris yang
-- sudah ada hanya bertujuan `hr_*`, `account_deactivation`, dst., yang tetap lolos CHECK baru.

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261128610000) THEN
    RAISE EXCEPTION 'migration order: version 20261128610000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan' AND purpose = 'provisioning_compensation')
    OR (operation = 'reconcile' AND purpose = 'reconciliation')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation') OR idp_realm = 'korporat')
    AND (purpose <> 'patient_self_registration' OR idp_realm = 'pasien'));
