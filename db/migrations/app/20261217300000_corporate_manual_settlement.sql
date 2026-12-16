-- Migrasi CR-057 Paket 5B / US-1925 "Catatan penyelesaian kasus khusus dan penutupan manual pesanan" (BR-141, AB-82,
-- UP-80; ADR-036 butir 8; [USER] Q5 = A, KEPUTUSAN-1638, KEPUTUSAN-1639; DD A22 baris b2b_manual_settlement_note dan
-- corporate_order_manual_closure; docs/05-physical-schema.md §16 baris 5B). Modul korporat.
--
-- Tabel baru:
--   b2b_manual_settlement_note (T, b2b_manual_note): catatan penyelesaian kasus khusus yang dikerjakan di luar aplikasi.
--   b2b_manual_settlement_note_decision (T, b2b_manual_note_dec): keputusan orang kedua atas satu catatan.
--   corporate_order_manual_closure (T, co_manual_closure): pengajuan penutupan manual pesanan sesudah bayar.
--   corporate_order_manual_closure_decision (T, co_manual_closure_dec): keputusan orang kedua atas satu pengajuan.
-- Perubahan tabel lama:
--   data_key: CHECK wadah ditambah 'manual_settlement_note' dan 'order_manual_closure' (DD §0.7, §16.1 5B).
--   corporate_order_status_event, corporate_order_state: CHECK status ditambah 'closed_manually' (KEPUTUSAN-1639),
--     trigger penjaga baru tg_co_status_event_closed_manually.
--   b2b_payment_receipt: UQ (id, b2b_invoice_id, corporate_client_id) sebagai sasaran FK komposit catatan.
--
-- Ketentuan:
-- - Immutable (ADR-004): keempat tabel hanya INSERT; persetujuan dan penolakan adalah baris keputusan, koreksi catatan
--   adalah catatan pembalik (reverses_id) yang juga diputuskan orang kedua (US-1925 AC4). Catatan tidak mengubah status
--   invoice atau pesanan dan tidak memindahkan uang (AC1).
-- - Empat mata (AC2, AC7): pemutus bukan pencatat/pengaju. Ditegakkan aplikasi (3147) DAN database: FK komposit
--   (catatan, pencatat) / (pengajuan, pengaju) ke baris asal + CHECK pemutus <> pencatat (pola A5.5).
-- - Teks bebas (ringkasan penyelesaian, alasan penutupan) dapat memuat nama orang: terenkripsi per wadah baru dengan FK
--   komposit wadah (DD §0.2, ADR-013). Bukti = stored_file (bucket claim_evidence, ADR-018), hanya Keuangan yang membuka.
-- - Pengajuan penutupan hanya dari Lunas, menunggu jadwal atau Terjadwal pada versi status terkini (FK komposit ke
--   riwayat status + penjaga yang mengunci proyeksi pesanan FOR UPDATE, kode aplikasi 3156); satu pengajuan menunggu per
--   pesanan (penjaga yang sama, 3157; keputusan DBA §16.3: penjaga di transaksi yang mengunci corporate_order_state).
-- - Status closed_manually (AC8): hanya dari paid_awaiting_schedule/scheduled, pelaku rs_admin = penyetuju keputusan
--   approved atas pengajuan pesanan itu pada versi asal yang sama; terminal (tidak ada event sesudahnya). CHECK status
--   diganti DROP + ADD NOT VALID lalu VALIDATE (§11.3; baris T/R tidak di-UPDATE).
-- - Pembalik catatan: hanya atas catatan asal yang disetujui dan bukan pembalik, salinan jenis kasus, invoice,
--   perusahaan, penerimaan, nominal, dan pihak terkait sama dengan asal; paling banyak satu pembalik hidup (menunggu atau
--   disetujui). Serialisasi lewat advisory lock transaksi per catatan asal (baris T tidak dapat dikunci rs_app).
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95). Pekerja privasi hanya membaca id dan
--   data_key_id (shred lewat DEK).
-- - Kunci (§11.3): CREATE TABLE baru; ALTER CHECK pada data_key dan tabel pesanan (NOT VALID lalu VALIDATE); UQ baru
--   pada b2b_payment_receipt (tabel kecil, SHARE lock singkat).
--
-- Modul kritis T1 (file migrasi ADR-008; penagihan ADR-015/ADR-036; enkripsi ADR-013): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217300000) THEN
    RAISE EXCEPTION 'migration order: version 20261217300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 0. Perluasan (expand §11.3): dua wadah DEK baru (DD §0.7, §16.1 5B). Hanya menambah nilai.
