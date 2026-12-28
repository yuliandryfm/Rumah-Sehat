-- Migrasi perbaikan US-1914 (TD-2760; KEPUTUSAN-1789, KEPUTUSAN-1791): penjaga ringkasan hasil peserta pesanan korporat
-- memakai jadwal BERLAKU, bukan jadwal awal. Modul korporat (submodul corporate/order).
--
-- Temuan: app.fn_co_result_summary_guard (migrasi 20261225200000) memeriksa hari layanan terhadap
-- app.corporate_order_schedule (jadwal awal). Jadwal berlaku = revisi terakhir di app.corporate_order_schedule_change,
-- atau jadwal awal bila belum ada perubahan (komentar migrasi 20261217800000, KEPUTUSAN-1791). Akibatnya:
-- - jadwal dimajukan: ringkasan ditolak database sampai tanggal jadwal awal, padahal pemeriksaan sudah berlangsung;
-- - jadwal dimundurkan: lapis database tidak menahan ringkasan yang dicatat sebelum hari layanan baru.
-- Perbaikan saudara untuk kehadiran: migrasi 20261227450000 (app.fn_co_attendance_guard), dengan pola yang sama.
--
-- Perubahan: CREATE OR REPLACE FUNCTION app.fn_co_result_summary_guard dengan jadwal berlaku (revisi terakhir per
-- pesanan dan perusahaan yang sama, dibaca lewat uq_co_schedule_change_corporate_order_id_revision; bila tidak ada,
-- jadwal awal). Pemeriksaan status pesanan tidak berubah; nama constraint galat tetap (ck_co_result_summary_order_status
-- -> 409 3292, ck_co_result_summary_service_day -> 409 3293). Gerbang aplikasi result_summary.rs memakai
-- attendance.rs order_gate/lock_order_gate, yang membaca jadwal berlaku yang sama (migrasi 20261227450000).
--
-- Kunci (§11.3): CREATE OR REPLACE FUNCTION tanpa DROP TRIGGER (KEPUTUSAN-158): trigger tg_co_result_summary_guard,
-- pemilik, SECURITY INVOKER, search_path, dan REVOKE PUBLIC tetap (REVOKE diulang di bawah, tanpa efek bila sudah
-- dicabut). Tanpa perubahan tabel, hak tabel, atau index.
--
-- Modul kritis T1 (file migrasi ADR-008; isolasi tenant ADR-028; enkripsi ADR-013 tidak tersentuh): review DBA. Maju
-- saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261228500000) THEN
    RAISE EXCEPTION 'migration order: version 20261228500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE OR REPLACE FUNCTION app.fn_co_result_summary_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_starts_at timestamptz;
  v_time_zone text;
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_state s
        WHERE s.corporate_order_id = NEW.corporate_order_id
          AND s.corporate_client_id = NEW.corporate_client_id
          AND s.status IN ('scheduled', 'completed')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_result_summary_order_status',
      MESSAGE = 'ck_co_result_summary_order_status: a summary requires the order to be scheduled or completed';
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
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_result_summary_service_day',
      MESSAGE = 'ck_co_result_summary_service_day: a summary is recorded from the service day onwards';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_result_summary_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_result_summary_guard() IS
  'Ringkasan hasil peserta pesanan korporat hanya untuk pesanan Terjadwal/Selesai sejak hari layanan jadwal berlaku (revisi terakhir, KEPUTUSAN-1791) (US-1914, KEPUTUSAN-1789)';
