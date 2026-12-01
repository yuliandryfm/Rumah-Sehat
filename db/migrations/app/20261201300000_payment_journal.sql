-- db/migrations/app/20261201300000_payment_journal.sql
-- US-803 irisan 1 (CR-047 gelombang 1): inti jurnal berpasangan ADR-015 butir 4. Tabel: journal_account (A13.1),
-- journal_entry (A13.2), journal_line (A13.3) + hak role + constraint trigger keseimbangan saat commit.
--
-- Modul kritis T1 (jurnal dan kewajiban rekanan; file migrasi skema dan hak role database; ADR-004, ADR-008,
-- ADR-015): review DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md §0.3-§0.6 A, A13.1-A13.3, §D.4 (a); docs/05-physical-schema.md §1, §4.1,
-- §4.2 (1), §4.5 (templat T), §4.11, §11.2, §13 butir (a); PRD US-803 AC3; ADR-004; ADR-015 butir 1 dan 4.
-- Perilaku constraint trigger diverifikasi ke dokumentasi PostgreSQL 18 (SRC-1140, SRC-1141) dan dibuktikan
-- db/test/tabel-app-a13.sql serta test Rust apps/rs-backend/tests/payment_journal_db.rs. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya jaring pengaman; FK tanpa CASCADE; FK aktor
--   tanpa index; index FK hanya yang ada di DD.
-- - Hak hanya ke role grup; TRUNCATE tidak diberikan. journal_account kelas M: S, I, U tanpa DELETE (ADR-003).
--   journal_entry dan journal_line kelas T: S, I dengan trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004).
--   Tanpa hak pekerja privasi pada tabel T: jurnal tidak memuat data pribadi (description "tanpa data pribadi").
-- - Keseimbangan tiga lapis (DD A13.3): (1) CHECK kepala total_debit_idr = total_credit_idr > 0; (2) jumlah baris
--   per sisi = total kepala, diperiksa constraint trigger DEFERRABLE INITIALLY DEFERRED di kedua tabel saat commit
--   (physical schema §13 (a), KEPUTUSAN-700); (3) job harian (irisan rekonsiliasi, US-811).
-- - journal_account tanpa baris awal: kode akun dan bagan akun [TIDAK DIKETAHUI] (belum ada di dokumen bisnis);
--   diisi sebagai data master oleh Keuangan atau migrasi seed setelah ditetapkan (TD-130). Kode tidak di-hardcode.
-- - Kolom identitas akun (code, account_class, normal_side, purpose_code, partner_id) tidak dapat diubah setelah
--   dibuat, supaya jurnal lama tidak berpindah arti (KEPUTUSAN-701; fungsi generik app.fn_catalog_immutable_columns
--   dari migrasi C8). Penggantian akun = hapus lunak lalu baris baru.
-- - journal_entry.patient_order_id, payment_capture_id, refund_id, partner_obligation_id BELUM dibuat: tabel
--   rujukannya (A8 patient_order, A12.6 payment_capture, A14 refund, A14 partner_obligation) belum ada (preseden
--   complaint_ticket.patient_order_id). Ditambahkan (NULL, FK, index parsial DD A13.2) oleh migrasi yang membuat
--   tabel itu (TD-131).
-- - Aturan pembalik (pembalik tidak membalik pembalik; baris pembalik = cermin baris asal: nomor, akun, dan nominal
--   sama, sisi berlawanan, tanpa baris kurang atau lebih) dijaga pustaka crates/ledger DAN constraint trigger kepala
--   saat commit (review DBA N1, TD-132, KEPUTUSAN-702). "Satu pembalik per jurnal" ditegakkan uqp DD A13.2.
-- - Batas panjang teks (preseden §1.2/C8): description 1..500, idempotency_key 1..200, code 1..64, name 1..200.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261201300000) THEN
    RAISE EXCEPTION 'migration order: version 20261201300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A13.1 journal_account (M): bagan akun jurnal; sub-akun per rekanan lewat partner_id.
