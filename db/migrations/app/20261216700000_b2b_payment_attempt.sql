-- db/migrations/app/20261216700000_b2b_payment_attempt.sql
-- CR-057 Paket 3A/3B (ADR-036 butir 2, 6, 7, 11; US-1921, US-1922; DD A22; docs/05-physical-schema.md §16.1 baris 3A dan
-- 3B, §16.2): percobaan pembayaran invoice korporat lewat DOKU Checkout dengan instruksi split ke rekening settlement
-- klinik, penerimaan dana, tangkapan pelunas, dan penggantian isi penjaga status invoice.
--
-- Tabel (modul korporat, submodul corporate/billing; alias §16.3):
--   b2b_payment_attempt (T, b2b_pay_attempt), b2b_payment_attempt_gateway_ref (T, b2b_pay_attempt_ref),
--   b2b_payment_attempt_status_event (R, b2b_pay_attempt_status_event), b2b_payment_attempt_state (P,
--   b2b_pay_attempt_state), b2b_fund_split_instruction_line (T, b2b_split_line), b2b_payment_receipt (T,
--   b2b_pay_receipt), b2b_payment_capture (T, b2b_pay_capture).
--
-- Ketentuan:
-- - Percobaan dan instruksi split ditulis SEBELUM DOKU dipanggil (ADR-015 butir 5, ADR-036 butir 2 dan 6); panggilan DOKU
--   di luar transaksi (KEPUTUSAN-125). Kunci idempotensi dikirim sebagai Request-Id [SRC-1125].
-- - Nominal: invoice_amount_idr = total invoice (trigger), invoice_amount_idr + fee_idr = amount_idr, QRIS fee_idr = 0
--   ([USER] Q1 = B, [SRC-24]); qris_mdr_idr = potongan MDR QRIS dari bagian klinik (0 untuk non-QRIS).
-- - Satu percobaan aktif (created, instruction_issued) per invoice: UQ parsial di proyeksi; pembuatan percobaan mengunci
--   proyeksi invoice FOR UPDATE lebih dulu (urutan kunci sama dengan pembatalan pesanan dan invoice pengganti). Masa
--   berlaku instruksi tidak melewati akhir hari jatuh tempo invoice WIB ([USER] Q2 = A, PB-26); percobaan aktif yang
--   lewat masa berlakunya ditandai expired di transaksi pembuatan percobaan berikutnya (tanpa job).
-- - URL halaman pembayaran TIDAK disimpan (keputusan §16.3): diambil ulang dengan Request-Id yang sama (jawaban ulang
--   DOKU [SRC-1125]); kolom URL terenkripsi tidak dibuat.
-- - payment_method_fee_id merujuk tarif terkunci (DD A6.4, Paket 1C 20261210300000_payment_method_fee.sql): FK deklaratif,
--   dan trigger penjaga memastikan tarif itu segmen korporat dengan kode metode yang sama (ck_b2b_pay_attempt_fee_matches).
-- - gateway_provider 'doku' atau 'doku_simulation' (KEPUTUSAN-1773: DOKU tiruan untuk demo, ditolak start di production);
--   baris percobaan simulasi dengan begitu selalu dapat dibedakan dari percobaan DOKU sungguhan.
-- - Penerimaan dana: satu per percobaan (UQ b2b_payment_attempt_id) karena referensi DOKU per percobaan dibayar sekali
--   (closed amount); field transaksi unik DOKU [TIDAK DIKETAHUI] (TD-125d, TD-639), jadi gateway_transaction_ref
--   disimpan tanpa UQ. Tangkapan: satu per invoice (UQ b2b_invoice_id).
-- - Penjaga invoice (ADR-036 butir 7, 11; KEPUTUSAN-158): isi app.fn_b2b_inv_state_payment_guard() diganti lewat
--   CREATE OR REPLACE tanpa DROP TRIGGER. Cabang lama (alokasi US-1910) dipertahankan; cabang baru: Lunas bila ada
--   tangkapan = total (ck_b2b_inv_state_paid_capture), batal ditolak selama ada percobaan aktif yang belum lewat masa
--   berlaku (ck_b2b_inv_state_cancel_attempt), dan invoice Lunas lewat tangkapan tidak kembali Terbit.
-- - Kanal tunggal (ADR-036 butir 11, review keamanan CR-057 P3): jalur transfer manual US-1910 dan kanal gateway tidak
--   pernah bersama atas satu invoice. Percobaan dan tangkapan ditolak bila ada alokasi hidup
--   (ck_b2b_pay_attempt_no_allocations, ck_b2b_pay_capture_no_allocations); alokasi baru atau yang menjadi Berlaku
--   ditolak bila ada tangkapan atau instruksi aktif (ck_b2b_pay_alloc_gateway_payment, isi
--   app.fn_b2b_pay_alloc_state_limits() diganti); Lunas lewat alokasi ditolak selama ada instruksi aktif
--   (ck_b2b_inv_state_paid_allocations_gateway). Dana gateway yang tiba saat ada alokasi hidup dicatat
--   manual_transfer_present untuk Keuangan. Rute mutasi/alokasi tidak dipasang selama CORPORATE_MANUAL_TRANSFER_ENABLED
--   mati (bawaan).
-- - Hak: T dan R rs_app S, I; P rs_app S, I, U; trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95).
-- - Kunci (§11.3): CREATE TABLE baru; fungsi penjaga diganti (tanpa perubahan tabel b2b_invoice_state).
--
-- Modul kritis T1 (pembayaran ADR-015/ADR-036, file migrasi ADR-008): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261216700000) THEN
    RAISE EXCEPTION 'migration order: version 20261216700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. b2b_payment_attempt (T).
