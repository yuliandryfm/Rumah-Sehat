-- Migrasi perbaikan TD-2817 (review DBA k29; KEPUTUSAN-1791, KEPUTUSAN-1788, KEPUTUSAN-1789): SATU fungsi SQL bersama
-- untuk jadwal BERLAKU pesanan korporat. Modul korporat (submodul corporate/order).
--
-- Temuan: aturan "jadwal berlaku = revisi terakhir app.corporate_order_schedule_change, atau jadwal awal
-- app.corporate_order_schedule bila belum pernah diubah" (komentar migrasi 20261217800000) disalin di empat tempat:
-- app.fn_co_schedule_change_guard (migrasi 20261217800000), app.fn_co_attendance_guard (20261227450000),
-- app.fn_co_result_summary_guard (20261228500000), dan gerbang aplikasi order_gate/lock_order_gate
-- (apps/rs-backend/src/modules/corporate/order/attendance.rs). Salinan yang menyimpang di salah satu tempat membuat
-- lapis aplikasi dan lapis database memakai jadwal yang berbeda (pola TD-2760).
--
-- Perubahan:
-- 1. Fungsi baru app.fn_co_effective_schedule(p_corporate_order_id, p_corporate_client_id): nol atau satu baris
--    (revision, starts_at, time_zone). revision = nomor revisi terakhir (>= 1, ck_co_schedule_change_revision), atau 0
--    untuk jadwal awal. Tanpa baris = pesanan tanpa jadwal awal dan tanpa revisi (pemanggil menolak). Kedua tabel
--    dibaca dengan pesanan DAN perusahaan yang sama (tenant, ADR-028), lewat uq_co_schedule_change_corporate_order_id_revision
--    (mundur satu baris) dan uq_co_schedule_corporate_order_id. LANGUAGE sql, STABLE (hanya membaca; snapshot pernyataan
--    pemanggil), SECURITY INVOKER (hak pemanggil: rs_app sudah punya SELECT atas kedua tabel), search_path tetap
--    pg_catalog, pg_temp (CR-020), REVOKE PUBLIC; EXECUTE hanya rs_app (pemanggil: penjaga trigger yang berjalan
--    sebagai role runtime, dan kueri gerbang aplikasi). Pola hak fungsi untuk role aplikasi sama dengan
--    util.fn_current_fasyankes_id (§5.2, GRANT EXECUTE ke rme_app).
-- 2. CREATE OR REPLACE FUNCTION ketiga penjaga: membaca jadwal berlaku lewat fungsi itu. Perilaku dipertahankan persis:
--    - fn_co_attendance_guard / fn_co_result_summary_guard: tanpa baris -> v_starts_at NULL -> ditolak
--      ck_co_attendance_service_day / ck_co_result_summary_service_day (sama dengan sebelumnya). Pemeriksaan status
--      pesanan dan rekanan pelaksana, urutan pemeriksaan, nama constraint, dan pesan galat tidak berubah.
--    - fn_co_schedule_change_guard: kunci FOR UPDATE proyeksi pesanan, status Terjadwal, dan invoice Lunas tetap lebih
--      dulu; lalu revisi dan jadwal berlaku dari fungsi (tanpa baris -> revisi 0 dan jadwal NULL -> ditolak
--      ck_co_schedule_change_sequence, sama dengan sebelumnya). Satu-satunya beda teks: pembacaan revisi kini juga
--      menyaring corporate_client_id. Setara: setiap baris perubahan jadwal terikat FK komposit
--      fk_co_schedule_change_order_client ke (pesanan, perusahaan pesanan), dan NEW.corporate_client_id yang bukan
--      perusahaan pesanan sudah ditolak lebih dulu oleh pemeriksaan status (ck_co_schedule_change_order_scheduled).
--    Snapshot: setiap pernyataan plpgsql di penjaga (fungsi VOLATILE) mengambil snapshot baru pada READ COMMITTED;
--    fungsi STABLE yang dipanggil di pernyataan itu memakai snapshot pernyataan tersebut, jadi yang terlihat sama dengan
--    SELECT langsung sebelumnya (termasuk sesudah FOR UPDATE di penjaga perubahan jadwal).
--
-- Kunci (§11.3): CREATE FUNCTION baru dan CREATE OR REPLACE FUNCTION tanpa DROP TRIGGER (KEPUTUSAN-158): trigger,
-- pemilik, SECURITY INVOKER, search_path, dan REVOKE PUBLIC ketiga penjaga tetap (REVOKE diulang, tanpa efek bila sudah
-- dicabut). Tanpa perubahan tabel, hak tabel, atau index.
--
-- Modul kritis T1 (file migrasi ADR-008; isolasi tenant ADR-028; gateway ADR-014; penagihan ADR-015/ADR-036 untuk
-- penjaga perubahan jadwal): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229300000) THEN
    RAISE EXCEPTION 'migration order: version 20261229300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Jadwal berlaku (KEPUTUSAN-1791): revisi terakhir, atau jadwal awal (revisi 0) bila belum pernah diubah.