CREATE TABLE app.journal_account (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  code          text        NOT NULL,
  name          text        NOT NULL,
  account_class text        NOT NULL,
  normal_side   text        NOT NULL,
  purpose_code  text        NOT NULL,
  partner_id    uuid        NULL,
  CONSTRAINT pk_journal_account PRIMARY KEY (id),
  CONSTRAINT fk_journal_account_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_journal_account_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_journal_account_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_journal_account_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_journal_account_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_journal_account_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_journal_account_account_class CHECK (
    account_class IN ('asset','liability','equity','revenue','expense')),
  CONSTRAINT ck_journal_account_normal_side CHECK (normal_side IN ('debit','credit')),
  -- Akun kurir (PT-29) dan pajak (PT-28) [TIDAK DIKETAHUI]: ditambah lewat migrasi CHECK baru tanpa ubah struktur.
  CONSTRAINT ck_journal_account_purpose_code CHECK (purpose_code IN (
    'patient_funds','partner_share','margin_revenue','gateway_fee',
    'partner_refund_obligation','platform_refund_obligation','shipping_funds')),
  CONSTRAINT ck_journal_account_code_length CHECK (char_length(btrim(code)) BETWEEN 1 AND 64),
  CONSTRAINT ck_journal_account_name_length CHECK (char_length(btrim(name)) BETWEEN 1 AND 200)
);
CREATE UNIQUE INDEX uqp_journal_account_code ON app.journal_account (code) WHERE deleted_at IS NULL;
-- Dua index parsial supaya NULL di partner_id tidak meloloskan duplikat akun platform (DD A13.1, review DBA S03).
CREATE UNIQUE INDEX uqp_journal_account_purpose_code
  ON app.journal_account (purpose_code) WHERE partner_id IS NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX uqp_journal_account_purpose_code_partner_id
  ON app.journal_account (purpose_code, partner_id) WHERE partner_id IS NOT NULL AND deleted_at IS NULL;
COMMENT ON TABLE app.journal_account IS 'class:M module:pembayaran';

REVOKE ALL ON app.journal_account FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.journal_account TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.journal_account TO rs_privacy_worker;

CREATE TRIGGER tg_journal_account_immutable_identity
  BEFORE UPDATE ON app.journal_account
  FOR EACH ROW EXECUTE FUNCTION app.fn_catalog_immutable_columns(
    'code', 'account_class', 'normal_side', 'purpose_code', 'partner_id');

-- A13.2 journal_entry (T): kepala jurnal untuk setiap kejadian uang. Koreksi = jurnal pembalik (ADR-004, AB-31).
CREATE TABLE app.journal_entry (
  id                        uuid        NOT NULL,
  created_at                timestamptz NOT NULL DEFAULT now(),
  created_by                uuid        NULL,
  entry_type                text        NOT NULL,
  reverses_journal_entry_id uuid        NULL,
  occurred_at               timestamptz NOT NULL,
  description               text        NOT NULL,
  total_debit_idr           bigint      NOT NULL,
  total_credit_idr          bigint      NOT NULL,
  idempotency_key           text        NOT NULL,
  CONSTRAINT pk_journal_entry PRIMARY KEY (id),
  CONSTRAINT fk_journal_entry_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_journal_entry_reverses_journal_entry_id
    FOREIGN KEY (reverses_journal_entry_id) REFERENCES app.journal_entry (id),
  CONSTRAINT uq_journal_entry_idempotency_key UNIQUE (idempotency_key),
  -- Sasaran FK komposit journal_line (journal_entry_id, occurred_at) (DD A13.3, review DBA S-N1).
  CONSTRAINT uq_journal_entry_id_occurred_at UNIQUE (id, occurred_at),
  CONSTRAINT ck_journal_entry_entry_type CHECK (entry_type IN (
    'payment_received','split_reported','refund_created','refund_succeeded',
    'partner_obligation_recorded','partner_obligation_settled','platform_obligation_recorded','reversal')),
  CONSTRAINT ck_journal_entry_reversal CHECK ((entry_type = 'reversal') = (reverses_journal_entry_id IS NOT NULL)),
  CONSTRAINT ck_journal_entry_not_self_reversal CHECK (reverses_journal_entry_id IS DISTINCT FROM id),
  CONSTRAINT ck_journal_entry_totals CHECK (total_debit_idr = total_credit_idr AND total_debit_idr > 0),
  CONSTRAINT ck_journal_entry_description_length CHECK (char_length(btrim(description)) BETWEEN 1 AND 500),
  CONSTRAINT ck_journal_entry_idempotency_key_length CHECK (char_length(idempotency_key) BETWEEN 1 AND 200)
);
-- Satu pembalik per jurnal (DD A13.2).
CREATE UNIQUE INDEX uqp_journal_entry_reverses_journal_entry_id
  ON app.journal_entry (reverses_journal_entry_id) WHERE reverses_journal_entry_id IS NOT NULL;
