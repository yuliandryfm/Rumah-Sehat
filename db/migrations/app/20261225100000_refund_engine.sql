-- db/migrations/app/20261225100000_refund_engine.sql
-- US-805/US-806/US-808 (refund pasien RF-01 lewat pembatalan sesudah bayar; mesin eksekusi dengan penyedia tiruan,
-- KEPUTUSAN-1777 pola simulasi; ADR-015 butir 6, ADR-004). Tujuh tabel modul pembayaran (DD A14.1-A14.4, A14.11-A14.13):
--   1. refund (T), 2. refund_status_event (R), 3. refund_state (P), 4. refund_execution_attempt (T),
--   5. partner_obligation (T), 6. partner_obligation_status_event (R), 7. partner_obligation_state (P).
--
-- Penyimpangan dari DD (USULAN, menunggu review DBA):
-- - refund_status_event dan partner_obligation_status_event: tanpa `note_enc`/`note_data_key_id`/`actor_partner_id` (varian
--   STD-R tanpa catatan bebas, pola KEPUTUSAN-305: hasil job dan rujukan bukti hanya kode atau teks pendek terstruktur);
--   `actor_type` = `patient`, `rs_admin` (Keuangan, sub-peran dari akun), `system`.
-- - refund: kolom `payment_attempt_id` ditambahkan dan FK komposit ke payment_receipt (id, payment_attempt_id,
--   patient_order_id) menggantikan FK tunggal `payment_receipt_id`, sehingga penerimaan dana pasti milik pesanan yang
--   sama; `created_by` NULL untuk refund otomatis (DD); tanpa kolom `claim_id` dan tanpa tabel klaim (US-807, Fase 3:
--   kolom ditambah NULL oleh migrasi klaim, expand §11.3). Refund RF-01 hanya untuk pesanan "Dibatalkan pasien"
--   dengan nominal paling banyak harga layanan terkunci tanpa biaya transaksi (US-806 AC3), ditegakkan trigger.
-- - refund_execution_attempt: kelas T (DD: L). Setiap pemanggilan refund ke penyedia adalah catatan transaksi uang yang
--   tidak boleh dipurge pekerja privasi (retensi keuangan). Kolom `phase`: `dispatch` ditulis SEBELUM penyedia dipanggil
--   (outcome `unknown`, klaim eksekusi satu putaran; pola ADR-015 butir 5), `result` sesudahnya. `attempt_no` = nomor
--   baris catatan per refund (dispatch dan result berurutan).
-- - partner_obligation: `journal_entry_id` NULL dan tanpa `refund_cause_determination_id` (tabelnya belum ada). Jurnal
--   refund belum diposting: gerbang keras TD-131 (tidak ada posting jurnal sebelum kolom rujukan jurnal ada). Kewajiban
--   Ruang Sehat (margin) tidak punya tabel; nilainya = nominal refund dikurangi kewajiban rekanan (DD A14.11 hanya
--   memuat kewajiban rekanan; sisanya dicatat di jurnal saat TD-131 selesai).
--
-- Ketentuan:
-- - Refund dibuat satu per penerimaan dana (UQ) dan satu per pesanan kecuali RF-12/13/14 (UQ parsial, AB-36, KEPUTUSAN-67).
-- - Status refund lahir `processing` lalu hanya mengikuti tabel transisi PRD §3.6/AB-32/AB-35 (trigger rantai versi):
--   processing -> succeeded | failed | needs_review; failed -> processing (Keuangan); needs_review -> succeeded | failed.
-- - Eksekusi: satu `dispatch` per putaran `processing` (trigger), hanya saat refund `processing` (tidak pernah saat
--   `needs_review`, AB-35).
-- - Hak: T dan R rs_app S, I; P rs_app S, I, U; trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95).
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER/FUNCTION baru.
--
-- Modul kritis T1 (pembayaran ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: DD A14.1-A14.4, A14.11-A14.13, §0.4 STD-T/R/P; PRD §3.5 (RF-01, AB-30..AB-36), §3.6, US-805, US-806, US-808;
-- ADR-004, ADR-015 butir 6; KEPUTUSAN-67, KEPUTUSAN-95, KEPUTUSAN-1777.

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225100000) THEN
    RAISE EXCEPTION 'migration order: version 20261225100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. refund (T, DD A14.1).
