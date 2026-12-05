-- db/migrations/app/20261205700000_idp_intent_history_review_fix.sql
-- A32-T14 perbaikan review T1 atas B0-B2 (e2953a8): review keamanan K-1, K-2, K-3, K-5; review DBA S1.
-- 1. Rantai versi ketat riwayat status niat (KEPUTUSAN-1031; review keamanan K-2, K-3; DBA S1): fungsi trigger
--    app.fn_idp_intent_event_terminal_final (migrasi 20261205600000) diganti CREATE OR REPLACE (pemilik, hak EXECUTE,
--    dan trigger tg_idp_intent_event_terminal_final tetap). Urutan pemeriksaan untuk setiap baris baru:
--    a. Versi (niat, version) yang sudah terlihat -> RETURN NEW; UQ uq_idp_intent_event_intent_id_version memutuskan
--       (ON CONFLICT DO NOTHING = 0 baris / Appended::Lost, INSERT biasa = 23505). Sebelumnya pemeriksaan terminal
--       mendahului arbitrase ON CONFLICT sehingga transaksi yang kalah balapan sesudah lawan meng-commit hasil terminal
--       mendapat 23514 dan transaksinya gagal (AB-36 dilanggar).
--    b. Status terminal final (KEPUTUSAN-1024, tidak berubah): from_status terminal atau riwayat sudah memuat
--       to_status terminal -> 23514 ck_idp_intent_event_terminal_final.
--    c. Rantai versi: event pertama wajib versi 1 (from_status NULL tetap ditegakkan ck_idp_intent_event_from_status);
--       selain itu version = max(version) + 1 dan from_status = to_status versi max -> selain itu 23514
--       ck_idp_intent_event_version_chain. Dengan (c), transaksi yang snapshot-nya lama (REPEATABLE READ, atau dua
--       transaksi bersamaan) hanya dapat menyisipkan versi max+1 menurut snapshotnya; bila lawan sudah memakai versi
--       itu, sisipan bertabrakan dengan UQ (niat, versi) yang memeriksa baris ter-commit di luar snapshot. Jadi baris
--       "sesudah terminal" tidak pernah tersimpan tanpa kunci tambahan.
-- 2. Proyeksi status niat maju saja (KEPUTUSAN-1032; review keamanan K-1): trigger BEFORE UPDATE baris
--    tg_idp_intent_state_forward_only pada app.idp_provisioning_intent_state menolak (23514
--    ck_idp_intent_state_forward_only) UPDATE yang mengganti idp_provisioning_intent_id, berangkat dari status terminal
--    (succeeded, rejected, failed), atau tidak menaikkan version tepat satu. FK komposit ke riwayat saja meloloskan
--    proyeksi yang dimundurkan ke versi lama yang benar-benar ada (mis. succeeded v2 -> pending v1). Jalur sah
--    IntentStatusStore::project (idp_repo.rs) selalu "SET version = $3 WHERE version = $3 - 1" dari status pending.
-- 3. Satu niat send_wa_reenroll per niat asal (KEPUTUSAN-1033; review keamanan K-5): partial unique index
--    uqp_idp_intent_origin_intent_id_send_wa_reenroll (origin_intent_id) WHERE operation = 'send_wa_reenroll'.
--
-- Modul kritis T1 (file migrasi skema; autentikasi/pemulihan akses): review DBA + keamanan. Maju saja (ADR-019); tidak
-- mengubah data dan hak. Kode versi sebelumnya tetap berjalan: idp_repo.rs hanya menulis v1 pending lalu satu hasil
-- dengan version = proyeksi + 1 dan from_status = status proyeksi (rantai sah), UPDATE proyeksi hanya v -> v+1 dari
-- pending, dan niat send_wa_reenroll belum ditulis kode mana pun (B6). Riwayat yang sudah ada tidak diperiksa ulang
-- (trigger hanya untuk baris baru); data production belum ada untuk fitur pemulihan (TD-241). Kunci (§11.3): CREATE OR
-- REPLACE FUNCTION tanpa kunci tabel; CREATE TRIGGER pada proyeksi mengambil SHARE ROW EXCLUSIVE sesaat; CREATE UNIQUE
-- INDEX (bukan CONCURRENTLY, tidak boleh di dalam transaksi migrasi) mengambil SHARE pada idp_provisioning_intent
-- (menahan INSERT niat selama pembangunan indeks; tabel kecil) di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205700000) THEN
    RAISE EXCEPTION 'migration order: version 20261205700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A1.6 idp_provisioning_intent_status_event: versi yang sudah ada ke UQ, status terminal final, rantai versi ketat.
CREATE OR REPLACE FUNCTION app.fn_idp_intent_event_terminal_final()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  -- a. AB-36: versi yang sudah ada diputuskan UQ (niat, versi) / ON CONFLICT, bukan trigger.
  IF EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e
              WHERE e.idp_provisioning_intent_id = NEW.idp_provisioning_intent_id
                AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  -- b. Status terminal final (KEPUTUSAN-1024).
  IF NEW.from_status IN ('succeeded','rejected','failed')
     OR EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event e
                 WHERE e.idp_provisioning_intent_id = NEW.idp_provisioning_intent_id
                   AND e.to_status IN ('succeeded','rejected','failed')) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_idp_intent_event_terminal_final',
      MESSAGE = 'ck_idp_intent_event_terminal_final: provisioning intent already reached a terminal status';
  END IF;
  -- c. Rantai versi ketat (KEPUTUSAN-1031).
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.idp_provisioning_intent_status_event e
   WHERE e.idp_provisioning_intent_id = NEW.idp_provisioning_intent_id
   ORDER BY e.version DESC
   LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status)) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_idp_intent_event_version_chain',
      MESSAGE = 'ck_idp_intent_event_version_chain: provisioning intent status event does not follow the latest version';
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_idp_intent_event_terminal_final() IS
  'Riwayat status niat penyediaan identitas: versi yang sudah ada diputuskan UQ/ON CONFLICT (AB-36); status terminal final (KEPUTUSAN-1024); versi baru = max+1 dengan from_status = to_status pendahulu, event pertama versi 1 (KEPUTUSAN-1031)';

-- 2. A1.7 idp_provisioning_intent_state: proyeksi maju saja.
CREATE FUNCTION app.fn_idp_intent_state_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.idp_provisioning_intent_id IS DISTINCT FROM OLD.idp_provisioning_intent_id
     OR OLD.status IN ('succeeded','rejected','failed')
     OR NEW.version IS DISTINCT FROM OLD.version + 1 THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_idp_intent_state_forward_only',
      MESSAGE = 'ck_idp_intent_state_forward_only: provisioning intent projection may only advance one version from a non-terminal status';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_idp_intent_state_forward_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_idp_intent_state_forward_only() IS
  'Proyeksi status niat penyediaan identitas hanya maju satu versi dari status non-terminal, tanpa berpindah niat (KEPUTUSAN-1032)';
CREATE TRIGGER tg_idp_intent_state_forward_only
  BEFORE UPDATE ON app.idp_provisioning_intent_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_idp_intent_state_forward_only();

-- 3. A1.5 idp_provisioning_intent: satu niat send_wa_reenroll per niat asal.
CREATE UNIQUE INDEX uqp_idp_intent_origin_intent_id_send_wa_reenroll
  ON app.idp_provisioning_intent (origin_intent_id) WHERE operation = 'send_wa_reenroll';