ALTER TABLE app.data_key
  DROP CONSTRAINT ck_data_key_container_type,
  ADD CONSTRAINT ck_data_key_container_type CHECK (container_type IN
    ('consultation_chat','consultation_clinical','lab_result','identity_document','claim',
     'integration_client','partner_bank_account','complaint_ticket','data_subject_request','status_note',
     'corporate_access_recovery','manual_settlement_note','order_manual_closure')) NOT VALID;
ALTER TABLE app.data_key VALIDATE CONSTRAINT ck_data_key_container_type;

-- Status pesanan korporat "Ditutup manual" (UP-80 CR-057, KEPUTUSAN-1639).
ALTER TABLE app.corporate_order_status_event
  DROP CONSTRAINT ck_co_status_event_to_status,
  ADD CONSTRAINT ck_co_status_event_to_status CHECK (to_status IN
    ('awaiting_payment','paid_awaiting_schedule','scheduled','completed','cancelled','closed_manually')) NOT VALID,
  DROP CONSTRAINT ck_co_status_event_from_status_value,
  ADD CONSTRAINT ck_co_status_event_from_status_value CHECK (from_status IS NULL OR from_status IN
    ('awaiting_payment','paid_awaiting_schedule','scheduled','completed','cancelled','closed_manually')) NOT VALID;
ALTER TABLE app.corporate_order_status_event VALIDATE CONSTRAINT ck_co_status_event_to_status;
ALTER TABLE app.corporate_order_status_event VALIDATE CONSTRAINT ck_co_status_event_from_status_value;
ALTER TABLE app.corporate_order_state
  DROP CONSTRAINT ck_co_state_status,
  ADD CONSTRAINT ck_co_state_status CHECK (status IN
    ('awaiting_payment','paid_awaiting_schedule','scheduled','completed','cancelled','closed_manually')) NOT VALID;
ALTER TABLE app.corporate_order_state VALIDATE CONSTRAINT ck_co_state_status;

-- Sasaran FK komposit catatan atas penerimaan dana (invoice dan perusahaan sama dengan penerimaan).
ALTER TABLE app.b2b_payment_receipt
  ADD CONSTRAINT uq_b2b_pay_receipt_id_invoice_client UNIQUE (id, b2b_invoice_id, corporate_client_id);