CREATE TABLE app.refund (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  created_by         uuid        NULL,
  patient_order_id   uuid        NOT NULL,
  payment_receipt_id uuid        NOT NULL,
  payment_attempt_id uuid        NOT NULL,
  refund_case        text        NOT NULL,
  liability_group    text        NOT NULL,
  amount_idr         bigint      NOT NULL,
  CONSTRAINT pk_refund PRIMARY KEY (id),
  CONSTRAINT fk_refund_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_refund_receipt
    FOREIGN KEY (payment_receipt_id, payment_attempt_id, patient_order_id)
    REFERENCES app.payment_receipt (id, payment_attempt_id, patient_order_id),
  -- Satu refund per penerimaan dana (DD A14.1).
  CONSTRAINT uq_refund_payment_receipt_id UNIQUE (payment_receipt_id),
  -- Sasaran FK komposit kewajiban rekanan: kelompok penanggung kewajiban sama dengan refund.
  CONSTRAINT uq_refund_id_liability_group UNIQUE (id, liability_group),
  CONSTRAINT ck_refund_refund_case CHECK (refund_case IN
    ('rf_01','rf_04','rf_05','rf_06','rf_07','rf_08','rf_09','rf_10','rf_12','rf_13','rf_14','rf_15','rf_16','rf_17',
     'rf_18')),
  CONSTRAINT ck_refund_liability_group CHECK (liability_group IN
    ('patient_cancellation','partner_cause','platform_cause','courier_cause','pending_determination')),
  CONSTRAINT ck_refund_rf_18_pending CHECK ((refund_case = 'rf_18') = (liability_group = 'pending_determination')),
  CONSTRAINT ck_refund_rf_01_patient_cancellation CHECK (
    (refund_case = 'rf_01') = (liability_group = 'patient_cancellation')),
  CONSTRAINT ck_refund_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999)
);
-- Satu refund per pesanan kecuali RF-12/13/14 (AB-36, KEPUTUSAN-67).
CREATE UNIQUE INDEX uqp_refund_patient_order_id
  ON app.refund (patient_order_id) WHERE refund_case NOT IN ('rf_12','rf_13','rf_14');
CREATE INDEX ix_refund_patient_order_id ON app.refund (patient_order_id);
CREATE INDEX ix_refund_created_by ON app.refund (created_by) WHERE created_by IS NOT NULL;  -- pelayan FK
CREATE INDEX ix_refund_payment_attempt_id ON app.refund (payment_attempt_id);                -- pelayan FK
COMMENT ON TABLE app.refund IS 'class:T module:pembayaran';

REVOKE ALL ON app.refund FROM PUBLIC;
GRANT SELECT, INSERT ON app.refund TO rs_app;

CREATE TRIGGER tg_refund_reject_ud
  BEFORE UPDATE OR DELETE ON app.refund
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_refund_reject_truncate
  BEFORE TRUNCATE ON app.refund
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Refund hanya atas dana yang sah dikembalikan (US-806 AC1-AC3): nominal tidak melebihi dana yang diterima; RF-01 hanya
-- atas penerimaan `captured` pesanan "Dibatalkan pasien" dan paling banyak harga layanan terkunci tanpa biaya transaksi;
-- RF-12/13/14 atas penerimaan duplicate/late_unavailable/amount_mismatch; kasus lain atas penerimaan `captured`.
CREATE FUNCTION app.fn_refund_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_outcome  text;
  v_received bigint;
  v_status   text;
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
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_refund_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_refund_guard() IS
  'Refund hanya atas dana yang sah dikembalikan: nominal, hasil penerimaan per kasus, RF-01 atas pesanan dibatalkan pasien (US-806, AB-34)';
CREATE TRIGGER tg_refund_guard
  BEFORE INSERT ON app.refund
  FOR EACH ROW EXECUTE FUNCTION app.fn_refund_guard();

