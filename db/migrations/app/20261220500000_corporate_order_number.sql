-- db/migrations/app/20261220500000_corporate_order_number.sql
-- TD-573 (KEPUTUSAN-1883): nomor pesanan korporat yang dibaca manusia, `PK-YYMMDD-XXXXXX`, pola KEPUTUSAN-107 (alfabet
-- 32 karakter docs/05-physical-schema.md §8, tanpa I, L, O, U). Modul korporat (submodul corporate/order).
--
-- Tabel baru:
--   corporate_order_number (T, co_number): satu nomor per pesanan korporat.
--
-- Ketentuan:
-- - corporate_order (T) immutable dan tidak diubah (ADR-004): nomor disimpan di tabel insert-only terpisah, 1:1 dengan
--   pesanan (UQ corporate_order_id), tenant sama lewat FK komposit ke uq_corporate_order_id_corporate_client_id
--   (ADR-028 butir 1).
-- - Awalan `PK-` (Pesanan Korporat). `KP-` sudah dipakai referensi pembayaran gateway (b2b_payment_attempt) dan `IV-`
--   nomor invoice, jadi ketiganya tidak tertukar. Nomor tidak pernah dikirim ke payment gateway.
-- - Bagian tanggal = tanggal WIB `created_at` (CHECK ck_co_number_date, pola ck_b2b_pay_attempt_gateway_order_ref_date).
--   Aplikasi menulis nomor di transaksi konfirmasi pesanan, sehingga created_at bawaan now() sama dengan
--   corporate_order.created_at (now() = waktu awal transaksi). Bentrok nomor = UQ uq_co_number_order_number; aplikasi
--   mengulang dengan nomor acak baru di savepoint (pola nomor invoice KEPUTUSAN-1320).
-- - Pesanan yang sudah ada sebelum migrasi ini (lokal/demo/staging; production belum berisi pesanan) diberi nomor di
--   langkah 2 dengan created_at = created_at pesanan, sehingga tanggal di nomor = tanggal pesanan dibuat. created_by
--   NULL (sistem, migrasi).
-- - Tidak ada constraint "setiap pesanan wajib bernomor" di database: pembacaan memakai LEFT JOIN dan nomor kosong
--   tampil "-" (pesanan fixture test dibuat tanpa nomor). Jalur produksi selalu menulis nomor bersama pesanan.
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95). Tanpa data pribadi.
-- - Kunci (§11.3): CREATE TABLE baru; langkah 2 hanya INSERT ke tabel baru (corporate_order hanya dibaca).
--
-- Modul kritis T1 (file migrasi skema dan hak role, ADR-008; isolasi tenant perusahaan, ADR-028): review DBA. Maju saja
-- (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261220500000) THEN
    RAISE EXCEPTION 'migration order: version 20261220500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_order_number (T).
CREATE TABLE app.corporate_order_number (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  corporate_order_id  uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  order_number        text        NOT NULL,
  CONSTRAINT pk_corporate_order_number PRIMARY KEY (id),
  CONSTRAINT fk_co_number_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Tenant sama dengan pesanan (FK komposit ke uq_corporate_order_id_corporate_client_id).
  CONSTRAINT fk_co_number_order_client
    FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order (id, corporate_client_id),
  -- Satu nomor per pesanan; juga index join daftar/detail pesanan.
  CONSTRAINT uq_co_number_corporate_order_id UNIQUE (corporate_order_id),
  CONSTRAINT uq_co_number_order_number UNIQUE (order_number),
  CONSTRAINT ck_co_number_order_number CHECK (order_number ~ '^PK-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  CONSTRAINT ck_co_number_date CHECK (
    substr(order_number, 4, 6) = to_char(created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD'))
);
COMMENT ON TABLE app.corporate_order_number IS 'class:T module:korporat alias:co_number';
-- Pelayan FK created_by (§4.9).
CREATE INDEX ix_co_number_created_by ON app.corporate_order_number (created_by);

REVOKE ALL ON app.corporate_order_number FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_number TO rs_app;

CREATE TRIGGER tg_corporate_order_number_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_number
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_order_number_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_number
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. Nomor untuk pesanan yang sudah ada. ID baris dari fungsi bawaan PostgreSQL 18 uuidv7() (ADR-002, pola
-- 20261208500000). Enam karakter acak dari byte 0-5 gen_random_uuid() (UUIDv4 dari RNG kuat; byte 0-5 seluruhnya acak,
-- versi/varian di byte 6 dan 8); byte & 31 tidak bias karena 256 habis dibagi 32. Bentrok UQ diulang dengan nomor baru.
DO $$
DECLARE
  v_alphabet constant text := '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
  r          record;
  v_bytes    bytea;
  v_suffix   text;
  v_attempt  integer;
  i          integer;
BEGIN
  FOR r IN
    SELECT o.id, o.corporate_client_id, o.created_at
      FROM app.corporate_order o
     WHERE NOT EXISTS (SELECT 1 FROM app.corporate_order_number n WHERE n.corporate_order_id = o.id)
     ORDER BY o.created_at, o.id
  LOOP
    v_attempt := 0;
    LOOP
      v_attempt := v_attempt + 1;
      v_bytes := uuid_send(gen_random_uuid());
      v_suffix := '';
      FOR i IN 0..5 LOOP
        v_suffix := v_suffix || substr(v_alphabet, (get_byte(v_bytes, i) & 31) + 1, 1);
      END LOOP;
      BEGIN
        INSERT INTO app.corporate_order_number (id, created_at, created_by, corporate_order_id, corporate_client_id,
                                                order_number)
        VALUES (uuidv7(), r.created_at, NULL, r.id, r.corporate_client_id,
                'PK-' || to_char(r.created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || v_suffix);
        EXIT;
      EXCEPTION WHEN unique_violation THEN
        IF v_attempt >= 8 THEN
          RAISE;
        END IF;
      END;
    END LOOP;
  END LOOP;
END $$;
