-- Migrasi perbaikan US-1912 / US-1917 AC4 (KEPUTUSAN-1788, KEPUTUSAN-1791): penjaga kehadiran peserta pesanan korporat
-- memakai jadwal BERLAKU, bukan jadwal awal. Modul korporat (submodul corporate/order).
--
-- Temuan: app.fn_co_attendance_guard (migrasi 20261217700000) memeriksa hari layanan terhadap
-- app.corporate_order_schedule (jadwal awal). Sejak perubahan jadwal (migrasi 20261217800000, KEPUTUSAN-1791/1799)
-- jadwal berlaku = revisi terakhir di app.corporate_order_schedule_change, atau jadwal awal bila belum ada perubahan
-- (komentar migrasi 20261217800000, repo.rs/schedule.rs/patient_services.rs memakai aturan yang sama). Akibatnya:
-- - jadwal dimajukan: kehadiran ditolak database sampai tanggal jadwal awal, padahal pemeriksaan sudah berlangsung;
-- - jadwal dimundurkan: lapis database tidak menahan kehadiran yang dicatat sebelum hari layanan baru.
--
-- Perubahan: CREATE OR REPLACE FUNCTION app.fn_co_attendance_guard dengan jadwal berlaku (revisi terakhir per pesanan
-- dan perusahaan yang sama, dibaca lewat uq_co_schedule_change_corporate_order_id_revision; bila tidak ada, jadwal
-- awal). Pemeriksaan status pesanan dan rekanan pelaksana tidak berubah; nama constraint galat tetap
-- (ck_co_attendance_service_day, dipetakan aplikasi ke 409 3291). Aplikasi (attendance.rs order_gate/lock_order_gate)
-- diperbaiki bersamaan supaya kedua lapis memakai aturan yang sama.
--
-- Kunci (§11.3): CREATE OR REPLACE FUNCTION tanpa DROP TRIGGER (KEPUTUSAN-158): trigger tg_co_attendance_guard,
-- pemilik, SECURITY INVOKER, search_path, dan REVOKE PUBLIC tetap (REVOKE diulang di bawah, tanpa efek bila sudah
-- dicabut). Tanpa perubahan tabel, hak tabel, atau index.
--
-- Modul kritis T1 (file migrasi ADR-008; isolasi tenant ADR-028; gateway ADR-014): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261227450000) THEN
    RAISE EXCEPTION 'migration order: version 20261227450000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE OR REPLACE FUNCTION app.fn_co_attendance_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_partner_id uuid;
  v_starts_at  timestamptz;
  v_time_zone  text;
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_state s
        WHERE s.corporate_order_id = NEW.corporate_order_id
          AND s.corporate_client_id = NEW.corporate_client_id
          AND s.status IN ('scheduled', 'completed')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_attendance_order_status',
      MESSAGE = 'ck_co_attendance_order_status: attendance requires the order to be scheduled or completed';
  END IF;
  -- Jadwal berlaku (KEPUTUSAN-1791): revisi terakhir, atau jadwal awal bila belum pernah diubah.
  SELECT c.starts_at, c.time_zone INTO v_starts_at, v_time_zone
    FROM app.corporate_order_schedule_change c
   WHERE c.corporate_order_id = NEW.corporate_order_id
     AND c.corporate_client_id = NEW.corporate_client_id
   ORDER BY c.revision DESC
   LIMIT 1;
  IF NOT FOUND THEN
    SELECT sc.starts_at, sc.time_zone INTO v_starts_at, v_time_zone
      FROM app.corporate_order_schedule sc
     WHERE sc.corporate_order_id = NEW.corporate_order_id
       AND sc.corporate_client_id = NEW.corporate_client_id;
  END IF;
  IF v_starts_at IS NULL
     OR (now() AT TIME ZONE v_time_zone)::date < (v_starts_at AT TIME ZONE v_time_zone)::date THEN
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
  'Kehadiran peserta pesanan korporat hanya untuk pesanan Terjadwal/Selesai sejak hari layanan jadwal berlaku (revisi terakhir, KEPUTUSAN-1791), dan catatan rekanan hanya oleh rekanan pelaksana (US-1912, US-1917 AC3/AC4, KEPUTUSAN-1788)';