-- 2. refund_status_event (R, DD A14.2): tabel transisi PRD §3.6, AB-32, AB-35 (payment::refund_domain::RefundRules).
CREATE TABLE app.refund_status_event (
  id               uuid        NOT NULL,
  refund_id        uuid        NOT NULL,
  version          integer     NOT NULL,
  from_status      text        NULL,
  to_status        text        NOT NULL,
  reason_code      text        NULL,
  actor_type       text        NOT NULL,
  actor_account_id uuid        NULL,
  correlation_id   uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_refund_status_event PRIMARY KEY (id),
  CONSTRAINT fk_refund_status_event_refund_id FOREIGN KEY (refund_id) REFERENCES app.refund (id),
  CONSTRAINT fk_refund_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_refund_status_event_refund_id_version UNIQUE (refund_id, version),
  CONSTRAINT uq_refund_status_event_refund_version_status UNIQUE (refund_id, version, to_status),
  CONSTRAINT ck_refund_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_refund_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_refund_status_event_version_initial CHECK (version <> 1 OR to_status = 'processing'),
  CONSTRAINT ck_refund_status_event_to_status CHECK (to_status IN ('processing','succeeded','failed','needs_review')),
  CONSTRAINT ck_refund_status_event_from_status_value CHECK (
    from_status IS NULL OR from_status IN ('processing','failed','needs_review')),
  CONSTRAINT ck_refund_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_refund_status_event_actor_type CHECK (actor_type IN ('patient','rs_admin','system')),
  CONSTRAINT ck_refund_status_event_actor_account CHECK (
    (actor_type IN ('patient','rs_admin')) = (actor_account_id IS NOT NULL))
);
CREATE INDEX ix_refund_status_event_actor_account_id
  ON app.refund_status_event (actor_account_id) WHERE actor_account_id IS NOT NULL;
COMMENT ON TABLE app.refund_status_event IS 'class:R module:pembayaran';

REVOKE ALL ON app.refund_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.refund_status_event TO rs_app;

CREATE TRIGGER tg_refund_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.refund_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_refund_status_event_reject_truncate
  BEFORE TRUNCATE ON app.refund_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

