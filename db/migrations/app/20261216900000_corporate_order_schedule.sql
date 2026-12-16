-- Migrasi US-1911 (Penjadwalan setelah lunas; BR-142, BR-135, AB-40, AB-83; ADR-036 butir 7): jadwal pelaksanaan
-- pesanan korporat. Modul korporat (submodul corporate/order).
--
-- Tabel baru:
--   corporate_order_schedule (T, co_schedule): jadwal yang ditetapkan untuk satu pesanan.
--
-- Ketentuan:
-- - Satu jadwal per pesanan (UQ corporate_order_id). Perubahan jadwal, jadwal per sesi, dan penolakan rekanan
--   [TIDAK DIKETAHUI] (PT-63); kalau diputuskan, ditambah lewat migrasi baru tanpa melonggarkan tabel ini.
-- - Pihak yang menetapkan jadwal [TIDAK DIKETAHUI] (US-1911 AC1 "pihak dan cara konfirmasi rekanan: PT-63"). Tabel
--   pelaku transisi pesanan (KEPUTUSAN-1164) hanya mengizinkan admin Ruang Sehat ke Terjadwal, jadi created_by wajib
--   akun admin (bukan sistem dan bukan rekanan). Kalau PT-63 memutuskan rekanan, kolom pelaku rekanan ditambah migrasi
--   baru.
-- - starts_at: saat mulai (timestamptz). time_zone: salinan partner.time_zone saat jadwal ditetapkan (AB-40: jadwal
--   tampil dalam zona waktu lokasi rekanan dengan label, mis. "10.00 WITA"); batas panjang sama dengan
--   ck_partner_time_zone_length.
-- - Penjaga AB-83 lapis database (tg_co_schedule_requires_paid): jadwal hanya untuk pesanan yang proyeksi statusnya
--   sudah Terjadwal (transisi Lunas, menunggu jadwal -> Terjadwal ditulis lebih dulu di transaksi yang sama) dan
--   punya invoice Lunas. Lunas hanya lahir dari pelunasan (US-1922 AC1; data lama US-1910), jadi pesanan Menunggu
--   pembayaran tidak dapat dijadwalkan walau aplikasi keliru.
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE baru, tanpa perubahan tabel lama.
--
-- Modul kritis T1 (file migrasi ADR-008; penagihan ADR-015/ADR-036): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261216900000) THEN
    RAISE EXCEPTION 'migration order: version 20261216900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_order_schedule (T).
CREATE TABLE app.corporate_order_schedule (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  corporate_order_id  uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  starts_at           timestamptz NOT NULL,
  time_zone           text        NOT NULL,
  CONSTRAINT pk_corporate_order_schedule PRIMARY KEY (id),
  CONSTRAINT fk_co_schedule_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Tenant sama dengan pesanan (FK komposit ke uq_corporate_order_id_corporate_client_id).
  CONSTRAINT fk_co_schedule_order_client
    FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order (id, corporate_client_id),
  CONSTRAINT uq_co_schedule_corporate_order_id UNIQUE (corporate_order_id),
  CONSTRAINT ck_co_schedule_time_zone CHECK (char_length(time_zone) BETWEEN 1 AND 64)
);
COMMENT ON TABLE app.corporate_order_schedule IS 'class:T module:korporat alias:co_schedule';

REVOKE ALL ON app.corporate_order_schedule FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_schedule TO rs_app;

CREATE TRIGGER tg_corporate_order_schedule_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_schedule
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_order_schedule_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_schedule
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. Penjaga AB-83: jadwal hanya untuk pesanan Terjadwal (ditulis di transaksi yang sama) yang invoicenya Lunas.
CREATE FUNCTION app.fn_co_schedule_requires_paid()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_state s
        WHERE s.corporate_order_id = NEW.corporate_order_id
          AND s.corporate_client_id = NEW.corporate_client_id
          AND s.status = 'scheduled') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_schedule_order_scheduled',
      MESSAGE = 'ck_co_schedule_order_scheduled: a schedule requires the order to be in status scheduled';
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.b2b_invoice i
         JOIN app.b2b_invoice_state st ON st.b2b_invoice_id = i.id
        WHERE i.corporate_order_id = NEW.corporate_order_id
          AND i.corporate_client_id = NEW.corporate_client_id
          AND st.status = 'paid') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_schedule_invoice_paid',
      MESSAGE = 'ck_co_schedule_invoice_paid: a schedule requires a paid invoice (AB-83)';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_schedule_requires_paid() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_schedule_requires_paid() IS
  'Jadwal pesanan korporat hanya untuk pesanan berstatus Terjadwal yang punya invoice Lunas (AB-83, US-1911 AC2)';
CREATE TRIGGER tg_co_schedule_requires_paid
  BEFORE INSERT ON app.corporate_order_schedule
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_schedule_requires_paid();