CREATE TABLE app.b2b_payment_attempt (
  id                    uuid        NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  created_by            uuid        NOT NULL,
  b2b_invoice_id        uuid        NOT NULL,
  corporate_client_id   uuid        NOT NULL,
  idempotency_key       uuid        NOT NULL,
  gateway_provider      text        NOT NULL,
  gateway_order_ref     text        NOT NULL,
  method_code           text        NOT NULL,
  payment_method_fee_id uuid        NOT NULL,
  invoice_amount_idr    bigint      NOT NULL,
  fee_idr               bigint      NOT NULL,
  amount_idr            bigint      NOT NULL,
  qris_mdr_idr          bigint      NOT NULL,
  due_minutes           integer     NOT NULL,
  expires_at            timestamptz NOT NULL,
  CONSTRAINT pk_b2b_payment_attempt PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_attempt_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_b2b_pay_attempt_payment_method_fee_id
    FOREIGN KEY (payment_method_fee_id) REFERENCES app.payment_method_fee (id),
  -- Tenant ikut invoice (ADR-028 butir 1).
  CONSTRAINT fk_b2b_pay_attempt_b2b_invoice_id_corporate_client_id
    FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice (id, corporate_client_id),
  CONSTRAINT uq_b2b_pay_attempt_idempotency_key UNIQUE (idempotency_key),
  CONSTRAINT uq_b2b_pay_attempt_gateway_order_ref UNIQUE (gateway_order_ref),
  -- Sasaran FK komposit proyeksi, instruksi split (nominal), penerimaan, dan tangkapan.
  CONSTRAINT uq_b2b_pay_attempt_id_invoice_client UNIQUE (id, b2b_invoice_id, corporate_client_id),
  CONSTRAINT uq_b2b_pay_attempt_id_amount_idr UNIQUE (id, amount_idr),
  CONSTRAINT ck_b2b_pay_attempt_gateway_provider CHECK (gateway_provider IN ('doku','doku_simulation')),
  -- KP-YYMMDD-XXXXXX (16 karakter, di bawah batas 30 order.invoice_number [SRC-1124]; alfabet KEPUTUSAN-1320).
  CONSTRAINT ck_b2b_pay_attempt_gateway_order_ref CHECK (gateway_order_ref ~ '^KP-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  CONSTRAINT ck_b2b_pay_attempt_gateway_order_ref_date CHECK (
    substr(gateway_order_ref, 4, 6) = to_char(created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD')),
  -- Kode metode penyedia (payment.payment_method_types) [SRC-1947]; korporat hanya VA, QRIS, kartu kredit ([USER] P3).
  CONSTRAINT ck_b2b_pay_attempt_method_code CHECK (
    method_code IN ('QRIS','CREDIT_CARD') OR method_code ~ '^VIRTUAL_ACCOUNT_[A-Z0-9_]{1,48}$'),
  CONSTRAINT ck_b2b_pay_attempt_amount CHECK (
    invoice_amount_idr BETWEEN 1 AND 999999999999 AND fee_idr BETWEEN 0 AND 999999999999
    AND amount_idr BETWEEN 1 AND 999999999999 AND invoice_amount_idr + fee_idr = amount_idr),
  CONSTRAINT ck_b2b_pay_attempt_qris_fee CHECK (method_code <> 'QRIS' OR fee_idr = 0),
  CONSTRAINT ck_b2b_pay_attempt_qris_mdr CHECK (
    qris_mdr_idr BETWEEN 0 AND 999999999999 AND (method_code = 'QRIS' OR qris_mdr_idr = 0)),
  -- payment.payment_due_date dalam menit, isian 6 digit [SRC-1947].
  CONSTRAINT ck_b2b_pay_attempt_due_minutes CHECK (due_minutes BETWEEN 1 AND 999999),
  CONSTRAINT ck_b2b_pay_attempt_expires_at CHECK (expires_at > created_at)
);
CREATE INDEX ix_b2b_pay_attempt_b2b_invoice_id_corporate_client_id
  ON app.b2b_payment_attempt (b2b_invoice_id, corporate_client_id);
CREATE INDEX ix_b2b_pay_attempt_created_by ON app.b2b_payment_attempt (created_by);              -- pelayan FK
CREATE INDEX ix_b2b_pay_attempt_payment_method_fee_id ON app.b2b_payment_attempt (payment_method_fee_id); -- pelayan FK
COMMENT ON TABLE app.b2b_payment_attempt IS 'class:T module:korporat alias:b2b_pay_attempt';

REVOKE ALL ON app.b2b_payment_attempt FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_attempt TO rs_app;

CREATE TRIGGER tg_b2b_pay_attempt_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_attempt_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Percobaan baru hanya untuk invoice Terbit tanpa alokasi transfer manual hidup, nominal invoice = total invoice, dan masa
-- berlaku tidak melewati akhir hari jatuh tempo WIB (US-1921 AC1, AC4; PB-26; ADR-036 butir 11). Proyeksi invoice dikunci FOR UPDATE (urutan kunci: invoice dulu).
CREATE FUNCTION app.fn_b2b_pay_attempt_invoice_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status text;
  v_total  bigint;
  v_due    date;
BEGIN
  SELECT s.status INTO v_status FROM app.b2b_invoice_state s
   WHERE s.b2b_invoice_id = NEW.b2b_invoice_id AND s.corporate_client_id = NEW.corporate_client_id FOR UPDATE;
  SELECT i.total_idr, i.due_date INTO v_total, v_due FROM app.b2b_invoice i WHERE i.id = NEW.b2b_invoice_id;
  IF v_status IS DISTINCT FROM 'issued' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_invoice_open',
      MESSAGE = 'ck_b2b_pay_attempt_invoice_open: a payment attempt requires an issued invoice';
  END IF;
  IF NEW.invoice_amount_idr IS DISTINCT FROM v_total THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_invoice_amount',
      MESSAGE = 'ck_b2b_pay_attempt_invoice_amount: invoice_amount_idr must equal the invoice total';
  END IF;
  -- ADR-036 butir 11: invoice yang sedang dialokasikan transfer manual (data lama US-1910) tidak dibayar lewat gateway.
  IF EXISTS (SELECT 1 FROM app.b2b_payment_allocation_state a
        WHERE a.b2b_invoice_id = NEW.b2b_invoice_id
          AND a.status IN ('pending_approval','effective','reversal_pending')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_no_allocations',
      MESSAGE = 'ck_b2b_pay_attempt_no_allocations: an invoice with live manual allocations cannot be paid through the gateway';
  END IF;
  -- Tarif terkunci wajib tarif segmen korporat untuk metode yang sama (US-1921 AC1, ADR-036 butir 5).
  IF NOT EXISTS (SELECT 1 FROM app.payment_method_fee f
                  WHERE f.id = NEW.payment_method_fee_id AND f.segment = 'corporate'
                    AND f.method_code = NEW.method_code AND f.deleted_at IS NULL) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_fee_matches',
      MESSAGE = 'ck_b2b_pay_attempt_fee_matches: the locked fee must be a corporate fee for the same method';
  END IF;
  IF NEW.expires_at > ((v_due + 1)::timestamp AT TIME ZONE 'Asia/Jakarta') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_before_due',
      MESSAGE = 'ck_b2b_pay_attempt_before_due: an instruction must expire by the end of the invoice due date (WIB)';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_pay_attempt_invoice_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_pay_attempt_invoice_guard() IS
  'Percobaan pembayaran korporat hanya untuk invoice Terbit tanpa alokasi transfer manual hidup, nominal = total invoice, berlaku paling lambat akhir hari jatuh tempo WIB (US-1921, PB-26, ADR-036 butir 11)';
CREATE TRIGGER tg_b2b_pay_attempt_invoice_guard
  BEFORE INSERT ON app.b2b_payment_attempt
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_pay_attempt_invoice_guard();

-- 2. b2b_payment_attempt_gateway_ref (T): referensi sesi dari DOKU per percobaan (tanpa URL).
CREATE TABLE app.b2b_payment_attempt_gateway_ref (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  b2b_payment_attempt_id uuid        NOT NULL,
  gateway_session_ref    text        NOT NULL,
  gateway_expires_at     timestamptz NULL,
  CONSTRAINT pk_b2b_payment_attempt_gateway_ref PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_attempt_ref_b2b_payment_attempt_id
    FOREIGN KEY (b2b_payment_attempt_id) REFERENCES app.b2b_payment_attempt (id),
  CONSTRAINT uq_b2b_pay_attempt_ref_b2b_payment_attempt_id UNIQUE (b2b_payment_attempt_id),
  CONSTRAINT ck_b2b_pay_attempt_ref_gateway_session_ref CHECK (
    char_length(gateway_session_ref) BETWEEN 1 AND 256 AND gateway_session_ref ~ '^[!-~]+$')
);
COMMENT ON TABLE app.b2b_payment_attempt_gateway_ref IS 'class:T module:korporat alias:b2b_pay_attempt_ref';

REVOKE ALL ON app.b2b_payment_attempt_gateway_ref FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_attempt_gateway_ref TO rs_app;

CREATE TRIGGER tg_b2b_pay_attempt_ref_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_attempt_gateway_ref
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_attempt_ref_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_attempt_gateway_ref
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. b2b_payment_attempt_status_event (R): created -> instruction_issued | failed | expired | captured;
--    instruction_issued -> captured | expired | failed; expired -> captured (dana terlambat yang tetap diterima DOKU).
CREATE TABLE app.b2b_payment_attempt_status_event (
  id                     uuid        NOT NULL,
  b2b_payment_attempt_id uuid        NOT NULL,
  version                integer     NOT NULL,
  from_status            text        NULL,
  to_status              text        NOT NULL,
  reason_code            text        NULL,
  actor_type             text        NOT NULL,
  actor_account_id       uuid        NULL,
  correlation_id         uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_b2b_payment_attempt_status_event PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_attempt_status_event_attempt_id
    FOREIGN KEY (b2b_payment_attempt_id) REFERENCES app.b2b_payment_attempt (id),
  CONSTRAINT fk_b2b_pay_attempt_status_event_actor_account_id
    FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_b2b_pay_attempt_status_event_attempt_id_version UNIQUE (b2b_payment_attempt_id, version),
  CONSTRAINT uq_b2b_pay_attempt_status_event_attempt_version_status
    UNIQUE (b2b_payment_attempt_id, version, to_status),
  CONSTRAINT ck_b2b_pay_attempt_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_b2b_pay_attempt_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_b2b_pay_attempt_status_event_version_initial CHECK (version <> 1 OR to_status = 'created'),
  CONSTRAINT ck_b2b_pay_attempt_status_event_to_status CHECK (to_status IN
    ('created','instruction_issued','captured','expired','failed')),
  CONSTRAINT ck_b2b_pay_attempt_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('created','instruction_issued','expired')),
  CONSTRAINT ck_b2b_pay_attempt_status_event_reason_code CHECK (
    reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_b2b_pay_attempt_status_event_actor_type CHECK (actor_type IN ('corporate_admin','system')),
  CONSTRAINT ck_b2b_pay_attempt_status_event_actor_account CHECK (
    (actor_type = 'corporate_admin') = (actor_account_id IS NOT NULL))
);
CREATE INDEX ix_b2b_pay_attempt_status_event_actor_account_id
  ON app.b2b_payment_attempt_status_event (actor_account_id);
COMMENT ON TABLE app.b2b_payment_attempt_status_event IS 'class:R module:korporat alias:b2b_pay_attempt_status_event';

REVOKE ALL ON app.b2b_payment_attempt_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_attempt_status_event TO rs_app;

CREATE TRIGGER tg_b2b_pay_attempt_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_attempt_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_attempt_status_event_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_attempt_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi dan tabel transisi percobaan (AB-36). Versi yang sudah ada diputuskan UQ / ON CONFLICT.
CREATE FUNCTION app.fn_b2b_pay_attempt_status_chain()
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
                   ('created','captured'), ('instruction_issued','captured'), ('instruction_issued','expired'),
                   ('instruction_issued','failed'), ('expired','captured')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_attempt_status_event_version_chain',
      MESSAGE = 'ck_b2b_pay_attempt_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_pay_attempt_status_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_pay_attempt_status_chain() IS
  'Riwayat status percobaan pembayaran korporat: rantai versi (AB-36) dan tabel transisi (ADR-036 butir 6)';
CREATE TRIGGER tg_b2b_pay_attempt_status_event_chain
  BEFORE INSERT ON app.b2b_payment_attempt_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_pay_attempt_status_chain();

-- 4. b2b_payment_attempt_state (P): STD-P + invoice (FK komposit ke baris T) untuk satu percobaan aktif per invoice.
CREATE TABLE app.b2b_payment_attempt_state (
  b2b_payment_attempt_id uuid        NOT NULL,
  status                 text        NOT NULL,
  version                integer     NOT NULL,
  b2b_invoice_id         uuid        NOT NULL,
  corporate_client_id    uuid        NOT NULL,
  updated_at             timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_b2b_payment_attempt_state PRIMARY KEY (b2b_payment_attempt_id),
  CONSTRAINT fk_b2b_pay_attempt_state_attempt
    FOREIGN KEY (b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id)
    REFERENCES app.b2b_payment_attempt (id, b2b_invoice_id, corporate_client_id),
  CONSTRAINT fk_b2b_pay_attempt_state_attempt_id_version_status
    FOREIGN KEY (b2b_payment_attempt_id, version, status)
    REFERENCES app.b2b_payment_attempt_status_event (b2b_payment_attempt_id, version, to_status),
  CONSTRAINT ck_b2b_pay_attempt_state_status CHECK (status IN
    ('created','instruction_issued','captured','expired','failed')),
  CONSTRAINT ck_b2b_pay_attempt_state_version CHECK (version >= 1)
);
-- Satu percobaan aktif per invoice (US-1921 AC6, §16.2 uqp_b2b_pay_attempt_state_active).
CREATE UNIQUE INDEX uqp_b2b_pay_attempt_state_active
  ON app.b2b_payment_attempt_state (b2b_invoice_id) WHERE status IN ('created','instruction_issued');
CREATE INDEX ix_b2b_pay_attempt_state_b2b_invoice_id ON app.b2b_payment_attempt_state (b2b_invoice_id);
COMMENT ON TABLE app.b2b_payment_attempt_state IS 'class:P module:korporat alias:b2b_pay_attempt_state';

REVOKE ALL ON app.b2b_payment_attempt_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.b2b_payment_attempt_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Maju saja (fungsi bersama US-1910, KEPUTUSAN-1032).
CREATE TRIGGER tg_b2b_pay_attempt_state_forward_only
  BEFORE INSERT OR UPDATE ON app.b2b_payment_attempt_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_state_forward_only('b2b_pay_attempt_state');

-- 5. b2b_fund_split_instruction_line (T): instruksi split per percobaan (pola DD A12.7), bagian klinik FIX.
CREATE TABLE app.b2b_fund_split_instruction_line (
  id                         uuid        NOT NULL,
  created_at                 timestamptz NOT NULL DEFAULT now(),
  b2b_payment_attempt_id     uuid        NOT NULL,
  attempt_amount_idr         bigint      NOT NULL,
  partner_id                 uuid        NOT NULL,
  partner_bank_account_id    uuid        NOT NULL,
  bank_account_settlement_id text        NOT NULL,
  split_type                 text        NOT NULL,
  value_idr                  bigint      NOT NULL,
  CONSTRAINT pk_b2b_fund_split_instruction_line PRIMARY KEY (id),
  -- Nominal percobaan disalin lewat FK komposit supaya CHECK nilai dapat membandingkannya (§16.2).
  CONSTRAINT fk_b2b_split_line_attempt_amount
    FOREIGN KEY (b2b_payment_attempt_id, attempt_amount_idr) REFERENCES app.b2b_payment_attempt (id, amount_idr),
  CONSTRAINT fk_b2b_split_line_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT fk_b2b_split_line_partner_bank_account_id
    FOREIGN KEY (partner_bank_account_id) REFERENCES app.partner_bank_account (id),
  CONSTRAINT uq_b2b_split_line_attempt_id_partner_id UNIQUE (b2b_payment_attempt_id, partner_id),
  CONSTRAINT ck_b2b_split_line_settlement_id CHECK (bank_account_settlement_id ~ '^[A-Za-z0-9_-]{1,64}$'),
  CONSTRAINT ck_b2b_split_line_split_type CHECK (split_type IN ('FIX')),
  -- Bagian klinik positif dan lebih kecil dari nominal (split yang tidak muat tidak dijalankan DOKU [SRC-1946]).
  CONSTRAINT ck_b2b_split_line_value CHECK (value_idr > 0 AND value_idr < attempt_amount_idr)
);
CREATE INDEX ix_b2b_split_line_partner_id ON app.b2b_fund_split_instruction_line (partner_id);
CREATE INDEX ix_b2b_split_line_partner_bank_account_id ON app.b2b_fund_split_instruction_line (partner_bank_account_id);
COMMENT ON TABLE app.b2b_fund_split_instruction_line IS 'class:T module:korporat alias:b2b_split_line';

REVOKE ALL ON app.b2b_fund_split_instruction_line FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_fund_split_instruction_line TO rs_app;

CREATE TRIGGER tg_b2b_split_line_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_fund_split_instruction_line
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_split_line_reject_truncate
  BEFORE TRUNCATE ON app.b2b_fund_split_instruction_line
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rekening tujuan wajib rekening Aktif klinik pelaksana dengan ID settlement yang sama saat instruksi ditulis
-- (ADR-036 butir 9; gagal-tertutup, US-1921 AC8).
CREATE FUNCTION app.fn_b2b_split_line_account_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM app.partner_bank_account a
                  WHERE a.id = NEW.partner_bank_account_id AND a.partner_id = NEW.partner_id
                    AND a.approval_status = 'active' AND a.deleted_at IS NULL
                    AND a.gateway_recipient_ref = NEW.bank_account_settlement_id) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_split_line_active_account',
      MESSAGE = 'ck_b2b_split_line_active_account: a split line requires the active settlement account of the partner';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_split_line_account_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_split_line_account_guard() IS
  'Instruksi split hanya ke rekening settlement Aktif klinik dengan ID settlement yang sama (ADR-036 butir 2, 9)';
CREATE TRIGGER tg_b2b_split_line_account_guard
  BEFORE INSERT ON app.b2b_fund_split_instruction_line
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_split_line_account_guard();

-- 6. b2b_payment_receipt (T): setiap dana masuk dari DOKU yang dikonfirmasi cek status (ADR-033 butir 10).
CREATE TABLE app.b2b_payment_receipt (
  id                              uuid        NOT NULL,
  created_at                      timestamptz NOT NULL DEFAULT now(),
  b2b_payment_attempt_id          uuid        NOT NULL,
  b2b_invoice_id                  uuid        NOT NULL,
  corporate_client_id             uuid        NOT NULL,
  payment_gateway_notification_id uuid        NOT NULL,
  gateway_transaction_ref         text        NULL,
  amount_idr                      bigint      NOT NULL,
  status_check_confirmed_at       timestamptz NOT NULL,
  assessment                      text        NOT NULL,
  CONSTRAINT pk_b2b_payment_receipt PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_receipt_attempt
    FOREIGN KEY (b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id)
    REFERENCES app.b2b_payment_attempt (id, b2b_invoice_id, corporate_client_id),
  CONSTRAINT fk_b2b_pay_receipt_payment_gateway_notification_id
    FOREIGN KEY (payment_gateway_notification_id) REFERENCES app.payment_gateway_notification (id),
  -- Satu penerimaan per percobaan (referensi DOKU per percobaan dibayar sekali; TD-639).
  CONSTRAINT uq_b2b_pay_receipt_b2b_payment_attempt_id UNIQUE (b2b_payment_attempt_id),
  -- Sasaran FK komposit tangkapan.
  CONSTRAINT uq_b2b_pay_receipt_id_attempt_invoice_client
    UNIQUE (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id),
  CONSTRAINT ck_b2b_pay_receipt_gateway_transaction_ref CHECK (
    gateway_transaction_ref IS NULL OR gateway_transaction_ref ~ '^[!-~]{1,128}$'),
  CONSTRAINT ck_b2b_pay_receipt_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999),
  CONSTRAINT ck_b2b_pay_receipt_assessment CHECK (assessment IN
    ('capturable','amount_mismatch','duplicate_after_capture','after_cancellation','manual_transfer_present'))
);
CREATE INDEX ix_b2b_pay_receipt_b2b_invoice_id_corporate_client_id
  ON app.b2b_payment_receipt (b2b_invoice_id, corporate_client_id);
CREATE INDEX ix_b2b_pay_receipt_payment_gateway_notification_id
  ON app.b2b_payment_receipt (payment_gateway_notification_id);
-- Antrean Keuangan (US-1922 AC4, US-1925): penerimaan selain capturable.
CREATE INDEX ix_b2b_pay_receipt_assessment_created_at
  ON app.b2b_payment_receipt (created_at) WHERE assessment <> 'capturable';
COMMENT ON TABLE app.b2b_payment_receipt IS 'class:T module:korporat alias:b2b_pay_receipt';

REVOKE ALL ON app.b2b_payment_receipt FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_receipt TO rs_app;

CREATE TRIGGER tg_b2b_pay_receipt_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_receipt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_receipt_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_receipt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 7. b2b_payment_capture (T): penerimaan sah yang melunasi invoice, satu per invoice.
CREATE TABLE app.b2b_payment_capture (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  b2b_payment_receipt_id uuid        NOT NULL,
  b2b_payment_attempt_id uuid        NOT NULL,
  b2b_invoice_id         uuid        NOT NULL,
  corporate_client_id    uuid        NOT NULL,
  invoice_amount_idr     bigint      NOT NULL,
  CONSTRAINT pk_b2b_payment_capture PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_capture_receipt
    FOREIGN KEY (b2b_payment_receipt_id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id)
    REFERENCES app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id),
  CONSTRAINT uq_b2b_pay_capture_b2b_payment_receipt_id UNIQUE (b2b_payment_receipt_id),
  CONSTRAINT uq_b2b_pay_capture_invoice UNIQUE (b2b_invoice_id),
  CONSTRAINT ck_b2b_pay_capture_invoice_amount_idr CHECK (invoice_amount_idr BETWEEN 1 AND 999999999999)
);
CREATE INDEX ix_b2b_pay_capture_b2b_payment_attempt_id ON app.b2b_payment_capture (b2b_payment_attempt_id);
COMMENT ON TABLE app.b2b_payment_capture IS 'class:T module:korporat alias:b2b_pay_capture';

