-- db/migrations/app/20261229200000_identity_wa_phone_sync.sql
-- US-101/US-105, KEPUTUSAN-752 `[USER]` (satu nomor), TD-460 (usulan amandemen ADR-030 2026-12-28, **Diusulkan**):
-- nomor WhatsApp terverifikasi pasien (atribut Keycloak `rs_wa_phone`, diikat `rs-wa-enroll` saat aktivasi atau
-- pemulihan) menjadi nomor HP profil `patient.phone`. Proses `api` tidak memanggil Keycloak (ADR-030 butir 1) dan event
-- Keycloak tidak pernah membawa nomor (ADR-032 butir 5), jadi pengambil event mencatat niat `sync_wa_phone` (tujuan
-- `wa_phone_sync`, realm `pasien` saja, tanpa niat asal) saat event `UPDATE_CREDENTIAL` `credential_type=rs-wa-phone`
-- sukses untuk akun pasien; worker IdP menjalankan satu `GET users/{id}` (hanya baca) lalu menulis `patient.phone` di
-- transaksi hasil.
--
-- 1. idp_provisioning_intent: operasi `sync_wa_phone`, tujuan `wa_phone_sync` (realm `pasien`). Daftar operasi
--    disalin dari migrasi 20261215000000, CHECK tujuan dan realm dari migrasi 20261215300000 dan 20261225430000, tanpa
--    mengurangi nilai mana pun. CHECK niat asal tidak berubah (operasi baru tidak ada di daftar wajib niat asal, jadi
--    niat asal wajib NULL).
--
-- Modul kritis T1 (file migrasi skema; autentikasi): review DBA + keamanan. Maju saja (ADR-019); tidak mengubah data.
-- Kode versi sebelumnya tetap berjalan (CHECK hanya menambah nilai, baris lama lolos; operasi baru tidak pernah ditulis
-- kode lama; job `idp_sync_wa_phone` yang mungkin tertinggal untuk worker lama digagalkan penyapu jenis tak dikenal).
-- Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS EXCLUSIVE dan memindai tabel untuk validasi CHECK
-- di bawah lock_timeout 5 detik (tabel kecil).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229200000) THEN
    RAISE EXCEPTION 'migration order: version 20261229200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A1.5 idp_provisioning_intent: operasi dan tujuan salin nomor WhatsApp terverifikasi (hanya menambah nilai).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_operation,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose,
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_operation CHECK (operation IN
    ('create_user','send_activation','disable_user','logout_user','delete_orphan','reconcile','reset_wa_factor',
     'send_wa_reenroll','update_email','end_other_sessions','list_sessions','end_session','enable_user',
     'sync_wa_phone')),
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
    OR (operation IN ('list_sessions','end_session') AND purpose = 'user_request')
    OR (operation = 'sync_wa_phone' AND purpose = 'wa_phone_sync')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change','patient_factor_reset',
                         'wa_phone_sync')
         OR idp_realm = 'pasien')
    AND (purpose <> 'user_request' OR idp_realm IN ('pasien','admin'))
    AND (purpose NOT IN ('admin_invitation','admin_invitation_cancellation') OR idp_realm = 'admin')
    AND (purpose <> 'health_worker_self_registration' OR idp_realm = 'nakes'));
