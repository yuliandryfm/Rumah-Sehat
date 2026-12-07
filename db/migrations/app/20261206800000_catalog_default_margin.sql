-- db/migrations/app/20261206800000_catalog_default_margin.sql
-- Margin default platform (`[USER]` Telegram 2026-12-06 07:33 UTC "gunakan margin default sebesar 5%"; 10:17 UTC
-- "1B 2A"; KEPUTUSAN-1310, KEPUTUSAN-1311): rekanan yang TIDAK punya margin_rule berlaku memakai margin default 5% dari
-- harga rekanan, di kanal korporat DAN pasien, termasuk production. Merevisi US-809 AC3 (rekanan tanpa margin tidak
-- tampil) dan KEPUTUSAN-574 (production tanpa margin = gagal-tertutup). Tabel baru default_margin (DD A6.9, M
-- berlaku-mulai, pola §0.8 sama dengan tax_rate) dan kolom sumber margin di harga terkunci corporate_order_price_lock
-- (A20).
--
-- Modul kritis T1 (harga dan margin ADR-015, file migrasi ADR-008): review DBA. Sumber: docs/04-data-dictionary.md
-- §0.8, A6.1, A6.8, A6.9, A20; docs/05-physical-schema.md §4.1, §4.2 (3), §11.2, §11.3; PRD AB-11a, AB-17, AB-80,
-- US-809 AC3, PT-17, PT-62; KEPUTUSAN-552, KEPUTUSAN-574, KEPUTUSAN-1222. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Satu default untuk semua kanal (kanal-netral): margin berlaku = margin_rule berlaku rekanan (termasuk nilai 0,
--   US-809 AC3) bila ada, selain itu default berlaku. margin_rule selalu menang. Tanpa keduanya = gagal-tertutup.
-- - Default selalu persen dari harga rekanan (CR-024), dalam basis poin seperti margin_rule.percent_bp (KEPUTUSAN-59);
--   pembulatan per satuan setengah ke atas (AB-11a) sama dengan margin_rule.
-- - Satu deret berlaku-mulai (unik per effective_from di antara baris belum terhapus); baris yang sudah berlaku tidak
--   dapat diubah atau dihapus lunak (util.fn_effective_row_lock); tanggal mundur ditolak kecuali rs_migration
--   (util.fn_effective_row_no_backdate). Endpoint tulis Keuangan belum ada (TD-430); hak tabel mengikuti kelas M
--   (rs_app S, I, U) agar endpoint itu tidak memerlukan migrasi hak.
-- - Nilai awal 500 bp berlaku segera di setiap lingkungan termasuk production (`[USER]` "2A"): blok "NILAI AWAL" di
--   bawah adalah satu-satunya tempat angka default ditetapkan; tidak ada angka margin di kode.
-- - Harga terkunci korporat: margin_rule_id menjadi boleh NULL, kolom baru default_margin_id; CHECK tepat satu sumber
--   terisi; sumber default selalu jenis persen, dan FK komposit (default_margin_id, margin_percent_bp) ke UQ
--   (id, percent_bp) menjamin nilai yang disalin sama dengan baris sumbernya. Tabel harga terkunci tetap Transaksi
--   (trigger penolak UPDATE/DELETE/TRUNCATE tidak disentuh). Harga terkunci pasien (A8) belum dibuat (TD-123).
-- - Kunci (§11.3): CREATE TABLE baru; ALTER TABLE corporate_order_price_lock (DROP NOT NULL, ADD COLUMN nullable tanpa
--   bawaan, ADD CONSTRAINT CHECK/FK) mengambil ACCESS EXCLUSIVE sesaat di bawah lock_timeout 5 detik dan memvalidasi
--   baris yang ada; tabel masih kecil (fitur baru CR-047 Paket 3). Baris lama semuanya bersumber margin_rule sehingga
--   lolos CHECK baru.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206800000) THEN
    RAISE EXCEPTION 'migration order: version 20261206800000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A6.9 default_margin (M, berlaku-mulai): margin default untuk rekanan tanpa margin_rule berlaku.
CREATE TABLE app.default_margin (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  created_by        uuid        NULL,
  updated_at        timestamptz NOT NULL DEFAULT now(),
  updated_by        uuid        NULL,
  deleted_at        timestamptz NULL,
  deleted_by        uuid        NULL,
  delete_reason     text        NULL,
  percent_bp        integer     NOT NULL,
  effective_from    timestamptz NOT NULL,
  CONSTRAINT pk_default_margin PRIMARY KEY (id),
  CONSTRAINT fk_default_margin_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_default_margin_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_default_margin_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_default_margin_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_default_margin_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  -- Batas sama dengan margin_rule.percent_bp (0-100%, US-809 AC1).
  CONSTRAINT ck_default_margin_percent_bp CHECK (percent_bp BETWEEN 0 AND 10000),
  -- Sasaran FK komposit harga terkunci (nilai yang disalin sama dengan baris sumber).
  CONSTRAINT uq_default_margin_id_percent_bp UNIQUE (id, percent_bp)
);
-- Satu default per waktu berlaku (§0.8 butir 3); index ini juga melayani pencarian default berlaku pada instan t.
CREATE UNIQUE INDEX uqp_default_margin_effective_from
  ON app.default_margin (effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.default_margin IS 'class:M module:katalog';

REVOKE ALL ON app.default_margin FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.default_margin TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.default_margin TO rs_privacy_worker;

CREATE TRIGGER tg_default_margin_effective_lock
  BEFORE UPDATE ON app.default_margin
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_default_margin_no_backdate
  BEFORE INSERT ON app.default_margin
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- NILAI AWAL: 5% (500 bp) berlaku segera, semua kanal, semua lingkungan (`[USER]` 2026-12-06 07:33 dan 10:17 UTC;
-- KEPUTUSAN-1311).
INSERT INTO app.default_margin (id, percent_bp, effective_from) VALUES
  ('01a24ad3-e3d0-7a62-abeb-71b5790968a8', 500, now());

-- A20 harga terkunci: sumber margin = margin_rule ATAU margin default, tepat satu.
ALTER TABLE app.corporate_order_price_lock
  ALTER COLUMN margin_rule_id DROP NOT NULL,
  ADD COLUMN default_margin_id uuid NULL,
  ADD CONSTRAINT fk_co_price_lock_default_margin_id_percent_bp
    FOREIGN KEY (default_margin_id, margin_percent_bp) REFERENCES app.default_margin (id, percent_bp),
  ADD CONSTRAINT ck_co_price_lock_margin_source CHECK (
    (margin_rule_id IS NOT NULL AND default_margin_id IS NULL)
    OR (margin_rule_id IS NULL AND default_margin_id IS NOT NULL AND margin_type = 'percent'));
