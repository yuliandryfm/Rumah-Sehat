-- Migrasi PT-63 sebagian (US-1911 sisa TD-738, US-1917 AC2 TD-740(a); [USER] KEPUTUSAN-1791 jawaban A): perubahan
-- jadwal pesanan korporat Terjadwal oleh Layanan Pelanggan setelah klinik menolak atau perusahaan meminta jadwal ulang.
-- Modul korporat (submodul corporate/order).
--
-- Tabel baru:
--   corporate_order_schedule_change (T, co_schedule_change): satu perubahan jadwal (revisi) pesanan Terjadwal.
-- Perubahan tabel lama:
--   integration_outbox: index baru (entity_type, entity_id, created_at) untuk membaca pesan keluar terakhir per pesanan
--     (penanda tindak lanjut Layanan Pelanggan, ADR-014 butir 4 "gagal terus 30 menit"; TD-740(a)).
--
-- Ketentuan:
-- - Jadwal awal tetap di corporate_order_schedule (tidak dilonggarkan, ADR-004). Jadwal berlaku = revisi terakhir di
--   tabel ini, atau jadwal awal bila belum ada perubahan. Revisi berurutan 1, 2, 3, ... per pesanan (UQ + penjaga).
-- - previous_starts_at = jadwal berlaku tepat sebelum perubahan (penjaga memeriksanya), dan wajib berbeda dari
--   starts_at. time_zone = salinan partner.time_zone saat perubahan (AB-40), batas panjang sama dengan jadwal awal.
-- - reason_code: sebab perubahan menurut KEPUTUSAN-1791 (klinik menolak/tidak dapat melaksanakan, atau permintaan
--   perusahaan). Tanpa teks bebas: kelas T tidak menyimpan PII teks terbuka (KEPUTUSAN-42), jadi alasan disimpan
--   sebagai kode.
-- - Pelaku = akun admin Ruang Sehat (Layanan Pelanggan; created_by wajib akun, bukan sistem atau rekanan).
-- - Penjaga tg_co_schedule_change_guard (BEFORE INSERT): proyeksi pesanan dikunci FOR UPDATE (urutan sama dengan
--   penjadwalan dan penutupan manual); pesanan wajib Terjadwal, invoice Lunas (AB-83), revisi = revisi terakhir + 1,
--   previous_starts_at = jadwal berlaku. Jadwal awal wajib ada (FK ke uq_co_schedule_corporate_order_id).
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE baru; CREATE INDEX biasa di integration_outbox (sebelum go-live, tabel kecil; sesudah
--   go-live index baru wajib CONCURRENTLY di migrasi terpisah).
--
-- Modul kritis T1 (file migrasi ADR-008; penagihan ADR-015/ADR-036; gateway integrasi ADR-014): review DBA. Maju saja
-- (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217800000) THEN
    RAISE EXCEPTION 'migration order: version 20261217800000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_order_schedule_change (T).
CREATE TABLE app.corporate_order_schedule_change (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  corporate_order_id  uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  revision            integer     NOT NULL,
  starts_at           timestamptz NOT NULL,
  previous_starts_at  timestamptz NOT NULL,
  time_zone           text        NOT NULL,
  reason_code         text        NOT NULL,
  CONSTRAINT pk_corporate_order_schedule_change PRIMARY KEY (id),
  CONSTRAINT fk_co_schedule_change_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Tenant sama dengan pesanan (FK komposit ke uq_corporate_order_id_corporate_client_id).
  CONSTRAINT fk_co_schedule_change_order_client
    FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order (id, corporate_client_id),
  -- Jadwal awal wajib ada sebelum perubahan.
  CONSTRAINT fk_co_schedule_change_schedule
    FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order_schedule (corporate_order_id),
  CONSTRAINT uq_co_schedule_change_corporate_order_id_revision UNIQUE (corporate_order_id, revision),
  CONSTRAINT ck_co_schedule_change_revision CHECK (revision >= 1),
  CONSTRAINT ck_co_schedule_change_moved CHECK (starts_at <> previous_starts_at),
  CONSTRAINT ck_co_schedule_change_time_zone CHECK (char_length(time_zone) BETWEEN 1 AND 64),
  CONSTRAINT ck_co_schedule_change_reason_code CHECK (reason_code IN ('clinic_declined', 'company_request'))
);
COMMENT ON TABLE app.corporate_order_schedule_change IS 'class:T module:korporat alias:co_schedule_change';
-- Pelayan FK created_by (§4.9).
CREATE INDEX ix_co_schedule_change_created_by ON app.corporate_order_schedule_change (created_by);

REVOKE ALL ON app.corporate_order_schedule_change FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_schedule_change TO rs_app;

CREATE TRIGGER tg_corporate_order_schedule_change_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_schedule_change
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_order_schedule_change_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_schedule_change
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. Penjaga: pesanan Terjadwal berinvoice Lunas, revisi berurutan, jadwal sebelumnya = jadwal berlaku.
CREATE FUNCTION app.fn_co_schedule_change_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status   text;
  v_revision integer;
  v_current  timestamptz;
BEGIN
  SELECT s.status INTO v_status
    FROM app.corporate_order_state s
   WHERE s.corporate_order_id = NEW.corporate_order_id AND s.corporate_client_id = NEW.corporate_client_id
     FOR UPDATE;
  IF v_status IS DISTINCT FROM 'scheduled' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_schedule_change_order_scheduled',
      MESSAGE = 'ck_co_schedule_change_order_scheduled: a schedule change requires the order to be in status scheduled';
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.b2b_invoice i
         JOIN app.b2b_invoice_state st ON st.b2b_invoice_id = i.id
        WHERE i.corporate_order_id = NEW.corporate_order_id
          AND i.corporate_client_id = NEW.corporate_client_id
          AND st.status = 'paid') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_schedule_change_invoice_paid',
      MESSAGE = 'ck_co_schedule_change_invoice_paid: a schedule change requires a paid invoice (AB-83)';
  END IF;
  SELECT c.revision, c.starts_at INTO v_revision, v_current
    FROM app.corporate_order_schedule_change c
   WHERE c.corporate_order_id = NEW.corporate_order_id
   ORDER BY c.revision DESC
   LIMIT 1;
  IF v_revision IS NULL THEN
    v_revision := 0;
    SELECT sc.starts_at INTO v_current
      FROM app.corporate_order_schedule sc
     WHERE sc.corporate_order_id = NEW.corporate_order_id AND sc.corporate_client_id = NEW.corporate_client_id;
  END IF;
  IF NEW.revision IS DISTINCT FROM v_revision + 1 OR NEW.previous_starts_at IS DISTINCT FROM v_current THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_schedule_change_sequence',
      MESSAGE = 'ck_co_schedule_change_sequence: a schedule change must follow the current schedule revision';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_schedule_change_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_schedule_change_guard() IS
  'Perubahan jadwal hanya untuk pesanan Terjadwal berinvoice Lunas, revisi berurutan dari jadwal berlaku (KEPUTUSAN-1791, AB-83)';
CREATE TRIGGER tg_co_schedule_change_guard
  BEFORE INSERT ON app.corporate_order_schedule_change
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_schedule_change_guard();

-- 3. Pesan keluar terakhir per entitas (penanda tindak lanjut, TD-740(a)).
CREATE INDEX ix_integration_outbox_entity_type_entity_id_created_at
  ON app.integration_outbox (entity_type, entity_id, created_at);