-- 1. b2b_manual_settlement_note (T).
CREATE TABLE app.b2b_manual_settlement_note (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NOT NULL,
  case_kind               text        NOT NULL,
  b2b_invoice_id          uuid        NULL,
  corporate_client_id     uuid        NULL,
  b2b_payment_receipt_id  uuid        NULL,
  amount_idr              bigint      NOT NULL,
  counterparty_kind       text        NOT NULL,
  summary_enc             bytea       NOT NULL,
  data_key_id             uuid        NOT NULL,
  evidence_stored_file_id uuid        NOT NULL,
  reverses_id             uuid        NULL,
  CONSTRAINT pk_b2b_manual_settlement_note PRIMARY KEY (id),
  CONSTRAINT fk_b2b_manual_note_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Invoice dan perusahaan bersama (tenant sama dengan invoice); NULL untuk dana tanpa invoice (DD A22).
  CONSTRAINT fk_b2b_manual_note_invoice_client
    FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice (id, corporate_client_id),
  CONSTRAINT fk_b2b_manual_note_receipt_invoice_client
    FOREIGN KEY (b2b_payment_receipt_id, b2b_invoice_id, corporate_client_id)
    REFERENCES app.b2b_payment_receipt (id, b2b_invoice_id, corporate_client_id),
  -- DEK milik wadah catatan ini (DD §0.2 FK komposit wadah); satu DEK satu catatan.
  CONSTRAINT fk_b2b_manual_note_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_b2b_manual_note_data_key_id UNIQUE (data_key_id),
  CONSTRAINT fk_b2b_manual_note_evidence_stored_file_id
    FOREIGN KEY (evidence_stored_file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_b2b_manual_note_evidence_stored_file_id UNIQUE (evidence_stored_file_id),
  CONSTRAINT fk_b2b_manual_note_reverses_id FOREIGN KEY (reverses_id) REFERENCES app.b2b_manual_settlement_note (id),
  -- Sasaran FK komposit keputusan (pemisahan tugas di database, US-1925 AC2).
  CONSTRAINT uq_b2b_manual_note_id_created_by UNIQUE (id, created_by),
  CONSTRAINT ck_b2b_manual_note_case_kind CHECK (case_kind IN
    ('duplicate_payment','amount_mismatch','after_cancellation','split_failed','post_payment_settlement')),
  CONSTRAINT ck_b2b_manual_note_counterparty_kind CHECK (counterparty_kind IN ('company','partner','gateway')),
  CONSTRAINT ck_b2b_manual_note_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999),
  CONSTRAINT ck_b2b_manual_note_invoice_client CHECK ((b2b_invoice_id IS NULL) = (corporate_client_id IS NULL)),
  CONSTRAINT ck_b2b_manual_note_receipt_invoice CHECK (b2b_payment_receipt_id IS NULL OR b2b_invoice_id IS NOT NULL),
  CONSTRAINT ck_b2b_manual_note_summary_enc_format CHECK (
    summary_enc IS NULL OR (octet_length(summary_enc) >= 29 AND get_byte(summary_enc, 0) = 1)),
  CONSTRAINT ck_b2b_manual_note_reverses_other CHECK (reverses_id IS DISTINCT FROM id)
);
-- Daftar Keuangan terbaru dulu; pelayan FK invoice, penerimaan, dan pembalik.
CREATE INDEX ix_b2b_manual_note_created_at_id ON app.b2b_manual_settlement_note (created_at DESC, id DESC);
CREATE INDEX ix_b2b_manual_note_b2b_invoice_id_corporate_client_id
  ON app.b2b_manual_settlement_note (b2b_invoice_id, corporate_client_id);
CREATE INDEX ix_b2b_manual_note_b2b_payment_receipt_id ON app.b2b_manual_settlement_note (b2b_payment_receipt_id);
CREATE INDEX ix_b2b_manual_note_reverses_id ON app.b2b_manual_settlement_note (reverses_id);
COMMENT ON TABLE app.b2b_manual_settlement_note IS 'class:T module:korporat alias:b2b_manual_note';

REVOKE ALL ON app.b2b_manual_settlement_note FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_manual_settlement_note TO rs_app;
GRANT SELECT (id, data_key_id) ON app.b2b_manual_settlement_note TO rs_privacy_worker;

CREATE TRIGGER tg_b2b_manual_note_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_manual_settlement_note
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_manual_note_reject_truncate
  BEFORE TRUNCATE ON app.b2b_manual_settlement_note
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. b2b_manual_settlement_note_decision (T).
CREATE TABLE app.b2b_manual_settlement_note_decision (
  id                            uuid        NOT NULL,
  created_at                    timestamptz NOT NULL DEFAULT now(),
  created_by                    uuid        NOT NULL,
  b2b_manual_settlement_note_id uuid        NOT NULL,
  decision                      text        NOT NULL,
  entered_by                    uuid        NOT NULL,
  CONSTRAINT pk_b2b_manual_settlement_note_decision PRIMARY KEY (id),
  CONSTRAINT fk_b2b_manual_note_dec_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Pencatat disalin dan diikat ke catatan (pemisahan tugas, US-1925 AC2).
  CONSTRAINT fk_b2b_manual_note_dec_note_entered_by
    FOREIGN KEY (b2b_manual_settlement_note_id, entered_by) REFERENCES app.b2b_manual_settlement_note (id, created_by),
  -- Satu keputusan per catatan (keputusan pertama menang, AB-36); juga pelayan FK.
  CONSTRAINT uq_b2b_manual_note_dec_b2b_manual_settlement_note_id UNIQUE (b2b_manual_settlement_note_id),
  CONSTRAINT ck_b2b_manual_note_dec_decision CHECK (decision IN ('approved','rejected')),
  CONSTRAINT ck_b2b_manual_note_dec_four_eyes CHECK (created_by <> entered_by)
);
COMMENT ON TABLE app.b2b_manual_settlement_note_decision IS 'class:T module:korporat alias:b2b_manual_note_dec';

