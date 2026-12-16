-- Migrasi US-1926 AC4-AC5 (CR-057 Paket 4A; BR-142, ADR-036 butir 4; [USER] P8, Q4 = A, KEPUTUSAN-1619,
-- KEPUTUSAN-1637): nomor faktur pajak klinik per invoice B2B Lunas, dicatat Keuangan di Back Office. Modul korporat
-- (submodul corporate/billing). Rancangan DD bagian A (tabel CR-057, baris `b2b_invoice_tax_invoice_ref`).
--
-- Tabel baru:
--   b2b_invoice_tax_invoice_ref (T, b2b_tax_inv_ref): pencatatan nomor faktur dan baris pembaliknya.
--
-- Ketentuan:
-- - Baris asal: tax_invoice_number + tax_invoice_date terisi, reverses_id NULL. Baris pembalik: reverses_id merujuk
--   baris asal di invoice yang sama (FK komposit), nomor dan tanggal NULL. Satu pembalik per baris asal (UQ
--   reverses_id); pembalik tidak dapat dibalik lagi (trigger).
-- - Satu nomor berlaku per invoice: baris asal baru ditolak selama ada baris asal yang belum dibalik (trigger, dengan
--   kunci FOR UPDATE proyeksi invoice agar dua pencatatan bersamaan tidak sama-sama lolos). DD menulis "UQp atas baris
--   yang belum dibalik"; indeks unik parsial tidak dapat melihat baris pembalik di baris lain, jadi ditegakkan trigger
--   yang berurutan lewat kunci proyeksi invoice (urutan kunci sama dengan alokasi dan percobaan bayar: invoice dulu).
-- - Baris asal hanya untuk invoice Lunas (b2b_invoice_state.status = 'paid', US-1926 AC5). Baris pembalik tidak
--   mensyaratkan Lunas: invoice Lunas dapat kembali Terbit lewat pembalik alokasi (US-1910), dan nomor yang keliru
--   harus tetap dapat dikoreksi (usulan KEPUTUSAN, laporan task).
-- - Format nomor faktur [TIDAK DIKETAHUI] (konsultan pajak PT-73): database hanya membatasi panjang 1-64 tanpa spasi
--   tepi; aturan karakter di aplikasi.
-- - created_by: akun Keuangan (input admin klinik lewat portal rekanan menyusul, US-1929).
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE baru, tanpa perubahan tabel lama.
--
-- Modul kritis T1 (file migrasi ADR-008; penagihan ADR-015/ADR-036): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217200000) THEN
    RAISE EXCEPTION 'migration order: version 20261217200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. b2b_invoice_tax_invoice_ref (T).
CREATE TABLE app.b2b_invoice_tax_invoice_ref (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  b2b_invoice_id      uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  tax_invoice_number  text        NULL,
  tax_invoice_date    date        NULL,
  reverses_id         uuid        NULL,
  CONSTRAINT pk_b2b_invoice_tax_invoice_ref PRIMARY KEY (id),
  CONSTRAINT fk_b2b_tax_inv_ref_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Tenant ikut invoice (ADR-028 butir 1).
  CONSTRAINT fk_b2b_tax_inv_ref_b2b_invoice_id_corporate_client_id
    FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice (id, corporate_client_id),
  -- Sasaran FK komposit pembalik: pembalik selalu di invoice yang sama dengan baris asalnya.
  CONSTRAINT uq_b2b_tax_inv_ref_id_b2b_invoice_id UNIQUE (id, b2b_invoice_id),
  CONSTRAINT fk_b2b_tax_inv_ref_reverses_id_b2b_invoice_id
    FOREIGN KEY (reverses_id, b2b_invoice_id) REFERENCES app.b2b_invoice_tax_invoice_ref (id, b2b_invoice_id),
  CONSTRAINT uq_b2b_tax_inv_ref_reverses_id UNIQUE (reverses_id),
  -- Bentuk baris: asal (nomor + tanggal, tanpa reverses_id) atau pembalik (reverses_id, tanpa nomor dan tanggal).
  CONSTRAINT ck_b2b_tax_inv_ref_shape CHECK (
    (reverses_id IS NULL AND tax_invoice_number IS NOT NULL AND tax_invoice_date IS NOT NULL)
    OR (reverses_id IS NOT NULL AND tax_invoice_number IS NULL AND tax_invoice_date IS NULL)),
  CONSTRAINT ck_b2b_tax_inv_ref_number CHECK (
    tax_invoice_number IS NULL
    OR (char_length(tax_invoice_number) BETWEEN 1 AND 64 AND tax_invoice_number = btrim(tax_invoice_number))),
  CONSTRAINT ck_b2b_tax_inv_ref_not_self CHECK (reverses_id IS DISTINCT FROM id)
);
CREATE INDEX ix_b2b_tax_inv_ref_b2b_invoice_id_corporate_client_id
  ON app.b2b_invoice_tax_invoice_ref (b2b_invoice_id, corporate_client_id);
