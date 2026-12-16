-- Migrasi US-1924 (Rekonsiliasi harian pembayaran korporat; CR-057 Paket 5; BR-041; ADR-015 butir 8 dan 9, ADR-036
-- butir 8): hasil rekonsiliasi percobaan pembayaran invoice korporat terhadap cek status payment gateway, dan
-- penerimaan dana yang ditemukan lewat cek status tanpa notifikasi. Modul korporat (submodul corporate/billing).
--
-- Tabel baru:
--   b2b_payment_reconciliation_run (T, b2b_pay_recon_run): satu putaran rekonsiliasi (terjadwal harian atau dijalankan
--     Keuangan), ditulis sekali setelah semua pemeriksaan selesai.
--   b2b_payment_reconciliation_item (T, b2b_pay_recon_item): satu temuan per percobaan yang diperiksa (cek status) atau
--     per tangkapan pada periode putaran (biaya aktual vs biaya terkunci, US-1924 AC4).
--
-- Perubahan tabel lama:
--   b2b_payment_receipt: payment_gateway_notification_id menjadi opsional dan kolom confirmation_source baru
--     ('notification' | 'status_check'). Dana yang ditemukan lewat cek status tanpa notifikasi (US-1924 AC2) dicatat
--     dengan sumber 'status_check' dan tanpa notifikasi; CHECK memastikan keduanya berpasangan. Baris lama bernilai
--     'notification' (nilai bawaan hanya untuk ADD COLUMN, lalu dibuang sehingga aplikasi wajib mengisi).
--
-- Ketentuan:
-- - Idempoten per dana: satu penerimaan per percobaan (uq_b2b_pay_receipt_b2b_payment_attempt_id, tetap); notifikasi yang
--   datang sesudah rekonsiliasi (atau sebaliknya) tidak membuat penerimaan atau pelunasan kedua (US-1924 AC2). Field
--   transaksi unik DOKU tetap [TIDAK DIKETAHUI] (TD-125d, TD-639).
-- - Laporan split dan biaya dari DOKU [TIDAK DIKETAHUI] (PT-36): perbandingan split (US-1924 AC3) belum dibangun;
--   b2b_fund_split_report_line dibuat setelah sumbernya diketahui (skema fisik §16.1 paket 5A). Biaya aktual per
--   tangkapan dicatat di item (actual_fee_idr) bila sumbernya tersedia; NULL = belum tersedia (fee_unavailable).
-- - Satu putaran terjadwal per tanggal bisnis (uqp_b2b_pay_recon_run_business_date_scheduled). Putaran yang dijalankan
--   Keuangan (manual) wajib berpelaku (created_by) dan boleh berulang.
-- - Temuan dan tingkatnya dikunci CHECK (ck_b2b_pay_recon_item_severity): aplikasi tidak dapat menurunkan tingkat
--   temuan diam-diam.
-- - Tanpa data pribadi dan tanpa referensi DOKU (KP-, ID settlement, ID transaksi): hanya ID dan nominal.
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE baru; ALTER b2b_payment_receipt (ADD COLUMN bernilai bawaan konstan tanpa penulisan
--   ulang tabel; CHECK baru memindai tabel sekali, tabel masih kecil sebelum go-live).
--
-- Modul kritis T1 (pembayaran ADR-015/ADR-036, file migrasi ADR-008): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217500000) THEN
    RAISE EXCEPTION 'migration order: version 20261217500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. b2b_payment_receipt: sumber konfirmasi (US-1924 AC2).
ALTER TABLE app.b2b_payment_receipt
  ALTER COLUMN payment_gateway_notification_id DROP NOT NULL,
  ADD COLUMN confirmation_source text NOT NULL DEFAULT 'notification',
  ADD CONSTRAINT ck_b2b_pay_receipt_confirmation_source
    CHECK (confirmation_source IN ('notification','status_check')),
  -- Dana dari notifikasi selalu merujuk notifikasinya; dana dari cek status rekonsiliasi tidak punya notifikasi.
  ADD CONSTRAINT ck_b2b_pay_receipt_source_notification
    CHECK ((confirmation_source = 'notification') = (payment_gateway_notification_id IS NOT NULL));
