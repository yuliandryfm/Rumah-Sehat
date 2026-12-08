-- db/migrations/app/20261207950000_bank_statement_allocation.sql
-- US-1910 "Pencatatan mutasi bank dan pelunasan" (BR-141, AB-82, ADR-029 butir 3; DD A20 baris bank_statement_entry dan
-- b2b_payment_allocation; KEPUTUSAN-268, KEPUTUSAN-1540..1546). Enam tabel modul korporat (submodul corporate/billing):
-- bank_statement_entry (T), bank_statement_entry_status_event (R), bank_statement_entry_state (P),
-- b2b_payment_allocation (T), b2b_payment_allocation_status_event (R), b2b_payment_allocation_state (P); ditambah
-- penjaga pelunasan dan pembatalan di b2b_invoice_state.
--
-- Modul kritis T1 (pembayaran ADR-015/ADR-029, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Data transaksi immutable (ADR-004): baris mutasi dan alokasi hanya INSERT. Persetujuan orang kedua, penolakan, dan
--   pembalik adalah event riwayat status (R, hanya INSERT) dengan proyeksi P; baris asal tidak pernah diubah. Status
--   bersama (KEPUTUSAN-1540, -1545): pending_approval (Menunggu persetujuan) -> effective (Berlaku) | rejected (Ditolak,
--   final); effective -> reversal_pending (Pembalik menunggu persetujuan) -> reversed (Dibalik, final) | effective
--   (pembalik ditolak). Jurnal belum diposting (TD-560, keputusan user Q1 = A): kelak diposting dari baris alokasi dan
--   event `reversed` yang immutable ini.
-- - Empat mata (US-1910 AC6, AC7; UP-84): keputusan atas status menunggu (pending_approval, reversal_pending) wajib oleh
--   akun selain pelaku event sebelumnya (pencatat atau pemohon pembalik). Ditegakkan aplikasi DAN trigger rantai versi.
-- - Kunci unik global mutasi (KEPUTUSAN-268, KEPUTUSAN-1542, catatan DBA R2-01): (rekening tujuan, tanggal valuta,
--   referensi bank) TANPA nominal, hanya atas mutasi yang belum Ditolak atau Dibalik (UQ parsial di proyeksi), sehingga
--   salah ketik nominal tidak lolos sebagai mutasi kedua dan mutasi yang dibalik dapat dicatat ulang. Kolom kunci di
--   proyeksi diikat FK komposit ke baris T.
-- - Jumlah alokasi aktif (menunggu, berlaku, pembalik menunggu) dari satu mutasi <= nominal mutasi (AC1a) dan ke satu
--   invoice <= total invoice (keputusan user Q2 = b, KEPUTUSAN-1547): pada alokasi baru trigger proyeksi alokasi
--   mengunci proyeksi mutasi lalu invoice (FOR UPDATE), sehingga alokasi bersamaan berurutan; pada perubahan status
--   hanya invoice yang dikunci (jumlah hidup tidak pernah bertambah), supaya urutan kunci keputusan (alokasi lalu
--   invoice) tidak membentuk siklus dengan alokasi baru (review US-1910, deadlock).
-- - Invoice Lunas hanya bila total alokasi Berlaku = total invoice; invoice Lunas tidak boleh kehilangan alokasi
--   Berlaku; invoice dengan alokasi aktif tidak dapat dibatalkan (KEPUTUSAN-1327).
-- - Rekening pembayar hanya 4 digit terakhir (ADR-029 butir 3, PRD §7.3). Rekening tujuan = rekening Ruang Sehat dari
--   konfigurasi (sama dengan salinan di invoice, TD-440). Bukti transfer = stored_file (bucket claim_evidence kategori
--   bank_transfer_proof, KEPUTUSAN-1548), hanya Keuangan yang membuka (AC8).
-- - Alias (§1.2): bank_stmt_entry, bank_stmt_status_event, bank_stmt_state, b2b_pay_alloc, b2b_pay_alloc_status_event,
--   b2b_pay_alloc_state.
-- - Kunci (§11.3): CREATE TABLE baru; b2b_invoice_state hanya mendapat trigger baru (SHARE ROW EXCLUSIVE singkat).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261207950000) THEN
    RAISE EXCEPTION 'migration order: version 20261207950000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. bank_statement_entry (T): satu transfer masuk dari rekening koran.
