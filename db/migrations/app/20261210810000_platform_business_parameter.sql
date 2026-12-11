-- db/migrations/app/20261210810000_platform_business_parameter.sql
-- US-812 AC1-AC3 (parameter bisnis PB-01-PB-10 dan PB-15-PB-20, PRD §3.7): tabel business_parameter (DD A6.3, kelas M
-- berlaku-mulai, pola §0.8), milik modul Platform (docs/04-arsitektur.md §3 "Platform dan KPI -> A6 (parameter bisnis,
-- kalender hari kerja)"). PB-11 (margin_rule), PB-12 (partner_fee_rule), PB-13 (consultation_rate), PB-14
-- (document_requirement) dan PB-21 (tax_rate) bukan bagian tabel ini (DD A6.3).
--
-- Modul kritis T1 (file migrasi ADR-008): review DBA. Sumber: docs/04-data-dictionary.md §0.8, A6.3;
-- docs/05-physical-schema.md §4.1, §4.2 (3), §11.2, §11.3; PRD §3.7, US-812, AB-17. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Setiap perubahan baris baru dengan effective_from (DD §0.8 butir 1); baris yang sudah berlaku tidak dapat diubah
--   atau dihapus lunak (util.fn_effective_row_lock), baris mendatang boleh dibatalkan dengan hapus lunak; tanggal mundur
--   ditolak kecuali rs_migration (util.fn_effective_row_no_backdate). Hak kelas M (rs_app S, I, U tanpa DELETE).
-- - value_number > 0 untuk semua parameter (US-812 AC1 "angka positif", AC3 "kosong, negatif, atau nol ... ditolak").
-- - Satuan ditentukan sistem per parameter (US-812 AC1 "satuan yang ditentukan"), bukan dipilih admin. CHECK
--   ck_business_parameter_definition mengikat param_code, scope_key, dan unit sehingga baris yang tidak cocok dengan
--   definisi ditolak database (lapis kedua; daftar yang sama di apps/rs-backend/src/modules/platform/parameter.rs).
--   Ini lebih ketat dari DD A6.3 (yang hanya membatasi masing-masing kolom); satuan per parameter mengikuti teks nilai
--   awal PRD §3.7 dan DD A6.3 (PB-05, PB-16, PB-20 hari kerja, UP-37; PB-10 jumlah). Mengubah satuan = migrasi baru.
-- - Lingkup (scope_key): PB-01 per jenis layanan terjadwal (consultation, clinic_registration, lab_registration,
--   home_visit), PB-08 reminder_1 dan reminder_2 (DD A6.3); parameter lain '' (tanpa lingkup).
-- - Kunci (§11.3): CREATE TABLE baru, tanpa tabel yang sudah ada disentuh.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261210810000) THEN
    RAISE EXCEPTION 'migration order: version 20261210810000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A6.3 business_parameter (M, berlaku-mulai).