CREATE INDEX ix_b2b_tax_inv_ref_created_by ON app.b2b_invoice_tax_invoice_ref (created_by);  -- pelayan FK
COMMENT ON TABLE app.b2b_invoice_tax_invoice_ref IS 'class:T module:korporat alias:b2b_tax_inv_ref';

REVOKE ALL ON app.b2b_invoice_tax_invoice_ref FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_invoice_tax_invoice_ref TO rs_app;

CREATE TRIGGER tg_b2b_invoice_tax_invoice_ref_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_invoice_tax_invoice_ref
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_invoice_tax_invoice_ref_reject_truncate
  BEFORE TRUNCATE ON app.b2b_invoice_tax_invoice_ref
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. Penjaga: proyeksi invoice dikunci FOR UPDATE lebih dulu (dua pencatatan bersamaan berurutan), lalu
--    - baris asal: invoice Lunas dan belum ada nomor berlaku (baris asal tanpa pembalik);
--    - baris pembalik: yang dibalik adalah baris asal (bukan pembalik).
CREATE FUNCTION app.fn_b2b_tax_inv_ref_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status text;
BEGIN
  SELECT s.status INTO v_status FROM app.b2b_invoice_state s
   WHERE s.b2b_invoice_id = NEW.b2b_invoice_id AND s.corporate_client_id = NEW.corporate_client_id FOR UPDATE;
  -- Pasangan invoice-perusahaan yang tidak ada ditolak FK komposit tenant (23503), bukan disamarkan sebagai "belum Lunas".
  IF v_status IS NULL AND NOT EXISTS (
       SELECT 1 FROM app.b2b_invoice i WHERE i.id = NEW.b2b_invoice_id AND i.corporate_client_id = NEW.corporate_client_id) THEN
    RETURN NEW;
  END IF;
  IF NEW.reverses_id IS NULL THEN
    IF v_status IS DISTINCT FROM 'paid' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_tax_inv_ref_invoice_paid',
        MESSAGE = 'ck_b2b_tax_inv_ref_invoice_paid: a tax invoice number requires a paid invoice (US-1926 AC5)';
    END IF;
    IF EXISTS (
         SELECT 1 FROM app.b2b_invoice_tax_invoice_ref o
          WHERE o.b2b_invoice_id = NEW.b2b_invoice_id AND o.reverses_id IS NULL
            AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice_tax_invoice_ref r WHERE r.reverses_id = o.id)) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_tax_inv_ref_one_active',
        MESSAGE = 'ck_b2b_tax_inv_ref_one_active: the invoice already has an active tax invoice number';
    END IF;
  ELSIF EXISTS (
         SELECT 1 FROM app.b2b_invoice_tax_invoice_ref o
          WHERE o.id = NEW.reverses_id AND o.reverses_id IS NOT NULL) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_tax_inv_ref_reverses_original',
      MESSAGE = 'ck_b2b_tax_inv_ref_reverses_original: only an original tax invoice number can be reversed';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_tax_inv_ref_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_tax_inv_ref_guard() IS
  'Nomor faktur pajak klinik: baris asal hanya untuk invoice Lunas dan satu nomor berlaku per invoice; pembalik hanya atas baris asal (US-1926 AC4, AC5)';
CREATE TRIGGER tg_b2b_tax_inv_ref_guard
  BEFORE INSERT ON app.b2b_invoice_tax_invoice_ref
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_tax_inv_ref_guard();
