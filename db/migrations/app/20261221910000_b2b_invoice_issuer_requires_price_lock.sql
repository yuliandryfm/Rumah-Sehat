-- db/migrations/app/20261221910000_b2b_invoice_issuer_requires_price_lock.sql
-- TD-872 (US-1909 AC1, ADR-036 butir 3; tindak lanjut migrasi 20261221100000_b2b_invoice_issuer.sql): penjaga baris
-- penerbit invoice B2B `fn_b2b_inv_issuer_guard` tidak lagi meloloskan baris penerbit untuk invoice yang pesanannya
-- tanpa `corporate_order_price_lock`. Modul korporat (submodul corporate/billing). Rancangan: docs/05-physical-schema.md
-- §16.3 (penegakan "rekening NULL <=> ada issuer").
--
-- Sebelumnya: penjaga mencari invoice DIGABUNG dengan harga terkunci pesanannya; bila gabungan kosong (invoice tidak ada
-- untuk perusahaan itu ATAU pesanannya tanpa harga terkunci) baris diloloskan dan diserahkan ke FK komposit tenant.
-- Untuk invoice yang ada tetapi tanpa harga terkunci, penjaga lama melewatkan pemeriksaan klinik = klinik harga
-- terkunci. Invoice semacam itu tidak dapat ada tanpa mematikan FK: `b2b_invoice` sudah ber-FK
-- `fk_b2b_invoice_corporate_order_id_price_lock` ke `corporate_order_price_lock` (20261206810000_b2b_invoice.sql) dan
-- `tg_b2b_invoice_from_price_lock` menolak invoice tanpa harga terkunci, jadi ini lapis pertahanan, bukan perbaikan data.
--
-- Sesudah: invoice dicari tersendiri. Tidak ada (pasangan invoice-perusahaan salah) = tetap diserahkan ke FK komposit
-- (23503, bukan disamarkan); ada tetapi pesanannya tanpa harga terkunci = ditolak `ck_b2b_inv_issuer_requires_price_lock`
-- (23514). Urutan pemeriksaan lain tidak berubah: rekening, harga terkunci, klinik, NPWP.
--
-- Ketentuan:
-- - CREATE OR REPLACE FUNCTION: trigger `tg_b2b_inv_issuer_guard`, pemilik, SECURITY INVOKER, search_path, dan hak
--   (REVOKE PUBLIC) tetap; tidak ada perubahan tabel atau data. Kunci: hanya katalog fungsi (tanpa kunci tabel).
-- - Panjang alamat penerbit (TD-872 butir 2): baris alamat (<= 500), kota (<= 100), provinsi (<= 100), dan kode pos
--   (<= 16) rekanan, digabung aplikasi dengan ", " dan spasi, paling banyak 721 karakter < 800
--   (`ck_b2b_inv_issuer_address`). Batas sumber dikunci test db/test/tabel-app-a20.sql bagian 15b dan test integrasi
--   corporate_order_confirm.rs; tidak ada perubahan skema untuk butir ini.
--
-- Modul kritis T1 (penagihan ADR-015/ADR-036, file migrasi ADR-008, isolasi tenant ADR-028): review DBA. Maju saja
-- (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261221910000) THEN
    RAISE EXCEPTION 'migration order: version 20261221910000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Penjaga baris issuer: invoice tanpa rekening, pesanan berharga terkunci, klinik = klinik harga terkunci, NPWP = profil
-- pajak terkunci. Isi diganti lewat CREATE OR REPLACE tanpa DROP TRIGGER (KEPUTUSAN-158).
CREATE OR REPLACE FUNCTION app.fn_b2b_inv_issuer_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_bank_number text;
  v_order_id uuid;
  v_partner_id uuid;
BEGIN
  SELECT i.bank_account_number, i.corporate_order_id INTO v_bank_number, v_order_id
    FROM app.b2b_invoice i
   WHERE i.id = NEW.b2b_invoice_id AND i.corporate_client_id = NEW.corporate_client_id;
  -- Pasangan invoice-perusahaan yang tidak ada ditolak FK komposit tenant (23503), bukan disamarkan.
  IF NOT FOUND THEN
    RETURN NEW;
  END IF;
  IF v_bank_number IS NOT NULL THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_invoice_without_bank',
      MESSAGE = 'ck_b2b_inv_issuer_invoice_without_bank: an issuer copy is only for an invoice without a destination account';
  END IF;
  SELECT l.partner_id INTO v_partner_id
    FROM app.corporate_order_price_lock l
   WHERE l.corporate_order_id = v_order_id;
  -- TD-872: invoice yang ada tetapi pesanannya tanpa harga terkunci tidak pernah mendapat penerbit.
  IF NOT FOUND THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_requires_price_lock',
      MESSAGE = 'ck_b2b_inv_issuer_requires_price_lock: an issuer copy requires the order price lock of the invoice';
  END IF;
  IF NEW.partner_id IS DISTINCT FROM v_partner_id THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_partner_matches_price_lock',
      MESSAGE = 'ck_b2b_inv_issuer_partner_matches_price_lock: the issuer must be the clinic of the order price lock';
  END IF;
  IF EXISTS (SELECT 1
               FROM app.corporate_order_tax_lock t
               JOIN app.partner_tax_profile p ON p.id = t.partner_tax_profile_id
              WHERE t.corporate_order_id = v_order_id
                AND p.npwp IS DISTINCT FROM NEW.issuer_npwp) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_issuer_npwp_matches_tax_lock',
      MESSAGE = 'ck_b2b_inv_issuer_npwp_matches_tax_lock: the issuer NPWP must copy the clinic tax profile locked at confirmation';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_b2b_inv_issuer_guard() IS
  'Penerbit invoice B2B: hanya untuk invoice tanpa rekening yang pesanannya berharga terkunci, klinik harga terkunci, NPWP profil pajak terkunci (US-1909 AC1, ADR-036 butir 3, TD-872)';
