-- db/migrations/app/20261215100000_identity_idp_health_worker_purpose.sql
-- US-202 bagian B1 (pendaftaran mandiri tenaga kesehatan, realm `nakes`; ADR-011 butir 6 "pola yang sama" dengan
-- pasien, ADR-030 langkah 1, KEPUTUSAN-1741, KEPUTUSAN-1742): tujuan niat baru `health_worker_self_registration` untuk
-- operasi `create_user` dan `send_activation`, hanya di realm `nakes`. Kompensasi (`delete_orphan` bertujuan
-- `provisioning_compensation`) sudah berlaku untuk semua realm dan tidak berubah.
--
-- Modul kritis T1 (autentikasi; file migrasi skema; ADR-008, ADR-030): review DBA + keamanan.
-- Ketentuan: hanya melonggarkan CHECK dengan menambah satu nilai tujuan dan mengikatnya ke satu realm; tidak ada
-- kolom, tabel, atau hak baru. Maju saja (ADR-019); tidak mengubah data. Kode versi sebelumnya tetap berjalan (baris
-- lama lolos CHECK baru; kode lama tidak pernah menulis tujuan baru).
--
-- Dua CHECK diganti dalam satu transaksi (DROP lalu ADD), sehingga tidak ada celah tanpa pembatasan. Isi CHECK lain
-- sama persis dengan 20261215000000 (termasuk `enable_user`/`account_reactivation` dari US-207). Kunci (§11.3): ALTER TABLE mengambil ACCESS EXCLUSIVE dan memindai tabel niat
-- untuk validasi CHECK di bawah lock_timeout 5 detik (tabel kecil).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215100000) THEN
    RAISE EXCEPTION 'migration order: version 20261215100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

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
    OR (operation IN ('reset_wa_factor','send_wa_reenroll') AND purpose = 'hr_access_recovery')
    OR (operation = 'update_email' AND purpose = 'email_change')
    OR (operation = 'end_other_sessions' AND purpose IN ('email_change','user_request'))
    OR (operation IN ('list_sessions','end_session') AND purpose = 'user_request')),
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change','user_request')
         OR idp_realm = 'pasien')
    AND (purpose NOT IN ('admin_invitation','admin_invitation_cancellation') OR idp_realm = 'admin')
    AND (purpose <> 'health_worker_self_registration' OR idp_realm = 'nakes'));