CREATE TABLE app.bank_statement_entry (
  id                         uuid        NOT NULL,
  created_at                 timestamptz NOT NULL DEFAULT now(),
  created_by                 uuid        NOT NULL,
  destination_bank_name      text        NOT NULL,
  destination_account_number text        NOT NULL,
  value_date                 date        NOT NULL,
  bank_reference             text        NOT NULL,
  amount_idr                 bigint      NOT NULL,
  payer_name                 text        NOT NULL,
  payer_account_last4        text        NOT NULL,
  transfer_note              text        NULL,
  proof_stored_file_id       uuid        NOT NULL,
  CONSTRAINT pk_bank_statement_entry PRIMARY KEY (id),
  CONSTRAINT fk_bank_stmt_entry_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_bank_stmt_entry_proof_stored_file_id FOREIGN KEY (proof_stored_file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_bank_stmt_entry_proof_stored_file_id UNIQUE (proof_stored_file_id),          -- juga pelayan FK
  -- Sasaran FK komposit proyeksi (kolom kunci unik global).
  CONSTRAINT uq_bank_stmt_entry_id_key UNIQUE (id, destination_account_number, value_date, bank_reference),
  CONSTRAINT ck_bank_stmt_entry_destination_bank_name CHECK (char_length(btrim(destination_bank_name)) BETWEEN 1 AND 100),
  CONSTRAINT ck_bank_stmt_entry_destination_account_number CHECK (destination_account_number ~ '^[0-9]{5,34}$'),
  -- Referensi dinormalkan aplikasi: tanpa spasi tepi, huruf besar, karakter cetak ASCII.
  CONSTRAINT ck_bank_stmt_entry_bank_reference CHECK (bank_reference ~ '^[!-~]([ -~]{0,98}[!-~])?$'
    AND bank_reference = upper(bank_reference)),
  CONSTRAINT ck_bank_stmt_entry_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999),
  CONSTRAINT ck_bank_stmt_entry_payer_name CHECK (char_length(btrim(payer_name)) BETWEEN 1 AND 200
    AND payer_name = btrim(payer_name)),
  CONSTRAINT ck_bank_stmt_entry_payer_account_last4 CHECK (payer_account_last4 ~ '^[0-9]{4}$'),
  CONSTRAINT ck_bank_stmt_entry_transfer_note CHECK (transfer_note IS NULL
    OR (char_length(btrim(transfer_note)) BETWEEN 1 AND 140 AND transfer_note = btrim(transfer_note)))
);
-- Daftar mutasi terbaru dulu (backoffice): urutan dan kursor `list_entries` (created_at DESC, id DESC).
CREATE INDEX ix_bank_stmt_entry_created_at_id ON app.bank_statement_entry (created_at DESC, id DESC);
CREATE INDEX ix_bank_stmt_entry_created_by ON app.bank_statement_entry (created_by);              -- pelayan FK
COMMENT ON TABLE app.bank_statement_entry IS 'class:T module:korporat alias:bank_stmt_entry';

REVOKE ALL ON app.bank_statement_entry FROM PUBLIC;
GRANT SELECT, INSERT ON app.bank_statement_entry TO rs_app;

