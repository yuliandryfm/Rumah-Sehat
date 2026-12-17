-- db/migrations/app/20261217900000_patient_payment_attempt.sql
-- US-802 slice 2 (pembayaran pasien untuk pendaftaran klinik/lab, US-402 AC2; KEPUTUSAN-1797: DOKU simulasi sampai
-- jawaban tertulis DOKU) dan US-801 AC1 sebagian. Tujuh tabel:
--   1. order_price_lock (T, DD A8.6, modul pemesanan): harga terkunci per percobaan pembayaran (AB-17, KEPUTUSAN-48).
--   2. payment_attempt (T, DD A12.1), 3. payment_attempt_gateway_ref (T, A12.1a), 4. payment_attempt_status_event
--      (R, A12.2), 5. payment_attempt_state (P, A12.3), 6. payment_receipt (T, A12.5), 7. payment_capture (T, A12.6),
--      semuanya modul pembayaran.
-- Ditambah penjaga proyeksi status pesanan: pesanan menjadi "Terkonfirmasi" dari "Menunggu pembayaran"/"Kedaluwarsa"
-- hanya bila punya tangkapan dana (pola penjaga invoice korporat ADR-036 butir 7).
--
-- Penyimpangan dari DD (USULAN, menunggu review DBA):
-- - order_price_lock: margin_rule_id boleh NULL dengan default_margin_id (pola KEPUTUSAN-1312 harga terkunci korporat);
--   partner_service_price_id ditambahkan (sumber harga rekanan, sama dengan order_price_quote); tanpa A8.7 baris per unit
--   (pendaftaran klinik/lab selalu satu layanan untuk satu orang; nilai satu unit = total) dan tanpa A8.8 (PB-07 sudah
--   tersalin di inventory_hold.expires_at, TD-733 butir 8). Tanpa kolom pajak (KEPUTUSAN-669): layanan berstatus PPN
--   `taxable` atau belum ditandai tidak ditawari pembayaran sama sekali (gagal-tertutup, AB-10a).
-- - payment_attempt: kolom penyedia dan referensi DOKU (`gateway_provider`, `gateway_order_ref` PP-YYMMDD-XXXXXX dikirim
--   sebagai order.invoice_number, ADR-036 butir 6 untuk kanal pasien), `due_minutes` (payment.payment_due_date), dan
--   `created_by`; amount_idr = total harga terkunci dijaga FK komposit (bukan hanya CHECK aplikasi).
-- - payment_attempt_gateway_ref: `gateway_session_ref` + `gateway_expires_at` (pola b2b; DD menyebut gateway_payment_ref).
--   URL halaman pembayaran tidak disimpan; diambil ulang dengan Request-Id yang sama (pola §16.3 korporat).
-- - payment_receipt: satu penerimaan per percobaan (UQ payment_attempt_id) dan gateway_transaction_ref boleh NULL tanpa
--   UQ, sama dengan b2b_payment_receipt (field transaksi unik DOKU [TIDAK DIKETAHUI], TD-125d/TD-639); received_at =
--   waktu server saat cek status membenarkan dana.
-- - Instruksi split (A12.7) tidak dibuat: pembayaran pasien sebelum US-803 tanpa additional_info.settlement
--   (payment::api CreatePayment.settlement kosong).
--
-- Ketentuan:
-- - Percobaan dan harga terkunci ditulis SEBELUM penyedia dipanggil (ADR-015 butir 5); panggilan di luar transaksi
--   (KEPUTUSAN-125). Kunci idempotensi dikirim sebagai Request-Id [SRC-1125].
-- - Satu percobaan `pending` per pesanan (UQ parsial di proyeksi). Berganti metode (US-802 AC4) = percobaan lama
--   `cancelled` di transaksi yang sama dengan percobaan baru.
-- - Percobaan baru hanya untuk pesanan "Menunggu pembayaran" (proyeksi pesanan dikunci FOR UPDATE, urutan kunci: pesanan
--   dulu, sama dengan penerima kanal pasien).
-- - Tarif terkunci wajib tarif segmen pasien untuk metode yang sama (DD A6.4).
-- - Hak: T dan R rs_app S, I; P rs_app S, I, U; trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE/INDEX/TRIGGER baru; trigger baru di order_state mengambil SHARE ROW EXCLUSIVE sesaat.
--
-- Modul kritis T1 (pembayaran ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: DD A6.4, A8.6, A12.1-A12.6, §0.4 STD-T/R/P; docs/05-physical-schema.md §4, §8, §11; PRD US-801, US-802,
-- US-402 AC2, AB-10a, AB-12, AB-17; KEPUTUSAN-48, KEPUTUSAN-49, KEPUTUSAN-690, KEPUTUSAN-695, KEPUTUSAN-1797.

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217900000) THEN
    RAISE EXCEPTION 'migration order: version 20261217900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. order_price_lock (T, DD A8.6).
