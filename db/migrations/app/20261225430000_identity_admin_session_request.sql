-- db/migrations/app/20261225430000_identity_admin_session_request.sql
-- US-110 bagian Back Office (realm `admin`, `/backoffice/v1/me/session-lists`, `/backoffice/v1/me/sessions/*`; ADR-030
-- amandemen 2026-12-13, KEPUTUSAN-1737, KEPUTUSAN-1740): admin Ruang Sehat melihat dan mengakhiri sesi aktif akunnya
-- sendiri dengan pola yang sama dengan aplikasi pasien. Proses `api` tetap tidak memanggil Keycloak: niat
-- `list_sessions`, `end_session`, dan `end_other_sessions` bertujuan `user_request` dijalankan worker IdP realm `admin`
-- (klien `rs-backend-idp-worker`, `manage-users`, tanpa peran Keycloak baru).
--
-- 1. idp_provisioning_intent: tujuan `user_request` boleh di realm `pasien` ATAU `admin` (sebelumnya `pasien` saja).
--    CHECK realm tujuan disalin dari definisi terakhir (migrasi 20261215300000) tanpa mengurangi nilai mana pun; CHECK
--    operasi, tujuan, dan niat asal tidak berubah. Realm `korporat` dan `nakes` tetap ditolak untuk `user_request`.
--
-- Tabel `idp_session_request`, `idp_session_list_entry`, dan alasan pencabutan `user_revoke` dipakai apa adanya
-- (tidak bergantung realm; FK komposit (intent_id, account_id) mengikat permintaan ke akun niat).
--
-- Modul kritis T1 (file migrasi skema; autentikasi dan sesi): review DBA + keamanan. Maju saja (ADR-019); tidak
-- mengubah data. Kode versi sebelumnya tetap berjalan (CHECK hanya menambah pasangan yang sah; baris lama lolos).
-- Kunci (§11.3): ALTER TABLE idp_provisioning_intent mengambil ACCESS EXCLUSIVE dan memvalidasi CHECK dengan memindai
-- tabel di bawah lock_timeout 5 detik (tabel kecil).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225430000) THEN
    RAISE EXCEPTION 'migration order: version 20261225430000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A1.5 idp_provisioning_intent: `user_request` di realm pasien atau admin (hanya menambah pasangan).
ALTER TABLE app.idp_provisioning_intent
  DROP CONSTRAINT ck_idp_provisioning_intent_purpose_realm,
  ADD CONSTRAINT ck_idp_provisioning_intent_purpose_realm CHECK (
    (purpose NOT IN ('hr_self_registration','hr_invitation','hr_access_recovery') OR idp_realm = 'korporat')
    AND (purpose NOT IN ('patient_self_registration','registration_expiry','email_change','patient_factor_reset')
         OR idp_realm = 'pasien')
    AND (purpose <> 'user_request' OR idp_realm IN ('pasien','admin'))
    AND (purpose NOT IN ('admin_invitation','admin_invitation_cancellation') OR idp_realm = 'admin')
    AND (purpose <> 'health_worker_self_registration' OR idp_realm = 'nakes'));
