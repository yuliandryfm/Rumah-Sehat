-- db/migrations/app/20261215000000_identity_account_reactivation.sql
-- US-207 AC4 (BR-060; usulan amandemen ADR-030 2026-12-14): pengaktifan kembali akun nonaktif oleh admin Ruang Sehat.
-- Proses `api` tidak memanggil Keycloak (ADR-030 butir 1): akun aplikasi kembali `active` di transaksi beraudit yang
-- sama dengan niat `enable_user` (tujuan `account_reactivation`) dan job-nya; worker IdP lalu menjalankan
-- `PUT users/{id}` `{"enabled": true}` hanya bila akun aplikasi masih `active`, dan memeriksa ulang status sesudahnya.
--
-- 1. idp_provisioning_intent: operasi `enable_user`, tujuan `account_reactivation` (semua realm akun; tanpa niat asal,
--    sehingga CHECK `ck_idp_provisioning_intent_origin` dan `ck_idp_provisioning_intent_purpose_realm` tidak berubah).
--
-- Pencabutan sesi saat penonaktifan memakai alasan yang sudah ada (`account_deactivated`, migrasi 20261119100000):
-- tidak ada perubahan `session_revocation`.
--
-- Modul kritis T1 (file migrasi skema; autentikasi dan sesi): review DBA + keamanan. Maju saja (ADR-019); tidak
-- mengubah data. Kode versi sebelumnya tetap berjalan (CHECK hanya menambah nilai, baris lama lolos; operasi baru
-- tidak pernah ditulis kode lama). Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS EXCLUSIVE dan
-- memindai tabel untuk validasi CHECK di bawah lock_timeout 5 detik (tabel kecil).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215000000) THEN
    RAISE EXCEPTION 'migration order: version 20261215000000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A1.5 idp_provisioning_intent: operasi dan tujuan pengaktifan kembali (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_operation,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  ADD CONSTRAINT ck_idp_provisioning_intent_operation CHECK (operation IN
    ('create_user','send_activation','disable_user','logout_user','delete_orphan','reconcile','reset_wa_factor',
     'send_wa_reenroll','update_email','end_other_sessions','list_sessions','end_session','enable_user')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose CHECK (
    (operation IN ('create_user','send_activation')
       AND purpose IN ('hr_self_registration','hr_invitation','patient_self_registration','admin_invitation'))
    OR (operation = 'disable_user' AND purpose = 'account_deactivation')
    OR (operation = 'enable_user' AND purpose = 'account_reactivation')
    OR (operation = 'logout_user' AND purpose = 'session_revocation')
    OR (operation = 'delete_orphan'
          AND purpose IN ('provisioning_compensation','registration_expiry','admin_invitation_cancellation'))
    OR (operation = 'reconcile' AND purpose = 'reconciliation')
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')
    OR (operation = 'update_email' AND purpose = 'email_change')
    OR (operation = 'end_other_sessions' AND purpose IN ('email_change','user_request'))
    OR (operation IN ('list_sessions','end_session') AND purpose = 'user_request'));
