-- db/migrations/app/20261216500000_content_support_complaint_ticket_attachment.sql
-- US-1103 AC1 (lampiran foto tiket keluhan, opsional; AC bertahap KEPUTUSAN-564, TD-94): tabel A16.5
-- complaint_ticket_attachment + hak role. Satu baris = satu foto yang dilampirkan pasien pada satu pesannya. Berkas
-- (stored_file, bucket claim_evidence, kategori complaint_photo, wadah retensi complaint_ticket) dicatat modul
-- platform di transaksi yang sama dengan pesan (ADR-018 butir 2-4).
--
-- Modul kritis T1 (file migrasi skema dan hak role ADR-008; berkas ADR-018; data pribadi ADR-013): review DBA.
-- Sumber: docs/04-data-dictionary.md §0.3 (STD-T), §0.6 A, A16.5; docs/05-physical-schema.md §1.2 (alias), §4.5
-- (templat T), §11.2, §11.3; PRD US-1103 AC1. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Transaksi (T): hanya SELECT, INSERT untuk rs_app; trigger penolak UPDATE/DELETE dan TRUNCATE (ADR-004).
-- - file_id UQ (DD A16.5): satu berkas hanya untuk satu lampiran; UQ sekaligus pelayan FK.
-- - Index (complaint_ticket_message_id) sesuai DD A16.5 (juga pelayan FK).
-- - Pekerja privasi: SELECT kolom ID dan created_at (DD §0.6 A) untuk menemukan berkas yang dimusnahkan bersama
--   wadah complaint_ticket; tanpa hak tulis.
-- - Nama > 60 byte memakai alias tabel di komentar (§1.2): ct_attachment.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada account,
--   complaint_ticket_message, stored_file.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261216500000) THEN
    RAISE EXCEPTION 'migration order: version 20261216500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A16.5 complaint_ticket_attachment (T).
CREATE TABLE app.complaint_ticket_attachment (
  id                          uuid        NOT NULL,
  created_at                  timestamptz NOT NULL DEFAULT now(),
  created_by                  uuid        NULL,
  complaint_ticket_message_id uuid        NOT NULL,
  file_id                     uuid        NOT NULL,
  CONSTRAINT pk_complaint_ticket_attachment PRIMARY KEY (id),
  CONSTRAINT fk_ct_attachment_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_ct_attachment_complaint_ticket_message_id
    FOREIGN KEY (complaint_ticket_message_id) REFERENCES app.complaint_ticket_message (id),
  CONSTRAINT fk_ct_attachment_file_id FOREIGN KEY (file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_ct_attachment_file_id UNIQUE (file_id)
);
CREATE INDEX ix_ct_attachment_complaint_ticket_message_id
  ON app.complaint_ticket_attachment (complaint_ticket_message_id);
COMMENT ON TABLE app.complaint_ticket_attachment IS 'class:T module:konten alias:ct_attachment';

REVOKE ALL ON app.complaint_ticket_attachment FROM PUBLIC;
GRANT SELECT, INSERT ON app.complaint_ticket_attachment TO rs_app;
GRANT SELECT (id, created_at, complaint_ticket_message_id, file_id) ON app.complaint_ticket_attachment TO rs_privacy_worker;

CREATE TRIGGER tg_ct_attachment_reject_ud
  BEFORE UPDATE OR DELETE ON app.complaint_ticket_attachment
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_ct_attachment_reject_truncate
  BEFORE TRUNCATE ON app.complaint_ticket_attachment
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