CREATE INDEX ix_journal_entry_occurred_at ON app.journal_entry (occurred_at);
COMMENT ON TABLE app.journal_entry IS 'class:T module:pembayaran';

REVOKE ALL ON app.journal_entry FROM PUBLIC;
GRANT SELECT, INSERT ON app.journal_entry TO rs_app;

CREATE TRIGGER tg_journal_entry_reject_ud
  BEFORE UPDATE OR DELETE ON app.journal_entry
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_journal_entry_reject_truncate
  BEFORE TRUNCATE ON app.journal_entry
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- A13.3 journal_line (T): baris debit dan kredit. occurred_at salinan kepala, dijamin FK komposit.
CREATE TABLE app.journal_line (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  created_by         uuid        NULL,
  journal_entry_id   uuid        NOT NULL,
  line_no            smallint    NOT NULL,
  journal_account_id uuid        NOT NULL,
  side               text        NOT NULL,
  amount_idr         bigint      NOT NULL,
  occurred_at        timestamptz NOT NULL,
  CONSTRAINT pk_journal_line PRIMARY KEY (id),
  CONSTRAINT fk_journal_line_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_journal_line_journal_entry_id_occurred_at
    FOREIGN KEY (journal_entry_id, occurred_at) REFERENCES app.journal_entry (id, occurred_at),
  CONSTRAINT fk_journal_line_journal_account_id FOREIGN KEY (journal_account_id) REFERENCES app.journal_account (id),
  CONSTRAINT uq_journal_line_journal_entry_id_line_no UNIQUE (journal_entry_id, line_no),
  CONSTRAINT ck_journal_line_line_no CHECK (line_no >= 1),
  CONSTRAINT ck_journal_line_side CHECK (side IN ('debit','credit')),
  CONSTRAINT ck_journal_line_amount_idr CHECK (amount_idr > 0)
);
-- Laporan rekanan dan keuangan per periode kejadian (US-811, US-1201).
CREATE INDEX ix_journal_line_journal_account_id_occurred_at ON app.journal_line (journal_account_id, occurred_at);
COMMENT ON TABLE app.journal_line IS 'class:T module:pembayaran';

REVOKE ALL ON app.journal_line FROM PUBLIC;
GRANT SELECT, INSERT ON app.journal_line TO rs_app;

CREATE TRIGGER tg_journal_line_reject_ud
  BEFORE UPDATE OR DELETE ON app.journal_line
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_journal_line_reject_truncate
  BEFORE TRUNCATE ON app.journal_line
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Lapis 2 keseimbangan (DD A13.3, physical schema §13 (a), KEPUTUSAN-700): saat commit, jumlah baris debit dan
-- kredit satu jurnal wajib sama dengan total kepala. Dipasang di kedua tabel: kepala tanpa baris (jumlah 0 <
-- total > 0) ditolak lewat trigger kepala, baris yang menyimpang atau baris tambahan pada jurnal lama ditolak lewat
-- trigger baris. Constraint trigger hanya AFTER ... FOR EACH ROW dan dapat ditunda ke akhir transaksi [SRC-1140];
-- SET CONSTRAINTS ... IMMEDIATE hanya memajukan pemeriksaan, tidak melewatinya [SRC-1141]. SECURITY INVOKER: rs_app
-- sudah punya SELECT atas kedua tabel; bila RLS kelak dipasang di tabel ini, fungsi wajib direview ulang. Jumlah
-- dihitung numeric (sum(bigint)), tanpa luapan. Aturan pembalik (TD-132) cukup diperiksa pada event kepala: baris yang
-- ditambahkan sesudahnya pasti melanggar keseimbangan (amount_idr > 0), dan jurnal asal immutable.
CREATE FUNCTION app.fn_journal_entry_balanced()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_entry_id     uuid;
  v_total_debit  bigint;
  v_total_credit bigint;
  v_sum_debit    numeric;
  v_sum_credit   numeric;