CREATE FUNCTION app.fn_refund_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.refund_status_event e WHERE e.refund_id = NEW.refund_id AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.refund_status_event e WHERE e.refund_id = NEW.refund_id ORDER BY e.version DESC LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR (NEW.from_status, NEW.to_status) NOT IN (
                   ('processing','succeeded'), ('processing','failed'), ('processing','needs_review'),
                   ('failed','processing'), ('needs_review','succeeded'), ('needs_review','failed')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_status_event_version_chain',
      MESSAGE = 'ck_refund_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_refund_status_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_refund_status_chain() IS
  'Riwayat status refund: rantai versi (AB-36) dan tabel transisi AB-32/AB-35';
CREATE TRIGGER tg_refund_status_event_chain
  BEFORE INSERT ON app.refund_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_refund_status_chain();

-- 3. refund_state (P, DD A14.3).
CREATE TABLE app.refund_state (
  refund_id  uuid        NOT NULL,
  status     text        NOT NULL,
  version    integer     NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_refund_state PRIMARY KEY (refund_id),
  CONSTRAINT fk_refund_state_refund_id FOREIGN KEY (refund_id) REFERENCES app.refund (id),
  CONSTRAINT fk_refund_state_refund_id_version_status
    FOREIGN KEY (refund_id, version, status) REFERENCES app.refund_status_event (refund_id, version, to_status),
  CONSTRAINT ck_refund_state_status CHECK (status IN ('processing','succeeded','failed','needs_review')),
  CONSTRAINT ck_refund_state_version CHECK (version >= 1)
);
-- Job PB-19 dan antrean Keuangan (AB-35).
CREATE INDEX ix_refund_state_status_updated_at
  ON app.refund_state (status, updated_at) WHERE status IN ('processing','failed','needs_review');
COMMENT ON TABLE app.refund_state IS 'class:P module:pembayaran';

REVOKE ALL ON app.refund_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.refund_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

CREATE TRIGGER tg_refund_state_forward_only
  BEFORE INSERT OR UPDATE ON app.refund_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_state_forward_only('refund_state');

-- 4. refund_execution_attempt (T, DD A14.4; kelas dan kolom `phase` lihat penyimpangan di kepala berkas).
CREATE TABLE app.refund_execution_attempt (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  refund_id         uuid        NOT NULL,
  attempt_no        smallint    NOT NULL,
  phase             text        NOT NULL,
  outcome           text        NOT NULL,
  gateway_refund_ref text       NULL,
  error_code        text        NULL,
  CONSTRAINT pk_refund_execution_attempt PRIMARY KEY (id),
  CONSTRAINT fk_refund_execution_attempt_refund_id FOREIGN KEY (refund_id) REFERENCES app.refund (id),
  CONSTRAINT uq_refund_execution_attempt_refund_id_attempt_no UNIQUE (refund_id, attempt_no),
  CONSTRAINT ck_refund_execution_attempt_attempt_no CHECK (attempt_no BETWEEN 1 AND 1000),
  CONSTRAINT ck_refund_execution_attempt_phase CHECK (phase IN ('dispatch','result')),
  CONSTRAINT ck_refund_execution_attempt_outcome CHECK (outcome IN ('accepted','succeeded','failed','unknown')),
  CONSTRAINT ck_refund_execution_attempt_dispatch_blank CHECK (
    phase = 'result' OR (outcome = 'unknown' AND gateway_refund_ref IS NULL AND error_code IS NULL)),
  CONSTRAINT ck_refund_execution_attempt_gateway_refund_ref CHECK (
    gateway_refund_ref IS NULL OR gateway_refund_ref ~ '^[!-~]{1,128}$'),
  CONSTRAINT ck_refund_execution_attempt_error_code CHECK (error_code IS NULL OR error_code ~ '^[a-z][a-z0-9_]{0,63}$')
);
COMMENT ON TABLE app.refund_execution_attempt IS 'class:T module:pembayaran';

REVOKE ALL ON app.refund_execution_attempt FROM PUBLIC;
GRANT SELECT, INSERT ON app.refund_execution_attempt TO rs_app;

CREATE TRIGGER tg_refund_execution_attempt_reject_ud
  BEFORE UPDATE OR DELETE ON app.refund_execution_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_refund_execution_attempt_reject_truncate
  BEFORE TRUNCATE ON app.refund_execution_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Nomor catatan berurutan per refund; `dispatch` hanya saat refund `processing` dan belum ada catatan sejak refund
-- memasuki `processing` (satu putaran eksekusi per masuk, AB-35: tidak pernah saat `needs_review`). Proyeksi dikunci
-- FOR SHARE sehingga perpindahan status bersamaan berurutan dengan penulisan catatan.
CREATE FUNCTION app.fn_refund_execution_attempt_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status  text;
  v_since   timestamptz;
  v_max     smallint;
BEGIN
  SELECT s.status, s.updated_at INTO v_status, v_since
    FROM app.refund_state s WHERE s.refund_id = NEW.refund_id FOR SHARE;
  IF v_status IS NULL THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_execution_attempt_refund_state',
      MESSAGE = 'ck_refund_execution_attempt_refund_state: a refund execution requires a refund with a status';
  END IF;
  SELECT coalesce(max(a.attempt_no), 0) INTO v_max FROM app.refund_execution_attempt a WHERE a.refund_id = NEW.refund_id;
  IF NEW.attempt_no <> v_max + 1 THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_execution_attempt_sequence',
      MESSAGE = 'ck_refund_execution_attempt_sequence: attempt numbers follow one another per refund';
  END IF;
  IF NEW.phase = 'dispatch' THEN
    IF v_status <> 'processing' OR EXISTS (
         SELECT 1 FROM app.refund_execution_attempt a WHERE a.refund_id = NEW.refund_id AND a.created_at >= v_since) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_execution_attempt_dispatch',
        MESSAGE = 'ck_refund_execution_attempt_dispatch: dispatch needs a processing refund not yet dispatched in this round';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_refund_execution_attempt_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_refund_execution_attempt_guard() IS
  'Catatan eksekusi refund: nomor berurutan, satu dispatch per putaran processing, tidak pernah saat needs_review (AB-35)';
CREATE TRIGGER tg_refund_execution_attempt_guard
  BEFORE INSERT ON app.refund_execution_attempt
  FOR EACH ROW EXECUTE FUNCTION app.fn_refund_execution_attempt_guard();

-- 5. partner_obligation (T, DD A14.11): kewajiban pengembalian rekanan (AB-34), dicatat saat refund dibuat.
CREATE TABLE app.partner_obligation (
  id              uuid        NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  created_by      uuid        NULL,
  refund_id       uuid        NOT NULL,
  partner_id      uuid        NOT NULL,
  liability_group text        NOT NULL,
  amount_idr      bigint      NOT NULL,
  journal_entry_id uuid       NULL,
  CONSTRAINT pk_partner_obligation PRIMARY KEY (id),
  CONSTRAINT fk_partner_obligation_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_obligation_refund FOREIGN KEY (refund_id, liability_group)
    REFERENCES app.refund (id, liability_group),
  CONSTRAINT fk_partner_obligation_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT fk_partner_obligation_journal_entry_id FOREIGN KEY (journal_entry_id) REFERENCES app.journal_entry (id),
  CONSTRAINT uq_partner_obligation_refund_id_partner_id UNIQUE (refund_id, partner_id),
  CONSTRAINT ck_partner_obligation_liability_group CHECK (
    liability_group IN ('patient_cancellation','partner_cause','platform_cause')),
  CONSTRAINT ck_partner_obligation_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999)
);
CREATE INDEX ix_partner_obligation_partner_id_created_at ON app.partner_obligation (partner_id, created_at);
CREATE INDEX ix_partner_obligation_created_by ON app.partner_obligation (created_by) WHERE created_by IS NOT NULL;
CREATE INDEX ix_partner_obligation_journal_entry_id
  ON app.partner_obligation (journal_entry_id) WHERE journal_entry_id IS NOT NULL;
