-- db/migrations/app/20261214900000_privacy_data_export_package.sql
-- US-1604 bagian backend: tabel A17.5 data_export_package (berkas salinan data pribadi per permintaan hak subjek data
-- dan format) + hak role. Expand saja (§11.3): tabel baru, tanpa mengubah A17.1-A17.4.
--
-- Modul kritis T1 (hak subjek data EP-16; berkas ADR-018; hak role ADR-008, ADR-012, ADR-013): review DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md §0.2-§0.7 (STD-T, hak §0.6 A) dan A17.5; docs/05-physical-schema.md §4.5 (templat
-- T), §11.2, §11.3; PRD US-1604 AC1, AC2; UP-47 (7 hari). Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya jaring pengaman: kode selalu mengisi waktu dari Clock
--   server (KEPUTUSAN-131). created_by = akun pasien pemohon yang memicu pembuatan saat unduhan pertama (usulan
--   KEPUTUSAN US-1604-B). FK aktor tidak diindeks.
-- - format CHECK dari DD (machine_readable, human_readable); kode kini hanya menulis machine_readable (format dapat dibaca
--   orang [TIDAK DIKETAHUI]).
-- - file_id (PII, Spesifik): stored_file bucket export, kategori data_export, pemilik = akun pemohon. Berkas dihapus setelah
--   tautan berakhir (DD A17.5) oleh pekerja privasi: belum ada (usulan TD US-1604-B).
-- - download_expires_at = waktu permintaan Selesai + 7 hari (UP-47, US-1604 AC2).
-- - UQ (data_subject_request_id, format) dari DD: satu berkas per permintaan dan format; index UQ juga melayani pembacaan
--   per permintaan.
-- - Hak hanya ke role grup (§4.1 butir 7); TRUNCATE tidak diberikan. Transaksi: rs_app SELECT, INSERT dengan trigger
--   penolak (ADR-004). Pekerja privasi: SELECT semua kolom (tanpa isi PII; berkas di object storage).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261214900000) THEN
    RAISE EXCEPTION 'migration order: version 20261214900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A17.5 data_export_package (T): berkas salinan data pribadi (US-1604 AC1, AC2).
CREATE TABLE app.data_export_package (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NULL,
  data_subject_request_id uuid        NOT NULL,
  format                  text        NOT NULL,
  file_id                 uuid        NOT NULL,
  download_expires_at     timestamptz NOT NULL,
  CONSTRAINT pk_data_export_package PRIMARY KEY (id),
  CONSTRAINT fk_data_export_package_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_data_export_package_data_subject_request_id
    FOREIGN KEY (data_subject_request_id) REFERENCES app.data_subject_request (id),
  CONSTRAINT fk_data_export_package_file_id FOREIGN KEY (file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_data_export_package_data_subject_request_id_format UNIQUE (data_subject_request_id, format),
  CONSTRAINT uq_data_export_package_file_id UNIQUE (file_id),
  CONSTRAINT ck_data_export_package_format CHECK (format IN ('machine_readable', 'human_readable'))
);
COMMENT ON TABLE app.data_export_package IS 'class:T module:privasi';

REVOKE ALL ON app.data_export_package FROM PUBLIC;
GRANT SELECT, INSERT ON app.data_export_package TO rs_app;
-- Pekerja privasi (kelas T, T-06): hanya ID, FK subjek, dan created_at untuk menelusuri berkas milik subjek.
GRANT SELECT (id, created_at, data_subject_request_id, file_id) ON app.data_export_package TO rs_privacy_worker;

CREATE TRIGGER tg_data_export_package_reject_ud
  BEFORE UPDATE OR DELETE ON app.data_export_package
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_data_export_package_reject_truncate
  BEFORE TRUNCATE ON app.data_export_package
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
