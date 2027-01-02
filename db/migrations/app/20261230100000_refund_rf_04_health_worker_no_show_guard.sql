-- db/migrations/app/20261230100000_refund_rf_04_health_worker_no_show_guard.sql
-- US-307 AC1/AC3 (RF-04 otomatis saat tenaga kesehatan tidak hadir di sesi konsultasi; PRD §3.5, §3.6; ADR-038 butir 9):
-- penjaga refund `app.fn_refund_guard()` (migrasi 20261225100000) diperluas supaya RF-04 hanya dapat dibuat untuk pesanan
-- konsultasi yang berstatus "Tenaga kesehatan tidak hadir" dengan kelompok penanggung "Penyebab rekanan" (AB-34), pola
-- yang sama dengan RF-01 ("Dibatalkan pasien"). Lapis kedua di bawah aplikasi (`payment::api::
-- create_health_worker_no_show_refund_in_tx` dipanggil di transaksi transisi status yang sama).
--
-- Ketentuan:
-- - Hanya CREATE OR REPLACE FUNCTION: tanpa perubahan tabel dan tanpa DROP TRIGGER (KEPUTUSAN-158); trigger
--   `tg_refund_guard`, pemilik, SECURITY INVOKER, `search_path`, dan REVOKE PUBLIC tetap. Isi aturan lama disalin persis
--   (nominal <= dana diterima, hasil penerimaan per kasus, RF-01 atas pesanan "Dibatalkan pasien" paling banyak harga
--   layanan terkunci); aturan RF-04 ditambahkan sesudahnya.
-- - Nominal RF-04 = seluruh pembayaran (PRD §3.5 "Seluruh pembayaran"), sudah dibatasi aturan lama "tidak melebihi dana
--   yang diterima"; tanpa batas harga layanan (biaya transaksi ikut dikembalikan).
-- - Status pesanan dibaca dari proyeksi `order_state` yang sudah dikunci pemanggil (`FOR UPDATE`) di transaksi yang
--   sama, sehingga refund dan transisi status tidak dapat terpisah.
-- - Kunci (§11.3): CREATE OR REPLACE FUNCTION tidak mengunci tabel. Kode versi sebelumnya tidak pernah membuat RF-04,
--   sehingga perilakunya tidak berubah.
--
-- Modul kritis T1 (pembayaran dan refund ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: PRD §3.5 (RF-04, AB-34, AB-36), §3.6 (konsultasi online), US-307; DD A14.1; ADR-038 butir 9.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261230100000) THEN
    RAISE EXCEPTION 'migration order: version 20261230100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE OR REPLACE FUNCTION app.fn_refund_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_outcome  text;
  v_received bigint;
  v_status   text;
  v_kind     text;
  v_service  bigint;
BEGIN
  SELECT r.outcome, r.amount_received_idr INTO v_outcome, v_received
    FROM app.payment_receipt r WHERE r.id = NEW.payment_receipt_id;
  IF v_outcome IS NULL OR NEW.amount_idr > v_received THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_within_received',
      MESSAGE = 'ck_refund_within_received: a refund cannot exceed the funds received';
  END IF;
  IF (NEW.refund_case = 'rf_12' AND v_outcome <> 'duplicate')
     OR (NEW.refund_case = 'rf_13' AND v_outcome <> 'late_unavailable')
     OR (NEW.refund_case = 'rf_14' AND v_outcome <> 'amount_mismatch')
     OR (NEW.refund_case NOT IN ('rf_12','rf_13','rf_14') AND v_outcome <> 'captured') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_receipt_outcome',
      MESSAGE = 'ck_refund_receipt_outcome: the refund case does not match the receipt outcome';
  END IF;
  IF NEW.refund_case = 'rf_01' THEN
    SELECT s.status INTO v_status FROM app.order_state s WHERE s.patient_order_id = NEW.patient_order_id;
    IF v_status IS DISTINCT FROM 'cancelled_by_patient' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_rf_01_order_cancelled',
        MESSAGE = 'ck_refund_rf_01_order_cancelled: RF-01 requires an order cancelled by the patient';
    END IF;
    SELECT l.service_price_total_idr INTO v_service
      FROM app.payment_attempt a JOIN app.order_price_lock l ON l.id = a.order_price_lock_id
     WHERE a.id = NEW.payment_attempt_id;
    IF v_service IS NULL OR NEW.amount_idr > v_service THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_rf_01_service_price',
        MESSAGE = 'ck_refund_rf_01_service_price: RF-01 refunds at most the locked service price without transaction fee';
    END IF;
  END IF;
  IF NEW.refund_case = 'rf_04' THEN
    SELECT s.status, o.order_kind INTO v_status, v_kind
      FROM app.order_state s JOIN app.patient_order o ON o.id = s.patient_order_id
     WHERE s.patient_order_id = NEW.patient_order_id;
    IF v_kind IS DISTINCT FROM 'consultation' OR v_status IS DISTINCT FROM 'health_worker_no_show' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_rf_04_health_worker_no_show',
        MESSAGE = 'ck_refund_rf_04_health_worker_no_show: RF-04 requires a consultation order whose health worker did not attend';
    END IF;
    IF NEW.liability_group <> 'partner_cause' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_rf_04_partner_cause',
        MESSAGE = 'ck_refund_rf_04_partner_cause: RF-04 is borne by the partner (liability group partner_cause)';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_refund_guard() IS
  'Refund hanya atas dana yang sah dikembalikan: nominal, hasil penerimaan per kasus, RF-01 atas pesanan dibatalkan pasien, RF-04 atas konsultasi tenaga kesehatan tidak hadir dengan penyebab rekanan (US-806, US-307, AB-34)';