COMMENT ON TABLE app.partner_obligation IS 'class:T module:pembayaran';

REVOKE ALL ON app.partner_obligation FROM PUBLIC;
GRANT SELECT, INSERT ON app.partner_obligation TO rs_app;

CREATE TRIGGER tg_partner_obligation_reject_ud
  BEFORE UPDATE OR DELETE ON app.partner_obligation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_partner_obligation_reject_truncate
  BEFORE TRUNCATE ON app.partner_obligation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Kewajiban tidak melebihi nominal refund dan ditujukan ke rekanan pesanan itu.
CREATE FUNCTION app.fn_partner_obligation_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.refund r JOIN app.patient_order o ON o.id = r.patient_order_id
        WHERE r.id = NEW.refund_id AND o.partner_id = NEW.partner_id AND NEW.amount_idr <= r.amount_idr) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_matches_refund',
      MESSAGE = 'ck_partner_obligation_matches_refund: the obligation belongs to the order partner and cannot exceed the refund';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_partner_obligation_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_partner_obligation_guard() IS
  'Kewajiban rekanan: rekanan pesanan dan tidak melebihi nominal refund (AB-34)';
CREATE TRIGGER tg_partner_obligation_guard
  BEFORE INSERT ON app.partner_obligation
  FOR EACH ROW EXECUTE FUNCTION app.fn_partner_obligation_guard();

