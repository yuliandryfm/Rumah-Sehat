-- db/migrations/app/20261225800000_refund_manual_transfer.sql
-- TD-1942 (sisa TD-1602, TD-1400; US-808 AC2/AC4, AB-35; ADR-004, ADR-005, ADR-015 butir 6). Modul pembayaran.
-- Pencatatan refund manual oleh Keuangan untuk refund "Perlu dicek" yang belum pernah dikirim ke payment gateway:
-- sebelum adaptor refund DOKU ada (TD-1606), pekerja refund hanya menandai "Perlu dicek" sesudah PB-19 dan Keuangan
-- mentransfer dana di luar aplikasi (KEPUTUSAN-2029, KEPUTUSAN-2682). Transisi `needs_review -> succeeded` sudah ada di
-- tabel transisi (PRD §3.6 "status penyedia diketahui"); yang ditambahkan hanya rujukan bukti transfer di baris riwayat
-- yang sama (pola `partner_obligation_status_event.evidence_reference`, TD-1613) dan penjaganya.
--
-- 1. `refund_status_event.evidence_reference` (NULL): rujukan bukti transfer (kode ASCII tercetak tanpa spasi, 1-128,
--    pola TD-1613; bukan teks bebas dan bukan nomor rekening, ADR-005). Diisi tepat untuk alasan
--    `finance_manual_transfer`, dan alasan itu hanya untuk `needs_review -> succeeded` oleh Keuangan (`rs_admin`).
--    Kolom baru NULL tanpa nilai bawaan (perubahan katalog saja); CHECK baru memvalidasi tabel R yang masih kecil
--    (pra-production).
-- 2. `fn_refund_status_chain`: refund yang pernah punya catatan `dispatch` ke penyedia tidak dapat dicatat manual
--    (AB-35: status penyedia harus diketahui lebih dulu; mencegah dana dikembalikan dua kali bila penyedia ternyata
--    sudah mengeksekusi). Refund "Perlu dicek" tidak pernah menerima `dispatch` baru (penjaga
--    `fn_refund_execution_attempt_guard`), sehingga pemeriksaan ini tidak berlomba dengan pekerja refund.
--
-- Kunci (§11.3): ALTER TABLE atas tabel R yang kecil; CREATE OR REPLACE FUNCTION tanpa DROP TRIGGER (KEPUTUSAN-158):
-- trigger, pemilik, SECURITY INVOKER, search_path, dan REVOKE PUBLIC tetap.
--
-- Modul kritis T1 (pembayaran ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: DD A14.2; PRD §3.5 (AB-32, AB-35), §3.6 (refund), US-808; ADR-004, ADR-005; KEPUTUSAN-2029, KEPUTUSAN-2682;
-- TD-1613.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225800000) THEN
    RAISE EXCEPTION 'migration order: version 20261225800000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1.
ALTER TABLE app.refund_status_event
  ADD COLUMN evidence_reference text NULL,
  ADD CONSTRAINT ck_refund_status_event_evidence_reference CHECK (
    evidence_reference IS NULL OR evidence_reference ~ '^[!-~]{1,128}$'),
  ADD CONSTRAINT ck_refund_status_event_manual_transfer_evidence CHECK (
    (reason_code IS NOT DISTINCT FROM 'finance_manual_transfer') = (evidence_reference IS NOT NULL)),
  ADD CONSTRAINT ck_refund_status_event_manual_transfer_shape CHECK (
    reason_code IS DISTINCT FROM 'finance_manual_transfer'
    OR (actor_type = 'rs_admin' AND from_status = 'needs_review' AND to_status = 'succeeded'));

-- 2.
CREATE OR REPLACE FUNCTION app.fn_refund_status_chain()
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
  IF NEW.reason_code = 'finance_manual_transfer' AND EXISTS (
       SELECT 1 FROM app.refund_execution_attempt a WHERE a.refund_id = NEW.refund_id AND a.phase = 'dispatch') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_refund_status_event_manual_transfer_undispatched',
      MESSAGE = 'ck_refund_status_event_manual_transfer_undispatched: a refund sent to the provider cannot be recorded as transferred manually';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_refund_status_chain() IS
  'Riwayat status refund: rantai versi (AB-36), tabel transisi AB-32/AB-35, dan transfer manual Keuangan hanya untuk refund yang belum pernah dikirim ke penyedia (TD-1942)';
