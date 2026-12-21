-- db/migrations/app/20261221100000_b2b_invoice_issuer.sql
-- CR-057 Paket 4A sisa (US-1909 AC1, AC7; ADR-036 butir 3; [USER] P2, P7, KEPUTUSAN-1610, KEPUTUSAN-1627): invoice B2B
-- diterbitkan untuk dan atas nama klinik pelaksana dan tidak memuat rekening tujuan. Modul korporat (submodul
-- corporate/billing). Rancangan: docs/04-data-dictionary.md baris `b2b_invoice_issuer`, docs/05-physical-schema.md §16.1
-- baris 4A dan §16.3 (penegakan "rekening NULL <=> ada issuer").
--
-- Isi:
-- 1. b2b_invoice_issuer (T, alias b2b_inv_issuer): salinan identitas klinik penerbit saat invoice terbit, 1:1 dengan
--    invoice (UQ b2b_invoice_id), tenant ikut invoice (FK komposit (b2b_invoice_id, corporate_client_id), ADR-028 butir 1).
-- 2. b2b_invoice: kolom rekening (bank_name, bank_account_holder, bank_account_number) menjadi opsional, dengan CHECK
--    ketiganya terisi atau ketiganya kosong. CHECK nilai lama (panjang nama, nomor hanya digit) tetap berlaku untuk
--    nilai yang terisi.
-- 3. Pasangan kanal (keputusan DBA §16.3, pilihan trigger, bukan kolom penanda):
--    - invoice tanpa rekening wajib punya baris issuer di transaksi yang sama (constraint trigger tertunda
--      `ck_b2b_invoice_issuer_required`, diperiksa saat COMMIT);
--    - baris issuer hanya untuk invoice tanpa rekening (`ck_b2b_inv_issuer_invoice_without_bank`), sehingga invoice
--      lama yang memuat rekening tidak dapat diberi penerbit belakangan dan dua kanal tidak tercampur;
--    - klinik penerbit = klinik harga terkunci pesanan invoice (`ck_b2b_inv_issuer_partner_matches_price_lock`), dan
--      NPWP salinan = NPWP profil pajak klinik yang dikunci saat konfirmasi bila kunci pajak ada
--      (`ck_b2b_inv_issuer_npwp_matches_tax_lock`).
--
-- Ketentuan:
-- - Invoice lama (kanal transfer manual, CR-047) tetap utuh: baris T tidak diubah (ADR-004); rekeningnya tetap tersimpan
--   tetapi tidak lagi ditampilkan ke HR (US-1909 AC7, keputusan aplikasi).
-- - issuer_npwp berklasifikasi Terbatas (data badan usaha, DD A22): tidak pernah ke log maupun audit.
-- - Alamat penerbit = alamat klinik saat terbit (baris alamat, kota, provinsi, kode pos), batas 1-800 karakter.
-- - Hak: T rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95); tanpa hak pekerja privasi
--   (tanpa data pribadi orang).
-- - Kunci (§11.3): CREATE TABLE baru; b2b_invoice: ALTER COLUMN ... DROP NOT NULL (ACCESS EXCLUSIVE sesaat, tanpa
--   pemindaian), ADD CONSTRAINT ... NOT VALID lalu VALIDATE CONSTRAINT (SHARE UPDATE EXCLUSIVE), trigger baru (SHARE ROW
--   EXCLUSIVE sesaat); semuanya di bawah lock_timeout 5 detik.
--
-- Modul kritis T1 (penagihan ADR-015/ADR-036, file migrasi ADR-008, isolasi tenant ADR-028): review DBA. Maju saja
-- (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261221100000) THEN
    RAISE EXCEPTION 'migration order: version 20261221100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. b2b_invoice_issuer (T).
