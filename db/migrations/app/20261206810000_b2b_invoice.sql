-- db/migrations/app/20261206810000_b2b_invoice.sql
-- CR-047 Paket 5a "Invoice B2B" (US-1906 AC2, US-1909 AC1-AC2, AC6; DD A20 baris b2b_invoice*; ADR-029 butir 1).
-- Empat tabel modul korporat (submodul corporate/billing, D4 KEPUTUSAN-1161): b2b_invoice (T), b2b_invoice_line (T),
-- b2b_invoice_status_event (R), b2b_invoice_state (P). Invoice terbit di transaksi konfirmasi pesanan yang sama
-- dengan corporate_order, harga terkunci, status pesanan versi 1, dan event audit (TD-354).
--
-- Modul kritis T1 (invoice B2B ADR-015/ADR-029, file migrasi ADR-008, isolasi tenant ADR-028): review DBA. Sumber: DD
-- A20, §0.4 STD-T/STD-R/STD-P; docs/05-physical-schema.md §4.1, §4.7, §4.11, §8 (nomor dibaca manusia, KEPUTUSAN-107),
-- §11.2, §11.3; PRD US-1909, UP-80 (status invoice), PB-25 (jatuh tempo); KEPUTUSAN-1320..1339 (Paket 5a).
-- Maju saja (ADR-019).
--
-- Ketentuan:
-- - Data transaksi immutable (ADR-004): b2b_invoice dan b2b_invoice_line hanya INSERT. Koreksi = invoice lama
--   dibatalkan (status) dan invoice pengganti terbit dengan replaces_invoice_id menunjuk invoice lama (US-1909 AC2).
--   Satu invoice asli per pesanan (UQp corporate_order_id WHERE replaces_invoice_id IS NULL), satu pengganti per
--   invoice (UQ replaces_invoice_id), pengganti selalu pesanan dan perusahaan yang sama (FK komposit), dan hanya atas
--   invoice yang sudah Dibatalkan (trigger). Rantai pengganti karena itu lurus: paling banyak satu invoice hidup per
--   pesanan.
-- - Nominal disalin dari corporate_order_price_lock pesanan yang sama (AB-81, ADR-029 butir 2) dan ditegakkan trigger
--   tg_b2b_invoice_from_price_lock (subtotal, perlakuan dan tarif PPN, PPN, total sama dengan harga terkunci), tanpa
--   mengubah tabel harga terkunci.
-- - Salinan data perusahaan (nama, NPWP, alamat) dan rekening tujuan (bank, pemilik, nomor) saat terbit
--   (KEPUTUSAN-1323): dokumen tagihan tidak berubah bila data perusahaan atau konfigurasi rekening berubah. NPWP
--   berklasifikasi Terbatas (DD A20): tidak pernah masuk log maupun audit. Rekening tujuan = rekening Ruang Sehat dari
--   konfigurasi (PT-59), tidak pernah dicatat lengkap di audit (ADR-005).
-- - Nomor invoice IV-YYMMDD-XXXXXX (KEPUTUSAN-1320, pola KEPUTUSAN-107): tanggal WIB terbit, enam karakter acak dari
--   alfabet 32, dibangkitkan aplikasi, ulang saat bentrok UQ.
-- - Jatuh tempo = tanggal terbit (WIB) + payment_term_days hari kalender, berlaku sampai akhir hari itu WIB
--   (KEPUTUSAN-1322, [USER] 2026-12-06; PB-25 14 hari).
-- - Baris invoice tidak menyebut peserta (AB-87, US-1909 AC6): hanya uraian paket, jumlah, harga per peserta, jumlah.
-- - Status UP-80: issued (Terbit), paid (Lunas), overdue (Lewat jatuh tempo), cancelled (Dibatalkan). Versi 1 selalu
--   issued. Dibatalkan final (trigger rantai versi). Transisi lain di tabel transisi kode (corporate/billing/domain.rs),
--   gagal-tertutup.
-- - Riwayat STD-R tanpa note_enc/note_data_key_id/actor_partner_id (preseden KEPUTUSAN-305): pembatalan hanya
--   membawa kode alasan, tanpa teks bebas dan tanpa pelaku rekanan; karena itu tanpa hak pekerja privasi.
-- - Tanpa data pribadi orang (DD A20 kolom Sensitivitas "—"). Isolasi tenant di aplikasi (ADR-012 butir 5, ADR-028
--   butir 1), corporate_client_id disalin dan diikat FK komposit.
-- - Hak: T dan R rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE; P rs_app S, I, U tanpa DELETE (ADR-008) dengan
--   trigger maju saja.
-- - Alias (§1.2): b2b_inv_line, b2b_inv_status_event, b2b_inv_state.
-- - Kunci (§11.3): hanya CREATE TABLE baru; tabel lain tidak diubah.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206810000) THEN
    RAISE EXCEPTION 'migration order: version 20261206810000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. b2b_invoice (T).
