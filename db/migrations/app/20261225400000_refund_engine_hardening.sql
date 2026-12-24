-- db/migrations/app/20261225400000_refund_engine_hardening.sql
-- TD-1610..TD-1613 (review DBA atas 20261225100000_refund_engine.sql, US-808; ADR-004, ADR-015 butir 6). Modul
-- pembayaran. Dijalankan sebelum ada data production refund.
--
-- 1. TD-1610 putaran eksekusi berbasis versi, bukan jam. Sebelumnya "satu dispatch per putaran processing" dibandingkan
--    lewat `refund_execution_attempt.created_at >= refund_state.updated_at`; kedua kolom bisa diisi pemanggil sehingga
--    batasnya bergantung jam. Sesudah: kolom `round_version` = versi riwayat status saat putaran processing dimulai,
--    FK `(refund_id, round_version)` -> `refund_status_event (refund_id, version)`, UQ parsial satu `dispatch` dan satu
--    `result` per putaran, dan penjaga `fn_refund_execution_attempt_guard` menuntut `dispatch` hanya saat
--    `refund_state.status = 'processing'` dengan `round_version = refund_state.version`; `result` hanya untuk putaran
--    yang sudah punya `dispatch`. Kolom NOT NULL tanpa nilai bawaan: tabel T tidak dapat di-backfill (tanpa UPDATE),
--    sehingga migrasi menolak berjalan bila tabel sudah berisi (penyedia refund belum pernah dipasang di lingkungan mana
--    pun, cli.rs; DB uji efemeral selalu kosong).
-- 2. TD-1611 satu arah tautan jurnal: `partner_obligation.journal_entry_id` (selalu NULL, jurnal refund belum diposting)
--    dihapus. Tautan memakai `journal_entry.partner_obligation_id` (DD A13.2) yang ditambahkan TD-131.
-- 3. TD-1612 kewajiban rekanan: (a) RF-01 (`patient_cancellation`) paling banyak harga rekanan terkunci
--    `order_price_lock.service_partner_total_idr` percobaan yang dibayar; (b) entri pembalik
--    `reverses_partner_obligation_id` (ADR-004: koreksi lewat baris pembalik). Pembalik menyalin refund, rekanan,
--    kelompok penanggung, dan nominal kewajiban asal, tidak membalik pembalik, satu pembalik per kewajiban (UQ parsial);
--    UQ (refund_id, partner_id) menjadi parsial untuk baris asal saja.
-- 4. TD-1613: `evidence_reference` dibatasi pola `^[!-~]{1,128}$` (rujukan bukti berupa kode ASCII tercetak tanpa
--    spasi, bukan teks bebas); `refund_status_event.actor_type` ditambah `payment_gateway` (STD-R, DD §0.4; transisi
--    dari notifikasi penyedia kelak); `ix_refund_payment_attempt_id` dihapus karena tidak melayani FK komposit
--    `fk_refund_receipt` (sudah dilayani `uq_refund_payment_receipt_id`) dan tidak dipakai query mana pun.
--
-- Kunci (§11.3): ALTER TABLE atas tabel refund yang kosong atau kecil (pra-production); CREATE OR REPLACE FUNCTION tanpa
-- DROP TRIGGER (KEPUTUSAN-158): trigger, pemilik, SECURITY INVOKER, search_path, dan REVOKE PUBLIC tetap.
--
-- Modul kritis T1 (pembayaran ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: DD A13.2, A14.1, A14.2, A14.4, A14.11, A14.12; PRD §3.5 (AB-34, AB-35); ADR-004, ADR-015 butir 6; TD-131.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225400000) THEN
    RAISE EXCEPTION 'migration order: version 20261225400000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Prasyarat butir 1: catatan eksekusi kosong (kolom NOT NULL tanpa backfill pada tabel T).
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.refund_execution_attempt) THEN
    RAISE EXCEPTION 'refund_execution_attempt must be empty before round_version is added (no backfill on class T)';
  END IF;
END $$;

-- 1. TD-1610.
ALTER TABLE app.refund_execution_attempt
  ADD COLUMN round_version integer NOT NULL,
  ADD CONSTRAINT fk_refund_execution_attempt_round
    FOREIGN KEY (refund_id, round_version) REFERENCES app.refund_status_event (refund_id, version),
  ADD CONSTRAINT ck_refund_execution_attempt_round_version CHECK (round_version >= 1);
-- Satu panggilan penyedia dan satu hasil per putaran processing (penjaga konkurensi di samping trigger).
CREATE UNIQUE INDEX uqp_refund_execution_attempt_dispatch_round
  ON app.refund_execution_attempt (refund_id, round_version) WHERE phase = 'dispatch';