CREATE TABLE app.b2b_invoice_issuer (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  b2b_invoice_id      uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  partner_id          uuid        NOT NULL,
  issuer_legal_name   text        NOT NULL,
  issuer_address      text        NOT NULL,
  issuer_npwp         text        NULL,
  CONSTRAINT pk_b2b_invoice_issuer PRIMARY KEY (id),
  CONSTRAINT fk_b2b_inv_issuer_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Tenant ikut invoice (ADR-028 butir 1).
  CONSTRAINT fk_b2b_inv_issuer_b2b_invoice_id_corporate_client_id
    FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice (id, corporate_client_id),
  CONSTRAINT fk_b2b_inv_issuer_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  -- Satu penerbit per invoice; juga pelayan FK komposit dan pembacaan per invoice.
  CONSTRAINT uq_b2b_inv_issuer_b2b_invoice_id UNIQUE (b2b_invoice_id),
  -- Batas sama dengan partner.legal_name; alamat = baris alamat (<= 500) + kota + provinsi + kode pos.
  CONSTRAINT ck_b2b_inv_issuer_legal_name CHECK (char_length(btrim(issuer_legal_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_b2b_inv_issuer_address CHECK (char_length(btrim(issuer_address)) BETWEEN 1 AND 800),
  -- Sama dengan ck_partner_tax_profile_npwp (16 angka).
  CONSTRAINT ck_b2b_inv_issuer_npwp CHECK (issuer_npwp IS NULL OR issuer_npwp ~ '^[0-9]{16}$')
);
-- FK partner_id tidak diindeks: partner tidak pernah dihapus keras (rs_app tanpa DELETE, ADR-003) dan belum ada
-- pembacaan "invoice per klinik penerbit" (pola §4.1 butir 4, sama dengan corporate_order_price_lock).
COMMENT ON TABLE app.b2b_invoice_issuer IS 'class:T module:korporat alias:b2b_inv_issuer';

REVOKE ALL ON app.b2b_invoice_issuer FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_invoice_issuer TO rs_app;

CREATE TRIGGER tg_b2b_invoice_issuer_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_invoice_issuer
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_invoice_issuer_reject_truncate
  BEFORE TRUNCATE ON app.b2b_invoice_issuer
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Penjaga baris issuer: invoice tanpa rekening, klinik = klinik harga terkunci, NPWP = profil pajak terkunci.
CREATE FUNCTION app.fn_b2b_inv_issuer_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_bank_number text;
  v_partner_id uuid;
  v_found boolean;
BEGIN
  SELECT i.bank_account_number, l.partner_id, true INTO v_bank_number, v_partner_id, v_found
    FROM app.b2b_invoice i
    JOIN app.corporate_order_price_lock l ON l.corporate_order_id = i.corporate_order_id
   WHERE i.id = NEW.b2b_invoice_id AND i.corporate_client_id = NEW.corporate_client_id;
  -- Pasangan invoice-perusahaan yang tidak ada ditolak FK komposit tenant (23503), bukan disamarkan.
  IF v_found IS NULL THEN
    RETURN NEW;
  END IF;
  IF v_bank_number IS NOT NULL THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_invoice_without_bank',
      MESSAGE = 'ck_b2b_inv_issuer_invoice_without_bank: an issuer copy is only for an invoice without a destination account';
  END IF;
  IF NEW.partner_id IS DISTINCT FROM v_partner_id THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_partner_matches_price_lock',
      MESSAGE = 'ck_b2b_inv_issuer_partner_matches_price_lock: the issuer must be the clinic of the order price lock';
  END IF;
  IF EXISTS (SELECT 1
               FROM app.b2b_invoice i
               JOIN app.corporate_order_tax_lock t ON t.corporate_order_id = i.corporate_order_id
               JOIN app.partner_tax_profile p ON p.id = t.partner_tax_profile_id
              WHERE i.id = NEW.b2b_invoice_id
                AND p.npwp IS DISTINCT FROM NEW.issuer_npwp) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_npwp_matches_tax_lock',
      MESSAGE = 'ck_b2b_inv_issuer_npwp_matches_tax_lock: the issuer NPWP must copy the clinic tax profile locked at confirmation';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_inv_issuer_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_inv_issuer_guard() IS
  'Penerbit invoice B2B: hanya untuk invoice tanpa rekening, klinik harga terkunci, NPWP profil pajak terkunci (US-1909 AC1, ADR-036 butir 3)';
CREATE TRIGGER tg_b2b_inv_issuer_guard
  BEFORE INSERT ON app.b2b_invoice_issuer
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_inv_issuer_guard();

-- 2. b2b_invoice: rekening opsional (ketiganya atau tidak sama sekali).
ALTER TABLE app.b2b_invoice
  ALTER COLUMN bank_name DROP NOT NULL,
  ALTER COLUMN bank_account_holder DROP NOT NULL,
  ALTER COLUMN bank_account_number DROP NOT NULL,
  ADD CONSTRAINT ck_b2b_invoice_bank_all_or_none CHECK (
    (bank_name IS NULL) = (bank_account_holder IS NULL) AND (bank_name IS NULL) = (bank_account_number IS NULL)) NOT VALID;
ALTER TABLE app.b2b_invoice VALIDATE CONSTRAINT ck_b2b_invoice_bank_all_or_none;

-- 3. Invoice tanpa rekening wajib punya penerbit di transaksi yang sama (diperiksa saat COMMIT).
CREATE FUNCTION app.fn_b2b_invoice_requires_issuer()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.bank_account_number IS NULL
     AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice_issuer s WHERE s.b2b_invoice_id = NEW.id) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_b2b_invoice_issuer_required',
      MESSAGE = 'ck_b2b_invoice_issuer_required: an invoice without a destination account requires its issuer copy in the same transaction';
  END IF;
  RETURN NULL;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_invoice_requires_issuer() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_invoice_requires_issuer() IS
  'Invoice B2B tanpa rekening tujuan wajib punya salinan penerbit klinik (US-1909 AC1, AC7; ADR-036 butir 3)';
CREATE CONSTRAINT TRIGGER tg_b2b_invoice_requires_issuer
  AFTER INSERT ON app.b2b_invoice
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_invoice_requires_issuer();
