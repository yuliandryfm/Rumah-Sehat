-- db/migrations/app/20261219700000_rs_admin_app_access.sql
-- CR-063 (keputusan pemilik Telegram 2026-12-19 opsi A [USER], KEPUTUSAN-1850): Back Office mengelola beberapa aplikasi.
-- Sub-peran admin tetap (rs_admin_role), ditambah daftar aplikasi Back Office yang boleh diakses setiap admin:
-- rs_admin_app_access (M, modul identitas), pola persis rs_admin_role (DD A1.2, physical schema §4.3). Akses endpoint
-- backoffice = sub-peran kebijakan rute DAN aplikasi rute (authz::AdminAppScope, ADR-012 amandemen CR-063).
--
-- Ketentuan:
-- - Kode aplikasi = authz::AdminApp::as_str: patient_app (Aplikasi Pasien), practitioner_app (Aplikasi Tenaga Kesehatan),
--   corporate_web (Web Korporat), partner_portal (Portal Rekanan), public_site (Situs Ruang Sehat), general (Umum).
-- - id tanpa nilai bawaan (ADR-002, KEPUTUSAN-93); created_at/updated_at DEFAULT now() hanya jaring pengaman, kode
--   mengisi jam server dari Clock; FK tanpa CASCADE; FK aktor tanpa index (sama dengan rs_admin_role).
-- - Master (ADR-003): pencabutan = soft delete (deleted_at, deleted_by, delete_reason); satu baris aktif per
--   (account_id, app) lewat partial unique index [SRC-33]. Setiap pemberian/pencabutan oleh Super Admin dicatat E-11
--   (admin_app_granted / admin_app_revoked) di transaksi yang sama (modul identity, admin_service).
-- - Pengisian awal (KEPUTUSAN-1850): setiap akun admin Ruang Sehat yang belum dihapus (aktif, menunggu aktivasi, atau
--   nonaktif) memperoleh keenam aplikasi, sehingga akses yang ada sebelum migrasi tidak berubah (tidak ada admin yang
--   kehilangan menu). Super Admin kemudian mempersempit lewat Kelola admin. created_by/updated_by NULL = sistem
--   (migrasi), sama dengan pengisian awal corporate_member_role_event; ID baris dari fungsi bawaan PostgreSQL 18 uuidv7()
--   [SRC-32] karena jumlah baris tidak diketahui saat menulis migrasi (bukan nilai bawaan kolom).
-- - Hak sama dengan rs_admin_role (kelas M): rs_app S, I, U tanpa DELETE; rs_privacy_worker S. Tanpa kolom anonymize
--   (tidak ada data pribadi: hanya ID akun dan kode aplikasi).
-- - Kunci (§11.3): CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada app.account; INSERT pengisian
--   awal hanya menyentuh tabel baru (jumlah admin kecil).
--
-- Modul kritis T1 (otorisasi ADR-012, migrasi dan hak role ADR-008): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261219700000) THEN
    RAISE EXCEPTION 'migration order: version 20261219700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.rs_admin_app_access (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  account_id    uuid        NOT NULL,
  app           text        NOT NULL,
  CONSTRAINT pk_rs_admin_app_access PRIMARY KEY (id),
  CONSTRAINT fk_rs_admin_app_access_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_rs_admin_app_access_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_rs_admin_app_access_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_rs_admin_app_access_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT ck_rs_admin_app_access_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_rs_admin_app_access_app CHECK (app IN
    ('patient_app','practitioner_app','corporate_web','partner_portal','public_site','general'))
);
-- Satu baris aktif per (akun, aplikasi); juga pelayan FK account_id dan bacaan resolver akun per akun.
CREATE UNIQUE INDEX uqp_rs_admin_app_access_account_id_app
  ON app.rs_admin_app_access (account_id, app) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.rs_admin_app_access IS 'class:M module:identitas';

REVOKE ALL ON app.rs_admin_app_access FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.rs_admin_app_access TO rs_app;        -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.rs_admin_app_access TO rs_privacy_worker;

-- Pengisian awal: semua admin Ruang Sehat yang ada memegang keenam aplikasi (akses tidak berubah, KEPUTUSAN-1850).
INSERT INTO app.rs_admin_app_access (id, created_by, updated_by, account_id, app)
SELECT uuidv7(), NULL, NULL, a.id, v.app
  FROM app.account a
 CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'),
                    ('general')) AS v(app)
 WHERE a.account_type = 'rs_admin' AND a.deleted_at IS NULL;
