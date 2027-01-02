-- db/migrations/app/20261231410000_payment_refund_claim_decision.sql
-- US-807 bagian 2 (keputusan klaim refund oleh Layanan Pelanggan atau Super Admin, AC3-AC5; TD-2853, sebagian TD-2858):
-- refund.claim_id (DD A14.1), rantai versi claim_status_event (A14.7), dan A14.10 claim_escalation (AB-33).
--
-- Modul kritis T1 (klaim, refund, dan kewajiban rekanan ADR-015; file migrasi dan hak role ADR-008): review DBA +
-- keamanan. Sumber: docs/04-data-dictionary.md §0.6 A, A14.1, A14.6, A14.7, A14.10; docs/05-physical-schema.md §4.5,
-- §4.6, §11.2, §11.3; PRD US-807 AC3-AC5, §3.5 (RF-07 "penyebab platform", AB-33, AB-34, AB-36); KEPUTUSAN-50. Maju
-- saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Perubahan:
-- 1. claim: UQ (id, patient_order_id, claim_case) sebagai sasaran FK komposit refund (refund atas klaim selalu untuk
--    pesanan dan kasus klaim itu sendiri).
-- 2. refund.claim_id (NULL, DD A14.1): FK komposit (claim_id, patient_order_id, refund_case) -> claim (MATCH SIMPLE:
--    refund tanpa klaim tidak diperiksa); CHECK kasus klaim (RF-06/07/10/16/17) = claim_id terisi; CHECK RF-07 =
--    kelompok penanggung `platform_cause` (PRD §3.5 matriks RF-07); UQp (claim_id) = satu refund per klaim. Trigger
--    tg_refund_claim_guard: refund atas klaim hanya bila proyeksi klaim berstatus `approved` (keputusan dan refund ditulis
--    di transaksi yang sama, US-807 AC3; lapis kedua di samping aplikasi).
-- 3. claim_status_event: trigger tg_claim_status_event_chain (pola fn_refund_status_chain): versi baru = versi terakhir
--    + 1, from_status = to_status terakhir, transisi hanya NULL -> submitted dan submitted -> approved | rejected.
--    CHECK ck_claim_status_event_shape tetap (keputusan di versi 2, final); koreksi keputusan menunggu TD-2854.
-- 4. A14.10 claim_escalation (T): satu baris per klaim yang melewati batas keputusan PB-05 tanpa keputusan (AB-33,
--    US-807 AC5), ditulis job eskalasi (created_by NULL = sistem). Penjaga tg_claim_escalation_guard: klaim masih
--    `submitted` dan batas keputusannya sudah lewat pada created_at (jam aplikasi, KEPUTUSAN-131). Klaim tidak pernah
--    disetujui atau ditolak otomatis; eskalasi hanya menandai dan memindahkan wewenang keputusan ke Super Admin.
--
-- Ketentuan:
-- - Kolom baru refund.claim_id NULL tanpa nilai bawaan (metadata saja); baris lama (RF-01) memenuhi CHECK baru (kasus
--   bukan klaim dan claim_id NULL), sehingga CHECK ditambah langsung tervalidasi (pola 20261224600000: sqlx menjalankan
--   satu berkas dalam satu transaksi, NOT VALID + VALIDATE di berkas yang sama tidak mengurangi kunci). Tabel refund
--   masih kecil sebelum go-live.
-- - claim_escalation tanpa data pribadi: rs_privacy_worker tanpa hak (pemusnahan wadah `claim` tidak menyentuhnya).
-- - Kunci (§11.3): ALTER TABLE refund/claim mengambil ACCESS EXCLUSIVE sesaat (lock_timeout 5s); CREATE TABLE/INDEX/
--   TRIGGER/FUNCTION baru.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261231410000) THEN
    RAISE EXCEPTION 'migration order: version 20261231410000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. claim: sasaran FK komposit refund.
ALTER TABLE app.claim
  ADD CONSTRAINT uq_claim_id_patient_order_id_claim_case UNIQUE (id, patient_order_id, claim_case);

-- 2. refund.claim_id (DD A14.1).
ALTER TABLE app.refund ADD COLUMN claim_id uuid NULL;
ALTER TABLE app.refund
  ADD CONSTRAINT fk_refund_claim_id_patient_order_id_refund_case
    FOREIGN KEY (claim_id, patient_order_id, refund_case) REFERENCES app.claim (id, patient_order_id, claim_case),
  -- Refund kasus klaim selalu lahir dari klaim yang disetujui; kasus lain tidak pernah membawa klaim (DD A14.1).
  ADD CONSTRAINT ck_refund_claim_id CHECK (
    (refund_case IN ('rf_06','rf_07','rf_10','rf_16','rf_17')) = (claim_id IS NOT NULL)),
  -- RF-07 "layanan gagal karena gangguan platform": kelompok penyebab platform (PRD §3.5, AB-34).
  ADD CONSTRAINT ck_refund_rf_07_platform_cause CHECK (refund_case <> 'rf_07' OR liability_group = 'platform_cause');
