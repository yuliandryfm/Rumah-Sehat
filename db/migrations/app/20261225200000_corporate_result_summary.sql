-- db/migrations/app/20261225200000_corporate_result_summary.sql
-- US-1914 "Ringkasan hasil untuk HR dengan persetujuan" (BR-144, AB-84, AB-87; ADR-028 butir 3-4; KEPUTUSAN-258,
-- KEPUTUSAN-1789; DD A22 baris corporate_result_summary). Dua perubahan:
-- 0. data_key.container_type: + 'corporate_result_summary' (wadah DEK isi ringkasan; expand, hanya menambah nilai).
-- 1. corporate_result_summary (T, alias co_result_summary): satu kesimpulan kelaikan per peserta beku pesanan, isi
--    terenkripsi (summary_enc). Dicatat Layanan Pelanggan dari laporan klinik pelaksana (jalur Back Office; jalur
--    Partner Integration API belum ada, TD-740(b)).
--
-- Ketentuan:
-- - Isi ringkasan = kode kesimpulan kelaikan (`fit`, `fit_with_notes`, `temporarily_unfit`) yang ditetapkan dokter
--   pemeriksa klinik pelaksana, tanpa diagnosis dan tanpa nilai lab (KEPUTUSAN-1789). Kodenya data kesehatan (KEPUTUSAN-258),
--   jadi hanya ada di summary_enc; basis data tidak dapat memvalidasi nilainya, aplikasi menolak nilai lain saat
--   menulis dan saat membaca. Satu DEK per baris (wadah = ID baris), sehingga pemusnahan kunci memusnahkan ringkasan.
-- - Data transaksi immutable (ADR-004): tanpa UPDATE/DELETE. Koreksi = baris baru yang menggantikan baris berlaku
--   (previous_id), pola corporate_order_attendance: UQ NULLS NOT DISTINCT (previous_id, pesanan, peserta) menjadikan
--   riwayat satu rantai lurus dan dua pencatat bersamaan tidak dapat sama-sama menggantikan baris yang sama.
-- - Persetujuan TIDAK menjadi syarat menulis: persetujuan diperiksa saat BACA oleh fungsi akses HR (ADR-028 butir 3,
--   AB-87), bukan oleh tabel ini. Tabel ini tidak pernah dibaca admin Ruang Sehat (US-1914 AC4): tidak ada kebijakan
--   baca, Back Office hanya menulis.
-- - Rujukan peserta: FK komposit ke snapshot peserta pesanan (tenant tidak tertukar, ADR-028 butir 1).
-- - Penjaga (tg_co_result_summary_guard): pesanan Terjadwal atau Selesai dan hari layanan sudah tiba menurut jam
--   database (sama dengan kehadiran). Aplikasi memeriksa lebih dulu dengan kode respons sendiri; ini lapis kedua.
-- - Hak: rs_app S, I; rs_privacy_worker hanya (id, data_key_id) untuk pemusnahan DEK. Kategori retensi menunggu PT-24
--   (tidak ada end_action; pola corporate_share_consent_record).
--
-- Modul kritis T1 (enkripsi ADR-013, isolasi tenant ADR-028, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Kunci (§11.3): ALTER data_key mengambil ACCESS EXCLUSIVE sesaat (tabel kecil, NOT VALID lalu VALIDATE); sisanya
-- CREATE TABLE/INDEX/FUNCTION/TRIGGER baru. Alias (§1.2): co_result_summary.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225200000) THEN
    RAISE EXCEPTION 'migration order: version 20261225200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 0. Wadah DEK baru.
ALTER TABLE app.data_key
  DROP CONSTRAINT ck_data_key_container_type,
  ADD CONSTRAINT ck_data_key_container_type CHECK (container_type IN
    ('consultation_chat','consultation_clinical','lab_result','identity_document','claim',
     'integration_client','partner_bank_account','complaint_ticket','data_subject_request','status_note',
     'corporate_access_recovery','manual_settlement_note','order_manual_closure',
     'corporate_result_summary')) NOT VALID;
ALTER TABLE app.data_key VALIDATE CONSTRAINT ck_data_key_container_type;

