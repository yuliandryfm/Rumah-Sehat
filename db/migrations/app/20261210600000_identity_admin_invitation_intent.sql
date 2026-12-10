-- db/migrations/app/20261210600000_identity_admin_invitation_intent.sql
-- US-208 AC1, AC5 (TD-102; ADR-030 "Perubahan implementasi" langkah 5, KEPUTUSAN-590): akun admin Ruang Sehat yang
-- dibuat Super Admin lewat backoffice disediakan worker IdP, bukan proses `api` (TD-26: `api` tidak memegang klien
-- `manage-users`). Perluasan (expand §11.3) CHECK idp_provisioning_intent: tujuan `admin_invitation` untuk operasi
-- `create_user` dan `send_activation`, hanya realm `admin`. Penonaktifan memakai pasangan yang sudah ada
-- (`disable_user` + `account_deactivation`, tanpa batas realm).
--
-- Modul kritis T1 (file migrasi skema; autentikasi dan akun admin): review DBA + keamanan. Maju saja (ADR-019);
-- tidak mengubah data, kolom, atau hak. Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS
-- EXCLUSIVE dan memindai tabel untuk validasi CHECK di bawah lock_timeout 5 detik (tabel kecil, kelas T). Baris
-- lama tidak memakai tujuan baru sehingga lolos CHECK baru. ck_idp_provisioning_intent_operation dan
-- ck_idp_provisioning_intent_origin tidak berubah.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261210600000) THEN
    RAISE EXCEPTION 'migration order: version 20261210600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A1.5 idp_provisioning_intent: tujuan undangan admin (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration','admin_invitation'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan' AND purpose IN ('provisioning_compensation','registration_expiry'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')
    OR (operation IN ('update_email','end_other_sessions') AND purpose = 'email_change')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change') OR idp_realm = 'pasien')
    AND (purpose <> 'admin_invitation' OR idp_realm = 'admin'));
