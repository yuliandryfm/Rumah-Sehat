-- db/migrations/app/20270102420000_refund_unconfirmed_receipt_guard.sql
-- US-806 AC1/AC2 (refund otomatis RF-12 dan RF-13, RF-14 oleh Keuangan dalam PB-16 atau otomatis sesudahnya; PRD §3.5
-- matriks RF-12/RF-13/RF-14, AB-34, AB-36; US-802 AC3/AC5/AC6; TD-1605): lapis DB untuk refund atas dana yang tidak
-- menjadi pembayaran pesanan (`payment_receipt.outcome` duplicate/late_unavailable/amount_mismatch).
--
-- Perubahan:
-- 1. CHECK `ck_refund_unconfirmed_receipt_platform_cause`: RF-12/RF-13/RF-14 selalu kelompok penanggung
--    `platform_cause` (PRD §3.5 kolom "Kelompok penanggung", pola `ck_refund_rf_07_platform_cause`).
-- 2. `app.fn_refund_guard()` (versi terakhir migrasi 20261230100000) diperluas: nominal RF-12/RF-13/RF-14 wajib sama
--    dengan seluruh dana yang diterima (PRD §3.5 "seluruh pembayaran ganda", "seluruh pembayaran", "seluruh nominal
--    yang diterima"); refund sebagian atas dana ini ditolak `ck_refund_unconfirmed_receipt_full_amount`.
--
-- Ketentuan:
-- - Fungsi hanya CREATE OR REPLACE: tanpa DROP TRIGGER (KEPUTUSAN-158); trigger `tg_refund_guard`, pemilik,
--   SECURITY INVOKER, `search_path`, dan REVOKE PUBLIC tetap. Isi aturan lama disalin persis (nominal <= dana diterima,
--   hasil penerimaan per kasus, RF-01, RF-04); aturan baru ditambahkan sesudahnya.
-- - CHECK ditambah langsung tervalidasi (pola 20261231410000): kode sebelum berkas ini tidak pernah membuat refund
--   RF-12/RF-13/RF-14, sehingga baris lama memenuhinya. Tabel refund masih kecil sebelum go-live.
-- - Batas satu refund per pesanan tidak berubah: `uqp_refund_patient_order_id` sudah mengecualikan RF-12/13/14 (AB-36,
--   KEPUTUSAN-67); satu refund per penerimaan tetap (`uq_refund_payment_receipt_id`).
-- - Kunci (§11.3): ALTER TABLE refund mengambil ACCESS EXCLUSIVE sesaat (lock_timeout 5s); CREATE OR REPLACE FUNCTION
--   tidak mengunci tabel.
--
-- Modul kritis T1 (pembayaran dan refund ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: PRD §3.5 (RF-12, RF-13, RF-14, AB-34, AB-36), US-802, US-806; DD A14.1; KEPUTUSAN-49, KEPUTUSAN-67.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20270102420000) THEN
    RAISE EXCEPTION 'migration order: version 20270102420000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. RF-12/RF-13/RF-14 = penyebab platform.
ALTER TABLE app.refund
  ADD CONSTRAINT ck_refund_unconfirmed_receipt_platform_cause CHECK (
    refund_case NOT IN ('rf_12','rf_13','rf_14') OR liability_group = 'platform_cause');

-- 2. Penjaga refund: RF-12/RF-13/RF-14 mengembalikan seluruh dana yang diterima.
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
  IF NEW.refund_case IN ('rf_12','rf_13','rf_14') AND NEW.amount_idr <> v_received THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_unconfirmed_receipt_full_amount',
      MESSAGE = 'ck_refund_unconfirmed_receipt_full_amount: RF-12, RF-13 and RF-14 refund all funds received';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_refund_guard() IS
  'Refund hanya atas dana yang sah dikembalikan: nominal, hasil penerimaan per kasus, RF-01 atas pesanan dibatalkan pasien, RF-04 atas konsultasi tenaga kesehatan tidak hadir dengan penyebab rekanan, RF-12/13/14 seluruh dana diterima (US-806, US-307, AB-34)';
