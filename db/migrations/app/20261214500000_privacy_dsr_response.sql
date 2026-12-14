-- db/migrations/app/20261214500000_privacy_dsr_response.sql
-- US-1603 bagian backend: tabel A17.4 data_subject_request_response (tanggapan tertulis Petugas PDP atas permintaan hak
-- subjek data) + hak role. Expand saja (§11.3): tabel baru, tanpa mengubah A17.1-A17.3.
--
-- Modul kritis T1 (persetujuan dan hak subjek data EP-16; hak role ADR-008, ADR-012, ADR-013): review DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md §0.2-§0.7 (STD-T, hak §0.6 A) dan A17.4; docs/05-physical-schema.md §4.1 butir 5
-- (CHECK amplop *_enc), §4.5 (templat T), §11.2, §11.3; PRD US-1603 AC3, AC7. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya jaring pengaman: kode selalu mengisi waktu dari Clock
--   server (KEPUTUSAN-131). created_by = akun Petugas PDP (DD A17.4). FK aktor tidak diindeks.
-- - response_enc (PII, Enc): isi tanggapan yang dikirim ke pasien, dienkripsi DEK wadah data_subject_request (DEK yang
--   sama dengan keterangan pemohon; FK komposit (data_key_id, data_subject_request_id) ke data_key (id, container_id),
--   DD A17.4). CHECK amplop v1 (§4.1 butir 5), diperiksa generik oleh T-20.
-- - evidence_file_id (bukti pengerjaan manual, US-1603 AC7; bucket export): kolom dari DD, opsional. Unggah bukti belum
--   ada di US-1603 bagian ini (usulan TD); kolom disiapkan supaya tidak perlu migrasi lagi.
-- - UQ (data_subject_request_id): satu tanggapan per permintaan, ditulis di transaksi yang sama dengan transisi ke status
--   akhir Selesai atau Ditolak (status akhir tidak dapat diubah lagi). Index UQ sekaligus melayani pembacaan per permintaan.
-- - Hak hanya ke role grup (§4.1 butir 7); TRUNCATE tidak diberikan. Transaksi: rs_app SELECT, INSERT dengan trigger
--   penolak (ADR-004). Pekerja privasi: SELECT kolom ID, created_at, FK, data_key_id (DD §0.6 A), bukan isi tanggapan.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261214500000) THEN
    RAISE EXCEPTION 'migration order: version 20261214500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A17.4 data_subject_request_response (T): tanggapan tertulis atas satu permintaan (US-1603 AC3, AC7).
CREATE TABLE app.data_subject_request_response (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NULL,
  data_subject_request_id uuid        NOT NULL,
  response_enc            bytea       NOT NULL,
  evidence_file_id        uuid        NULL,
  data_key_id             uuid        NOT NULL,
  CONSTRAINT pk_data_subject_request_response PRIMARY KEY (id),
  CONSTRAINT fk_dsr_response_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_dsr_response_data_subject_request_id
    FOREIGN KEY (data_subject_request_id) REFERENCES app.data_subject_request (id),
  CONSTRAINT fk_dsr_response_evidence_file_id FOREIGN KEY (evidence_file_id) REFERENCES app.stored_file (id),
  -- Wadah DEK = permintaan yang ditanggapi (DD A17.4): DEK wadah lain ditolak database.
  CONSTRAINT fk_dsr_response_data_key_id_dsr_id
    FOREIGN KEY (data_key_id, data_subject_request_id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_dsr_response_data_subject_request_id UNIQUE (data_subject_request_id),
  -- Bentuk CHECK generik T-20 (kolom sudah NOT NULL; cabang IS NULL hanya menyamakan bentuk pemeriksa).
  CONSTRAINT ck_dsr_response_response_enc_format CHECK (response_enc IS NULL
    OR (octet_length(response_enc) >= 29 AND get_byte(response_enc, 0) = 1))
);
CREATE INDEX ix_dsr_response_evidence_file_id ON app.data_subject_request_response (evidence_file_id)
  WHERE evidence_file_id IS NOT NULL;
COMMENT ON TABLE app.data_subject_request_response IS 'class:T module:privasi alias:dsr_response';

REVOKE ALL ON app.data_subject_request_response FROM PUBLIC;
GRANT SELECT, INSERT ON app.data_subject_request_response TO rs_app;
GRANT SELECT (id, created_at, data_subject_request_id, evidence_file_id, data_key_id)
  ON app.data_subject_request_response TO rs_privacy_worker;

CREATE TRIGGER tg_dsr_response_reject_ud
  BEFORE UPDATE OR DELETE ON app.data_subject_request_response
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_dsr_response_reject_truncate
  BEFORE TRUNCATE ON app.data_subject_request_response
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
