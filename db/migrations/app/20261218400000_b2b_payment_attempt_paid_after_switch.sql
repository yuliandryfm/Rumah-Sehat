-- db/migrations/app/20261218400000_b2b_payment_attempt_paid_after_switch.sql
-- Dana untuk instruksi yang diganti HR tetap melunasi invoice yang belum dibayar ([USER] owner via Telegram 2026-12-18
-- 12:14 UTC, jawaban B atas TD-756(d); dicatat orkestrator sebagai KEPUTUSAN-1816). Menggantikan butir "`cancelled`
-- final" migrasi 20261218300000_b2b_payment_attempt_method_switch.sql; pola pasien `cancelled -> succeeded` dan
-- penutupan percobaan lain `order_paid` (20261217900000_patient_payment_attempt.sql, patient_payment_sink.rs).
--
-- Ketentuan:
-- - Transisi baru: cancelled -> captured, hanya bila pembatalan itu karena ganti metode (event terakhir beralasan
--   `method_switched`). Dana bernominal persis untuk invoice Terbit dengan pesanan Menunggu pembayaran melunasi lewat
--   jalur tangkapan yang sama dengan percobaan aktif (gateway_payment_sink.rs; tangkapan tetap dijaga
--   fn_b2b_pay_capture_guard dan satu tangkapan per invoice uq_b2b_pay_capture_invoice).
-- - Saat satu percobaan tertangkap, percobaan aktif lain invoice yang sama (instruksi pengganti) ditutup `cancelled` oleh
--   sistem dengan alasan `invoice_paid` di transaksi pelunasan yang sama. Percobaan `cancelled`/`invoice_paid` tidak
--   pernah dapat tertangkap (invoice sudah punya tangkapan); dananya dicatat `duplicate_after_capture` untuk Keuangan.
-- - ck_b2b_pay_attempt_status_event_cancelled: (corporate_admin, method_switched) atau (system, invoice_paid).
-- - ck_b2b_pay_attempt_status_event_from_status_value diperluas dengan `cancelled` (asal transisi ke captured).
-- - Isi app.fn_b2b_pay_attempt_status_chain() diganti lewat CREATE OR REPLACE tanpa DROP TRIGGER (KEPUTUSAN-158).
-- - Baris lama lolos CHECK baru (perluasan saja). Tidak mengubah data, kolom, indeks, atau hak.
-- - Kunci (§11.3): ALTER TABLE b2b_payment_attempt_status_event mengambil ACCESS EXCLUSIVE dan memindai tabel untuk
--   validasi CHECK di bawah lock_timeout 5 detik (tabel kecil).
--
-- Modul kritis T1 (pembayaran ADR-015/ADR-036, file migrasi ADR-008): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261218400000) THEN
    RAISE EXCEPTION 'migration order: version 20261218400000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Riwayat status percobaan: asal `cancelled` dan pelaku/alasan pembatalan.
ALTER TABLE app.b2b_payment_attempt_status_event
  DROP CONSTRAINT ck_b2b_pay_attempt_status_event_from_status_value,
  ADD CONSTRAINT ck_b2b_pay_attempt_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('created','instruction_issued','expired','cancelled')),
  DROP CONSTRAINT ck_b2b_pay_attempt_status_event_cancelled,
  ADD CONSTRAINT ck_b2b_pay_attempt_status_event_cancelled CHECK (
    to_status <> 'cancelled'
    OR (actor_type = 'corporate_admin' AND reason_code = 'method_switched')
    OR (actor_type = 'system' AND reason_code = 'invoice_paid'));

-- 2. Tabel transisi (sama dengan AttemptRules di gateway_payment_domain.rs; syarat alasan `method_switched` untuk
--    cancelled -> captured hanya di lapis ini, penerima kanal tidak pernah sampai ke sana karena invoice sudah tertangkap).
CREATE OR REPLACE FUNCTION app.fn_b2b_pay_attempt_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
  v_prev_reason text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.b2b_payment_attempt_status_event e
              WHERE e.b2b_payment_attempt_id = NEW.b2b_payment_attempt_id AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status, e.reason_code INTO v_max_version, v_prev_status, v_prev_reason
    FROM app.b2b_payment_attempt_status_event e
   WHERE e.b2b_payment_attempt_id = NEW.b2b_payment_attempt_id
   ORDER BY e.version DESC LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR (NEW.from_status, NEW.to_status) NOT IN (
                   ('created','instruction_issued'), ('created','failed'), ('created','expired'),
                   ('created','captured'), ('created','cancelled'), ('instruction_issued','captured'),
                   ('instruction_issued','expired'), ('instruction_issued','failed'),
                   ('instruction_issued','cancelled'), ('expired','captured'), ('cancelled','captured'))
              OR (NEW.from_status = 'cancelled' AND v_prev_reason IS DISTINCT FROM 'method_switched'))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_status_event_version_chain',
      MESSAGE = 'ck_b2b_pay_attempt_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_pay_attempt_status_chain() FROM PUBLIC;