CREATE TABLE app.business_parameter (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  param_code     text        NOT NULL,
  scope_key      text        NOT NULL,
  value_number   bigint      NOT NULL,
  unit           text        NOT NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_business_parameter PRIMARY KEY (id),
  CONSTRAINT fk_business_parameter_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_business_parameter_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_business_parameter_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_business_parameter_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_business_parameter_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_business_parameter_param_code CHECK (param_code IN (
    'pb_01','pb_02','pb_03','pb_04','pb_05','pb_06','pb_07','pb_08','pb_09','pb_10',
    'pb_15','pb_16','pb_17','pb_18','pb_19','pb_20')),
  CONSTRAINT ck_business_parameter_unit CHECK (unit IN ('minute','hour','day','workday','count')),
  -- US-812 AC1/AC3: angka positif; nol dan negatif ditolak.
  CONSTRAINT ck_business_parameter_value_number CHECK (value_number > 0),
  -- Definisi per parameter (lingkup dan satuan); daftar sama dengan parameter.rs.
  CONSTRAINT ck_business_parameter_definition CHECK (
    (param_code = 'pb_01' AND unit = 'hour'
       AND scope_key IN ('consultation','clinic_registration','lab_registration','home_visit'))
    OR (param_code = 'pb_08' AND unit = 'hour' AND scope_key IN ('reminder_1','reminder_2'))
    OR (scope_key = '' AND (
         (param_code IN ('pb_02','pb_03','pb_07') AND unit = 'minute')
      OR (param_code IN ('pb_04','pb_06','pb_15','pb_17','pb_19') AND unit = 'hour')
      OR (param_code IN ('pb_09','pb_18') AND unit = 'day')
      OR (param_code IN ('pb_05','pb_16','pb_20') AND unit = 'workday')
      OR (param_code = 'pb_10' AND unit = 'count'))))
);
-- Satu nilai per parameter dan lingkup per waktu berlaku (DD A6.3, §0.8 butir 3); index ini juga melayani pencarian
-- nilai berlaku pada instan t.
CREATE UNIQUE INDEX uqp_business_parameter_param_code_scope_key_effective_from
  ON app.business_parameter (param_code, scope_key, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.business_parameter IS 'class:M module:platform';

REVOKE ALL ON app.business_parameter FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.business_parameter TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.business_parameter TO rs_privacy_worker;

CREATE TRIGGER tg_business_parameter_effective_lock
  BEFORE UPDATE ON app.business_parameter
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_business_parameter_no_backdate
  BEFORE INSERT ON app.business_parameter
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- NILAI AWAL dari PRD §3.7 kolom "Nilai awal" (DD A6.3 "Nilai awal diisi dari PRD §3.7 lewat migrasi data"), berlaku
-- segera, tanpa aktor. Sumber per baris: PB-01 [USER] T3-Q5; PB-02 [UP-02]; PB-03 [USER] T3-Q8 [UP-13]; PB-04 [USER]
-- T3-Q8; PB-05 [USER] T3-Q8; PB-06 [UP-03]; PB-07 [UP-04] (dibatasi kemampuan payment gateway); PB-08 [UP-05]; PB-09
-- [UP-06]; PB-10 [UP-12]; PB-15 [UP-53]; PB-16, PB-17, PB-18 [UP-52]; PB-19 [UP-55]; PB-20 [UP-56]. "2 x 24 jam" =
-- 48 jam. Ini satu-satunya tempat angka parameter ditetapkan; tidak ada angka parameter di kode.
INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES
  ('01a26051-d050-7db4-8333-5922a37af057', 'pb_01', 'consultation',        24, 'hour',    now()),
  ('01a26051-d051-717b-8490-d51b673efb81', 'pb_01', 'clinic_registration', 24, 'hour',    now()),
  ('01a26051-d052-75cb-829b-34d95e8b482e', 'pb_01', 'lab_registration',    24, 'hour',    now()),
  ('01a26051-d053-7507-b449-2aa55624ac4b', 'pb_01', 'home_visit',          24, 'hour',    now()),
  ('01a26051-d054-73b0-ae95-ef25053e9b9e', 'pb_02', '',                    15, 'minute',  now()),
  ('01a26051-d055-72a6-8086-af2f08fcc2ff', 'pb_03', '',                    15, 'minute',  now()),
  ('01a26051-d056-732b-b972-8bb4463d89a7', 'pb_04', '',                    48, 'hour',    now()),
  ('01a26051-d057-7c9a-83ba-e4dd840fc214', 'pb_05', '',                     3, 'workday', now()),
  ('01a26051-d058-7f4e-9e36-fc185ad50049', 'pb_06', '',                    24, 'hour',    now()),
  ('01a26051-d059-7626-a302-a7f7bf25a6d3', 'pb_07', '',                    30, 'minute',  now()),
  ('01a26051-d05a-739f-9a82-acc730d04827', 'pb_08', 'reminder_1',          24, 'hour',    now()),
  ('01a26051-d05b-7a3b-8f8a-08e1433e9faa', 'pb_08', 'reminder_2',           1, 'hour',    now()),
  ('01a26051-d05c-7ca7-a295-79eca1029e35', 'pb_09', '',                    30, 'day',     now()),
  ('01a26051-d05d-72bc-a384-1d4d16cf806b', 'pb_10', '',                     3, 'count',   now()),
  ('01a26051-d05e-7bea-9e08-f42cf073ac08', 'pb_15', '',                    48, 'hour',    now()),
  ('01a26051-d05f-730b-b6d8-2cc7720291b8', 'pb_16', '',                     1, 'workday', now()),
  ('01a26051-d060-7b2f-8799-2b6789ed6742', 'pb_17', '',                    48, 'hour',    now()),
  ('01a26051-d061-766d-9d81-4a0ef33e74c9', 'pb_18', '',                     7, 'day',     now()),
  ('01a26051-d062-7d3b-abd5-aa0840bf53ae', 'pb_19', '',                    48, 'hour',    now()),
  ('01a26051-d063-73da-b194-3dda9e4e6fb9', 'pb_20', '',                     3, 'workday', now());