ALTER TABLE app.b2b_payment_receipt ALTER COLUMN confirmation_source DROP DEFAULT;
-- Tangkapan per periode putaran (US-1924 AC4; pola DD A12.6 ix (created_at) untuk rekonsiliasi).
CREATE INDEX ix_b2b_pay_capture_created_at ON app.b2b_payment_capture (created_at);

-- 2. b2b_payment_reconciliation_run (T).
CREATE TABLE app.b2b_payment_reconciliation_run (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  created_by             uuid        NULL,
  trigger_kind           text        NOT NULL,
  business_date          date        NOT NULL,
  period_start           timestamptz NOT NULL,
  period_end             timestamptz NOT NULL,
  started_at             timestamptz NOT NULL,
  finished_at            timestamptz NOT NULL,
  gateway_provider       text        NOT NULL,
  checked_attempt_count  integer     NOT NULL,
  checked_capture_count  integer     NOT NULL,
  warning_count          integer     NOT NULL,
  high_count             integer     NOT NULL,
  truncated              boolean     NOT NULL,
  CONSTRAINT pk_b2b_payment_reconciliation_run PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_recon_run_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT ck_b2b_pay_recon_run_trigger_kind CHECK (trigger_kind IN ('scheduled','manual')),
  -- Putaran manual selalu berpelaku (Keuangan); putaran terjadwal dijalankan sistem.
  CONSTRAINT ck_b2b_pay_recon_run_actor CHECK ((trigger_kind = 'manual') = (created_by IS NOT NULL)),
  CONSTRAINT ck_b2b_pay_recon_run_period CHECK (period_end > period_start),
  CONSTRAINT ck_b2b_pay_recon_run_finished_at CHECK (finished_at >= started_at),
  CONSTRAINT ck_b2b_pay_recon_run_gateway_provider CHECK (gateway_provider IN ('doku','doku_simulation')),
  CONSTRAINT ck_b2b_pay_recon_run_counts CHECK (
    checked_attempt_count >= 0 AND checked_capture_count >= 0 AND warning_count >= 0 AND high_count >= 0
    AND warning_count + high_count <= checked_attempt_count + checked_capture_count)
);
-- Satu putaran terjadwal per tanggal bisnis (job harian yang berjalan di beberapa instans worker).
CREATE UNIQUE INDEX uqp_b2b_pay_recon_run_business_date_scheduled
  ON app.b2b_payment_reconciliation_run (business_date) WHERE trigger_kind = 'scheduled';
-- Daftar putaran terbaru dulu (layar Keuangan, cursor (created_at, id)).
CREATE INDEX ix_b2b_pay_recon_run_created_at_id ON app.b2b_payment_reconciliation_run (created_at, id);
CREATE INDEX ix_b2b_pay_recon_run_created_by ON app.b2b_payment_reconciliation_run (created_by);   -- pelayan FK
COMMENT ON TABLE app.b2b_payment_reconciliation_run IS 'class:T module:korporat alias:b2b_pay_recon_run';

REVOKE ALL ON app.b2b_payment_reconciliation_run FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_reconciliation_run TO rs_app;

