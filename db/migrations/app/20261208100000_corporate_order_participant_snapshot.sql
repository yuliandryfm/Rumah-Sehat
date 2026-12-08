-- db/migrations/app/20261208100000_corporate_order_participant_snapshot.sql
-- CR-051 P4 "US-1906 wizard: snapshot peserta pesanan" (DD A20 baris corporate_order_participant dan
-- corporate_order_group_snapshot, KEPUTUSAN-1419, KEPUTUSAN-1427, KEPUTUSAN-1428; K-3 kelas T -> MS). Dua tabel modul
-- korporat:
-- - corporate_order_participant (MS): daftar peserta beku pesanan, salinan data peserta saat konfirmasi (US-1906 AC2,
--   [USER] U-6). Ditulis sekali di transaksi konfirmasi; perubahan peserta atau grup sesudahnya tidak mengubahnya.
-- - corporate_order_group_snapshot (T): grup yang dipilih HR beserta namanya saat konfirmasi, untuk detail pesanan
--   setelah grup diganti nama atau dihapus. Tanpa data pribadi peserta.
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; data pribadi peserta; ADR-004, ADR-008,
-- ADR-013 butir 5, ADR-028): review DBA. Sumber: DD A20, §0.3 (M-snapshot, KEPUTUSAN-69), §0.4 STD-M/STD-T, §0.6 A;
-- docs/05-physical-schema.md §4.1, §4.4, §4.5, §4.11, §11.2; CR-051 §6.1. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Isolasi tenant di lapisan aplikasi (CorporateScope), TANPA RLS (ADR-012 butir 5, ADR-028 butir 1). Kedua tabel
--   memakai FK komposit (pesanan, perusahaan) ke uq_corporate_order_id_corporate_client_id, dan (peserta|grup,
--   perusahaan) ke UQ (id, corporate_client_id) tabel induknya, sehingga snapshot tidak pernah dapat menunjuk peserta
--   atau grup perusahaan lain dari pesanan, juga oleh kode yang salah.
-- - corporate_order_participant kelas MS (K-3, KEPUTUSAN-1419; §4.4): struktur STD-M, rs_app hanya S, I (tanpa UPDATE,
--   salinan beku); rs_privacy_worker S + U per kolom Anonimkan, anonymized_at, updated_at, updated_by (pola
--   order_personal_snapshot). Batas kolom sama dengan corporate_participant (nama 1-100 tanpa spasi tepi, email huruf
--   kecil, nomor HP +62, nomor induk karyawan KEPUTUSAN-1429), supaya salinan selalu sah.
-- - NIK snapshot (CR-051 §6.1 catatan, KEPUTUSAN-1428, K-2): nik_enc + nik_data_key_id (rencana: dienkripsi ulang
--   dengan DEK wadah corporate_participant_identity milik peserta, AAD per baris) dan nik_last4 dibuat sekarang seperti
--   corporate_participant, tetapi ck_corporate_order_participant_nik_disabled memaksa NULL selama NIK peserta nonaktif
--   (PT-66). Pengaktifan = migrasi expand bersama TD-511, dengan review keamanan.
-- - corporate_order_group_snapshot kelas T: rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004). Nama grup
--   adalah teks bebas HR, bukan data pribadi peserta (KEPUTUSAN-1424); tidak pernah dikirim ke peserta, rekanan, atau
--   invoice.
-- - Pesanan sebelum CR-051 (hanya data demo dan uji) tidak punya snapshot dan tidak di-backfill (KEPUTUSAN-1427).
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER baru; FK ke corporate_order, corporate_participant,
--   corporate_participant_group, data_key, dan account mengambil SHARE ROW EXCLUSIVE sesaat pada tabel induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261208100000) THEN
    RAISE EXCEPTION 'migration order: version 20261208100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_order_participant (MS): peserta beku pesanan.
