-- Migrasi US-1912 (Rekap kehadiran untuk HR; BR-144, AB-84) + US-1917 AC4 bagian kehadiran (ADR-014): kehadiran
-- peserta pesanan korporat. Modul korporat (submodul corporate/order).
--
-- Tabel baru:
--   corporate_order_attendance (T, co_attendance): catatan kehadiran per peserta beku pesanan.
--
-- Ketentuan:
-- - Pencatat dan definisi kehadiran (PT-64) `[USER]` Telegram 2026-12-16 09:09 UTC (KEPUTUSAN-1788, jawaban A): klinik
--   pelaksana yang terintegrasi mengirim lewat Partner Integration API (source 'partner', partner_id = rekanan
--   pelaksana); klinik tanpa integrasi dicatat Layanan Pelanggan di Back Office dari laporan klinik (source
--   'backoffice', recorded_by = akun admin). "Hadir" = peserta datang dan pemeriksaan dimulai pada hari layanan;
--   "absent" = tidak hadir. "Belum dicatat" = tidak ada baris.
-- - Data transaksi immutable (ADR-004): tanpa UPDATE/DELETE. Koreksi = baris baru yang menggantikan baris berlaku
--   (previous_id menunjuk baris berlaku). UQ NULLS NOT DISTINCT (previous_id, pesanan, peserta) menjadikan riwayat
--   satu rantai lurus: satu baris pertama per peserta per pesanan dan satu pengganti per baris, sehingga dua pencatat
--   bersamaan tidak dapat sama-sama menggantikan baris yang sama (yang kalah mendapat 23505 dan dicoba ulang).
--   Status berlaku = baris tanpa pengganti.
-- - Rujukan peserta: (corporate_order_id, corporate_participant_id, corporate_client_id) ke snapshot peserta pesanan
--   (uq_co_participant_order_participant_client, US-1908), jadi kehadiran tidak pernah dapat menunjuk peserta pesanan
--   atau perusahaan lain. `participant_ref` yang dikirim ke rekanan (US-1917) adalah ID baris snapshot; aplikasi
--   menerjemahkannya ke pasangan ini.
-- - Penjaga (tg_co_attendance_guard): pesanan berstatus Terjadwal atau Selesai (US-1912 AC1), jadwal sudah ada dan hari
--   layanan (tanggal jadwal di zona jadwal) sudah tiba menurut jam database; catatan rekanan hanya oleh rekanan
--   pelaksana pesanan (ADR-014 butir 3, US-1917 AC3). Aplikasi memeriksa hal yang sama lebih dulu dengan kode respons
--   sendiri; ini lapis kedua.
-- - Tanpa data kesehatan: hanya status kehadiran (US-1912 AC2). Klasifikasi kehadiran menunggu L-18.
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada tabel induk.
--
-- Modul kritis T1 (file migrasi ADR-008; isolasi tenant ADR-028; gateway ADR-014): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217700000) THEN
    RAISE EXCEPTION 'migration order: version 20261217700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_order_attendance (T).
CREATE TABLE app.corporate_order_attendance (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  corporate_order_id       uuid        NOT NULL,
  corporate_participant_id uuid        NOT NULL,
  corporate_client_id      uuid        NOT NULL,
  status                   text        NOT NULL,
  source                   text        NOT NULL,
  recorded_by              uuid        NULL,
  partner_id               uuid        NULL,
  previous_id              uuid        NULL,
  correlation_id           uuid        NOT NULL,
  CONSTRAINT pk_corporate_order_attendance PRIMARY KEY (id),
  CONSTRAINT fk_co_attendance_recorded_by FOREIGN KEY (recorded_by) REFERENCES app.account (id),
  CONSTRAINT fk_co_attendance_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  -- Peserta beku pesanan yang sama dengan tenant yang sama (ADR-028 butir 1).
  CONSTRAINT fk_co_attendance_order_participant_client
    FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id)
    REFERENCES app.corporate_order_participant (corporate_order_id, corporate_participant_id, corporate_client_id),
  -- Sasaran FK pengganti: baris yang digantikan selalu milik peserta dan pesanan yang sama.
  CONSTRAINT uq_co_attendance_id_order_participant UNIQUE (id, corporate_order_id, corporate_participant_id),
  CONSTRAINT fk_co_attendance_previous
    FOREIGN KEY (previous_id, corporate_order_id, corporate_participant_id)
    REFERENCES app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id),
  -- Riwayat satu rantai lurus: satu baris pertama per peserta per pesanan, satu pengganti per baris.
  CONSTRAINT uq_co_attendance_previous
    UNIQUE NULLS NOT DISTINCT (previous_id, corporate_order_id, corporate_participant_id),
  CONSTRAINT ck_co_attendance_not_self CHECK (previous_id IS NULL OR previous_id <> id),
  CONSTRAINT ck_co_attendance_status CHECK (status IN ('attended', 'absent')),
  -- Pelaku: rekanan pelaksana lewat integrasi, atau akun admin Ruang Sehat lewat Back Office.
  CONSTRAINT ck_co_attendance_source CHECK (
    (source = 'partner' AND partner_id IS NOT NULL AND recorded_by IS NULL)
    OR (source = 'backoffice' AND recorded_by IS NOT NULL AND partner_id IS NULL))
);
-- Status berlaku per peserta (rekap HR, Back Office): baris pesanan, lalu baris tanpa pengganti lewat uq_co_attendance_previous.
CREATE INDEX ix_co_attendance_order_participant
  ON app.corporate_order_attendance (corporate_order_id, corporate_participant_id);
COMMENT ON TABLE app.corporate_order_attendance IS 'class:T module:korporat alias:co_attendance';

REVOKE ALL ON app.corporate_order_attendance FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_attendance TO rs_app;

CREATE TRIGGER tg_corporate_order_attendance_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_attendance
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_order_attendance_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_attendance
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. Penjaga: status pesanan, hari layanan, dan rekanan pelaksana.
CREATE FUNCTION app.fn_co_attendance_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_partner_id uuid;
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_state s
        WHERE s.corporate_order_id = NEW.corporate_order_id
          AND s.corporate_client_id = NEW.corporate_client_id
          AND s.status IN ('scheduled', 'completed')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_attendance_order_status',
      MESSAGE = 'ck_co_attendance_order_status: attendance requires the order to be scheduled or completed';
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_schedule sc
        WHERE sc.corporate_order_id = NEW.corporate_order_id
          AND sc.corporate_client_id = NEW.corporate_client_id
          AND (now() AT TIME ZONE sc.time_zone)::date >= (sc.starts_at AT TIME ZONE sc.time_zone)::date) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_attendance_service_day',
      MESSAGE = 'ck_co_attendance_service_day: attendance is recorded from the service day onwards';
  END IF;
  IF NEW.source = 'partner' THEN
    SELECT o.partner_id INTO v_partner_id FROM app.corporate_order o WHERE o.id = NEW.corporate_order_id;
    IF v_partner_id IS DISTINCT FROM NEW.partner_id THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_attendance_executing_partner',
        MESSAGE = 'ck_co_attendance_executing_partner: only the executing partner of the order records attendance';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_attendance_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_attendance_guard() IS
  'Kehadiran peserta pesanan korporat hanya untuk pesanan Terjadwal/Selesai sejak hari layanan, dan catatan rekanan hanya oleh rekanan pelaksana (US-1912, US-1917 AC3/AC4, KEPUTUSAN-1788)';
CREATE TRIGGER tg_co_attendance_guard
  BEFORE INSERT ON app.corporate_order_attendance
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_attendance_guard();