REVOKE ALL ON app.b2b_manual_settlement_note_decision FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_manual_settlement_note_decision TO rs_app;

CREATE TRIGGER tg_b2b_manual_note_dec_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_manual_settlement_note_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_manual_note_dec_reject_truncate
  BEFORE TRUNCATE ON app.b2b_manual_settlement_note_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Penjaga catatan pembalik (AC4, ADR-004): asal disetujui dan bukan pembalik, isi pokok sama, satu pembalik hidup.
CREATE FUNCTION app.fn_b2b_manual_note_reversal_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  o app.b2b_manual_settlement_note%ROWTYPE;
BEGIN
  IF NEW.reverses_id IS NULL THEN
    RETURN NEW;
  END IF;
  -- Pembalik bersamaan atas asal yang sama berurutan (baris T tidak dapat dikunci FOR UPDATE oleh rs_app).
  PERFORM pg_advisory_xact_lock(hashtextextended('b2b_manual_settlement_note:' || NEW.reverses_id::text, 0));
  SELECT * INTO o FROM app.b2b_manual_settlement_note n WHERE n.id = NEW.reverses_id;
  IF NOT FOUND OR o.reverses_id IS NOT NULL
     OR NOT EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note_decision d
                     WHERE d.b2b_manual_settlement_note_id = o.id AND d.decision = 'approved') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_manual_note_reverses_approved',
      MESSAGE = 'ck_b2b_manual_note_reverses_approved: only an approved original note can be reversed';
  END IF;
  IF NEW.case_kind IS DISTINCT FROM o.case_kind
     OR NEW.b2b_invoice_id IS DISTINCT FROM o.b2b_invoice_id
     OR NEW.corporate_client_id IS DISTINCT FROM o.corporate_client_id
     OR NEW.b2b_payment_receipt_id IS DISTINCT FROM o.b2b_payment_receipt_id
     OR NEW.amount_idr IS DISTINCT FROM o.amount_idr
     OR NEW.counterparty_kind IS DISTINCT FROM o.counterparty_kind THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_manual_note_reverses_same_case',
      MESSAGE = 'ck_b2b_manual_note_reverses_same_case: a reversal copies the case of its original note';
  END IF;
  IF EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note r
              WHERE r.reverses_id = NEW.reverses_id
                AND NOT EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note_decision d
                                 WHERE d.b2b_manual_settlement_note_id = r.id AND d.decision = 'rejected')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_manual_note_reverses_once',
      MESSAGE = 'ck_b2b_manual_note_reverses_once: the original note already has a pending or approved reversal';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_manual_note_reversal_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_manual_note_reversal_guard() IS
  'Catatan pembalik hanya atas catatan asal yang disetujui dan bukan pembalik, menyalin kasus asal, paling banyak satu pembalik hidup (US-1925 AC4, ADR-004)';
CREATE TRIGGER tg_b2b_manual_note_reversal_guard
  BEFORE INSERT ON app.b2b_manual_settlement_note
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_manual_note_reversal_guard();

