-- Migrasi TD-2781 butir (c) lanjutan (KEPUTUSAN-4032 atas jadwal yang diundur sesudah sebagian
-- peserta hadir; KEPUTUSAN-4006, KEPUTUSAN-1791, KEPUTUSAN-1788, KEPUTUSAN-2813). Modul korporat (submodul
-- corporate/order).
--
-- Keputusan: jadwal pelaksanaan korporat tetap boleh diubah sesudah sebagian peserta tercatat Hadir (KEPUTUSAN-4006).
-- Sesudah jadwal diundur, peserta yang SUDAH tercatat Hadir langsung diproses tanpa menunggu tanggal jadwal baru:
-- kehadirannya boleh dikoreksi dan ringkasan hasilnya boleh dicatat. Peserta yang belum punya kehadiran, atau yang
-- kehadiran berlakunya Tidak hadir, tetap menunggu hari pelaksanaan jadwal berlaku.
--
-- "Sudah tercatat Hadir" = baris kehadiran BERLAKU (tanpa pengganti) berstatus `attended` untuk peserta yang sama di
-- pesanan yang sama dan perusahaan yang sama (tenant, ADR-028). Baris Hadir yang sudah digantikan tidak dihitung.
--
-- Perubahan (CREATE OR REPLACE FUNCTION tanpa DROP TRIGGER, KEPUTUSAN-158; isi disalin utuh dari migrasi
-- 20261229300000, hanya syarat hari layanan yang berubah; trigger, pemilik, SECURITY INVOKER, search_path, REVOKE
-- PUBLIC, urutan pemeriksaan, nama constraint, dan pesan galat tetap):
-- 1. app.fn_co_attendance_guard: sebelum hari layanan jadwal berlaku, baris BARU diterima hanya bila ia pengganti
--    (`previous_id`) baris berstatus `attended` milik pesanan, peserta, dan perusahaan yang sama. Pengganti baris yang
--    sudah digantikan tetap ditolak uq_co_attendance_previous (23505), jadi yang dapat dikoreksi hanya baris berlaku.
--    Baris pertama (tanpa `previous_id`) dan pengganti baris `absent` tetap ditolak ck_co_attendance_service_day.
-- 2. app.fn_co_result_summary_guard: sebelum hari layanan jadwal berlaku, ringkasan diterima hanya bila peserta punya
--    kehadiran berlaku `attended` di pesanan dan perusahaan yang sama; selain itu tetap ck_co_result_summary_service_day.
-- Pesanan tanpa jadwal (fn_co_effective_schedule tanpa baris, TD-2816) tetap ditolak tanpa pengecualian
-- (gagal-tertutup). Pemeriksaan status pesanan dan rekanan pelaksana tidak berubah.
--
-- Snapshot: pernyataan plpgsql di penjaga (fungsi VOLATILE) mengambil snapshot baru pada READ COMMITTED; gerbang
-- aplikasi (attendance.rs lock_order_gate) mengunci proyeksi pesanan lebih dulu, jadi pencatat kehadiran, pencatat
-- ringkasan, dan perubahan jadwal berurutan (KEPUTUSAN-3940 tetap: tanpa FOR UPDATE tambahan di penjaga).
-- Pembacaan kehadiran memakai ix_co_attendance_order_participant (pesanan, peserta), uq_co_attendance_previous
-- (pengganti), dan pk_corporate_order_attendance; rs_app sudah punya SELECT atas corporate_order_attendance.
--
-- Kunci (§11.3): CREATE OR REPLACE FUNCTION saja; tanpa perubahan tabel, hak tabel, atau index.
--
-- Modul kritis T1 (file migrasi ADR-008; isolasi tenant ADR-028; gateway ADR-014): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261231500000) THEN
    RAISE EXCEPTION 'migration order: version 20261231500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Penjaga kehadiran (migrasi 20261229300000): pengecualian koreksi baris berlaku Hadir sebelum hari layanan.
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
  -- Jadwal berlaku (KEPUTUSAN-1791, TD-2817): tanpa baris = tanpa jadwal, ditolak di bawah. Sebelum hari layanan hanya
  -- koreksi baris berlaku Hadir peserta ini (jadwal diundur sesudah peserta hadir, KEPUTUSAN-4032).
  SELECT e.starts_at, e.time_zone INTO v_starts_at, v_time_zone
    FROM app.fn_co_effective_schedule(NEW.corporate_order_id, NEW.corporate_client_id) e;
  IF v_starts_at IS NULL
     OR ((now() AT TIME ZONE v_time_zone)::date < (v_starts_at AT TIME ZONE v_time_zone)::date
         AND NOT EXISTS (
               SELECT 1 FROM app.corporate_order_attendance p
                WHERE p.id = NEW.previous_id
                  AND p.corporate_order_id = NEW.corporate_order_id
                  AND p.corporate_participant_id = NEW.corporate_participant_id
                  AND p.corporate_client_id = NEW.corporate_client_id
                  AND p.status = 'attended')) THEN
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

-- 2. Penjaga ringkasan hasil (migrasi 20261229300000): pengecualian peserta yang kehadiran berlakunya Hadir.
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
  -- Jadwal berlaku (KEPUTUSAN-1791, TD-2817): tanpa baris = tanpa jadwal, ditolak di bawah. Sebelum hari layanan hanya
  -- peserta yang kehadiran berlakunya Hadir (jadwal diundur sesudah peserta hadir, KEPUTUSAN-4032).
  SELECT e.starts_at, e.time_zone INTO v_starts_at, v_time_zone
    FROM app.fn_co_effective_schedule(NEW.corporate_order_id, NEW.corporate_client_id) e;
  IF v_starts_at IS NULL
     OR ((now() AT TIME ZONE v_time_zone)::date < (v_starts_at AT TIME ZONE v_time_zone)::date
         AND NOT EXISTS (
               SELECT 1 FROM app.corporate_order_attendance a
                WHERE a.corporate_order_id = NEW.corporate_order_id
                  AND a.corporate_participant_id = NEW.corporate_participant_id
                  AND a.corporate_client_id = NEW.corporate_client_id
                  AND a.status = 'attended'
                  AND NOT EXISTS (
                        SELECT 1 FROM app.corporate_order_attendance n
                         WHERE n.previous_id = a.id
                           AND n.corporate_order_id = a.corporate_order_id
                           AND n.corporate_participant_id = a.corporate_participant_id))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_result_summary_service_day',
      MESSAGE = 'ck_co_result_summary_service_day: a summary is recorded from the service day onwards';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_result_summary_guard() FROM PUBLIC;
