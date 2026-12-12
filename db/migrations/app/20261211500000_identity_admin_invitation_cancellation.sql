-- db/migrations/app/20261211500000_identity_admin_invitation_cancellation.sql
-- US-208 TD-653 (`[USER]` Telegram 2026-12-12 08:10 UTC "A"; ADR-030 butir 3 dan 5): Super Admin membatalkan undangan
-- admin yang belum diterima dari layar Kelola admin. Bila pengguna Keycloak undangan sudah dibuat worker IdP (akun
-- `pending_activation`), proses `api` mencatat niat `delete_orphan` bertujuan baru `admin_invitation_cancellation`
-- (asal: niat `create_user` undangan itu) di transaksi beraudit yang sama dengan pembatalannya; worker IdP menghapus
-- pengguna Keycloak menurut atribut niat asal lalu menghapus lunak akun di transaksi hasilnya (email bebas lagi
-- hanya sesudah pengguna Keycloak tiada, pola KEPUTUSAN-526). Perluasan (expand §11.3) CHECK
-- idp_provisioning_intent: tujuan baru hanya untuk operasi `delete_orphan`, hanya realm `admin`.
--
-- Modul kritis T1 (file migrasi skema; autentikasi dan akun admin): review DBA + keamanan. Maju saja (ADR-019);
-- tidak mengubah data, kolom, atau hak. Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS
-- EXCLUSIVE dan memindai tabel untuk validasi CHECK di bawah lock_timeout 5 detik (tabel kecil, kelas T). Baris
-- lama tidak memakai tujuan baru sehingga lolos CHECK baru. ck_idp_provisioning_intent_operation dan
-- ck_idp_provisioning_intent_origin tidak berubah (`delete_orphan` tetap wajib punya niat asal).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261211500000) THEN
    RAISE EXCEPTION 'migration order: version 20261211500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A1.5 idp_provisioning_intent: tujuan pembatalan undangan admin (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration','admin_invitation'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan'
          AND purpose IN ('provisioning_compensation','registration_expiry','admin_invitation_cancellation'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')
    OR (operation IN ('update_email','end_other_sessions') AND purpose = 'email_change')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change') OR idp_realm = 'pasien')
    AND (purpose NOT IN ('admin_invitation','admin_invitation_cancellation') OR idp_realm = 'admin'));