CREATE TRIGGER tg_bank_stmt_entry_reject_ud
  BEFORE UPDATE OR DELETE ON app.bank_statement_entry
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_bank_stmt_entry_reject_truncate
  BEFORE TRUNCATE ON app.bank_statement_entry
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. bank_statement_entry_status_event (R).
CREATE TABLE app.bank_statement_entry_status_event (
  id                      uuid        NOT NULL,
  bank_statement_entry_id uuid        NOT NULL,
  version                 integer     NOT NULL,
  from_status             text        NULL,
  to_status               text        NOT NULL,
  reason_code             text        NULL,
  statement_checked       boolean     NOT NULL,
  actor_account_id        uuid        NOT NULL,
  correlation_id          uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_bank_statement_entry_status_event PRIMARY KEY (id),
  CONSTRAINT fk_bank_stmt_status_event_bank_statement_entry_id
    FOREIGN KEY (bank_statement_entry_id) REFERENCES app.bank_statement_entry (id),
  CONSTRAINT fk_bank_stmt_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_bank_stmt_status_event_entry_id_version UNIQUE (bank_statement_entry_id, version),          -- AB-36
  CONSTRAINT uq_bank_stmt_status_event_entry_id_version_to_status UNIQUE (bank_statement_entry_id, version, to_status),
  CONSTRAINT ck_bank_stmt_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_bank_stmt_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_bank_stmt_status_event_version_initial CHECK (version <> 1 OR to_status = 'pending_approval'),
  CONSTRAINT ck_bank_stmt_status_event_to_status CHECK (to_status IN
    ('pending_approval','effective','rejected','reversal_pending','reversed')),
  CONSTRAINT ck_bank_stmt_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('pending_approval','effective','reversal_pending')),
  -- Alasan wajib untuk penolakan, permintaan pembalik, dan penolakan pembalik; selain itu tanpa alasan.
  CONSTRAINT ck_bank_stmt_status_event_reason_code CHECK (
    (to_status IN ('rejected','reversal_pending') OR (from_status = 'reversal_pending' AND to_status = 'effective'))
      = (reason_code IS NOT NULL)
    AND (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$')),
  -- Persetujuan mutasi = pemeriksaan terhadap rekening koran (US-1910 AC6, KEPUTUSAN-1541).
  CONSTRAINT ck_bank_stmt_status_event_statement_checked CHECK (
    statement_checked = (from_status IS NOT DISTINCT FROM 'pending_approval' AND to_status = 'effective'))
);
CREATE INDEX ix_bank_stmt_status_event_actor_account_id ON app.bank_statement_entry_status_event (actor_account_id);
COMMENT ON TABLE app.bank_statement_entry_status_event IS 'class:R module:korporat alias:bank_stmt_status_event';

REVOKE ALL ON app.bank_statement_entry_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.bank_statement_entry_status_event TO rs_app;

CREATE TRIGGER tg_bank_stmt_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.bank_statement_entry_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_bank_stmt_status_event_reject_truncate
  BEFORE TRUNCATE ON app.bank_statement_entry_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi, tabel transisi, dan empat mata untuk riwayat mutasi dan alokasi (satu fungsi, argumen = nama tabel
-- riwayat dan tabel T). Versi yang sudah ada diputuskan UQ / ON CONFLICT (AB-36). Pelanggaran 23514 dengan nama
-- constraint <alias>_version_chain atau <alias>_four_eyes.
CREATE FUNCTION app.fn_payment_record_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
  v_prev_actor  uuid;
  v_record_id   uuid;
  v_alias       text := TG_ARGV[0];
BEGIN
  IF TG_TABLE_NAME = 'bank_statement_entry_status_event' THEN
    v_record_id := NEW.bank_statement_entry_id;
    IF EXISTS (SELECT 1 FROM app.bank_statement_entry_status_event e
                WHERE e.bank_statement_entry_id = v_record_id AND e.version = NEW.version) THEN
      RETURN NEW;
    END IF;
    SELECT e.version, e.to_status, e.actor_account_id INTO v_max_version, v_prev_status, v_prev_actor
      FROM app.bank_statement_entry_status_event e
     WHERE e.bank_statement_entry_id = v_record_id
     ORDER BY e.version DESC LIMIT 1;
    IF v_max_version IS NULL AND NOT EXISTS (SELECT 1 FROM app.bank_statement_entry t
                                              WHERE t.id = v_record_id AND t.created_by = NEW.actor_account_id) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = format('ck_%s_four_eyes', v_alias),
        MESSAGE = format('ck_%s_four_eyes: the first status event must be written by the recorder', v_alias);
    END IF;
  ELSE
    v_record_id := NEW.b2b_payment_allocation_id;
    IF EXISTS (SELECT 1 FROM app.b2b_payment_allocation_status_event e
                WHERE e.b2b_payment_allocation_id = v_record_id AND e.version = NEW.version) THEN
      RETURN NEW;
    END IF;
    SELECT e.version, e.to_status, e.actor_account_id INTO v_max_version, v_prev_status, v_prev_actor
      FROM app.b2b_payment_allocation_status_event e
     WHERE e.b2b_payment_allocation_id = v_record_id
     ORDER BY e.version DESC LIMIT 1;
    IF v_max_version IS NULL AND NOT EXISTS (SELECT 1 FROM app.b2b_payment_allocation t
                                              WHERE t.id = v_record_id AND t.created_by = NEW.actor_account_id) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = format('ck_%s_four_eyes', v_alias),
        MESSAGE = format('ck_%s_four_eyes: the first status event must be written by the recorder', v_alias);
    END IF;
  END IF;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR (NEW.from_status, NEW.to_status) NOT IN (('pending_approval','effective'), ('pending_approval','rejected'),
                                                          ('effective','reversal_pending'), ('reversal_pending','reversed'),
                                                          ('reversal_pending','effective')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = format('ck_%s_version_chain', v_alias),
      MESSAGE = format('ck_%s_version_chain: status event does not follow the latest version or the transition table', v_alias);
  END IF;
  -- Empat mata: keputusan atas status menunggu oleh akun selain pelaku event sebelumnya.
  IF v_prev_status IN ('pending_approval','reversal_pending') AND NEW.actor_account_id = v_prev_actor THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = format('ck_%s_four_eyes', v_alias),
      MESSAGE = format('ck_%s_four_eyes: a pending record must be decided by another account', v_alias);
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_record_status_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_record_status_chain() IS
  'Riwayat status mutasi bank dan alokasi: rantai versi (AB-36), tabel transisi KEPUTUSAN-1540/-1545, event pertama oleh pencatat, keputusan atas status menunggu oleh akun lain (US-1910 AC6/AC7, UP-84)';
CREATE TRIGGER tg_bank_stmt_status_event_chain
  BEFORE INSERT ON app.bank_statement_entry_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_status_chain('bank_stmt_status_event');

-- 3. bank_statement_entry_state (P): STD-P + kolom kunci unik global (FK komposit ke baris T).
CREATE TABLE app.bank_statement_entry_state (
  bank_statement_entry_id    uuid        NOT NULL,
  status                     text        NOT NULL,
  version                    integer     NOT NULL,
  destination_account_number text        NOT NULL,
  value_date                 date        NOT NULL,
  bank_reference             text        NOT NULL,
  updated_at                 timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_bank_statement_entry_state PRIMARY KEY (bank_statement_entry_id),
  CONSTRAINT fk_bank_stmt_state_entry_key
    FOREIGN KEY (bank_statement_entry_id, destination_account_number, value_date, bank_reference)
    REFERENCES app.bank_statement_entry (id, destination_account_number, value_date, bank_reference),
  CONSTRAINT fk_bank_stmt_state_entry_id_version_status
    FOREIGN KEY (bank_statement_entry_id, version, status)
    REFERENCES app.bank_statement_entry_status_event (bank_statement_entry_id, version, to_status),
  CONSTRAINT ck_bank_stmt_state_status CHECK (status IN
    ('pending_approval','effective','rejected','reversal_pending','reversed')),
  CONSTRAINT ck_bank_stmt_state_version CHECK (version >= 1)
);
-- Kunci unik global mutasi yang masih hidup (KEPUTUSAN-268, KEPUTUSAN-1542).
CREATE UNIQUE INDEX uqp_bank_stmt_state_key_live
  ON app.bank_statement_entry_state (destination_account_number, value_date, bank_reference)
  WHERE status IN ('pending_approval','effective','reversal_pending');
-- Saringan status di daftar dan antrean persetujuan.
CREATE INDEX ix_bank_stmt_state_status ON app.bank_statement_entry_state (status);
COMMENT ON TABLE app.bank_statement_entry_state IS 'class:P module:korporat alias:bank_stmt_state';

REVOKE ALL ON app.bank_statement_entry_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.bank_statement_entry_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- 4. b2b_payment_allocation (T): sebagian nominal mutasi untuk satu invoice.
CREATE TABLE app.b2b_payment_allocation (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NOT NULL,
  client_request_id       uuid        NOT NULL,
  bank_statement_entry_id uuid        NOT NULL,
  b2b_invoice_id          uuid        NOT NULL,
  corporate_client_id     uuid        NOT NULL,
  amount_idr              bigint      NOT NULL,
  -- Q5 = A (jawaban user 2026-12-07, KEPUTUSAN-1550): admin mengonfirmasi peringatan lintas perusahaan (pengirim
  -- tidak cocok dengan perusahaan invoice, atau mutasi dipakai untuk lebih dari satu perusahaan). Juga di audit trail.
  cross_company_acknowledged boolean NOT NULL,
  CONSTRAINT pk_b2b_payment_allocation PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_alloc_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_b2b_pay_alloc_bank_statement_entry_id
    FOREIGN KEY (bank_statement_entry_id) REFERENCES app.bank_statement_entry (id),
  -- Tenant ikut invoice (ADR-028 butir 1).
  CONSTRAINT fk_b2b_pay_alloc_b2b_invoice_id_corporate_client_id
    FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice (id, corporate_client_id),
  -- Idempotensi: satu permintaan alokasi (kunci buatan klien) paling banyak satu baris per invoice.
  CONSTRAINT uq_b2b_pay_alloc_client_request_id_b2b_invoice_id UNIQUE (client_request_id, b2b_invoice_id),
  -- Sasaran FK komposit proyeksi.
  CONSTRAINT uq_b2b_pay_alloc_id_entry_invoice_amount UNIQUE (id, bank_statement_entry_id, b2b_invoice_id, amount_idr),
  CONSTRAINT ck_b2b_pay_alloc_amount_idr CHECK (amount_idr BETWEEN 1 AND 999999999999)
);
CREATE INDEX ix_b2b_pay_alloc_bank_statement_entry_id ON app.b2b_payment_allocation (bank_statement_entry_id);
CREATE INDEX ix_b2b_pay_alloc_b2b_invoice_id_corporate_client_id ON app.b2b_payment_allocation (b2b_invoice_id, corporate_client_id);
CREATE INDEX ix_b2b_pay_alloc_created_by ON app.b2b_payment_allocation (created_by);
COMMENT ON TABLE app.b2b_payment_allocation IS 'class:T module:korporat alias:b2b_pay_alloc';

REVOKE ALL ON app.b2b_payment_allocation FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_allocation TO rs_app;

CREATE TRIGGER tg_b2b_pay_alloc_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_allocation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_alloc_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_allocation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 5. b2b_payment_allocation_status_event (R).
CREATE TABLE app.b2b_payment_allocation_status_event (
  id                        uuid        NOT NULL,
  b2b_payment_allocation_id uuid        NOT NULL,
  version                   integer     NOT NULL,
  from_status               text        NULL,
  to_status                 text        NOT NULL,
  reason_code               text        NULL,
  actor_account_id          uuid        NOT NULL,
  correlation_id            uuid        NOT NULL,
  created_at                timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_b2b_payment_allocation_status_event PRIMARY KEY (id),
  CONSTRAINT fk_b2b_pay_alloc_status_event_allocation_id
    FOREIGN KEY (b2b_payment_allocation_id) REFERENCES app.b2b_payment_allocation (id),
  CONSTRAINT fk_b2b_pay_alloc_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_b2b_pay_alloc_status_event_allocation_id_version UNIQUE (b2b_payment_allocation_id, version),
  CONSTRAINT uq_b2b_pay_alloc_status_event_alloc_id_version_to_status
    UNIQUE (b2b_payment_allocation_id, version, to_status),
  CONSTRAINT ck_b2b_pay_alloc_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_b2b_pay_alloc_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_b2b_pay_alloc_status_event_version_initial CHECK (version <> 1 OR to_status = 'pending_approval'),
  CONSTRAINT ck_b2b_pay_alloc_status_event_to_status CHECK (to_status IN
    ('pending_approval','effective','rejected','reversal_pending','reversed')),
  CONSTRAINT ck_b2b_pay_alloc_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('pending_approval','effective','reversal_pending')),
  CONSTRAINT ck_b2b_pay_alloc_status_event_reason_code CHECK (
    (to_status IN ('rejected','reversal_pending') OR (from_status = 'reversal_pending' AND to_status = 'effective'))
      = (reason_code IS NOT NULL)
    AND (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'))
);
CREATE INDEX ix_b2b_pay_alloc_status_event_actor_account_id ON app.b2b_payment_allocation_status_event (actor_account_id);
COMMENT ON TABLE app.b2b_payment_allocation_status_event IS 'class:R module:korporat alias:b2b_pay_alloc_status_event';

REVOKE ALL ON app.b2b_payment_allocation_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_payment_allocation_status_event TO rs_app;

CREATE TRIGGER tg_b2b_pay_alloc_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_payment_allocation_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_alloc_status_event_reject_truncate
  BEFORE TRUNCATE ON app.b2b_payment_allocation_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_pay_alloc_status_event_chain
  BEFORE INSERT ON app.b2b_payment_allocation_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_status_chain('b2b_pay_alloc_status_event');

-- 6. b2b_payment_allocation_state (P): STD-P + mutasi, invoice, nominal (FK komposit ke baris T) untuk penjumlahan.
CREATE TABLE app.b2b_payment_allocation_state (
  b2b_payment_allocation_id uuid        NOT NULL,
  status                    text        NOT NULL,
  version                   integer     NOT NULL,
  bank_statement_entry_id   uuid        NOT NULL,
  b2b_invoice_id            uuid        NOT NULL,
  amount_idr                bigint      NOT NULL,
  updated_at                timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_b2b_payment_allocation_state PRIMARY KEY (b2b_payment_allocation_id),
  CONSTRAINT fk_b2b_pay_alloc_state_allocation
    FOREIGN KEY (b2b_payment_allocation_id, bank_statement_entry_id, b2b_invoice_id, amount_idr)
    REFERENCES app.b2b_payment_allocation (id, bank_statement_entry_id, b2b_invoice_id, amount_idr),
  CONSTRAINT fk_b2b_pay_alloc_state_allocation_id_version_status
    FOREIGN KEY (b2b_payment_allocation_id, version, status)
    REFERENCES app.b2b_payment_allocation_status_event (b2b_payment_allocation_id, version, to_status),
  CONSTRAINT ck_b2b_pay_alloc_state_status CHECK (status IN
    ('pending_approval','effective','rejected','reversal_pending','reversed')),
  CONSTRAINT ck_b2b_pay_alloc_state_version CHECK (version >= 1)
);
CREATE INDEX ix_b2b_pay_alloc_state_bank_statement_entry_id_status
  ON app.b2b_payment_allocation_state (bank_statement_entry_id, status);
CREATE INDEX ix_b2b_pay_alloc_state_b2b_invoice_id_status ON app.b2b_payment_allocation_state (b2b_invoice_id, status);
COMMENT ON TABLE app.b2b_payment_allocation_state IS 'class:P module:korporat alias:b2b_pay_alloc_state';

REVOKE ALL ON app.b2b_payment_allocation_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.b2b_payment_allocation_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Proyeksi mutasi dan alokasi maju saja (pola KEPUTUSAN-1032): lahir di versi 1, lalu hanya maju satu versi tanpa
-- mengubah kolom identitas.
CREATE FUNCTION app.fn_payment_record_state_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.version IS DISTINCT FROM 1 THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = format('ck_%s_forward_only', TG_ARGV[0]),
        MESSAGE = format('ck_%s_forward_only: projection must start at version 1', TG_ARGV[0]);
    END IF;
    RETURN NEW;
  END IF;
  IF (to_jsonb(NEW) - 'status' - 'version' - 'updated_at') IS DISTINCT FROM (to_jsonb(OLD) - 'status' - 'version' - 'updated_at')
     OR NEW.version IS DISTINCT FROM OLD.version + 1 THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = format('ck_%s_forward_only', TG_ARGV[0]),
      MESSAGE = format('ck_%s_forward_only: projection may only advance one version without changing identity columns', TG_ARGV[0]);
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_record_state_forward_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_record_state_forward_only() IS
  'Proyeksi status mutasi bank dan alokasi lahir di versi 1 lalu hanya maju satu versi tanpa mengubah kolom identitas (pola KEPUTUSAN-1032)';
CREATE TRIGGER tg_bank_stmt_state_forward_only
  BEFORE INSERT OR UPDATE ON app.bank_statement_entry_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_state_forward_only('bank_stmt_state');
CREATE TRIGGER tg_b2b_pay_alloc_state_forward_only
  BEFORE INSERT OR UPDATE ON app.b2b_payment_allocation_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_record_state_forward_only('b2b_pay_alloc_state');

-- Batas alokasi (US-1910 AC1a, AC4; Q2 = b): alokasi baru hanya dari mutasi Berlaku ke invoice Terbit; jumlah alokasi
-- aktif per mutasi <= nominal mutasi dan per invoice <= total invoice. Pembalik alokasi tidak boleh membuat invoice
-- Lunas kehilangan pelunasannya. Proyeksi mutasi dan invoice dikunci FOR UPDATE sehingga keputusan bersamaan berurutan.
CREATE FUNCTION app.fn_b2b_pay_alloc_state_limits()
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
  'Alokasi baru hanya dari mutasi Berlaku ke invoice Terbit, jumlah aktif per mutasi <= nominal mutasi dan per invoice <= total (US-1910 AC1a, AC4, Q2 = b); alokasi invoice Lunas tidak dibalik';
CREATE TRIGGER tg_b2b_pay_alloc_state_limits
  BEFORE INSERT OR UPDATE ON app.b2b_payment_allocation_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_pay_alloc_state_limits();

-- Mutasi dengan alokasi aktif tidak dapat dibalik (KEPUTUSAN-1544 butir pembalik): balik alokasinya dulu.
CREATE FUNCTION app.fn_bank_stmt_state_no_live_allocations()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.status IN ('reversal_pending','reversed') AND EXISTS (
       SELECT 1 FROM app.b2b_payment_allocation_state a
        WHERE a.bank_statement_entry_id = NEW.bank_statement_entry_id
          AND a.status IN ('pending_approval','effective','reversal_pending')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_bank_stmt_state_no_live_allocations',
      MESSAGE = 'ck_bank_stmt_state_no_live_allocations: reverse the allocations before the bank statement entry';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_bank_stmt_state_no_live_allocations() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_bank_stmt_state_no_live_allocations() IS
  'Mutasi bank dengan alokasi aktif tidak dapat dibalik (US-1910 AC5)';
CREATE TRIGGER tg_bank_stmt_state_no_live_allocations
  BEFORE UPDATE ON app.bank_statement_entry_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_bank_stmt_state_no_live_allocations();

-- Penjaga invoice: Lunas hanya bila alokasi Berlaku = total (US-1910 AC2, ADR-029 butir 5); invoice dengan alokasi
-- aktif tidak dapat dibatalkan (KEPUTUSAN-1327).
CREATE FUNCTION app.fn_b2b_inv_state_payment_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_paid bigint;
BEGIN
  IF NEW.status = 'paid' AND OLD.status IS DISTINCT FROM 'paid' THEN
    SELECT COALESCE(sum(a.amount_idr), 0) INTO v_paid FROM app.b2b_payment_allocation_state a
     WHERE a.b2b_invoice_id = NEW.b2b_invoice_id AND a.status = 'effective';
    IF v_paid IS DISTINCT FROM (SELECT i.total_idr FROM app.b2b_invoice i WHERE i.id = NEW.b2b_invoice_id) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_paid_allocations',
        MESSAGE = 'ck_b2b_inv_state_paid_allocations: an invoice is paid only when effective allocations equal its total';
    END IF;
  ELSIF NEW.status = 'cancelled' AND EXISTS (
       SELECT 1 FROM app.b2b_payment_allocation_state a
        WHERE a.b2b_invoice_id = NEW.b2b_invoice_id
          AND a.status IN ('pending_approval','effective','reversal_pending')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_b2b_inv_state_cancel_allocations',
      MESSAGE = 'ck_b2b_inv_state_cancel_allocations: an invoice with live allocations cannot be cancelled';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_inv_state_payment_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_inv_state_payment_guard() IS
  'Invoice B2B Lunas hanya bila alokasi Berlaku = total (US-1910 AC2); invoice beralokasi aktif tidak dibatalkan (KEPUTUSAN-1327)';
CREATE TRIGGER tg_b2b_inv_state_payment_guard
  BEFORE UPDATE ON app.b2b_invoice_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_inv_state_payment_guard();