CREATE TRIGGER tg_b2b_pay_recon_run_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_reconciliation_run
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_recon_run_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_reconciliation_run
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. b2b_payment_reconciliation_item (T).
CREATE TABLE app.b2b_payment_reconciliation_item (
  id                                uuid        NOT NULL,
  created_at                        timestamptz NOT NULL DEFAULT now(),
  b2b_payment_reconciliation_run_id uuid        NOT NULL,
  b2b_payment_attempt_id            uuid        NOT NULL,
  b2b_invoice_id                    uuid        NOT NULL,
  corporate_client_id               uuid        NOT NULL,
  check_kind                        text        NOT NULL,
  attempt_status                    text        NOT NULL,
  gateway_status                    text        NULL,
  gateway_amount_idr                bigint      NULL,
  finding                           text        NOT NULL,
  severity                          text        NOT NULL,
  locked_fee_idr                    bigint      NULL,
  actual_fee_idr                    bigint      NULL,
  CONSTRAINT pk_b2b_payment_reconciliation_item PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_recon_item_run
    FOREIGN KEY (b2b_payment_reconciliation_run_id) REFERENCES app.b2b_payment_reconciliation_run (id),
  -- Tenant ikut percobaan (ADR-028 butir 1).
  CONSTRAINT fk_b2b_pay_recon_item_attempt
    FOREIGN KEY (b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id)
    REFERENCES app.b2b_payment_attempt (id, b2b_invoice_id, corporate_client_id),
  CONSTRAINT uq_b2b_pay_recon_item_run_attempt_check_kind
    UNIQUE (b2b_payment_reconciliation_run_id, b2b_payment_attempt_id, check_kind),
  CONSTRAINT ck_b2b_pay_recon_item_check_kind CHECK (check_kind IN ('status_check','capture')),
  CONSTRAINT ck_b2b_pay_recon_item_attempt_status CHECK (attempt_status IN
    ('created','instruction_issued','failed','expired','captured')),
  CONSTRAINT ck_b2b_pay_recon_item_gateway_status CHECK (gateway_status IS NULL OR gateway_status IN
    ('pending','paid','failed','expired','cancelled','refunded','unknown')),
  CONSTRAINT ck_b2b_pay_recon_item_gateway_amount_idr CHECK (
    gateway_amount_idr IS NULL OR gateway_amount_idr BETWEEN 1 AND 999999999999),
  CONSTRAINT ck_b2b_pay_recon_item_finding CHECK (
    (check_kind = 'status_check' AND finding IN ('gateway_pending','gateway_not_paid','gateway_refunded',
       'status_check_failed','settled_without_notification','receipt_without_notification','already_recorded',
       'settlement_failed'))
    OR (check_kind = 'capture' AND finding IN ('fee_matched','fee_difference','fee_unavailable'))),
  -- Tingkat temuan tetap per jenis (ADR-036 butir 8: dana tanpa notifikasi = peringatan tinggi).
  CONSTRAINT ck_b2b_pay_recon_item_severity CHECK (severity = CASE
    WHEN finding IN ('gateway_refunded','settled_without_notification','receipt_without_notification',
                     'settlement_failed') THEN 'high'
    WHEN finding IN ('status_check_failed','fee_difference') THEN 'warning'
    ELSE 'info' END),
  -- Cek status menyimpan status penyedia kecuali panggilannya gagal; pemeriksaan tangkapan tidak memanggil cek status.
  CONSTRAINT ck_b2b_pay_recon_item_gateway_status_present CHECK (
    (check_kind = 'status_check' AND (finding = 'status_check_failed') = (gateway_status IS NULL))
    OR (check_kind = 'capture' AND gateway_status IS NULL AND gateway_amount_idr IS NULL)),
  -- Biaya hanya untuk pemeriksaan tangkapan; temuan biaya diturunkan dari nominalnya (US-1924 AC4).
  CONSTRAINT ck_b2b_pay_recon_item_fee CHECK (
    (check_kind = 'status_check' AND locked_fee_idr IS NULL AND actual_fee_idr IS NULL)
    OR (check_kind = 'capture' AND locked_fee_idr BETWEEN 0 AND 999999999999
        AND (actual_fee_idr IS NULL OR actual_fee_idr BETWEEN 0 AND 999999999999)
        AND finding = CASE WHEN actual_fee_idr IS NULL THEN 'fee_unavailable'
                           WHEN actual_fee_idr = locked_fee_idr THEN 'fee_matched'
                           ELSE 'fee_difference' END))
);
CREATE INDEX ix_b2b_pay_recon_item_attempt
  ON app.b2b_payment_reconciliation_item (b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id); -- pelayan FK
COMMENT ON TABLE app.b2b_payment_reconciliation_item IS 'class:T module:korporat alias:b2b_pay_recon_item';

REVOKE ALL ON app.b2b_payment_reconciliation_item FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_reconciliation_item TO rs_app;

CREATE TRIGGER tg_b2b_pay_recon_item_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_reconciliation_item
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_recon_item_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_reconciliation_item
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
