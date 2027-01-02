-- db/migrations/app/20270102100000_payment_refund_claim_evidence.sql
-- US-807 sisa (TD-2892): A14.9 claim_evidence, foto bukti klaim refund yang dilampirkan pasien saat atau sesudah
-- pengajuan. Berkas (stored_file, bucket claim_evidence, kategori claim_evidence_photo, wadah retensi `claim` = ID
-- klaim, pemilik = akun pasien pengaju) dicatat modul platform di transaksi yang sama dengan baris bukti (ADR-018 butir
-- 2-4). Foto ikut dimusnahkan bersama wadah `claim` (DD §0.7 baris claim, ADR-013 §3).
--
-- Modul kritis T1 (klaim ADR-015; berkas ADR-018; data pribadi ADR-013; file migrasi dan hak role ADR-008): review
-- DBA + keamanan. Sumber: docs/04-data-dictionary.md §0.3 (STD-T), §0.6 A, §0.7, A14.9, A19.6; docs/05-physical-schema.md
-- §4.5 (templat T), §11.2, §11.3; PRD US-807 AC1 ("alasan dan bukti"), US-705 AC2; pola migrasi lampiran keluhan
-- 20261216500000. Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Ketentuan:
-- - Transaksi (T): hanya SELECT, INSERT untuk rs_app; trigger penolak UPDATE/DELETE dan TRUNCATE (ADR-004).
-- - file_id UQ (DD A14.9): satu berkas hanya untuk satu bukti; UQ sekaligus pelayan FK. Index (claim_id) sesuai DD
--   (juga pelayan FK).
-- - created_by = akun pasien pengaju klaim (STD-T). Penjaga tg_claim_evidence_guard (lapis kedua di samping aplikasi):
--   berkas wajib bucket claim_evidence berwadah `claim` klaim ini dan milik akun pengaju (claim.created_by = created_by
--   = stored_file.owner_account_id), dan klaim masih berstatus `submitted` (bukti tidak ditambah sesudah keputusan;
--   pengajuan menulis proyeksi `submitted` sebelum buktinya di transaksi yang sama).
-- - Pekerja privasi: SELECT kolom ID, created_at, FK (DD §0.6 A) untuk menemukan berkas yang dimusnahkan bersama wadah
--   `claim`; tanpa hak tulis.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/FUNCTION/TRIGGER baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada account,
--   claim, stored_file.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20270102100000) THEN
    RAISE EXCEPTION 'migration order: version 20270102100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A14.9 claim_evidence (T).
CREATE TABLE app.claim_evidence (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  created_by uuid        NULL,
  claim_id   uuid        NOT NULL,
  file_id    uuid        NOT NULL,
  CONSTRAINT pk_claim_evidence PRIMARY KEY (id),
  CONSTRAINT fk_claim_evidence_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_claim_evidence_claim_id FOREIGN KEY (claim_id) REFERENCES app.claim (id),
  CONSTRAINT fk_claim_evidence_file_id FOREIGN KEY (file_id) REFERENCES app.stored_file (id),
  -- Satu berkas satu bukti (DD A14.9); juga pelayan FK file_id.
  CONSTRAINT uq_claim_evidence_file_id UNIQUE (file_id),
  -- Pengunggah selalu akun pasien (STD-T created_by = pasien pengaju).
  CONSTRAINT ck_claim_evidence_created_by CHECK (created_by IS NOT NULL)
);
CREATE INDEX ix_claim_evidence_claim_id ON app.claim_evidence (claim_id);
COMMENT ON TABLE app.claim_evidence IS 'class:T module:pembayaran';

REVOKE ALL ON app.claim_evidence FROM PUBLIC;
GRANT SELECT, INSERT ON app.claim_evidence TO rs_app;
GRANT SELECT (id, created_at, claim_id, file_id) ON app.claim_evidence TO rs_privacy_worker;

CREATE TRIGGER tg_claim_evidence_reject_ud
  BEFORE UPDATE OR DELETE ON app.claim_evidence
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_claim_evidence_reject_truncate
  BEFORE TRUNCATE ON app.claim_evidence
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Bukti hanya berkas klaim ini milik pengajunya, dan hanya selama klaim Diajukan (US-807 AC1; ADR-018 butir 4).
CREATE FUNCTION app.fn_claim_evidence_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  -- Pencatat kosong ditolak CHECK ck_claim_evidence_created_by (trigger BEFORE berjalan sebelum CHECK).
  IF NEW.created_by IS NULL THEN
    RETURN NEW;
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.stored_file f JOIN app.claim c ON c.id = NEW.claim_id
        WHERE f.id = NEW.file_id AND f.bucket = 'claim_evidence' AND f.container_type = 'claim'
          AND f.container_id = NEW.claim_id AND f.deleted_at IS NULL
          AND f.owner_account_id = c.created_by AND NEW.created_by = c.created_by) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_claim_evidence_file',
      MESSAGE = 'ck_claim_evidence_file: evidence file must belong to the claim container and its submitter';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM app.claim_state s WHERE s.claim_id = NEW.claim_id AND s.status = 'submitted') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_claim_evidence_claim_submitted',
      MESSAGE = 'ck_claim_evidence_claim_submitted: evidence can only be added while the claim is submitted';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_claim_evidence_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_claim_evidence_guard() IS
  'Bukti klaim: berkas wadah klaim milik pengaju, hanya selama klaim Diajukan (US-807 AC1, ADR-018)';
CREATE TRIGGER tg_claim_evidence_guard
  BEFORE INSERT ON app.claim_evidence
  FOR EACH ROW EXECUTE FUNCTION app.fn_claim_evidence_guard();