BEGIN
  IF TG_TABLE_NAME = 'journal_entry' THEN
    v_entry_id := NEW.id;
  ELSE
    v_entry_id := NEW.journal_entry_id;
  END IF;
  SELECT e.total_debit_idr, e.total_credit_idr INTO v_total_debit, v_total_credit
    FROM app.journal_entry e WHERE e.id = v_entry_id;
  SELECT coalesce(sum(l.amount_idr) FILTER (WHERE l.side = 'debit'), 0),
         coalesce(sum(l.amount_idr) FILTER (WHERE l.side = 'credit'), 0)
    INTO v_sum_debit, v_sum_credit
    FROM app.journal_line l WHERE l.journal_entry_id = v_entry_id;
  IF v_total_debit IS NULL OR v_sum_debit <> v_total_debit OR v_sum_credit <> v_total_credit THEN
    -- Pesan hanya memuat ID jurnal, tanpa nominal (kelas Keu, DD §0.4): galat dapat masuk log server.
    RAISE EXCEPTION 'journal_unbalanced: entry=%', v_entry_id
      USING ERRCODE = 'check_violation';
  END IF;
  -- IF bersarang, bukan AND: NEW.reverses_journal_entry_id tidak ada pada event journal_line.
  IF TG_TABLE_NAME = 'journal_entry' THEN
    IF NEW.reverses_journal_entry_id IS NOT NULL THEN
      IF NOT EXISTS (SELECT 1 FROM app.journal_entry o
                      WHERE o.id = NEW.reverses_journal_entry_id AND o.entry_type <> 'reversal') THEN
        RAISE EXCEPTION 'journal_reversal_of_reversal: entry=%', v_entry_id
          USING ERRCODE = 'check_violation';
      END IF;
      IF EXISTS (
        SELECT 1
          FROM (SELECT l.line_no, l.journal_account_id, l.side, l.amount_idr
                  FROM app.journal_line l WHERE l.journal_entry_id = v_entry_id) r
          FULL JOIN (SELECT l.line_no, l.journal_account_id, l.side, l.amount_idr
                  FROM app.journal_line l WHERE l.journal_entry_id = NEW.reverses_journal_entry_id) o
            ON o.line_no = r.line_no
         WHERE r.line_no IS NULL OR o.line_no IS NULL
            OR r.journal_account_id <> o.journal_account_id
            OR r.amount_idr <> o.amount_idr OR r.side = o.side) THEN
        RAISE EXCEPTION 'journal_reversal_mismatch: entry=%', v_entry_id
          USING ERRCODE = 'check_violation';
      END IF;
    END IF;
  END IF;
  RETURN NULL;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_journal_entry_balanced() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_journal_entry_balanced() IS
  'Lapis 2 keseimbangan jurnal: jumlah baris per sisi = total kepala, diperiksa saat commit (DD A13.3, KEPUTUSAN-700); pembalik = cermin jurnal asal dan tidak membalik pembalik (TD-132)';

CREATE CONSTRAINT TRIGGER tg_journal_entry_balanced
  AFTER INSERT ON app.journal_entry
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION app.fn_journal_entry_balanced();
CREATE CONSTRAINT TRIGGER tg_journal_line_balanced
  AFTER INSERT ON app.journal_line
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION app.fn_journal_entry_balanced();