-- 3. corporate_order_manual_closure (T).
CREATE TABLE app.corporate_order_manual_closure (
  id                            uuid        NOT NULL,
  created_at                    timestamptz NOT NULL DEFAULT now(),
  requested_by                  uuid        NOT NULL,
  corporate_order_id            uuid        NOT NULL,
  corporate_client_id           uuid        NOT NULL,
  from_status                   text        NOT NULL,
  from_version                  integer     NOT NULL,
  reason_enc                    bytea       NOT NULL,
  data_key_id                   uuid        NOT NULL,
  b2b_manual_settlement_note_id uuid        NULL,
  CONSTRAINT pk_corporate_order_manual_closure PRIMARY KEY (id),
  CONSTRAINT fk_co_manual_closure_requested_by FOREIGN KEY (requested_by) REFERENCES app.account (id),
  -- Tenant sama dengan pesanan (FK komposit ke uq_corporate_order_id_corporate_client_id).
  CONSTRAINT fk_co_manual_closure_order_client
    FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order (id, corporate_client_id),
  -- Status asal benar-benar pernah menjadi status pesanan pada versi itu.
  CONSTRAINT fk_co_manual_closure_order_version_status
    FOREIGN KEY (corporate_order_id, from_version, from_status)
    REFERENCES app.corporate_order_status_event (corporate_order_id, version, to_status),
  CONSTRAINT fk_co_manual_closure_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_co_manual_closure_data_key_id UNIQUE (data_key_id),
  CONSTRAINT fk_co_manual_closure_b2b_manual_settlement_note_id
    FOREIGN KEY (b2b_manual_settlement_note_id) REFERENCES app.b2b_manual_settlement_note (id),
  -- Sasaran FK komposit keputusan (pemisahan tugas di database, US-1925 AC7).
  CONSTRAINT uq_co_manual_closure_id_requested_by UNIQUE (id, requested_by),
  CONSTRAINT ck_co_manual_closure_from_status CHECK (from_status IN ('paid_awaiting_schedule','scheduled')),
  CONSTRAINT ck_co_manual_closure_from_version CHECK (from_version >= 1),
  CONSTRAINT ck_co_manual_closure_reason_enc_format CHECK (
    reason_enc IS NULL OR (octet_length(reason_enc) >= 29 AND get_byte(reason_enc, 0) = 1))
);
CREATE INDEX ix_co_manual_closure_corporate_order_id_created_at
  ON app.corporate_order_manual_closure (corporate_order_id, created_at DESC);
CREATE INDEX ix_co_manual_closure_created_at_id ON app.corporate_order_manual_closure (created_at DESC, id DESC);
CREATE INDEX ix_co_manual_closure_b2b_manual_settlement_note_id
  ON app.corporate_order_manual_closure (b2b_manual_settlement_note_id);
COMMENT ON TABLE app.corporate_order_manual_closure IS 'class:T module:korporat alias:co_manual_closure';

REVOKE ALL ON app.corporate_order_manual_closure FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_manual_closure TO rs_app;
GRANT SELECT (id, data_key_id) ON app.corporate_order_manual_closure TO rs_privacy_worker;

CREATE TRIGGER tg_co_manual_closure_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_manual_closure
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_co_manual_closure_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_manual_closure
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 4. corporate_order_manual_closure_decision (T).
CREATE TABLE app.corporate_order_manual_closure_decision (
  id                                uuid        NOT NULL,
  created_at                        timestamptz NOT NULL DEFAULT now(),
  corporate_order_manual_closure_id uuid        NOT NULL,
  decision                          text        NOT NULL,
  requested_by                      uuid        NOT NULL,
  decided_by                        uuid        NOT NULL,
  CONSTRAINT pk_corporate_order_manual_closure_decision PRIMARY KEY (id),
  CONSTRAINT fk_co_manual_closure_dec_decided_by FOREIGN KEY (decided_by) REFERENCES app.account (id),
  CONSTRAINT fk_co_manual_closure_dec_closure_requested_by
    FOREIGN KEY (corporate_order_manual_closure_id, requested_by)
    REFERENCES app.corporate_order_manual_closure (id, requested_by),
  CONSTRAINT uq_co_manual_closure_dec_closure_id UNIQUE (corporate_order_manual_closure_id),
  CONSTRAINT ck_co_manual_closure_dec_decision CHECK (decision IN ('approved','rejected')),
  CONSTRAINT ck_co_manual_closure_decision_four_eyes CHECK (decided_by <> requested_by)
);
COMMENT ON TABLE app.corporate_order_manual_closure_decision IS 'class:T module:korporat alias:co_manual_closure_dec';

