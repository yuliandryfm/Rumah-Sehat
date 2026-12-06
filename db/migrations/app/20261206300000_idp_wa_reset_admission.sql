-- db/migrations/app/20261206300000_idp_wa_reset_admission.sql
-- A32-T14 bagian B5b (rancangan A32-T14 Revisi 1 §3.2 "Batas harian lapis IdP"; TD-259; review DBA bagian 3 D1, D2;
-- review keamanan bagian 3 L-C):
-- 1. Tabel app.idp_wa_reset_admission (T, alias idp_reset_admission, KEPUTUSAN-1191): tiket penerimaan batas harian
--    reset faktor WhatsApp lapis IdP. Worker IdP menyisipkan tiket niat reset di transaksi yang sama dengan hitungan
--    batas harian, di bawah pg_advisory_xact_lock(102, 1) (physical schema §6.4), sebelum panggilan Keycloak. Job serentak
--    berikutnya menghitung tiket yang riwayat niatnya belum rejected/failed bersama niat yang sudah succeeded, sehingga
--    batas 5 per 24 jam tidak lagi terlewati sebesar ukuran batch (TD-259). Satu tiket per niat (UNIQUE intent_id);
--    niat yang sudah bertiket adalah lanjutan percobaan sebelumnya dan tidak dihitung ulang. created_at selalu jam server
--    (pola fn_car_execution_server_time, KEPUTUSAN-1024) supaya pemanggil tidak dapat memundurkan tiket keluar jendela
--    24 jam. Tiket palsu yang disisipkan rs_app hanya menghabiskan kuota (gagal-tertutup: reset tertunda, bukan lolos).
-- 2. Indeks parsial ix_idp_intent_id_reset_wa_factor (review DBA bagian 3 D2): hitungan harian mulai dari niat
--    reset_wa_factor (sedikit) lalu riwayatnya lewat uq_idp_intent_event_intent_id_version, bukan memindai seluruh
--    riwayat niat.
--
-- Modul kritis T1 (file migrasi skema dan hak role; autentikasi/pemulihan akses): review DBA + keamanan. Maju saja
-- (ADR-019); tidak mengubah data. Hak baru hanya rs_app SELECT, INSERT pada tabel baru (kelas T, DD §0.6); trigger
-- menolak UPDATE/DELETE/TRUNCATE. Kode versi sebelumnya tetap berjalan: tabel baru tidak dibaca kode lama, dan indeks
-- tidak mengubah hasil query. Retensi tiket mengikuti TD-241 (baris kecil, paling banyak beberapa per hari). Kunci
-- (§11.3): CREATE TABLE baru tanpa kunci pada tabel lain selain REFERENCES (SHARE ROW EXCLUSIVE sesaat pada
-- idp_provisioning_intent); CREATE INDEX (bukan CONCURRENTLY, tidak boleh di dalam transaksi migrasi) mengambil SHARE
-- pada idp_provisioning_intent (menahan INSERT niat selama pembangunan; tabel kecil) di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206300000) THEN
    RAISE EXCEPTION 'migration order: version 20261206300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1a. A1.8 idp_wa_reset_admission (T): STD-T.
CREATE TABLE app.idp_wa_reset_admission (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  intent_id  uuid        NOT NULL,
  CONSTRAINT pk_idp_wa_reset_admission PRIMARY KEY (id),
  CONSTRAINT uq_idp_reset_admission_intent_id UNIQUE (intent_id),
  CONSTRAINT fk_idp_reset_admission_intent_id FOREIGN KEY (intent_id)
    REFERENCES app.idp_provisioning_intent (id)
);
COMMENT ON TABLE app.idp_wa_reset_admission IS 'class:T module:identitas alias:idp_reset_admission';

REVOKE ALL ON app.idp_wa_reset_admission FROM PUBLIC;
GRANT SELECT, INSERT ON app.idp_wa_reset_admission TO rs_app;

CREATE TRIGGER tg_idp_reset_admission_reject_ud
  BEFORE UPDATE OR DELETE ON app.idp_wa_reset_admission
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_idp_reset_admission_reject_truncate
  BEFORE TRUNCATE ON app.idp_wa_reset_admission
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 1b. Jam server: pemanggil dengan hak INSERT tidak dapat memundurkan tiket keluar jendela 24 jam.
CREATE FUNCTION app.fn_idp_reset_admission_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_idp_reset_admission_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_idp_reset_admission_server_time() IS
  'Waktu tiket penerimaan batas harian reset faktor WhatsApp selalu jam server saat INSERT (KEPUTUSAN-1191, TD-259)';
CREATE TRIGGER tg_idp_reset_admission_server_time
  BEFORE INSERT ON app.idp_wa_reset_admission
  FOR EACH ROW EXECUTE FUNCTION app.fn_idp_reset_admission_server_time();

-- 2. A1.5 idp_provisioning_intent: indeks hitungan harian reset (review DBA bagian 3 D2).
CREATE INDEX ix_idp_intent_id_reset_wa_factor
  ON app.idp_provisioning_intent (id) WHERE operation = 'reset_wa_factor';
