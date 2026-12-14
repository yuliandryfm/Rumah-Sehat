-- db/migrations/app/20261215200000_practitioner_health_worker.sql
-- US-202 bagian B1 (pendaftaran tenaga kesehatan; KEPUTUSAN-1742): dua tabel modul Tenaga kesehatan (`practitioner`,
-- kode modul 03, docs/04-arsitektur.md §3 "Tenaga kesehatan → A4"):
-- 1. health_worker (M, DD A4.1): profil tenaga kesehatan, satu akun realm `nakes` per baris hidup, dinaungi satu
--    klinik rekanan (AB-50, `[USER] T4-Q4`).
-- 2. health_worker_license (M, DD A4.2): nomor dan berkas STR, SIP, surat penugasan; setiap unggahan baru = baris baru.
--
-- Modul kritis T1 (file migrasi skema dan hak role ADR-008; berkas dokumen identitas dan klinis ADR-018; data pribadi
-- ADR-013): review DBA + keamanan. Sumber: DD A4.1, A4.2, §0.4 STD-M, §0.6 A; docs/05-physical-schema.md §1, §4.1,
-- §4.11, §11.2, §11.3, §12 (T-06, T-07); PRD US-202 AC1-AC3, US-204. Maju saja (ADR-019).
--
-- Ketentuan:
-- - health_worker_license.file_id NULL diperbolehkan (SIMPANGAN dari DD A4.2 "tidak", usulan pembaruan DD): sesuai
--   KEPUTUSAN-1742 dokumen diunggah SETELAH login pertama dari layar status (slot unggah milik pemilik, ADR-018),
--   sedangkan nomor STR/SIP dan tanggal berakhir SIP dicatat saat pendaftaran (US-202 AC1, AC3). Baris tanpa berkas
--   hanya boleh berstatus `pending` (ck_health_worker_license_file_review): dokumen tanpa berkas tidak dapat disetujui.
-- - document_type_code: DD A4.2 "kode dari document_requirement"; tabel itu (A5.6) dan daftar final dokumen tenaga
--   kesehatan belum ada ([TIDAK DIKETAHUI] L-07), sehingga tanpa FK; daftar awal `str`, `sip`, `assignment_letter`
--   ditegakkan aplikasi. CHECK di sini hanya bentuk kode (preseden partner_license_document, 20261210750000).
-- - CHECK DD A4.2: baris `sip` wajib punya expires_on. Penolakan SIP yang sudah berakhir (US-202 AC3) di aplikasi,
--   karena "hari ini" bergantung jam server WIB, bukan CHECK.
-- - health_worker.phone dibiarkan NULL saat pendaftaran: nomor WhatsApp belum terverifikasi hanya disimpan terenkripsi
--   di idp_phone_pending (CR-048 B48-T5) sampai dibuktikan di tautan aktivasi.
-- - Profesi dan status verifikasi = CHECK DD. approved_at wajib bila disetujui.
-- - Hak (T-06/T-07): rs_app S, I, U tanpa DELETE (ADR-003); rs_privacy_worker S + U per kolom "Anonimkan" (DD:
--   health_worker.full_name, health_worker.phone, health_worker_license.document_number) beserta anonymized_at,
--   updated_at, updated_by. file_id bukan kolom "Anonimkan" (berkas dimusnahkan lewat jalur berkas ADR-018).
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada account, partner,
--   stored_file.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215200000) THEN
    RAISE EXCEPTION 'migration order: version 20261215200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. health_worker (M).
CREATE TABLE app.health_worker (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  updated_by          uuid        NULL,
  deleted_at          timestamptz NULL,
  deleted_by          uuid        NULL,
  delete_reason       text        NULL,
  account_id          uuid        NOT NULL,
  partner_id          uuid        NOT NULL,
  full_name           text        NOT NULL,
  profession          text        NOT NULL,
  phone               text        NULL,
  verification_status text        NOT NULL,
  approved_at         timestamptz NULL,
  anonymized_at       timestamptz NULL,
  CONSTRAINT pk_health_worker PRIMARY KEY (id),
  CONSTRAINT fk_health_worker_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_health_worker_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_health_worker_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  -- Nama sesudah pemangkasan aplikasi (aturan nama US-105 AC1a): 1-100 karakter, tanpa spasi tepi.
  CONSTRAINT ck_health_worker_full_name CHECK (char_length(full_name) BETWEEN 1 AND 100
    AND full_name = btrim(full_name)),
  CONSTRAINT ck_health_worker_profession CHECK (
    profession IN ('doctor','psychologist','physiotherapist','medical_staff')),
  -- Bentuk normal aplikasi (ADR-032 butir 6): +62 lalu 8-13 digit.
  CONSTRAINT ck_health_worker_phone CHECK (phone IS NULL OR phone ~ '^\+62[0-9]{8,13}$'),
  CONSTRAINT ck_health_worker_verification_status CHECK (
    verification_status IN ('pending','approved','rejected')),
  CONSTRAINT ck_health_worker_approved_at CHECK (verification_status <> 'approved' OR approved_at IS NOT NULL)
);
-- DD A4.1: satu profil hidup per akun.
CREATE UNIQUE INDEX uqp_health_worker_account_id
  ON app.health_worker (account_id) WHERE deleted_at IS NULL;                 -- [SRC-33]