CREATE TABLE app.b2b_invoice (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  created_by             uuid        NULL,
  invoice_number         text        NOT NULL,
  corporate_client_id    uuid        NOT NULL,
  corporate_order_id     uuid        NOT NULL,
  replaces_invoice_id    uuid        NULL,
  issued_at              timestamptz NOT NULL,
  issue_date             date        NOT NULL,
  payment_term_days      integer     NOT NULL,
  due_date               date        NOT NULL,
  company_legal_name     text        NOT NULL,
  company_npwp           text        NOT NULL,
  company_office_address text        NOT NULL,
  bank_name              text        NOT NULL,
  bank_account_holder    text        NOT NULL,
  bank_account_number    text        NOT NULL,
  subtotal_idr           bigint      NOT NULL,
  tax_treatment          text        NOT NULL,
  tax_rate_bp            integer     NOT NULL,
  tax_idr                bigint      NOT NULL,
  total_idr              bigint      NOT NULL,
  CONSTRAINT pk_b2b_invoice PRIMARY KEY (id),
  CONSTRAINT fk_b2b_invoice_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Pesanan milik perusahaan yang sama (tenant tidak dapat berbeda dari pesanan).
  CONSTRAINT fk_b2b_invoice_corporate_order_id_corporate_client_id
    FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order (id, corporate_client_id),
  -- Pesanan wajib punya harga terkunci (sumber nominal, AB-81); UQ corporate_order_id harga terkunci jadi sasaran.
  CONSTRAINT fk_b2b_invoice_corporate_order_id_price_lock
    FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order_price_lock (corporate_order_id),
  -- Pengganti merujuk invoice pesanan dan perusahaan yang sama.
  CONSTRAINT fk_b2b_invoice_replaces_invoice_id
    FOREIGN KEY (replaces_invoice_id, corporate_order_id, corporate_client_id)
    REFERENCES app.b2b_invoice (id, corporate_order_id, corporate_client_id),
  CONSTRAINT uq_b2b_invoice_invoice_number UNIQUE (invoice_number),
  -- Sasaran FK komposit pengganti dan proyeksi.
  CONSTRAINT uq_b2b_invoice_id_corporate_order_id_corporate_client_id UNIQUE (id, corporate_order_id, corporate_client_id),
  CONSTRAINT uq_b2b_invoice_id_corporate_client_id UNIQUE (id, corporate_client_id),
  -- Satu pengganti per invoice (rantai lurus, US-1909 AC2).
  CONSTRAINT uq_b2b_invoice_replaces_invoice_id UNIQUE (replaces_invoice_id),
  CONSTRAINT ck_b2b_invoice_not_self_replacing CHECK (replaces_invoice_id IS DISTINCT FROM id),
  -- KEPUTUSAN-1320 (pola KEPUTUSAN-107, alfabet tanpa I, L, O, U).
  CONSTRAINT ck_b2b_invoice_invoice_number CHECK (invoice_number ~ '^IV-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  -- Bagian tanggal nomor = tanggal terbit WIB.
  CONSTRAINT ck_b2b_invoice_invoice_number_date CHECK (substr(invoice_number, 4, 6) = to_char(issue_date, 'YYMMDD')),
  -- KEPUTUSAN-1322: hari kalender, batas teknis 1..365 (nilai konfigurasi; PB-25 bawaan 14).
  CONSTRAINT ck_b2b_invoice_payment_term_days CHECK (payment_term_days BETWEEN 1 AND 365),
  CONSTRAINT ck_b2b_invoice_due_date CHECK (due_date = issue_date + payment_term_days),
  -- Salinan data perusahaan; batas sama dengan corporate_client (DD A20 K1).
  CONSTRAINT ck_b2b_invoice_company_legal_name CHECK (char_length(btrim(company_legal_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_b2b_invoice_company_npwp CHECK (char_length(btrim(company_npwp)) BETWEEN 1 AND 64),
  CONSTRAINT ck_b2b_invoice_company_office_address CHECK (char_length(btrim(company_office_address)) BETWEEN 1 AND 500),
  -- Rekening tujuan dari konfigurasi (KEPUTUSAN-1324); nomor hanya digit.
  CONSTRAINT ck_b2b_invoice_bank_name CHECK (char_length(btrim(bank_name)) BETWEEN 1 AND 100),
  CONSTRAINT ck_b2b_invoice_bank_account_holder CHECK (char_length(btrim(bank_account_holder)) BETWEEN 1 AND 200),
  CONSTRAINT ck_b2b_invoice_bank_account_number CHECK (bank_account_number ~ '^[0-9]{5,34}$'),
  CONSTRAINT ck_b2b_invoice_tax_treatment CHECK (tax_treatment IN ('taxable','exempt')),
  CONSTRAINT ck_b2b_invoice_tax_rate_bp CHECK (tax_rate_bp BETWEEN 0 AND 10000),
  CONSTRAINT ck_b2b_invoice_amounts CHECK (subtotal_idr >= 0 AND tax_idr >= 0 AND total_idr = subtotal_idr + tax_idr)
);
-- Satu invoice asli per pesanan; juga pencarian invoice per pesanan (detail pesanan HR) dan pelayan FK pesanan.
CREATE UNIQUE INDEX uqp_b2b_invoice_corporate_order_id_original
  ON app.b2b_invoice (corporate_order_id) WHERE replaces_invoice_id IS NULL;
-- Pelayan FK komposit pesanan + perusahaan dan pencarian invoice per pesanan termasuk pengganti.
CREATE INDEX ix_b2b_invoice_corporate_order_id_corporate_client_id
  ON app.b2b_invoice (corporate_order_id, corporate_client_id);
-- Daftar invoice per perusahaan (Paket 5b), terbaru dulu.
CREATE INDEX ix_b2b_invoice_corporate_client_id_issued_at_id
  ON app.b2b_invoice (corporate_client_id, issued_at DESC, id DESC);
COMMENT ON TABLE app.b2b_invoice IS 'class:T module:korporat';

REVOKE ALL ON app.b2b_invoice FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_invoice TO rs_app;

CREATE TRIGGER tg_b2b_invoice_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_invoice
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_invoice_reject_truncate
  BEFORE TRUNCATE ON app.b2b_invoice
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Nominal invoice = harga terkunci pesanannya (AB-81, ADR-029 butir 2); pengganti hanya atas invoice Dibatalkan.
CREATE FUNCTION app.fn_b2b_invoice_from_price_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM app.corporate_order_price_lock l
                  WHERE l.corporate_order_id = NEW.corporate_order_id
                    AND l.subtotal_idr = NEW.subtotal_idr
                    AND l.tax_treatment = NEW.tax_treatment
                    AND l.tax_rate_bp = NEW.tax_rate_bp
                    AND l.tax_idr = NEW.tax_idr
                    AND l.total_idr = NEW.total_idr) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_b2b_invoice_amounts_match_price_lock',
      MESSAGE = 'ck_b2b_invoice_amounts_match_price_lock: invoice amounts differ from the order price lock';
  END IF;
  IF NEW.replaces_invoice_id IS NOT NULL
     AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice_state s
                      WHERE s.b2b_invoice_id = NEW.replaces_invoice_id AND s.status = 'cancelled') THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_b2b_invoice_replaces_cancelled',
      MESSAGE = 'ck_b2b_invoice_replaces_cancelled: a replacement invoice requires the replaced invoice to be cancelled';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_invoice_from_price_lock() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_invoice_from_price_lock() IS
  'Invoice B2B: nominal sama dengan harga terkunci pesanan (AB-81) dan pengganti hanya atas invoice Dibatalkan (US-1909 AC2, KEPUTUSAN-1325)';

-- 2. b2b_invoice_line (T): baris tanpa peserta (AB-87).
CREATE TABLE app.b2b_invoice_line (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  b2b_invoice_id uuid        NOT NULL,
  line_no        integer     NOT NULL,
  description    text        NOT NULL,
  quantity       integer     NOT NULL,
  unit_price_idr bigint      NOT NULL,
  amount_idr     bigint      NOT NULL,
  CONSTRAINT pk_b2b_invoice_line PRIMARY KEY (id),
  CONSTRAINT fk_b2b_inv_line_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_b2b_inv_line_b2b_invoice_id FOREIGN KEY (b2b_invoice_id) REFERENCES app.b2b_invoice (id),
  CONSTRAINT uq_b2b_inv_line_b2b_invoice_id_line_no UNIQUE (b2b_invoice_id, line_no),   -- juga pelayan FK
  CONSTRAINT ck_b2b_inv_line_line_no CHECK (line_no BETWEEN 1 AND 100),
  CONSTRAINT ck_b2b_inv_line_description CHECK (char_length(btrim(description)) BETWEEN 1 AND 200),
  CONSTRAINT ck_b2b_inv_line_quantity CHECK (quantity BETWEEN 1 AND 100000),
  CONSTRAINT ck_b2b_inv_line_unit_price CHECK (unit_price_idr BETWEEN 0 AND 999999999999),
  CONSTRAINT ck_b2b_inv_line_amount CHECK (amount_idr::numeric = unit_price_idr::numeric * quantity)
);
COMMENT ON TABLE app.b2b_invoice_line IS 'class:T module:korporat alias:b2b_inv_line';

REVOKE ALL ON app.b2b_invoice_line FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_invoice_line TO rs_app;

CREATE TRIGGER tg_b2b_inv_line_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_invoice_line
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_inv_line_reject_truncate
  BEFORE TRUNCATE ON app.b2b_invoice_line
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. b2b_invoice_status_event (R): STD-R tanpa catatan dan pelaku rekanan (preseden KEPUTUSAN-305).
CREATE TABLE app.b2b_invoice_status_event (
  id               uuid        NOT NULL,
  b2b_invoice_id   uuid        NOT NULL,
  version          integer     NOT NULL,
  from_status      text        NULL,
  to_status        text        NOT NULL,
  reason_code      text        NULL,
  actor_type       text        NOT NULL,
  actor_account_id uuid        NULL,
  correlation_id   uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_b2b_invoice_status_event PRIMARY KEY (id),
  CONSTRAINT fk_b2b_inv_status_event_b2b_invoice_id FOREIGN KEY (b2b_invoice_id) REFERENCES app.b2b_invoice (id),
  CONSTRAINT fk_b2b_inv_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_b2b_inv_status_event_b2b_invoice_id_version UNIQUE (b2b_invoice_id, version),                  -- AB-36
  CONSTRAINT uq_b2b_inv_status_event_b2b_invoice_id_version_to_status
    UNIQUE (b2b_invoice_id, version, to_status),                                                               -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_b2b_inv_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_b2b_inv_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_b2b_inv_status_event_version_initial CHECK (version <> 1 OR to_status = 'issued'),
  CONSTRAINT ck_b2b_inv_status_event_to_status CHECK (to_status IN ('issued','paid','overdue','cancelled')),
  CONSTRAINT ck_b2b_inv_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('issued','paid','overdue')),
  -- Pembatalan wajib kode alasan (KEPUTUSAN-1326); status lain tanpa kode.
  CONSTRAINT ck_b2b_inv_status_event_reason_code CHECK ((to_status = 'cancelled') = (reason_code IS NOT NULL)
    AND (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$')),
  CONSTRAINT ck_b2b_inv_status_event_actor_type CHECK (actor_type IN ('corporate_admin','rs_admin','system')),
  CONSTRAINT ck_b2b_inv_status_event_actor_account CHECK (
    (actor_type IN ('corporate_admin','rs_admin')) = (actor_account_id IS NOT NULL))
);
COMMENT ON TABLE app.b2b_invoice_status_event IS 'class:R module:korporat alias:b2b_inv_status_event';

REVOKE ALL ON app.b2b_invoice_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.b2b_invoice_status_event TO rs_app;

CREATE TRIGGER tg_b2b_inv_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.b2b_invoice_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_b2b_inv_status_event_reject_truncate
  BEFORE TRUNCATE ON app.b2b_invoice_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi ketat (pola KEPUTUSAN-1031) dengan Dibatalkan final: versi yang sudah ada diputuskan UQ / ON CONFLICT
-- (AB-36); event pertama versi 1; versi baru = max+1 dengan from_status = to_status versi max, dan tidak ada event
-- sesudah cancelled. Selain itu 23514 ck_b2b_inv_status_event_version_chain.
CREATE FUNCTION app.fn_b2b_inv_status_event_version_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.b2b_invoice_status_event e
              WHERE e.b2b_invoice_id = NEW.b2b_invoice_id
                AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.b2b_invoice_status_event e
   WHERE e.b2b_invoice_id = NEW.b2b_invoice_id
   ORDER BY e.version DESC
   LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR v_prev_status = 'cancelled')) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_b2b_inv_status_event_version_chain',
      MESSAGE = 'ck_b2b_inv_status_event_version_chain: invoice status event does not follow the latest version';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_inv_status_event_version_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_inv_status_event_version_chain() IS
  'Riwayat status invoice B2B: versi yang sudah ada diputuskan UQ/ON CONFLICT (AB-36); versi baru = max+1 dengan from_status = to_status pendahulu, event pertama versi 1, Dibatalkan final (KEPUTUSAN-1325, pola KEPUTUSAN-1031)';
CREATE TRIGGER tg_b2b_inv_status_event_version_chain
  BEFORE INSERT ON app.b2b_invoice_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_inv_status_event_version_chain();

-- 4. b2b_invoice_state (P): STD-P + corporate_client_id (daftar per perusahaan, Paket 5b).
CREATE TABLE app.b2b_invoice_state (
  b2b_invoice_id      uuid        NOT NULL,
  status              text        NOT NULL,
  version             integer     NOT NULL,
  corporate_client_id uuid        NOT NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_b2b_invoice_state PRIMARY KEY (b2b_invoice_id),
  CONSTRAINT fk_b2b_inv_state_b2b_invoice_id_corporate_client_id
    FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice (id, corporate_client_id),
  CONSTRAINT fk_b2b_inv_state_b2b_invoice_id_version_status
    FOREIGN KEY (b2b_invoice_id, version, status)
    REFERENCES app.b2b_invoice_status_event (b2b_invoice_id, version, to_status),
  CONSTRAINT ck_b2b_inv_state_status CHECK (status IN ('issued','paid','overdue','cancelled')),
  CONSTRAINT ck_b2b_inv_state_version CHECK (version >= 1)
);
COMMENT ON TABLE app.b2b_invoice_state IS 'class:P module:korporat alias:b2b_inv_state';

REVOKE ALL ON app.b2b_invoice_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.b2b_invoice_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Proyeksi maju saja (pola KEPUTUSAN-1032).
CREATE FUNCTION app.fn_b2b_inv_state_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.version IS DISTINCT FROM 1 THEN
      RAISE EXCEPTION USING
        ERRCODE = 'check_violation',
        CONSTRAINT = 'ck_b2b_inv_state_forward_only',
        MESSAGE = 'ck_b2b_inv_state_forward_only: invoice projection must start at version 1';
    END IF;
    RETURN NEW;
  END IF;
  IF NEW.b2b_invoice_id IS DISTINCT FROM OLD.b2b_invoice_id
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id
     OR NEW.version IS DISTINCT FROM OLD.version + 1 THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_b2b_inv_state_forward_only',
      MESSAGE = 'ck_b2b_inv_state_forward_only: invoice projection may only advance one version for the same invoice and company';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_b2b_inv_state_forward_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_b2b_inv_state_forward_only() IS
  'Proyeksi status invoice B2B lahir di versi 1 lalu hanya maju satu versi, tanpa berpindah invoice atau perusahaan (pola KEPUTUSAN-1032)';
CREATE TRIGGER tg_b2b_inv_state_forward_only
  BEFORE INSERT OR UPDATE ON app.b2b_invoice_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_inv_state_forward_only();

-- Trigger sumber nominal dibuat setelah b2b_invoice_state ada (pemeriksaan pengganti membaca proyeksi).
CREATE TRIGGER tg_b2b_invoice_from_price_lock
  BEFORE INSERT ON app.b2b_invoice
  FOR EACH ROW EXECUTE FUNCTION app.fn_b2b_invoice_from_price_lock();