-- 6. partner_obligation_status_event (R, DD A14.12): open -> settled dengan rujukan bukti (US-808 AC5).
CREATE TABLE app.partner_obligation_status_event (
  id                    uuid        NOT NULL,
  partner_obligation_id uuid        NOT NULL,
  version               integer     NOT NULL,
  from_status           text        NULL,
  to_status             text        NOT NULL,
  reason_code           text        NULL,
  evidence_reference    text        NULL,
  actor_type            text        NOT NULL,
  actor_account_id      uuid        NULL,
  correlation_id        uuid        NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_partner_obligation_status_event PRIMARY KEY (id),
  CONSTRAINT fk_partner_obligation_status_event_obligation
    FOREIGN KEY (partner_obligation_id) REFERENCES app.partner_obligation (id),
  CONSTRAINT fk_partner_obligation_status_event_actor_account_id
    FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_partner_obligation_status_event_obligation_version UNIQUE (partner_obligation_id, version),
  CONSTRAINT uq_partner_obligation_status_event_obligation_version_status
    UNIQUE (partner_obligation_id, version, to_status),
  CONSTRAINT ck_partner_obligation_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_partner_obligation_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_partner_obligation_status_event_version_initial CHECK (version <> 1 OR to_status = 'open'),
  CONSTRAINT ck_partner_obligation_status_event_to_status CHECK (to_status IN ('open','settled')),
  CONSTRAINT ck_partner_obligation_status_event_from_status_value CHECK (from_status IS NULL OR from_status = 'open'),
  CONSTRAINT ck_partner_obligation_status_event_reason_code CHECK (
    reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_partner_obligation_status_event_evidence CHECK (
    to_status <> 'settled' OR (evidence_reference IS NOT NULL AND char_length(btrim(evidence_reference)) BETWEEN 1 AND 200)),
  CONSTRAINT ck_partner_obligation_status_event_actor_type CHECK (actor_type IN ('rs_admin','system')),
  CONSTRAINT ck_partner_obligation_status_event_actor_account CHECK (
    (actor_type = 'rs_admin') = (actor_account_id IS NOT NULL))
);
CREATE INDEX ix_partner_obligation_status_event_actor_account_id
  ON app.partner_obligation_status_event (actor_account_id) WHERE actor_account_id IS NOT NULL;
COMMENT ON TABLE app.partner_obligation_status_event IS 'class:R module:pembayaran';

REVOKE ALL ON app.partner_obligation_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.partner_obligation_status_event TO rs_app;

CREATE TRIGGER tg_partner_obligation_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.partner_obligation_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_partner_obligation_status_event_reject_truncate
  BEFORE TRUNCATE ON app.partner_obligation_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

CREATE FUNCTION app.fn_partner_obligation_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner_obligation_status_event e
              WHERE e.partner_obligation_id = NEW.partner_obligation_id AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.partner_obligation_status_event e
   WHERE e.partner_obligation_id = NEW.partner_obligation_id ORDER BY e.version DESC LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR (NEW.from_status, NEW.to_status) NOT IN (('open','settled')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_status_event_version_chain',
      MESSAGE = 'ck_partner_obligation_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_partner_obligation_status_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_partner_obligation_status_chain() IS
  'Riwayat status kewajiban rekanan: rantai versi dan transisi open -> settled (US-808 AC5)';
CREATE TRIGGER tg_partner_obligation_status_event_chain
  BEFORE INSERT ON app.partner_obligation_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_partner_obligation_status_chain();

-- 7. partner_obligation_state (P, DD A14.13).
CREATE TABLE app.partner_obligation_state (
  partner_obligation_id uuid        NOT NULL,
  status                text        NOT NULL,
  version               integer     NOT NULL,
  updated_at            timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_partner_obligation_state PRIMARY KEY (partner_obligation_id),
  CONSTRAINT fk_partner_obligation_state_obligation
    FOREIGN KEY (partner_obligation_id) REFERENCES app.partner_obligation (id),
  CONSTRAINT fk_partner_obligation_state_obligation_version_status
    FOREIGN KEY (partner_obligation_id, version, status)
    REFERENCES app.partner_obligation_status_event (partner_obligation_id, version, to_status),
  CONSTRAINT ck_partner_obligation_state_status CHECK (status IN ('open','settled')),
  CONSTRAINT ck_partner_obligation_state_version CHECK (version >= 1)
);
CREATE INDEX ix_partner_obligation_state_status_updated_at
  ON app.partner_obligation_state (status, updated_at) WHERE status = 'open';
COMMENT ON TABLE app.partner_obligation_state IS 'class:P module:pembayaran';

REVOKE ALL ON app.partner_obligation_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_obligation_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

CREATE TRIGGER tg_partner_obligation_state_forward_only
  BEFORE INSERT OR UPDATE ON app.partner_obligation_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_state_forward_only('partner_obligation_state');