REVOKE ALL ON app.corporate_order_manual_closure_decision FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_manual_closure_decision TO rs_app;

CREATE TRIGGER tg_co_manual_closure_dec_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_manual_closure_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_co_manual_closure_dec_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_manual_closure_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Penjaga pengajuan (AC5, AC8): proyeksi pesanan dikunci, status dan versi asal = terkini, satu pengajuan menunggu.
CREATE FUNCTION app.fn_co_manual_closure_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status  text;
  v_version integer;
BEGIN
  SELECT s.status, s.version INTO v_status, v_version
    FROM app.corporate_order_state s
   WHERE s.corporate_order_id = NEW.corporate_order_id AND s.corporate_client_id = NEW.corporate_client_id
     FOR UPDATE;
  IF v_status IS DISTINCT FROM NEW.from_status OR v_version IS DISTINCT FROM NEW.from_version THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_manual_closure_current_status',
      MESSAGE = 'ck_co_manual_closure_current_status: a closure request must start from the current order status';
  END IF;
  IF EXISTS (SELECT 1 FROM app.corporate_order_manual_closure c
              WHERE c.corporate_order_id = NEW.corporate_order_id
                AND NOT EXISTS (SELECT 1 FROM app.corporate_order_manual_closure_decision d
                                 WHERE d.corporate_order_manual_closure_id = c.id)) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_manual_closure_one_pending',
      MESSAGE = 'ck_co_manual_closure_one_pending: the order already has a pending closure request';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_manual_closure_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_manual_closure_guard() IS
  'Pengajuan penutupan manual hanya dari status dan versi pesanan terkini, satu pengajuan menunggu per pesanan (US-1925 AC5, AC8; KEPUTUSAN-1639)';
CREATE TRIGGER tg_co_manual_closure_guard
  BEFORE INSERT ON app.corporate_order_manual_closure
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_manual_closure_guard();

-- 5. Penjaga status closed_manually di riwayat status pesanan (AC8, KEPUTUSAN-1639).
CREATE FUNCTION app.fn_co_status_event_closed_manually()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.from_status = 'closed_manually' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_status_event_after_closed_manually',
      MESSAGE = 'ck_co_status_event_after_closed_manually: closed_manually is terminal';
  END IF;
  IF NEW.to_status = 'closed_manually' AND (
       NEW.from_status IS NULL
       OR NEW.from_status NOT IN ('paid_awaiting_schedule','scheduled')
       OR NEW.actor_type IS DISTINCT FROM 'rs_admin'
       OR NOT EXISTS (
            SELECT 1 FROM app.corporate_order_manual_closure c
              JOIN app.corporate_order_manual_closure_decision d ON d.corporate_order_manual_closure_id = c.id
             WHERE c.corporate_order_id = NEW.corporate_order_id
               AND c.from_status = NEW.from_status
               AND c.from_version = NEW.version - 1
               AND d.decision = 'approved'
               AND d.decided_by = NEW.actor_account_id)) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_status_event_closed_manually',
      MESSAGE = 'ck_co_status_event_closed_manually: closed_manually requires a matching approved closure decision';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_status_event_closed_manually() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_status_event_closed_manually() IS
  'Ditutup manual hanya dari Lunas, menunggu jadwal/Terjadwal oleh penyetuju keputusan approved yang cocok; terminal (US-1925 AC8, KEPUTUSAN-1639)';
CREATE TRIGGER tg_co_status_event_closed_manually
  BEFORE INSERT ON app.corporate_order_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_status_event_closed_manually();
