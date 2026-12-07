-- db/migrations/app/20261207100000_corporate_participant.sql
-- CR-051 P1 "US-1918 Kelola peserta perusahaan: backend" (DD A20 baris corporate_participant, KEPUTUSAN-1419,
-- KEPUTUSAN-1420, KEPUTUSAN-1426, KEPUTUSAN-1428, KEPUTUSAN-1429). Satu tabel modul korporat: corporate_participant (M),
-- daftar peserta per perusahaan yang dipakai berulang untuk pesanan. Grup dan keanggotaan (P3) serta snapshot peserta
-- pesanan (P4) TIDAK dibuat di sini.
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; data pribadi peserta; ADR-003, ADR-008,
-- ADR-013, ADR-028): review DBA. Sumber: DD A20 + §0.4 STD-M, §0.6 A; docs/05-physical-schema.md §4.1, §4.3, §4.11,
-- §7.1, §7.2, §11.2; CR-051 §6.1. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Isolasi tenant di lapisan aplikasi (CorporateScope), TANPA RLS (ADR-012 butir 5, ADR-028 butir 1, KEPUTUSAN-1163).
--   UQ (id, corporate_client_id) menjadi sasaran FK komposit keanggotaan grup (P3) dan snapshot pesanan (P4), sehingga
--   baris turunan tidak dapat menunjuk peserta perusahaan lain.
-- - Data pribadi (nama, email, nomor HP, tanggal lahir, nomor induk karyawan) disimpan tanpa enkripsi aplikasi supaya
--   dapat dicari dan diperiksa ganda (KEPUTUSAN-1422, CR-051 §6.5); semuanya kolom "Anonimkan" (DD §0.2) yang
--   dapat diubah pekerja privasi. Email huruf kecil, nomor HP bentuk +62 (aturan US-105 AC1a/US-1907 AC4).
-- - Keunikan per perusahaan di antara peserta yang belum dihapus (KEPUTUSAN-1420): email, nomor HP, nomor induk
--   karyawan tanpa beda huruf, dan blind index NIK; masing-masing hanya bila terisi. Perusahaan lain bukan ganda.
-- - NIK (KEPUTUSAN-1428): kolom nik_enc + nik_data_key_id (wadah corporate_participant_identity, ADR-028 butir 4),
--   nik_bidx + nik_bidx_key_version (§7.2), nik_last4 dibuat sekarang, tetapi ck_corporate_participant_nik_disabled
--   memaksa semuanya NULL sampai PT-66 menetapkan paket wajib NIK. Pengaktifan = migrasi expand yang melepas CHECK ini
--   sekaligus menambah wadah data_key (DD A19.7) dan aturan semua-atau-tidak (TD-511).
-- - version (integer, mulai 1) adalah token versi ubah (KEPUTUSAN-1426, bentuk integer KEPUTUSAN-1450): aplikasi
--   menaikkan tepat satu pada setiap ubah; versi lama = 409.
-- - Trigger tg_corporate_participant_identity_immutable (pola corporate_member, KEPUTUSAN-962/966): id, created_at,
--   created_by, corporate_client_id tidak dapat diubah dan hapus lunak tidak dapat dibalik, untuk semua role (tanpa UI
--   pemulihan, KEPUTUSAN-1426). Peserta tidak dapat dipindah ke perusahaan lain lewat UPDATE.
-- - Hak: rs_app S, I, U (tanpa DELETE, ADR-003); rs_privacy_worker S + U per kolom Anonimkan, anonymized_at, updated_at,
--   updated_by (T-07). nik_enc tidak Anonimkan: musnah bersama DEK wadahnya.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/FUNCTION/TRIGGER baru; tidak mengunci tabel yang ada selain ROW SHARE dari FK.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261207100000) THEN
    RAISE EXCEPTION 'migration order: version 20261207100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.corporate_participant (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  created_by           uuid        NULL,
  updated_at           timestamptz NOT NULL DEFAULT now(),
  updated_by           uuid        NULL,
  deleted_at           timestamptz NULL,
  deleted_by           uuid        NULL,
  delete_reason        text        NULL,
  corporate_client_id  uuid        NOT NULL,
  full_name            text        NOT NULL,
  email                text        NULL,
  phone                text        NULL,
  birth_date           date        NOT NULL,
  employee_number      text        NULL,
  nik_enc              bytea       NULL,
  nik_data_key_id      uuid        NULL,
  nik_bidx             bytea       NULL,
  nik_bidx_key_version smallint    NULL,
  nik_last4            char(4)     NULL,
  version              integer     NOT NULL DEFAULT 1,
  anonymized_at        timestamptz NULL,
  CONSTRAINT pk_corporate_participant PRIMARY KEY (id),
  CONSTRAINT fk_corporate_participant_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_corporate_client_id
    FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client (id),
  CONSTRAINT fk_corporate_participant_nik_data_key_id FOREIGN KEY (nik_data_key_id) REFERENCES app.data_key (id),
  -- Sasaran FK komposit keanggotaan grup (P3) dan snapshot peserta pesanan (P4): tenant tetap sama.
  CONSTRAINT uq_corporate_participant_id_corporate_client_id UNIQUE (id, corporate_client_id),
  CONSTRAINT ck_corporate_participant_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_corporate_participant_delete_reason_length CHECK (delete_reason IS NULL
    OR char_length(btrim(delete_reason)) BETWEEN 1 AND 500),
  -- Nama sesudah pemangkasan aplikasi (US-105 AC1a, KEPUTUSAN-775): 1-100 karakter, tanpa spasi tepi.
  CONSTRAINT ck_corporate_participant_full_name CHECK (char_length(full_name) BETWEEN 1 AND 100
    AND full_name = btrim(full_name)),
  -- Bentuk normal aplikasi (US-1907 AC4): huruf kecil, ≤ 254 karakter, satu '@'.
  CONSTRAINT ck_corporate_participant_email CHECK (email IS NULL
    OR (email = lower(email) AND char_length(email) BETWEEN 3 AND 254 AND email LIKE '_%@_%')),
  -- Bentuk normal aplikasi (US-105 AC1a): +62 lalu 8-13 digit.
  CONSTRAINT ck_corporate_participant_phone CHECK (phone IS NULL OR phone ~ '^\+62[0-9]{8,13}$'),
  -- Minimal satu kontak (US-1907 AC4), kecuali baris yang sudah dianonimkan pekerja privasi.
  CONSTRAINT ck_corporate_participant_contact CHECK (email IS NOT NULL OR phone IS NOT NULL
    OR anonymized_at IS NOT NULL),
  -- KEPUTUSAN-1429: 1-50 karakter huruf/angka ASCII, '-', '.', '/', '_' (KEPUTUSAN-1454).
  CONSTRAINT ck_corporate_participant_employee_number CHECK (employee_number IS NULL
    OR employee_number ~ '^[A-Za-z0-9._/-]{1,50}$'),
  CONSTRAINT ck_corporate_participant_nik_enc_format CHECK (nik_enc IS NULL
    OR (octet_length(nik_enc) >= 29 AND get_byte(nik_enc, 0) = 1)),
  -- Bentuk satu-kolom T-20 (NULL lolos CHECK dengan sendirinya).
  CONSTRAINT ck_corporate_participant_nik_bidx CHECK (octet_length(nik_bidx) = 32),
  CONSTRAINT ck_corporate_participant_nik_bidx_key_version CHECK (nik_bidx_key_version >= 1),
  CONSTRAINT ck_corporate_participant_nik_last4 CHECK (nik_last4 IS NULL OR nik_last4 ~ '^[0-9]{4}$'),
  -- KEPUTUSAN-1428: NIK peserta nonaktif sampai PT-66 (dilepas migrasi expand, TD-511).
  CONSTRAINT ck_corporate_participant_nik_disabled CHECK (nik_enc IS NULL AND nik_data_key_id IS NULL
    AND nik_bidx IS NULL AND nik_bidx_key_version IS NULL AND nik_last4 IS NULL),
  CONSTRAINT ck_corporate_participant_version CHECK (version >= 1)
);
-- Daftar per perusahaan urut nama lalu ID (US-1918 AC1, kursor); juga melayani FK corporate_client_id untuk baris aktif.
CREATE INDEX ix_corporate_participant_corporate_client_id_full_name
  ON app.corporate_participant (corporate_client_id, lower(full_name), id) WHERE deleted_at IS NULL;