REVOKE ALL ON app.b2b_payment_capture FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_capture TO rs_app;

CREATE TRIGGER tg_b2b_pay_capture_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_capture
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_capture_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_capture
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Tangkapan hanya dari penerimaan capturable, nominal invoice tangkapan = total invoice = nominal invoice percobaan, dan
-- penerimaan = nominal percobaan (ADR-036 butir 7: Lunas hanya bila nominal = amount_idr percobaan).
CREATE FUNCTION app.fn_b2b_pay_capture_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.b2b_payment_receipt r
         JOIN app.b2b_payment_attempt a ON a.id = r.b2b_payment_attempt_id
         JOIN app.b2b_invoice i ON i.id = a.b2b_invoice_id
        WHERE r.id = NEW.b2b_payment_receipt_id AND r.assessment = 'capturable'
          AND r.amount_idr = a.amount_idr AND a.invoice_amount_idr = i.total_idr
          AND NEW.invoice_amount_idr = i.total_idr) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_capture_matches',
      MESSAGE = 'ck_b2b_pay_capture_matches: a capture requires a capturable receipt equal to the attempt and the invoice total';
  END IF;
  -- ADR-036 butir 11: tidak ada tangkapan selama invoice punya alokasi transfer manual hidup (urutan terbalik: alokasi
  -- sebagian Berlaku lalu dana gateway penuh).
  IF EXISTS (SELECT 1 FROM app.b2b_payment_allocation_state a
        WHERE a.b2b_invoice_id = NEW.b2b_invoice_id
          AND a.status IN ('pending_approval','effective','reversal_pending')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_capture_no_allocations',
      MESSAGE = 'ck_b2b_pay_capture_no_allocations: an invoice with live manual allocations cannot be captured';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_pay_capture_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_pay_capture_guard() IS
  'Tangkapan pelunas hanya dari penerimaan capturable yang nominalnya sama dengan percobaan dan total invoice, tanpa alokasi transfer manual hidup (ADR-036 butir 7, 11)';
CREATE TRIGGER tg_b2b_pay_capture_guard
  BEFORE INSERT ON app.b2b_payment_capture
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_pay_capture_guard();

-- 8. Penggantian isi penjaga status invoice (ADR-036 butir 7, 11; KEPUTUSAN-158: tanpa DROP TRIGGER).
CREATE OR REPLACE FUNCTION app.fn_b2b_inv_state_payment_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_paid  bigint;
  v_total bigint;
BEGIN
  SELECT i.total_idr INTO v_total FROM app.b2b_invoice i WHERE i.id = NEW.b2b_invoice_id;
  IF NEW.status = 'paid' AND OLD.status IS DISTINCT FROM 'paid' THEN
    -- Kanal payment gateway: tepat satu tangkapan (UQ per invoice) dengan nominal invoice = total.
    IF NOT EXISTS (SELECT 1 FROM app.b2b_payment_capture c
                    WHERE c.b2b_invoice_id = NEW.b2b_invoice_id AND c.invoice_amount_idr = v_total) THEN
      -- Data lama jalur transfer manual (US-1910): alokasi Berlaku = total.
      SELECT COALESCE(sum(a.amount_idr), 0) INTO v_paid FROM app.b2b_payment_allocation_state a
       WHERE a.b2b_invoice_id = NEW.b2b_invoice_id AND a.status = 'effective';
      -- ADR-036 butir 11: Lunas lewat alokasi ditolak selama ada instruksi pembayaran gateway aktif.
      IF v_paid = v_total AND EXISTS (
           SELECT 1 FROM app.b2b_payment_attempt_state s
             JOIN app.b2b_payment_attempt p ON p.id = s.b2b_payment_attempt_id
            WHERE s.b2b_invoice_id = NEW.b2b_invoice_id AND s.status IN ('created','instruction_issued')
              AND p.expires_at > statement_timestamp()) THEN
        RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_paid_allocations_gateway',
          MESSAGE = 'ck_b2b_inv_state_paid_allocations_gateway: an invoice with an active payment instruction cannot be paid by allocations';
      END IF;
      IF v_paid IS DISTINCT FROM v_total THEN
        -- Invoice tanpa alokasi sama sekali = kanal payment gateway: nama constraint kanal baru.
        IF NOT EXISTS (SELECT 1 FROM app.b2b_payment_allocation_state a WHERE a.b2b_invoice_id = NEW.b2b_invoice_id) THEN
          RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_paid_capture',
            MESSAGE = 'ck_b2b_inv_state_paid_capture: an invoice is paid only with one capture equal to its total';
        END IF;
        RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_paid_allocations',
          MESSAGE = 'ck_b2b_inv_state_paid_allocations: an invoice is paid only when effective allocations equal its total';
      END IF;
    END IF;
  ELSIF OLD.status = 'paid' AND NEW.status IS DISTINCT FROM 'paid'
        AND EXISTS (SELECT 1 FROM app.b2b_payment_capture c WHERE c.b2b_invoice_id = NEW.b2b_invoice_id) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_paid_capture',
      MESSAGE = 'ck_b2b_inv_state_paid_capture: an invoice paid through the payment gateway cannot leave paid';
  ELSIF NEW.status = 'cancelled' AND EXISTS (
       SELECT 1 FROM app.b2b_payment_allocation_state a
        WHERE a.b2b_invoice_id = NEW.b2b_invoice_id
          AND a.status IN ('pending_approval','effective','reversal_pending')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_cancel_allocations',
      MESSAGE = 'ck_b2b_inv_state_cancel_allocations: an invoice with live allocations cannot be cancelled';
  ELSIF NEW.status = 'cancelled' AND EXISTS (
       SELECT 1 FROM app.b2b_payment_attempt_state s
         JOIN app.b2b_payment_attempt p ON p.id = s.b2b_payment_attempt_id
        WHERE s.b2b_invoice_id = NEW.b2b_invoice_id AND s.status IN ('created','instruction_issued')
          AND p.expires_at > statement_timestamp()) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_cancel_attempt',
      MESSAGE = 'ck_b2b_inv_state_cancel_attempt: an invoice with an active payment instruction cannot be cancelled';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_inv_state_payment_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_inv_state_payment_guard() IS
  'Invoice B2B Lunas hanya dengan satu tangkapan = total (ADR-036 butir 7) atau, data lama US-1910, alokasi Berlaku = total; Lunas lewat tangkapan tidak kembali; batal ditolak bila ada alokasi hidup atau instruksi pembayaran aktif (butir 11)';

-- 9. Penggantian isi penjaga alokasi transfer manual (ADR-036 butir 11; KEPUTUSAN-158: tanpa DROP TRIGGER atas
--    tg_b2b_pay_alloc_state_limits, migrasi 20261207950000_bank_statement_allocation.sql). Isi lama dipertahankan
--    utuh; tambahan: ck_b2b_pay_alloc_gateway_payment.
CREATE OR REPLACE FUNCTION app.fn_b2b_pay_alloc_state_limits()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_entry_status   text;
  v_entry_amount   bigint;
  v_invoice_status text;
  v_invoice_total  bigint;
  v_used           bigint;
BEGIN
  -- Urutan kunci (review US-1910, cegah deadlock): INSERT mengunci mutasi lalu invoice, sama dengan use case alokasi.
  -- UPDATE tidak mengunci mutasi: keputusan dan pembalik hanya memindahkan alokasi di dalam himpunan hidup
  -- (menunggu -> Berlaku, menunggu pembalik -> Berlaku) atau keluar darinya (Ditolak, Dibalik), jadi jumlah hidup per
  -- mutasi dan per invoice tidak pernah bertambah; yang perlu hanya status invoice (alokasi invoice Lunas tidak dibalik).
  -- Use case keputusan mengunci alokasi lalu invoice, jadi tidak ada siklus dengan alokasi baru (mutasi lalu invoice).
  IF TG_OP = 'INSERT' THEN
    SELECT s.status INTO v_entry_status FROM app.bank_statement_entry_state s
     WHERE s.bank_statement_entry_id = NEW.bank_statement_entry_id FOR UPDATE;
  END IF;
  SELECT s.status INTO v_invoice_status FROM app.b2b_invoice_state s
   WHERE s.b2b_invoice_id = NEW.b2b_invoice_id FOR UPDATE;
  -- ADR-036 butir 11 (CR-057 P3): alokasi baru atau alokasi yang menjadi Berlaku ditolak bila invoice sudah punya
  -- tangkapan payment gateway atau instruksi pembayaran gateway aktif, agar satu invoice tidak lunas dua kali. Diperiksa
  -- di bawah kunci invoice yang sama dengan pembuatan percobaan dan pelunasan gateway.
  IF (TG_OP = 'INSERT' OR NEW.status = 'effective') AND (
       EXISTS (SELECT 1 FROM app.b2b_payment_capture c WHERE c.b2b_invoice_id = NEW.b2b_invoice_id)
       OR EXISTS (SELECT 1 FROM app.b2b_payment_attempt_state s
                    JOIN app.b2b_payment_attempt p ON p.id = s.b2b_payment_attempt_id
                   WHERE s.b2b_invoice_id = NEW.b2b_invoice_id AND s.status IN ('created','instruction_issued')
                     AND p.expires_at > statement_timestamp())) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_alloc_gateway_payment',
      MESSAGE = 'ck_b2b_pay_alloc_gateway_payment: an invoice paid or being paid through the gateway takes no manual allocation';
  END IF;
  IF TG_OP = 'INSERT' THEN
    IF v_entry_status IS DISTINCT FROM 'effective' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_alloc_entry_effective',
        MESSAGE = 'ck_b2b_pay_alloc_entry_effective: allocations require an effective bank statement entry';
    END IF;
    IF v_invoice_status IS DISTINCT FROM 'issued' THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_alloc_invoice_open',
        MESSAGE = 'ck_b2b_pay_alloc_invoice_open: allocations require an issued invoice';
    END IF;
    SELECT t.amount_idr INTO v_entry_amount FROM app.bank_statement_entry t WHERE t.id = NEW.bank_statement_entry_id;
    SELECT COALESCE(sum(a.amount_idr), 0) INTO v_used FROM app.b2b_payment_allocation_state a
     WHERE a.bank_statement_entry_id = NEW.bank_statement_entry_id
       AND a.status IN ('pending_approval','effective','reversal_pending');
    IF v_used + NEW.amount_idr > v_entry_amount THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_alloc_entry_amount',
        MESSAGE = 'ck_b2b_pay_alloc_entry_amount: allocations exceed the bank statement entry amount';
    END IF;
    SELECT i.total_idr INTO v_invoice_total FROM app.b2b_invoice i WHERE i.id = NEW.b2b_invoice_id;
    SELECT COALESCE(sum(a.amount_idr), 0) INTO v_used FROM app.b2b_payment_allocation_state a
     WHERE a.b2b_invoice_id = NEW.b2b_invoice_id
       AND a.status IN ('pending_approval','effective','reversal_pending');
    IF v_used + NEW.amount_idr > v_invoice_total THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_alloc_invoice_amount',
        MESSAGE = 'ck_b2b_pay_alloc_invoice_amount: allocations exceed the invoice total';
    END IF;
  ELSIF NEW.status = 'reversed' AND v_invoice_status = 'paid' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_pay_alloc_invoice_paid',
      MESSAGE = 'ck_b2b_pay_alloc_invoice_paid: an allocation of a paid invoice cannot be reversed';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_pay_alloc_state_limits() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_pay_alloc_state_limits() IS
  'Alokasi baru hanya dari mutasi Berlaku ke invoice Terbit, jumlah aktif per mutasi <= nominal mutasi dan per invoice <= total (US-1910 AC1a, AC4, Q2 = b); alokasi invoice Lunas tidak dibalik; tanpa alokasi baru atau Berlaku atas invoice bertangkapan atau berinstruksi gateway aktif (ADR-036 butir 11)';
