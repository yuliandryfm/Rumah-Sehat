-- db/migrations/app/20261202100000_payment_journal_server_time.sql
-- US-803 irisan 2 (CR-047 gelombang 1): created_at jurnal = jam server saat INSERT untuk semua role (KEPUTUSAN-708,
-- disetujui user lewat KEPUTUSAN-786; review keamanan US-803 T-01). Waktu pencatatan menjadi bukti urutan yang tidak
-- dapat diisi pemanggil, sehingga catatan uang tidak dapat disisipkan seolah-olah dicatat di periode lalu.
-- occurred_at (waktu kejadian uang) tidak disentuh.
--
-- Modul kritis T1 (jurnal; file migrasi skema): review DBA + keamanan. Expand murni (§11.3): satu fungsi dan dua
-- trigger baru; tidak ada perubahan data, kolom, hak, atau trigger lain. Pola sama dengan
-- app.fn_consent_record_server_time dan app.fn_payment_gateway_notification_server_time; satu fungsi untuk kedua
-- tabel karena keduanya kelas T dengan kolom created_at yang sama. Dua nama trigger ini satu-satunya tambahan daftar
-- trigger yang diizinkan db/test/tabel-app-a19.sql (KEPUTUSAN-786). Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261202100000) THEN
    RAISE EXCEPTION 'migration order: version 20261202100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE FUNCTION app.fn_journal_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_journal_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_journal_server_time() IS
  'Waktu pencatatan jurnal selalu jam server saat INSERT (KEPUTUSAN-708, KEPUTUSAN-786)';

CREATE TRIGGER tg_journal_entry_server_time
  BEFORE INSERT ON app.journal_entry
  FOR EACH ROW EXECUTE FUNCTION app.fn_journal_server_time();
CREATE TRIGGER tg_journal_line_server_time
  BEFORE INSERT ON app.journal_line
  FOR EACH ROW EXECUTE FUNCTION app.fn_journal_server_time();
