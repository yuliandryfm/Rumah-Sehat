-- db/migrations/app/20261210750000_partner_onboarding.sql
-- US-205 AC1 (BR-006, BR-031): pendaftaran rekanan oleh Verifikator di Back Office. Dua tabel modul katalog:
-- 1. partner_capability (M, DD A5.2): kemampuan rekanan; klinik yang juga menjual produk punya dua baris (AB-65,
--    "klinik dapat sekaligus outlet" US-205 AC1).
-- 2. partner_license_document (M, DD A5.3): dokumen izin usaha rekanan = stored_file kategori
--    partner_license_document di bucket license_document (ADR-018).
-- Tabel partner (A5.1) sudah ada sejak 20261130100000; pendaftaran menulis baris baru berstatus
-- pending_verification dan integration_status not_started.
--
-- Modul kritis T1 (berkas dokumen ADR-018, migrasi ADR-008): review DBA. Sumber: DD A5.2, A5.3, §0.3-§0.6;
-- docs/05-physical-schema.md §1, §4.1, §4.2, §11.2, §11.3; PRD US-205 AC1, AC4. Maju saja (ADR-019).
--
-- Ketentuan:
-- - document_type_code: DD A5.3 "kode dari document_requirement". Tabel document_requirement (A5.6, diatur Super
--   Admin, UP-19) dan daftar dokumen wajib per jenis rekanan belum ada ([TIDAK DIKETAHUI] L-02, L-03; US-205 AC4),
--   sehingga tidak ada FK; daftar kode yang diterima ditegakkan aplikasi. CHECK di sini hanya bentuk kode.
-- - review_status beserta kolom keputusan (reviewed_at, reviewed_by, rejection_reason) disiapkan sesuai DD; jalur
--   pemeriksaan dokumen (US-205 AC2) belum ditulis di migrasi ini. CHECK menjaga konsistensi keputusan.
-- - Satu berkas satu dokumen (UQ file_id). Hapus lunak rekanan (TD-92) tidak menyentuh tabel ini; pembaca selalu
--   menyaring rekanan terhapus.
-- - Hak: M rs_app S, I, U tanpa DELETE (ADR-003); pekerja privasi S. Tanpa kolom data pribadi (nomor dokumen izin
--   usaha milik badan usaha), sehingga tanpa kolom "Anonimkan".
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261210750000) THEN
    RAISE EXCEPTION 'migration order: version 20261210750000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. partner_capability (M).
CREATE TABLE app.partner_capability (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  partner_id    uuid        NOT NULL,
  capability    text        NOT NULL,
  CONSTRAINT pk_partner_capability PRIMARY KEY (id),
  CONSTRAINT fk_partner_capability_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_capability_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_capability_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_capability_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_partner_capability_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_capability_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_capability_capability CHECK (capability IN ('clinic','lab','outlet'))
);
-- DD A5.2; juga pelayan FK partner_id untuk baris belum terhapus.
CREATE UNIQUE INDEX uqp_partner_capability_partner_id_capability
  ON app.partner_capability (partner_id, capability) WHERE deleted_at IS NULL;   -- [SRC-33]
-- Pelayan FK partner_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_partner_capability_partner_id ON app.partner_capability (partner_id);
COMMENT ON TABLE app.partner_capability IS 'class:M module:katalog';

REVOKE ALL ON app.partner_capability FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_capability TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_capability TO rs_privacy_worker;

-- 2. partner_license_document (M).
CREATE TABLE app.partner_license_document (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  created_by         uuid        NULL,
  updated_at         timestamptz NOT NULL DEFAULT now(),
  updated_by         uuid        NULL,
  deleted_at         timestamptz NULL,
  deleted_by         uuid        NULL,
  delete_reason      text        NULL,
  partner_id         uuid        NOT NULL,
  document_type_code text        NOT NULL,
  document_number    text        NULL,
  issued_on          date        NULL,
  expires_on         date        NULL,
  file_id            uuid        NOT NULL,
  review_status      text        NOT NULL,
  reviewed_at        timestamptz NULL,
  reviewed_by        uuid        NULL,
  rejection_reason   text        NULL,
  CONSTRAINT pk_partner_license_document PRIMARY KEY (id),
  CONSTRAINT fk_partner_license_document_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_license_document_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_license_document_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_license_document_reviewed_by FOREIGN KEY (reviewed_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_license_document_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT fk_partner_license_document_file_id FOREIGN KEY (file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_partner_license_document_file_id UNIQUE (file_id),
  CONSTRAINT ck_partner_license_document_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_license_document_reason_length CHECK (
    delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_license_document_document_type_code CHECK (document_type_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_partner_license_document_document_number_length CHECK (
    document_number IS NULL OR char_length(btrim(document_number)) BETWEEN 1 AND 100),
  CONSTRAINT ck_partner_license_document_dates CHECK (
    issued_on IS NULL OR expires_on IS NULL OR expires_on >= issued_on),
  CONSTRAINT ck_partner_license_document_review_status CHECK (
    review_status IN ('pending','approved','rejected','superseded')),
  -- Menunggu: belum diputuskan; disetujui/ditolak: pemutus dan waktunya wajib; alasan hanya untuk penolakan.
  CONSTRAINT ck_partner_license_document_review_decision CHECK (
    (review_status = 'pending' AND reviewed_at IS NULL AND reviewed_by IS NULL AND rejection_reason IS NULL)
    OR (review_status = 'approved' AND reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL AND rejection_reason IS NULL)
    OR (review_status = 'rejected' AND reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL
        AND rejection_reason IS NOT NULL)
    OR review_status = 'superseded'),
  CONSTRAINT ck_partner_license_document_rejection_reason_length CHECK (
    rejection_reason IS NULL OR char_length(btrim(rejection_reason)) BETWEEN 1 AND 500)
);
-- Dokumen per rekanan (layar Back Office) dan pelayan FK partner_id.
CREATE INDEX ix_partner_license_document_partner_id_created_at
  ON app.partner_license_document (partner_id, created_at);
COMMENT ON TABLE app.partner_license_document IS 'class:M module:katalog';

REVOKE ALL ON app.partner_license_document FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_license_document TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_license_document TO rs_privacy_worker;