CREATE UNIQUE INDEX uqp_refund_execution_attempt_result_round
  ON app.refund_execution_attempt (refund_id, round_version) WHERE phase = 'result';

-- Nomor catatan berurutan per refund; `dispatch` hanya saat refund `processing` dan untuk putaran versi proyeksi saat
-- ini (AB-35: tidak pernah saat `needs_review`); `result` hanya untuk putaran yang sudah dikirim. Proyeksi dikunci
-- FOR SHARE sehingga perpindahan status bersamaan berurutan dengan penulisan catatan.
CREATE OR REPLACE FUNCTION app.fn_refund_execution_attempt_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status  text;
  v_version integer;
  v_max     smallint;
BEGIN
  SELECT s.status, s.version INTO v_status, v_version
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
    IF v_status <> 'processing' OR NEW.round_version IS DISTINCT FROM v_version OR EXISTS (
         SELECT 1 FROM app.refund_execution_attempt a
          WHERE a.refund_id = NEW.refund_id AND a.round_version = NEW.round_version AND a.phase = 'dispatch') THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_execution_attempt_dispatch',
        MESSAGE = 'ck_refund_execution_attempt_dispatch: dispatch needs a processing refund not yet dispatched in this round';
    END IF;
  ELSIF NOT EXISTS (
         SELECT 1 FROM app.refund_execution_attempt a
          WHERE a.refund_id = NEW.refund_id AND a.round_version = NEW.round_version AND a.phase = 'dispatch') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_execution_attempt_result_round',
      MESSAGE = 'ck_refund_execution_attempt_result_round: a result belongs to a round that was dispatched';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_refund_execution_attempt_guard() IS
  'Catatan eksekusi refund: nomor berurutan, satu dispatch per putaran processing (round_version = versi proyeksi), result hanya untuk putaran yang dikirim, tidak pernah saat needs_review (AB-35)';

-- TD-1613 butir 3 (lihat kepala berkas).
DROP INDEX app.ix_refund_payment_attempt_id;

-- 2. TD-1611 (indeks parsial dan FK ikut terhapus bersama kolom).
ALTER TABLE app.partner_obligation DROP COLUMN journal_entry_id;

-- 3. TD-1612.
ALTER TABLE app.partner_obligation
  ADD COLUMN reverses_partner_obligation_id uuid NULL,
  ADD CONSTRAINT fk_partner_obligation_reverses_partner_obligation_id
    FOREIGN KEY (reverses_partner_obligation_id) REFERENCES app.partner_obligation (id),
  ADD CONSTRAINT ck_partner_obligation_not_self_reversal CHECK (reverses_partner_obligation_id IS DISTINCT FROM id),
  DROP CONSTRAINT uq_partner_obligation_refund_id_partner_id;
-- Satu kewajiban asal per rekanan per refund; satu pembalik per kewajiban (juga pelayan FK pembalik).
CREATE UNIQUE INDEX uqp_partner_obligation_refund_id_partner_id
  ON app.partner_obligation (refund_id, partner_id) WHERE reverses_partner_obligation_id IS NULL;
CREATE UNIQUE INDEX uqp_partner_obligation_reverses_partner_obligation_id
  ON app.partner_obligation (reverses_partner_obligation_id) WHERE reverses_partner_obligation_id IS NOT NULL;

-- Kewajiban asal: rekanan pesanan, tidak melebihi nominal refund, dan untuk pembatalan pasien tidak melebihi harga
-- rekanan terkunci (AB-34). Pembalik: menyalin kewajiban asal yang bukan pembalik.
CREATE OR REPLACE FUNCTION app.fn_partner_obligation_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_partner_total bigint;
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
    RETURN NEW;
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
  'Kewajiban rekanan: rekanan pesanan, tidak melebihi nominal refund dan (pembatalan pasien) harga rekanan terkunci; pembalik menyalin kewajiban asal (AB-34, ADR-004)';

-- 4. TD-1613.
ALTER TABLE app.partner_obligation_status_event
  DROP CONSTRAINT ck_partner_obligation_status_event_evidence,
  ADD CONSTRAINT ck_partner_obligation_status_event_evidence CHECK (
    to_status <> 'settled' OR evidence_reference IS NOT NULL),
  ADD CONSTRAINT ck_partner_obligation_status_event_evidence_reference CHECK (
    evidence_reference IS NULL OR evidence_reference ~ '^[!-~]{1,128}$');

ALTER TABLE app.refund_status_event
  DROP CONSTRAINT ck_refund_status_event_actor_type,
  ADD CONSTRAINT ck_refund_status_event_actor_type CHECK (actor_type IN ('patient','rs_admin','payment_gateway','system'));