-- Satu refund per klaim (DD A14.1 UQp); juga pelayan FK komposit.
CREATE UNIQUE INDEX uqp_refund_claim_id ON app.refund (claim_id) WHERE claim_id IS NOT NULL;

-- Refund atas klaim hanya untuk klaim yang sudah Disetujui (US-807 AC3).
CREATE FUNCTION app.fn_refund_claim_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.claim_id IS NOT NULL
     AND NOT EXISTS (SELECT 1 FROM app.claim_state s WHERE s.claim_id = NEW.claim_id AND s.status = 'approved') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_claim_approved',
      MESSAGE = 'ck_refund_claim_approved: a claim refund requires an approved claim';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_refund_claim_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_refund_claim_guard() IS
  'Refund atas klaim hanya bila klaim berstatus Disetujui (US-807 AC3)';
CREATE TRIGGER tg_refund_claim_guard
  BEFORE INSERT ON app.refund
  FOR EACH ROW EXECUTE FUNCTION app.fn_refund_claim_guard();

-- 3. Rantai versi claim_status_event (AB-36; TD-2858).
CREATE FUNCTION app.fn_claim_status_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  -- Versi yang sudah ada: biarkan UQ uq_claim_status_event_claim_id_version yang menolak (ON CONFLICT DO NOTHING
  -- di aplikasi = kalah bersaing tanpa membatalkan transaksi).
  IF EXISTS (SELECT 1 FROM app.claim_status_event e WHERE e.claim_id = NEW.claim_id AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.claim_status_event e WHERE e.claim_id = NEW.claim_id ORDER BY e.version DESC LIMIT 1;
  IF (v_max_version IS NULL AND (NEW.version <> 1 OR NEW.to_status <> 'submitted'))
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status
              OR (NEW.from_status, NEW.to_status) NOT IN (('submitted','approved'), ('submitted','rejected')))) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_claim_status_event_version_chain',
      MESSAGE = 'ck_claim_status_event_version_chain: status event does not follow the latest version or the transition table';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_claim_status_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_claim_status_chain() IS
  'Riwayat status klaim: rantai versi (AB-36) dan transisi submitted -> approved | rejected (US-807 AC3-AC4)';
CREATE TRIGGER tg_claim_status_event_chain
  BEFORE INSERT ON app.claim_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_claim_status_chain();

-- 4. A14.10 claim_escalation (T).
CREATE TABLE app.claim_escalation (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  created_by uuid        NULL,
  claim_id   uuid        NOT NULL,
  CONSTRAINT pk_claim_escalation PRIMARY KEY (id),
  CONSTRAINT fk_claim_escalation_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_claim_escalation_claim_id FOREIGN KEY (claim_id) REFERENCES app.claim (id),
  -- Satu eskalasi per klaim (DD A14.10); juga pelayan FK claim_id.
  CONSTRAINT uq_claim_escalation_claim_id UNIQUE (claim_id),
  -- Eskalasi ditulis job sistem (AB-33).
  CONSTRAINT ck_claim_escalation_created_by CHECK (created_by IS NULL)
);
COMMENT ON TABLE app.claim_escalation IS 'class:T module:pembayaran';

REVOKE ALL ON app.claim_escalation FROM PUBLIC;
GRANT SELECT, INSERT ON app.claim_escalation TO rs_app;

CREATE TRIGGER tg_claim_escalation_reject_ud
  BEFORE UPDATE OR DELETE ON app.claim_escalation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_claim_escalation_reject_truncate
  BEFORE TRUNCATE ON app.claim_escalation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Eskalasi hanya untuk klaim Diajukan yang batas keputusannya sudah lewat (AB-33, US-807 AC5).
CREATE FUNCTION app.fn_claim_escalation_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.claim c JOIN app.claim_state s ON s.claim_id = c.id
        WHERE c.id = NEW.claim_id AND s.status = 'submitted' AND c.decision_due_at < NEW.created_at) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_claim_escalation_overdue_submitted',
      MESSAGE = 'ck_claim_escalation_overdue_submitted: only a submitted claim past its decision deadline can be escalated';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_claim_escalation_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_claim_escalation_guard() IS
  'Eskalasi klaim: hanya klaim Diajukan yang melewati batas keputusan PB-05 (AB-33)';
CREATE TRIGGER tg_claim_escalation_guard
  BEFORE INSERT ON app.claim_escalation
  FOR EACH ROW EXECUTE FUNCTION app.fn_claim_escalation_guard();