CREATE FUNCTION app.fn_co_effective_schedule(p_corporate_order_id uuid, p_corporate_client_id uuid)
RETURNS TABLE (revision integer, starts_at timestamptz, time_zone text)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, pg_temp
AS $$
  SELECT e.revision, e.starts_at, e.time_zone
    FROM ((SELECT c.revision, c.starts_at, c.time_zone
             FROM app.corporate_order_schedule_change c
            WHERE c.corporate_order_id = p_corporate_order_id
              AND c.corporate_client_id = p_corporate_client_id
            ORDER BY c.revision DESC
            LIMIT 1)
          UNION ALL
          (SELECT 0, sc.starts_at, sc.time_zone
             FROM app.corporate_order_schedule sc
            WHERE sc.corporate_order_id = p_corporate_order_id
              AND sc.corporate_client_id = p_corporate_client_id)) e
   ORDER BY e.revision DESC
   LIMIT 1
$$;
REVOKE ALL ON FUNCTION app.fn_co_effective_schedule(uuid, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION app.fn_co_effective_schedule(uuid, uuid) TO rs_app;
COMMENT ON FUNCTION app.fn_co_effective_schedule(uuid, uuid) IS
  'Jadwal berlaku pesanan korporat: revisi terakhir corporate_order_schedule_change, atau jadwal awal corporate_order_schedule (revisi 0); tanpa baris bila keduanya tidak ada (KEPUTUSAN-1791, TD-2817)';

-- 2. Penjaga kehadiran (migrasi 20261227450000), kini lewat fungsi bersama.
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
  -- Jadwal berlaku (KEPUTUSAN-1791, TD-2817): tanpa baris = tanpa jadwal, ditolak di bawah.
  SELECT e.starts_at, e.time_zone INTO v_starts_at, v_time_zone
    FROM app.fn_co_effective_schedule(NEW.corporate_order_id, NEW.corporate_client_id) e;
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

-- 3. Penjaga ringkasan hasil (migrasi 20261228500000), kini lewat fungsi bersama.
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
  -- Jadwal berlaku (KEPUTUSAN-1791, TD-2817): tanpa baris = tanpa jadwal, ditolak di bawah.
  SELECT e.starts_at, e.time_zone INTO v_starts_at, v_time_zone
    FROM app.fn_co_effective_schedule(NEW.corporate_order_id, NEW.corporate_client_id) e;
  IF v_starts_at IS NULL
     OR (now() AT TIME ZONE v_time_zone)::date < (v_starts_at AT TIME ZONE v_time_zone)::date THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_result_summary_service_day',
      MESSAGE = 'ck_co_result_summary_service_day: a summary is recorded from the service day onwards';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_result_summary_guard() FROM PUBLIC;

-- 4. Penjaga perubahan jadwal (migrasi 20261217800000), kini lewat fungsi bersama.
CREATE OR REPLACE FUNCTION app.fn_co_schedule_change_guard()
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
  -- Jadwal berlaku (KEPUTUSAN-1791, TD-2817): revisi 0 = jadwal awal; tanpa baris = revisi 0 tanpa jadwal (ditolak).
  SELECT e.revision, e.starts_at INTO v_revision, v_current
    FROM app.fn_co_effective_schedule(NEW.corporate_order_id, NEW.corporate_client_id) e;
  v_revision := COALESCE(v_revision, 0);
  IF NEW.revision IS DISTINCT FROM v_revision + 1 OR NEW.previous_starts_at IS DISTINCT FROM v_current THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_schedule_change_sequence',
      MESSAGE = 'ck_co_schedule_change_sequence: a schedule change must follow the current schedule revision';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_schedule_change_guard() FROM PUBLIC;