-- DD A4.1: pencarian nama (US-303 AC1).
CREATE INDEX ix_health_worker_full_name_trgm
  ON app.health_worker USING gin (full_name ext.gin_trgm_ops) WHERE deleted_at IS NULL;   -- [SRC-42]
-- Pelayan FK account_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_health_worker_account_id ON app.health_worker (account_id);
-- DD A4.1 "ix (partner_id) WHERE deleted_at IS NULL" dipenuhi index penuh ini (juga pelayan FK untuk baris terhapus);
-- index parsial terpisah di kolom yang sama hanya menambah biaya tulis.
CREATE INDEX ix_health_worker_partner_id ON app.health_worker (partner_id);
COMMENT ON TABLE app.health_worker IS 'class:M module:tenaga_kesehatan';
COMMENT ON COLUMN app.health_worker.full_name IS 'anonymize';
COMMENT ON COLUMN app.health_worker.phone IS 'anonymize';

REVOKE ALL ON app.health_worker FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.health_worker TO rs_app;               -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.health_worker TO rs_privacy_worker;
GRANT UPDATE (full_name, phone, anonymized_at, updated_at, updated_by) ON app.health_worker TO rs_privacy_worker;

-- 2. health_worker_license (M).
CREATE TABLE app.health_worker_license (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  created_by         uuid        NULL,
  updated_at         timestamptz NOT NULL DEFAULT now(),
  updated_by         uuid        NULL,
  deleted_at         timestamptz NULL,
  deleted_by         uuid        NULL,
  delete_reason      text        NULL,
  health_worker_id   uuid        NOT NULL,
  document_type_code text        NOT NULL,
  document_number    text        NULL,
  expires_on         date        NULL,
  file_id            uuid        NULL,
  review_status      text        NOT NULL,
  reviewed_at        timestamptz NULL,
  reviewed_by        uuid        NULL,
  rejection_reason   text        NULL,
  anonymized_at      timestamptz NULL,
  CONSTRAINT pk_health_worker_license PRIMARY KEY (id),
  CONSTRAINT fk_health_worker_license_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_license_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_license_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_license_reviewed_by FOREIGN KEY (reviewed_by) REFERENCES app.account (id),
  CONSTRAINT fk_health_worker_license_health_worker_id
    FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  CONSTRAINT fk_health_worker_license_file_id FOREIGN KEY (file_id) REFERENCES app.stored_file (id),
  -- Satu berkas satu dokumen (NULL tidak bentrok).
  CONSTRAINT uq_health_worker_license_file_id UNIQUE (file_id),
  CONSTRAINT ck_health_worker_license_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_health_worker_license_reason_length CHECK (
    delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_health_worker_license_document_type_code CHECK (document_type_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_health_worker_license_document_number_length CHECK (
    document_number IS NULL OR char_length(btrim(document_number)) BETWEEN 1 AND 100),
  -- DD A4.2.
  CONSTRAINT ck_health_worker_license_sip_expires_on CHECK (
    document_type_code <> 'sip' OR expires_on IS NOT NULL),
  CONSTRAINT ck_health_worker_license_review_status CHECK (
    review_status IN ('pending','approved','rejected','superseded')),
  -- Menunggu: belum diputuskan; disetujui/ditolak: pemutus dan waktunya wajib; alasan hanya untuk penolakan.
  CONSTRAINT ck_health_worker_license_review_decision CHECK (
    (review_status = 'pending' AND reviewed_at IS NULL AND reviewed_by IS NULL AND rejection_reason IS NULL)
    OR (review_status = 'approved' AND reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL AND rejection_reason IS NULL)
    OR (review_status = 'rejected' AND reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL
        AND rejection_reason IS NOT NULL)
    OR review_status = 'superseded'),
  CONSTRAINT ck_health_worker_license_rejection_reason_length CHECK (
    rejection_reason IS NULL OR char_length(btrim(rejection_reason)) BETWEEN 1 AND 500),
  -- KEPUTUSAN-1742: berkas menyusul; tanpa berkas hanya menunggu atau digantikan baris baru.
  CONSTRAINT ck_health_worker_license_file_review CHECK (
    file_id IS NOT NULL OR review_status IN ('pending','superseded'))
);
-- DD A4.2: dokumen per tenaga kesehatan dan jenis.
CREATE INDEX ix_health_worker_license_health_worker_id_document_type_code
  ON app.health_worker_license (health_worker_id, document_type_code) WHERE deleted_at IS NULL;
-- DD A4.2: pemeriksaan harian SIP (PB-09, US-204).
CREATE INDEX ix_health_worker_license_expires_on
  ON app.health_worker_license (expires_on)
  WHERE document_type_code = 'sip' AND review_status = 'approved' AND deleted_at IS NULL;
-- Pelayan FK health_worker_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_health_worker_license_health_worker_id ON app.health_worker_license (health_worker_id);
COMMENT ON TABLE app.health_worker_license IS 'class:M module:tenaga_kesehatan';
COMMENT ON COLUMN app.health_worker_license.document_number IS 'anonymize';

REVOKE ALL ON app.health_worker_license FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.health_worker_license TO rs_app;       -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.health_worker_license TO rs_privacy_worker;
GRANT UPDATE (document_number, anonymized_at, updated_at, updated_by)
  ON app.health_worker_license TO rs_privacy_worker;
