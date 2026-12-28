-- db/migrations/app/20261228410000_partner_obligation_correction_guard.sql
-- TD-1800 (review DBA atas TD-1612): penjaga alur koreksi kewajiban rekanan (DD A14.11-A14.13; ADR-004 entri pembalik,
-- ADR-015 butir 6). Modul pembayaran. Hanya CREATE OR REPLACE FUNCTION; tanpa perubahan tabel.
--
-- 1. Status riwayat baris pembalik: baris pembalik (`reverses_partner_obligation_id IS NOT NULL`) TIDAK punya riwayat
--    status maupun proyeksi. Daur status (`open -> settled`) milik kewajiban asal; pembalik adalah penanda koreksi yang
--    menetralkan kewajiban asal ("Dibalik" = ada baris pembalik). `fn_partner_obligation_status_chain` menolak baris
--    riwayat untuk pembalik (`ck_partner_obligation_status_event_reversal_row`); proyeksi pembalik tidak dapat dibuat
--    karena FK `fk_partner_obligation_state_obligation_version_status` menuntut baris riwayat.
-- 2. Kewajiban yang sudah dibalik tidak dapat berubah status lagi, termasuk ditandai `settled`
--    (`ck_partner_obligation_status_event_reversed`); dan sebaliknya hanya kewajiban asal yang masih `open` (riwayat
--    tanpa `settled`) yang dapat dibalik (`ck_partner_obligation_reversal_open`). Pembalikan kewajiban yang sudah
--    dilunasi rekanan belum punya aturan bisnis (`[TIDAK DIKETAHUI]`, pertanyaan owner TD-1800): bawaan aman = tolak.
-- 3. Kunci: kedua penjaga mengunci proyeksi kewajiban asal (`partner_obligation_state`, `FOR UPDATE`) sebelum
--    memeriksa, sehingga pelunasan dan pembalikan atas kewajiban yang sama berurutan. Di READ COMMITTED pemeriksaan
--    sesudah kunci memakai snapshot baru (pernyataan berikutnya di fungsi VOLATILE) dan melihat hasil transaksi yang
--    ditunggu; di REPEATABLE READ ke atas, kunci atas baris yang berubah memunculkan serialization failure (gagal
--    tertutup). Role aplikasi punya UPDATE atas `partner_obligation_state` (syarat `FOR UPDATE`, ADR-008); tabel T
--    `partner_obligation` tidak dikunci baris karena aplikasi hanya punya SELECT, INSERT.
-- 4. Penerbitan ulang kewajiban sesudah dibalik (rekanan dan refund yang sama) belum punya aturan bisnis
--    (`[TIDAK DIKETAHUI]`, pertanyaan owner TD-1800). Bawaan aman = tolak dengan galat jelas
--    `ck_partner_obligation_reissue_after_reversal` (sebelumnya hanya pelanggaran UQ parsial
--    `uqp_partner_obligation_refund_id_partner_id`, yang tetap menjadi penjaga konkurensi).
--
-- Kunci DDL (§11.3): CREATE OR REPLACE FUNCTION tanpa DROP TRIGGER (KEPUTUSAN-158): trigger, pemilik, SECURITY INVOKER,
-- dan REVOKE PUBLIC tetap; `SET search_path` ditulis ulang karena CREATE OR REPLACE mengganti klausa konfigurasi.
--
-- Modul kritis T1 (pembayaran ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: DD A14.11, A14.12, A14.13; ADR-004; ADR-015 butir 6; TD-1612; TD-1800.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261228410000) THEN
    RAISE EXCEPTION 'migration order: version 20261228410000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Butir 2 (pembalik hanya atas kewajiban Terbuka, dengan kunci) dan butir 4 (penerbitan ulang ditolak).
CREATE OR REPLACE FUNCTION app.fn_partner_obligation_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_partner_total bigint;
  v_locked uuid;