CREATE TABLE app.order_price_lock (
  id                         uuid        NOT NULL,
  created_at                 timestamptz NOT NULL DEFAULT now(),
  created_by                 uuid        NOT NULL,
  patient_order_id           uuid        NOT NULL,
  partner_service_price_id   uuid        NOT NULL,
  margin_rule_id             uuid        NULL,
  default_margin_id          uuid        NULL,
  margin_type                text        NOT NULL,
  margin_percent_bp          integer     NULL,
  margin_fixed_idr           bigint      NULL,
  service_partner_total_idr  bigint      NOT NULL,
  service_margin_total_idr   bigint      NOT NULL,
  service_price_total_idr    bigint      NOT NULL,
  shipping_fee_idr           bigint      NOT NULL,
  payment_method_fee_id      uuid        NOT NULL,
  payment_method_code        text        NOT NULL,
  transaction_fee_idr        bigint      NOT NULL,
  expected_mdr_idr           bigint      NULL,
  expected_partner_share_idr bigint      NOT NULL,
  total_idr                  bigint      NOT NULL,
  CONSTRAINT pk_order_price_lock PRIMARY KEY (id),
  CONSTRAINT fk_order_price_lock_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_price_lock_patient_order_id FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT fk_order_price_lock_partner_service_price_id
    FOREIGN KEY (partner_service_price_id) REFERENCES app.partner_service_price (id),
  CONSTRAINT fk_order_price_lock_margin_rule_id FOREIGN KEY (margin_rule_id) REFERENCES app.margin_rule (id),
  CONSTRAINT fk_order_price_lock_default_margin_id FOREIGN KEY (default_margin_id) REFERENCES app.default_margin (id),
  CONSTRAINT fk_order_price_lock_payment_method_fee_id
    FOREIGN KEY (payment_method_fee_id) REFERENCES app.payment_method_fee (id),
  -- Sasaran FK komposit payment_attempt: percobaan, pesanan, dan nominal sama dengan harga terkunci (review DBA S04).
  CONSTRAINT uq_order_price_lock_id_patient_order_id UNIQUE (id, patient_order_id),
  CONSTRAINT uq_order_price_lock_id_patient_order_id_total_idr UNIQUE (id, patient_order_id, total_idr),
  -- Tepat satu sumber margin (KEPUTUSAN-1310): aturan rekanan atau margin default (selalu persen).
  CONSTRAINT ck_order_price_lock_margin_source CHECK ((margin_rule_id IS NULL) <> (default_margin_id IS NULL)),
  CONSTRAINT ck_order_price_lock_margin_type CHECK (
    (margin_type = 'percent' AND margin_percent_bp BETWEEN 0 AND 10000 AND margin_fixed_idr IS NULL)
    OR (margin_type = 'fixed' AND margin_fixed_idr >= 0 AND margin_percent_bp IS NULL AND default_margin_id IS NULL)),
  CONSTRAINT ck_order_price_lock_payment_method_code CHECK (payment_method_code ~ '^[A-Z][A-Z0-9_]{1,63}$'),
  CONSTRAINT ck_order_price_lock_amounts CHECK (
    service_partner_total_idr BETWEEN 0 AND 999999999999 AND service_margin_total_idr BETWEEN 0 AND 999999999999
    AND service_price_total_idr = service_partner_total_idr + service_margin_total_idr
    AND shipping_fee_idr BETWEEN 0 AND 999999999999 AND transaction_fee_idr BETWEEN 0 AND 999999999999
    AND (expected_mdr_idr IS NULL OR expected_mdr_idr BETWEEN 0 AND 999999999999)
    AND expected_partner_share_idr BETWEEN 0 AND 999999999999
    AND total_idr = service_price_total_idr + shipping_fee_idr + transaction_fee_idr
    AND total_idr BETWEEN 1 AND 999999999999),
  -- AB-12: QRIS tanpa biaya transaksi bagi pasien, MDR dipotong dari bagian rekanan; metode lain tanpa MDR terkunci.
  CONSTRAINT ck_order_price_lock_qris CHECK (
    (payment_method_code = 'QRIS' AND transaction_fee_idr = 0 AND expected_mdr_idr IS NOT NULL)
    OR (payment_method_code <> 'QRIS' AND expected_mdr_idr IS NULL)),
  -- AB-22: bagian rekanan = harga rekanan dikurangi MDR QRIS.
  CONSTRAINT ck_order_price_lock_partner_share CHECK (
    expected_partner_share_idr = service_partner_total_idr - coalesce(expected_mdr_idr, 0))
);
CREATE INDEX ix_order_price_lock_patient_order_id ON app.order_price_lock (patient_order_id);
CREATE INDEX ix_order_price_lock_payment_method_fee_id ON app.order_price_lock (payment_method_fee_id);  -- pelayan FK
COMMENT ON TABLE app.order_price_lock IS 'class:T module:pemesanan';