-- 1. corporate_result_summary (T).
CREATE TABLE app.corporate_result_summary (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  corporate_order_id       uuid        NOT NULL,
  corporate_participant_id uuid        NOT NULL,
  corporate_client_id      uuid        NOT NULL,
  summary_enc              bytea       NOT NULL,
  data_key_id              uuid        NOT NULL,
  recorded_by              uuid        NOT NULL,
  previous_id              uuid        NULL,
  correlation_id           uuid        NOT NULL,
  CONSTRAINT pk_corporate_result_summary PRIMARY KEY (id),
  CONSTRAINT fk_co_result_summary_recorded_by FOREIGN KEY (recorded_by) REFERENCES app.account (id),
  -- Peserta beku pesanan yang sama dengan tenant yang sama (ADR-028 butir 1).
  CONSTRAINT fk_co_result_summary_order_participant_client
    FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id)
    REFERENCES app.corporate_order_participant (corporate_order_id, corporate_participant_id, corporate_client_id),
  CONSTRAINT fk_co_result_summary_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_co_result_summary_data_key_id UNIQUE (data_key_id),
  -- Sasaran FK pengganti: baris yang digantikan selalu milik peserta dan pesanan yang sama.
  CONSTRAINT uq_co_result_summary_id_order_participant UNIQUE (id, corporate_order_id, corporate_participant_id),
  CONSTRAINT fk_co_result_summary_previous
    FOREIGN KEY (previous_id, corporate_order_id, corporate_participant_id)
    REFERENCES app.corporate_result_summary (id, corporate_order_id, corporate_participant_id),
  CONSTRAINT uq_co_result_summary_previous
    UNIQUE NULLS NOT DISTINCT (previous_id, corporate_order_id, corporate_participant_id),
  CONSTRAINT ck_co_result_summary_not_self CHECK (previous_id IS NULL OR previous_id <> id),
  CONSTRAINT ck_co_result_summary_enc_format CHECK (
    summary_enc IS NULL OR (octet_length(summary_enc) >= 29 AND get_byte(summary_enc, 0) = 1))
);
-- Ringkasan berlaku per peserta pesanan (baca HR): baris pesanan, lalu baris tanpa pengganti lewat uq_co_result_summary_previous.
CREATE INDEX ix_co_result_summary_order_participant
  ON app.corporate_result_summary (corporate_order_id, corporate_participant_id);
COMMENT ON TABLE app.corporate_result_summary IS 'class:T module:korporat alias:co_result_summary';

REVOKE ALL ON app.corporate_result_summary FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_result_summary TO rs_app;
GRANT SELECT (id, data_key_id) ON app.corporate_result_summary TO rs_privacy_worker;

CREATE TRIGGER tg_corporate_result_summary_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_result_summary
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_result_summary_reject_truncate
  BEFORE TRUNCATE ON app.corporate_result_summary
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. Penjaga: status pesanan dan hari layanan (pola fn_co_attendance_guard).
CREATE FUNCTION app.fn_co_result_summary_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_state s
        WHERE s.corporate_order_id = NEW.corporate_order_id
          AND s.corporate_client_id = NEW.corporate_client_id
          AND s.status IN ('scheduled', 'completed')) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_result_summary_order_status',
      MESSAGE = 'ck_co_result_summary_order_status: a summary requires the order to be scheduled or completed';
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.corporate_order_schedule sc
        WHERE sc.corporate_order_id = NEW.corporate_order_id
          AND sc.corporate_client_id = NEW.corporate_client_id
          AND (now() AT TIME ZONE sc.time_zone)::date >= (sc.starts_at AT TIME ZONE sc.time_zone)::date) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_co_result_summary_service_day',
      MESSAGE = 'ck_co_result_summary_service_day: a summary is recorded from the service day onwards';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_result_summary_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_result_summary_guard() IS
  'Ringkasan hasil peserta pesanan korporat hanya untuk pesanan Terjadwal/Selesai sejak hari layanan (US-1914, KEPUTUSAN-1789)';
CREATE TRIGGER tg_co_result_summary_guard
  BEFORE INSERT ON app.corporate_result_summary
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_result_summary_guard();