BEGIN
  IF NEW.reverses_partner_obligation_id IS NOT NULL THEN
    IF NOT EXISTS (
         SELECT 1 FROM app.partner_obligation o
          WHERE o.id = NEW.reverses_partner_obligation_id AND o.reverses_partner_obligation_id IS NULL
            AND o.refund_id = NEW.refund_id AND o.partner_id = NEW.partner_id
            AND o.liability_group = NEW.liability_group AND o.amount_idr = NEW.amount_idr) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reversal_matches',
        MESSAGE = 'ck_partner_obligation_reversal_matches: a reversal copies an original obligation that is not itself a reversal';
    END IF;
    -- Kunci proyeksi kewajiban asal dulu; pemeriksaan riwayat sesudahnya melihat pelunasan yang baru di-commit.
    SELECT s.partner_obligation_id INTO v_locked
      FROM app.partner_obligation_state s
     WHERE s.partner_obligation_id = NEW.reverses_partner_obligation_id
       FOR UPDATE;
    IF v_locked IS NULL OR EXISTS (
         SELECT 1 FROM app.partner_obligation_status_event e
          WHERE e.partner_obligation_id = NEW.reverses_partner_obligation_id AND e.to_status <> 'open') THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reversal_open',
        MESSAGE = 'ck_partner_obligation_reversal_open: only an open obligation with a status can be reversed';
    END IF;
    RETURN NEW;
  END IF;
  IF EXISTS (
       SELECT 1 FROM app.partner_obligation o
        WHERE o.refund_id = NEW.refund_id AND o.partner_id = NEW.partner_id AND o.reverses_partner_obligation_id IS NULL
          AND EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = o.id)) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reissue_after_reversal',
      MESSAGE = 'ck_partner_obligation_reissue_after_reversal: an obligation cannot be issued again after its reversal (no reissue rule yet)';
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.refund r JOIN app.patient_order o ON o.id = r.patient_order_id
        WHERE r.id = NEW.refund_id AND o.partner_id = NEW.partner_id AND NEW.amount_idr <= r.amount_idr) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_matches_refund',
      MESSAGE = 'ck_partner_obligation_matches_refund: the obligation belongs to the order partner and cannot exceed the refund';
  END IF;
  IF NEW.liability_group = 'patient_cancellation' THEN
    SELECT l.service_partner_total_idr INTO v_partner_total
      FROM app.refund r
      JOIN app.payment_attempt a ON a.id = r.payment_attempt_id
      JOIN app.order_price_lock l ON l.id = a.order_price_lock_id
     WHERE r.id = NEW.refund_id;
    IF v_partner_total IS NULL OR NEW.amount_idr > v_partner_total THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_partner_price',
        MESSAGE = 'ck_partner_obligation_partner_price: a patient cancellation obligation cannot exceed the locked partner price';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_partner_obligation_guard() IS
  'Kewajiban rekanan: rekanan pesanan, tidak melebihi nominal refund dan (pembatalan pasien) harga rekanan terkunci, tanpa penerbitan ulang sesudah dibalik; pembalik menyalin kewajiban asal yang masih Terbuka, di bawah kunci proyeksinya (AB-34, ADR-004, TD-1800)';

-- Butir 1 dan 2: pembalik tanpa riwayat status; kewajiban yang sudah dibalik tidak berubah status (dengan kunci).
CREATE OR REPLACE FUNCTION app.fn_partner_obligation_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner_obligation o
              WHERE o.id = NEW.partner_obligation_id AND o.reverses_partner_obligation_id IS NOT NULL) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_status_event_reversal_row',
      MESSAGE = 'ck_partner_obligation_status_event_reversal_row: a reversal entry has no status history';
  END IF;
  -- Kunci proyeksi dulu (belum ada untuk versi 1); pemeriksaan pembalik sesudahnya melihat pembalik yang baru di-commit.
  PERFORM 1 FROM app.partner_obligation_state s WHERE s.partner_obligation_id = NEW.partner_obligation_id FOR UPDATE;
  IF EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = NEW.partner_obligation_id) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_status_event_reversed',
      MESSAGE = 'ck_partner_obligation_status_event_reversed: a reversed obligation cannot change status';
  END IF;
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
COMMENT ON FUNCTION app.fn_partner_obligation_status_chain() IS
  'Riwayat status kewajiban rekanan: rantai versi dan transisi open -> settled (US-808 AC5); pembalik tanpa riwayat status dan kewajiban yang sudah dibalik tidak berubah status, di bawah kunci proyeksi (ADR-004, TD-1800)';
