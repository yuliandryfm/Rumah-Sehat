-- db/migrations/app/20261218300000_b2b_payment_attempt_method_switch.sql
-- Ganti metode pembayaran invoice korporat selama belum dibayar ([USER] owner via Telegram 2026-12-18: "selama belum
-- dibayar bisa melakukan ubah metode pembayaran"; menggantikan larangan US-1921 AC6; pola US-802 AC4 pasien,
-- 20261217900000_patient_payment_attempt.sql). Perluasan (expand §11.3) status percobaan korporat dengan `cancelled`:
-- percobaan aktif (created, instruction_issued) yang belum lewat masa berlaku ditutup `cancelled` alasan `method_switched`
-- oleh HR di transaksi yang sama dengan pembuatan percobaan baru.
--
-- Ketentuan:
-- - Transisi baru: created -> cancelled, instruction_issued -> cancelled. `cancelled` final: tidak ada transisi keluar,
--   termasuk ke captured. Dana yang tetap dibayarkan ke instruksi lama (DOKU Checkout tidak mendukung pembatalan
--   instruksi lewat API, `doku_checkout.rs` cancel_payment = Unsupported) dicatat sebagai penerimaan
--   `after_cancellation` untuk antrean Keuangan tanpa mengubah status invoice dan pesanan (US-1922 AC4, US-1925), sama
--   dengan dana untuk percobaan `failed`.
-- - `cancelled` hanya oleh HR (actor_type corporate_admin) dengan reason_code `method_switched`
--   (ck_b2b_pay_attempt_status_event_cancelled).
-- - Rekonsiliasi harian ikut memeriksa percobaan `cancelled` yang masa berlakunya belum lama berakhir (dana tanpa
--   notifikasi ke instruksi lama tetap ditemukan): CHECK attempt_status item rekonsiliasi diperluas.
-- - Isi app.fn_b2b_pay_attempt_status_chain() diganti lewat CREATE OR REPLACE tanpa DROP TRIGGER (KEPUTUSAN-158).
-- - Baris lama tidak memakai status baru sehingga lolos CHECK baru. Tidak mengubah data, kolom, indeks, atau hak.
-- - Kunci (§11.3): ALTER TABLE b2b_payment_attempt_status_event, b2b_payment_attempt_state, dan
--   b2b_payment_reconciliation_item mengambil ACCESS EXCLUSIVE dan memindai tabel untuk validasi CHECK di bawah
--   lock_timeout 5 detik (tabel kecil).
--
-- Modul kritis T1 (pembayaran ADR-015/ADR-036, file migrasi ADR-008): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261218300000) THEN
    RAISE EXCEPTION 'migration order: version 20261218300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Riwayat status percobaan: nilai `cancelled` dan syarat pelaku/alasannya.
ALTER TABLE app.b2b_payment_attempt_status_event
  DROP CONSTRAINT ck_b2b_pay_attempt_status_event_to_status,
  ADD CONSTRAINT ck_b2b_pay_attempt_status_event_to_status CHECK (to_status IN
    ('created','instruction_issued','captured','expired','failed','cancelled')),
  ADD CONSTRAINT ck_b2b_pay_attempt_status_event_cancelled CHECK (
    to_status <> 'cancelled' OR (actor_type = 'corporate_admin' AND reason_code = 'method_switched'));

-- 2. Tabel transisi (sama dengan AttemptRules di gateway_payment_domain.rs).
CREATE OR REPLACE FUNCTION app.fn_b2b_pay_attempt_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.b2b_payment_attempt_status_event e
              WHERE e.b2b_payment_attempt_id = NEW.b2b_payment_attempt_id AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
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
                   ('instruction_issued','cancelled'), ('expired','captured')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_status_event_version_chain',
      MESSAGE = 'ck_b2b_pay_attempt_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_pay_attempt_status_chain() FROM PUBLIC;

-- 3. Proyeksi status percobaan.
ALTER TABLE app.b2b_payment_attempt_state
  DROP CONSTRAINT ck_b2b_pay_attempt_state_status,
  ADD CONSTRAINT ck_b2b_pay_attempt_state_status CHECK (status IN
    ('created','instruction_issued','captured','expired','failed','cancelled'));

-- 4. Item rekonsiliasi: status percobaan saat diperiksa.
ALTER TABLE app.b2b_payment_reconciliation_item
  DROP CONSTRAINT ck_b2b_pay_recon_item_attempt_status,
  ADD CONSTRAINT ck_b2b_pay_recon_item_attempt_status CHECK (attempt_status IN
    ('created','instruction_issued','failed','expired','captured','cancelled'));