-- Pelayan FK corporate_client_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_corporate_participant_corporate_client_id
  ON app.corporate_participant (corporate_client_id);
-- KEPUTUSAN-1420: keunikan per perusahaan di antara peserta yang belum dihapus.
CREATE UNIQUE INDEX uqp_corporate_participant_corporate_client_id_email
  ON app.corporate_participant (corporate_client_id, email) WHERE deleted_at IS NULL AND email IS NOT NULL;
CREATE UNIQUE INDEX uqp_corporate_participant_corporate_client_id_phone
  ON app.corporate_participant (corporate_client_id, phone) WHERE deleted_at IS NULL AND phone IS NOT NULL;
-- Nama lengkap > 60 byte: bagian tabel memakai alias corp_participant (§1.2).
CREATE UNIQUE INDEX uqp_corp_participant_corporate_client_id_employee_number
  ON app.corporate_participant (corporate_client_id, lower(employee_number))
  WHERE deleted_at IS NULL AND employee_number IS NOT NULL;
CREATE UNIQUE INDEX uqp_corporate_participant_corporate_client_id_nik_bidx
  ON app.corporate_participant (corporate_client_id, nik_bidx) WHERE deleted_at IS NULL AND nik_bidx IS NOT NULL;
COMMENT ON TABLE app.corporate_participant IS 'class:M module:korporat alias:corp_participant';
COMMENT ON COLUMN app.corporate_participant.full_name IS 'anonymize';
COMMENT ON COLUMN app.corporate_participant.email IS 'anonymize';
COMMENT ON COLUMN app.corporate_participant.phone IS 'anonymize';
COMMENT ON COLUMN app.corporate_participant.birth_date IS 'anonymize';
COMMENT ON COLUMN app.corporate_participant.employee_number IS 'anonymize';
COMMENT ON COLUMN app.corporate_participant.nik_bidx IS 'anonymize';
COMMENT ON COLUMN app.corporate_participant.nik_last4 IS 'anonymize';

REVOKE ALL ON app.corporate_participant FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_participant TO rs_app;        -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.corporate_participant TO rs_privacy_worker;
GRANT UPDATE (full_name, email, phone, birth_date, employee_number, nik_bidx, nik_last4, anonymized_at, updated_at,
              updated_by)
  ON app.corporate_participant TO rs_privacy_worker;                        -- nik_enc musnah bersama DEK

CREATE FUNCTION app.fn_corporate_participant_identity_immutable()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id THEN
    RAISE EXCEPTION 'immutable_violation: corporate_participant id=% identity column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
    RAISE EXCEPTION 'immutable_violation: corporate_participant id=% soft delete cannot be reversed', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corporate_participant_identity_immutable() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corporate_participant_identity_immutable() IS
  'Kolom id, created_at, created_by, corporate_client_id peserta perusahaan tidak dapat diubah dan hapus lunak tidak dapat dibalik (CR-051, KEPUTUSAN-1426)';
CREATE TRIGGER tg_corporate_participant_identity_immutable
  BEFORE UPDATE ON app.corporate_participant
  FOR EACH ROW EXECUTE FUNCTION app.fn_corporate_participant_identity_immutable();