REVOKE ALL ON app.order_price_lock FROM PUBLIC;
GRANT SELECT, INSERT ON app.order_price_lock TO rs_app;

CREATE TRIGGER tg_order_price_lock_reject_ud
  BEFORE UPDATE OR DELETE ON app.order_price_lock
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_price_lock_reject_truncate
  BEFORE TRUNCATE ON app.order_price_lock
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Tarif terkunci wajib tarif segmen pasien untuk metode yang sama (DD A6.4, AB-12).
CREATE FUNCTION app.fn_order_price_lock_fee_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM app.payment_method_fee f
                  WHERE f.id = NEW.payment_method_fee_id AND f.segment = 'patient'
                    AND f.method_code = NEW.payment_method_code AND f.deleted_at IS NULL) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_order_price_lock_fee_matches',
      MESSAGE = 'ck_order_price_lock_fee_matches: the locked fee must be a patient fee for the same method';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_order_price_lock_fee_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_order_price_lock_fee_guard() IS
  'Harga terkunci pasien hanya memakai tarif segmen pasien untuk metode yang sama (DD A6.4, AB-12)';
CREATE TRIGGER tg_order_price_lock_fee_guard
  BEFORE INSERT ON app.order_price_lock
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_price_lock_fee_guard();

-- 2. payment_attempt (T, DD A12.1).
CREATE TABLE app.payment_attempt (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  patient_order_id    uuid        NOT NULL,
  order_price_lock_id uuid        NOT NULL,
  idempotency_key     uuid        NOT NULL,
  gateway_provider    text        NOT NULL,
  gateway_order_ref   text        NOT NULL,
  payment_method_code text        NOT NULL,
  amount_idr          bigint      NOT NULL,
  due_minutes         integer     NOT NULL,
  expires_at          timestamptz NOT NULL,
  CONSTRAINT pk_payment_attempt PRIMARY KEY (id),
  CONSTRAINT fk_payment_attempt_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Harga terkunci milik pesanan yang sama dan nominal = total terkunci (US-802 AC1, review DBA S04).
  CONSTRAINT fk_payment_attempt_order_price_lock
    FOREIGN KEY (order_price_lock_id, patient_order_id, amount_idr)
    REFERENCES app.order_price_lock (id, patient_order_id, total_idr),
  CONSTRAINT uq_payment_attempt_order_price_lock_id UNIQUE (order_price_lock_id),
  CONSTRAINT uq_payment_attempt_idempotency_key UNIQUE (idempotency_key),
  CONSTRAINT uq_payment_attempt_gateway_order_ref UNIQUE (gateway_order_ref),
  -- Sasaran FK komposit proyeksi, penerimaan, dan tangkapan.
  CONSTRAINT uq_payment_attempt_id_patient_order_id UNIQUE (id, patient_order_id),
  CONSTRAINT ck_payment_attempt_gateway_provider CHECK (gateway_provider IN ('doku','doku_simulation')),
  -- PP-YYMMDD-XXXXXX (16 karakter, di bawah batas 30 order.invoice_number [SRC-1124]; alfabet KEPUTUSAN-107). Awalan
  -- selain KP- memilah notifikasi ke kanal pasien (payment::reference::classify).
  CONSTRAINT ck_payment_attempt_gateway_order_ref CHECK (gateway_order_ref ~ '^PP-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  CONSTRAINT ck_payment_attempt_gateway_order_ref_date CHECK (
    substr(gateway_order_ref, 4, 6) = to_char(created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD')),
  CONSTRAINT ck_payment_attempt_payment_method_code CHECK (payment_method_code ~ '^[A-Z][A-Z0-9_]{1,63}$'),
  CONSTRAINT ck_payment_attempt_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999),
  -- payment.payment_due_date dalam menit, isian 6 digit [SRC-1947].
  CONSTRAINT ck_payment_attempt_due_minutes CHECK (due_minutes BETWEEN 1 AND 999999),
  CONSTRAINT ck_payment_attempt_expires_at CHECK (expires_at > created_at)
);
CREATE INDEX ix_payment_attempt_patient_order_id ON app.payment_attempt (patient_order_id);
CREATE INDEX ix_payment_attempt_expires_at ON app.payment_attempt (expires_at);           -- jaring pengaman PB-07
CREATE INDEX ix_payment_attempt_created_by ON app.payment_attempt (created_by);           -- pelayan FK
COMMENT ON TABLE app.payment_attempt IS 'class:T module:pembayaran';

REVOKE ALL ON app.payment_attempt FROM PUBLIC;
GRANT SELECT, INSERT ON app.payment_attempt TO rs_app;

CREATE TRIGGER tg_payment_attempt_reject_ud
  BEFORE UPDATE OR DELETE ON app.payment_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_payment_attempt_reject_truncate
  BEFORE TRUNCATE ON app.payment_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Percobaan baru hanya untuk pesanan "Menunggu pembayaran" dan berakhir paling lambat saat penahanan slot (PB-07)
-- berakhir (US-802 AC4). Proyeksi pesanan dikunci FOR UPDATE (urutan kunci: pesanan dulu).
CREATE FUNCTION app.fn_payment_attempt_order_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status text;
  v_hold   timestamptz;
BEGIN
  SELECT s.status INTO v_status FROM app.order_state s WHERE s.patient_order_id = NEW.patient_order_id FOR UPDATE;
  IF v_status IS DISTINCT FROM 'awaiting_payment' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_payment_attempt_order_awaiting_payment',
      MESSAGE = 'ck_payment_attempt_order_awaiting_payment: a payment attempt requires an order awaiting payment';
  END IF;
  SELECT h.expires_at INTO v_hold FROM app.inventory_hold h WHERE h.patient_order_id = NEW.patient_order_id;
  IF v_hold IS NOT NULL AND NEW.expires_at > v_hold THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_payment_attempt_within_hold',
      MESSAGE = 'ck_payment_attempt_within_hold: an instruction must expire by the end of the slot hold (PB-07)';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_attempt_order_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_attempt_order_guard() IS
  'Percobaan pembayaran pasien hanya untuk pesanan Menunggu pembayaran dan tidak melewati penahanan slot PB-07 (US-802 AC1, AC4)';
CREATE TRIGGER tg_payment_attempt_order_guard
  BEFORE INSERT ON app.payment_attempt
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_attempt_order_guard();

-- 3. payment_attempt_gateway_ref (T, DD A12.1a): referensi sesi dari penyedia per percobaan (tanpa URL).
CREATE TABLE app.payment_attempt_gateway_ref (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  payment_attempt_id  uuid        NOT NULL,
  gateway_session_ref text        NOT NULL,
  gateway_expires_at  timestamptz NULL,
  CONSTRAINT pk_payment_attempt_gateway_ref PRIMARY KEY (id),
  CONSTRAINT fk_payment_attempt_gateway_ref_payment_attempt_id
    FOREIGN KEY (payment_attempt_id) REFERENCES app.payment_attempt (id),
  CONSTRAINT uq_payment_attempt_gateway_ref_payment_attempt_id UNIQUE (payment_attempt_id),
  CONSTRAINT ck_payment_attempt_gateway_ref_gateway_session_ref CHECK (
    char_length(gateway_session_ref) BETWEEN 1 AND 256 AND gateway_session_ref ~ '^[!-~]+$')
);
COMMENT ON TABLE app.payment_attempt_gateway_ref IS 'class:T module:pembayaran';

REVOKE ALL ON app.payment_attempt_gateway_ref FROM PUBLIC;
GRANT SELECT, INSERT ON app.payment_attempt_gateway_ref TO rs_app;

CREATE TRIGGER tg_payment_attempt_gateway_ref_reject_ud
  BEFORE UPDATE OR DELETE ON app.payment_attempt_gateway_ref
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_payment_attempt_gateway_ref_reject_truncate
  BEFORE TRUNCATE ON app.payment_attempt_gateway_ref
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 4. payment_attempt_status_event (R, DD A12.2): tabel transisi KEPUTUSAN-690 (payment::domain::AttemptRules).
CREATE TABLE app.payment_attempt_status_event (
  id                 uuid        NOT NULL,
  payment_attempt_id uuid        NOT NULL,
  version            integer     NOT NULL,
  from_status        text        NULL,
  to_status          text        NOT NULL,
  reason_code        text        NULL,
  actor_type         text        NOT NULL,
  actor_account_id   uuid        NULL,
  correlation_id     uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_payment_attempt_status_event PRIMARY KEY (id),
  CONSTRAINT fk_payment_attempt_status_event_payment_attempt_id
    FOREIGN KEY (payment_attempt_id) REFERENCES app.payment_attempt (id),
  CONSTRAINT fk_payment_attempt_status_event_actor_account_id
    FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_payment_attempt_status_event_payment_attempt_id_version UNIQUE (payment_attempt_id, version),
  CONSTRAINT uq_payment_attempt_status_event_attempt_version_status
    UNIQUE (payment_attempt_id, version, to_status),
  CONSTRAINT ck_payment_attempt_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_payment_attempt_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_payment_attempt_status_event_version_initial CHECK (version <> 1 OR to_status = 'pending'),
  CONSTRAINT ck_payment_attempt_status_event_to_status CHECK (to_status IN
    ('pending','succeeded','failed','expired','cancelled')),
  CONSTRAINT ck_payment_attempt_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('pending','failed','expired','cancelled')),
  CONSTRAINT ck_payment_attempt_status_event_reason_code CHECK (
    reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_payment_attempt_status_event_actor_type CHECK (actor_type IN ('patient','system')),
  CONSTRAINT ck_payment_attempt_status_event_actor_account CHECK (
    (actor_type = 'patient') = (actor_account_id IS NOT NULL))
);
CREATE INDEX ix_payment_attempt_status_event_actor_account_id
  ON app.payment_attempt_status_event (actor_account_id);
COMMENT ON TABLE app.payment_attempt_status_event IS 'class:R module:pembayaran';

REVOKE ALL ON app.payment_attempt_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.payment_attempt_status_event TO rs_app;

CREATE TRIGGER tg_payment_attempt_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.payment_attempt_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_payment_attempt_status_event_reject_truncate
  BEFORE TRUNCATE ON app.payment_attempt_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi dan tabel transisi percobaan (AB-36, KEPUTUSAN-690). Versi yang sudah ada diputuskan UQ / ON CONFLICT.
CREATE FUNCTION app.fn_payment_attempt_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.payment_attempt_status_event e
              WHERE e.payment_attempt_id = NEW.payment_attempt_id AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.payment_attempt_status_event e
   WHERE e.payment_attempt_id = NEW.payment_attempt_id
   ORDER BY e.version DESC LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR (NEW.from_status, NEW.to_status) NOT IN (
                   ('pending','succeeded'), ('pending','failed'), ('pending','expired'), ('pending','cancelled'),
                   ('failed','succeeded'), ('expired','succeeded'), ('cancelled','succeeded')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_payment_attempt_status_event_version_chain',
      MESSAGE = 'ck_payment_attempt_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_attempt_status_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_attempt_status_chain() IS
  'Riwayat status percobaan pembayaran pasien: rantai versi (AB-36) dan tabel transisi KEPUTUSAN-690';
CREATE TRIGGER tg_payment_attempt_status_event_chain
  BEFORE INSERT ON app.payment_attempt_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_attempt_status_chain();

-- 5. payment_attempt_state (P, DD A12.3): STD-P + pesanan (FK komposit ke baris T) untuk satu percobaan pending per
-- pesanan.
CREATE TABLE app.payment_attempt_state (
  payment_attempt_id uuid        NOT NULL,
  status             text        NOT NULL,
  version            integer     NOT NULL,
  patient_order_id   uuid        NOT NULL,
  updated_at         timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_payment_attempt_state PRIMARY KEY (payment_attempt_id),
  CONSTRAINT fk_payment_attempt_state_attempt
    FOREIGN KEY (payment_attempt_id, patient_order_id) REFERENCES app.payment_attempt (id, patient_order_id),
  CONSTRAINT fk_payment_attempt_state_attempt_id_version_status
    FOREIGN KEY (payment_attempt_id, version, status)
    REFERENCES app.payment_attempt_status_event (payment_attempt_id, version, to_status),
  CONSTRAINT ck_payment_attempt_state_status CHECK (status IN
    ('pending','succeeded','failed','expired','cancelled')),
  CONSTRAINT ck_payment_attempt_state_version CHECK (version >= 1)
);
-- Satu percobaan pending per pesanan (US-802 AC4: berganti metode membatalkan yang lama lebih dulu).
CREATE UNIQUE INDEX uqp_payment_attempt_state_pending
  ON app.payment_attempt_state (patient_order_id) WHERE status = 'pending';
CREATE INDEX ix_payment_attempt_state_patient_order_id ON app.payment_attempt_state (patient_order_id);
COMMENT ON TABLE app.payment_attempt_state IS 'class:P module:pembayaran';

REVOKE ALL ON app.payment_attempt_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.payment_attempt_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Maju saja (fungsi bersama US-1910, KEPUTUSAN-1032).
CREATE TRIGGER tg_payment_attempt_state_forward_only
  BEFORE INSERT OR UPDATE ON app.payment_attempt_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_state_forward_only('payment_attempt_state');

-- 6. payment_receipt (T, DD A12.5): setiap dana masuk yang dibenarkan cek status (ADR-033 butir 10), dengan penilaian
-- KEPUTUSAN-695 (payment::domain::assess_receipt).
CREATE TABLE app.payment_receipt (
  id                              uuid        NOT NULL,
  created_at                      timestamptz NOT NULL DEFAULT now(),
  payment_attempt_id              uuid        NOT NULL,
  patient_order_id                uuid        NOT NULL,
  payment_gateway_notification_id uuid        NULL,
  gateway_transaction_ref         text        NULL,
  amount_received_idr             bigint      NOT NULL,
  received_at                     timestamptz NOT NULL,
  outcome                         text        NOT NULL,
  CONSTRAINT pk_payment_receipt PRIMARY KEY (id),
  CONSTRAINT fk_payment_receipt_attempt
    FOREIGN KEY (payment_attempt_id, patient_order_id) REFERENCES app.payment_attempt (id, patient_order_id),
  CONSTRAINT fk_payment_receipt_payment_gateway_notification_id
    FOREIGN KEY (payment_gateway_notification_id) REFERENCES app.payment_gateway_notification (id),
  -- Satu penerimaan per percobaan (referensi DOKU per percobaan dibayar sekali; TD-639 pola b2b).
  CONSTRAINT uq_payment_receipt_payment_attempt_id UNIQUE (payment_attempt_id),
  -- Sasaran FK komposit tangkapan.
  CONSTRAINT uq_payment_receipt_id_attempt_order UNIQUE (id, payment_attempt_id, patient_order_id),
  CONSTRAINT ck_payment_receipt_gateway_transaction_ref CHECK (
    gateway_transaction_ref IS NULL OR gateway_transaction_ref ~ '^[!-~]{1,128}$'),
  CONSTRAINT ck_payment_receipt_amount_received_idr CHECK (amount_received_idr BETWEEN 1 AND 999999999999),
  CONSTRAINT ck_payment_receipt_outcome CHECK (outcome IN
    ('captured','duplicate','amount_mismatch','late_unavailable'))
);
CREATE INDEX ix_payment_receipt_patient_order_id ON app.payment_receipt (patient_order_id);
-- Satu notifikasi paling banyak satu penerimaan (review DBA S-N5).
CREATE UNIQUE INDEX uqp_payment_receipt_payment_gateway_notification_id
  ON app.payment_receipt (payment_gateway_notification_id) WHERE payment_gateway_notification_id IS NOT NULL;
CREATE INDEX ix_payment_receipt_received_at ON app.payment_receipt (received_at);       -- rekonsiliasi harian
-- Antrean Keuangan (US-802 AC3, RF-12/RF-13/RF-14): penerimaan selain captured.
CREATE INDEX ix_payment_receipt_outcome_created_at
  ON app.payment_receipt (created_at) WHERE outcome <> 'captured';
COMMENT ON TABLE app.payment_receipt IS 'class:T module:pembayaran';

REVOKE ALL ON app.payment_receipt FROM PUBLIC;
GRANT SELECT, INSERT ON app.payment_receipt TO rs_app;

CREATE TRIGGER tg_payment_receipt_reject_ud
  BEFORE UPDATE OR DELETE ON app.payment_receipt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_payment_receipt_reject_truncate
  BEFORE TRUNCATE ON app.payment_receipt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 7. payment_capture (T, DD A12.6): penerimaan yang mengonfirmasi pesanan, satu per pesanan (ADR-015 butir 5, US-802
-- AC6: tangkapan kedua gagal dan dialihkan ke RF-12).
CREATE TABLE app.payment_capture (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  patient_order_id   uuid        NOT NULL,
  payment_receipt_id uuid        NOT NULL,
  payment_attempt_id uuid        NOT NULL,
  amount_idr         bigint      NOT NULL,
  CONSTRAINT pk_payment_capture PRIMARY KEY (id),
  CONSTRAINT fk_payment_capture_receipt
    FOREIGN KEY (payment_receipt_id, payment_attempt_id, patient_order_id)
    REFERENCES app.payment_receipt (id, payment_attempt_id, patient_order_id),
  CONSTRAINT uq_payment_capture_patient_order_id UNIQUE (patient_order_id),
  CONSTRAINT uq_payment_capture_payment_receipt_id UNIQUE (payment_receipt_id),
  CONSTRAINT ck_payment_capture_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999)
);
CREATE INDEX ix_payment_capture_payment_attempt_id ON app.payment_capture (payment_attempt_id);
CREATE INDEX ix_payment_capture_created_at ON app.payment_capture (created_at);          -- laporan periode
COMMENT ON TABLE app.payment_capture IS 'class:T module:pembayaran';

REVOKE ALL ON app.payment_capture FROM PUBLIC;
GRANT SELECT, INSERT ON app.payment_capture TO rs_app;

CREATE TRIGGER tg_payment_capture_reject_ud
  BEFORE UPDATE OR DELETE ON app.payment_capture
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_payment_capture_reject_truncate
  BEFORE TRUNCATE ON app.payment_capture
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Tangkapan hanya dari penerimaan `captured` yang nominalnya sama dengan percobaan dan dengan nominal tangkapan
-- (US-802 AC2, AC3: nominal berbeda tidak pernah mengonfirmasi).
CREATE FUNCTION app.fn_payment_capture_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.payment_receipt r
         JOIN app.payment_attempt a ON a.id = r.payment_attempt_id
        WHERE r.id = NEW.payment_receipt_id AND r.outcome = 'captured'
          AND r.amount_received_idr = a.amount_idr AND NEW.amount_idr = a.amount_idr) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_payment_capture_matches',
      MESSAGE = 'ck_payment_capture_matches: a capture requires a captured receipt equal to the attempt amount';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_capture_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_capture_guard() IS
  'Tangkapan pesanan pasien hanya dari penerimaan captured yang nominalnya sama dengan percobaan (US-802 AC2, AC3)';
CREATE TRIGGER tg_payment_capture_guard
  BEFORE INSERT ON app.payment_capture
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_capture_guard();

-- 8. Penjaga proyeksi status pesanan (pola ADR-036 butir 7): "Terkonfirmasi" dari "Menunggu pembayaran" atau
-- "Kedaluwarsa" hanya bila pesanan punya tangkapan dana.
CREATE FUNCTION app.fn_order_state_paid_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.status = 'confirmed' AND OLD.status IN ('awaiting_payment','expired')
     AND NOT EXISTS (SELECT 1 FROM app.payment_capture c WHERE c.patient_order_id = NEW.patient_order_id) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_order_state_confirmed_requires_capture',
      MESSAGE = 'ck_order_state_confirmed_requires_capture: an order is confirmed only with a captured payment';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_order_state_paid_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_order_state_paid_guard() IS
  'Pesanan pasien menjadi Terkonfirmasi dari Menunggu pembayaran/Kedaluwarsa hanya dengan tangkapan dana (US-802 AC2, US-402 AC2)';
CREATE TRIGGER tg_order_state_paid_guard
  BEFORE UPDATE ON app.order_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_state_paid_guard();