CREATE TABLE app.corporate_order_participant (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NULL,
  updated_at               timestamptz NOT NULL DEFAULT now(),
  updated_by               uuid        NULL,
  deleted_at               timestamptz NULL,
  deleted_by               uuid        NULL,
  delete_reason            text        NULL,
  corporate_order_id       uuid        NOT NULL,
  corporate_client_id      uuid        NOT NULL,
  corporate_participant_id uuid        NOT NULL,
  full_name                text        NOT NULL,
  email                    text        NULL,
  phone                    text        NULL,
  birth_date               date        NOT NULL,
  employee_number          text        NULL,
  nik_enc                  bytea       NULL,
  nik_data_key_id          uuid        NULL,
  nik_last4                char(4)     NULL,
  anonymized_at            timestamptz NULL,
  CONSTRAINT pk_corporate_order_participant PRIMARY KEY (id),
  CONSTRAINT fk_corporate_order_participant_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_order_participant_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_order_participant_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  -- CR-051 §6.1: pesanan dan peserta harus milik perusahaan yang sama dengan baris snapshot (alias co_participant).
  CONSTRAINT fk_co_participant_order_id_client_id
    FOREIGN KEY (corporate_order_id, corporate_client_id)
    REFERENCES app.corporate_order (id, corporate_client_id),
  CONSTRAINT fk_co_participant_participant_id_client_id
    FOREIGN KEY (corporate_participant_id, corporate_client_id)
    REFERENCES app.corporate_participant (id, corporate_client_id),
  CONSTRAINT fk_corporate_order_participant_nik_data_key_id FOREIGN KEY (nik_data_key_id) REFERENCES app.data_key (id),
  -- Satu orang sekali per pesanan (U-4 b: orang di dua grup dihitung sekali).
  CONSTRAINT uq_co_participant_order_id_participant_id UNIQUE (corporate_order_id, corporate_participant_id),
  CONSTRAINT ck_corporate_order_participant_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_corporate_order_participant_delete_reason_length CHECK (delete_reason IS NULL
    OR char_length(btrim(delete_reason)) BETWEEN 1 AND 500),
  -- Batas sama dengan corporate_participant (US-105 AC1a, US-1907 AC4, KEPUTUSAN-1429).
  CONSTRAINT ck_corporate_order_participant_full_name CHECK (char_length(full_name) BETWEEN 1 AND 100
    AND full_name = btrim(full_name)),
  CONSTRAINT ck_corporate_order_participant_email CHECK (email IS NULL
    OR (email = lower(email) AND char_length(email) BETWEEN 3 AND 254 AND email LIKE '_%@_%')),
  CONSTRAINT ck_corporate_order_participant_phone CHECK (phone IS NULL OR phone ~ '^\+62[0-9]{8,13}$'),
  CONSTRAINT ck_corporate_order_participant_contact CHECK (email IS NOT NULL OR phone IS NOT NULL
    OR anonymized_at IS NOT NULL),
  CONSTRAINT ck_corporate_order_participant_employee_number CHECK (employee_number IS NULL
    OR employee_number ~ '^[A-Za-z0-9._/-]{1,50}$'),
  CONSTRAINT ck_corporate_order_participant_nik_enc_format CHECK (nik_enc IS NULL
    OR (octet_length(nik_enc) >= 29 AND get_byte(nik_enc, 0) = 1)),
  CONSTRAINT ck_corporate_order_participant_nik_last4 CHECK (nik_last4 IS NULL OR nik_last4 ~ '^[0-9]{4}$'),
  -- KEPUTUSAN-1428: NIK peserta nonaktif sampai PT-66 (dilepas migrasi expand bersama TD-511).
  CONSTRAINT ck_corporate_order_participant_nik_disabled CHECK (nik_enc IS NULL AND nik_data_key_id IS NULL
    AND nik_last4 IS NULL)
);
-- Daftar peserta pesanan urut nama lalu ID (tab Peserta detail pesanan, kursor).
CREATE INDEX ix_co_participant_corporate_order_id_full_name
  ON app.corporate_order_participant (corporate_order_id, lower(full_name), corporate_participant_id);
-- Pelayan FK peserta (pesanan yang memuat seorang peserta, dialog hapus peserta US-1918 AC10).
CREATE INDEX ix_co_participant_corporate_participant_id
  ON app.corporate_order_participant (corporate_participant_id);
COMMENT ON TABLE app.corporate_order_participant IS 'class:MS module:korporat alias:co_participant';
COMMENT ON COLUMN app.corporate_order_participant.full_name IS 'anonymize';
COMMENT ON COLUMN app.corporate_order_participant.email IS 'anonymize';
COMMENT ON COLUMN app.corporate_order_participant.phone IS 'anonymize';
COMMENT ON COLUMN app.corporate_order_participant.birth_date IS 'anonymize';
COMMENT ON COLUMN app.corporate_order_participant.employee_number IS 'anonymize';
COMMENT ON COLUMN app.corporate_order_participant.nik_last4 IS 'anonymize';

REVOKE ALL ON app.corporate_order_participant FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_participant TO rs_app;          -- tanpa UPDATE/DELETE [DOK: KEPUTUSAN-69]
GRANT SELECT ON app.corporate_order_participant TO rs_privacy_worker;
GRANT UPDATE (full_name, email, phone, birth_date, employee_number, nik_last4, anonymized_at, updated_at, updated_by)
  ON app.corporate_order_participant TO rs_privacy_worker;                  -- nik_enc musnah bersama DEK

-- 2. corporate_order_group_snapshot (T): grup yang dipilih saat konfirmasi.
CREATE TABLE app.corporate_order_group_snapshot (
  id                             uuid        NOT NULL,
  created_at                     timestamptz NOT NULL DEFAULT now(),
  created_by                     uuid        NULL,
  corporate_order_id             uuid        NOT NULL,
  corporate_client_id            uuid        NOT NULL,
  corporate_participant_group_id uuid        NOT NULL,
  group_name                     text        NOT NULL,
  CONSTRAINT pk_corporate_order_group_snapshot PRIMARY KEY (id),
  CONSTRAINT fk_corporate_order_group_snapshot_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Tenant sama dengan pesanan dan grup (alias co_group_snap).
  CONSTRAINT fk_co_group_snap_order_id_client_id
    FOREIGN KEY (corporate_order_id, corporate_client_id)
    REFERENCES app.corporate_order (id, corporate_client_id),
  CONSTRAINT fk_co_group_snap_group_id_client_id
    FOREIGN KEY (corporate_participant_group_id, corporate_client_id)
    REFERENCES app.corporate_participant_group (id, corporate_client_id),
  CONSTRAINT uq_co_group_snap_order_id_group_id UNIQUE (corporate_order_id, corporate_participant_group_id),
  -- Salinan nama grup yang sah (KEPUTUSAN-1424): 1-100 karakter tanpa spasi tepi dan tanpa karakter kontrol.
  CONSTRAINT ck_corporate_order_group_snapshot_group_name CHECK (char_length(group_name) BETWEEN 1 AND 100
    AND group_name = btrim(group_name) AND group_name !~ '[[:cntrl:]]')
);
-- Pelayan FK grup.
CREATE INDEX ix_co_group_snap_corporate_participant_group_id
  ON app.corporate_order_group_snapshot (corporate_participant_group_id);
COMMENT ON TABLE app.corporate_order_group_snapshot IS 'class:T module:korporat alias:co_group_snap';

REVOKE ALL ON app.corporate_order_group_snapshot FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_group_snapshot TO rs_app;

CREATE TRIGGER tg_co_group_snap_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_group_snapshot
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_co_group_snap_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_group_snapshot
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
