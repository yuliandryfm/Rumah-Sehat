-- db/migrations/app/20261217600000_corporate_share_consent.sql
-- US-1913 "Persetujuan berbagi ringkasan oleh peserta" (ADR-028 butir 3, KEPUTUSAN-257; DD A20 baris
-- corporate_share_consent_record). Tiga perubahan:
-- 1. A3.1 consent_text_version.consent_type: + 'corporate_result_sharing' (teks persetujuan peserta korporat untuk
--    membagikan ringkasan hasil ke perusahaan pemesan). Hanya menambah nilai (expand, ADR-019 butir 2).
-- 2. Seed versi teks jenis itu bertanda DRAF beserta satu butir (pola seed 20261126310000 dan 20261216410000,
--    KEPUTUSAN-289): teks final menunggu L-18 (US-1913 AC4), jenis ringkasan menunggu PT-65 [TIDAK DIKETAHUI].
-- 3. corporate_share_consent_record (L): bukti beri/tarik persetujuan berbagi per peserta tertaut, per perusahaan, per
--    pesanan, dengan versi teks (US-1913 AC2). Append-only; status terkini = baris terbaru per penautan; bawaan (tanpa
--    baris) = tidak berbagi (AC1); penarikan berlaku ke depan (baris baru, baris lama tetap).
--
-- Modul kritis T1 (persetujuan dan hak subjek data EP-16; persetujuan berbagi ringkasan hasil peserta AB-87; file
-- migrasi skema dan hak role; ADR-004, ADR-008, ADR-028): review DBA. Sumber: DD §0.4 STD-L, §0.6 A, A3.1, A20;
-- docs/05-physical-schema.md §4.1, §4.9, §11.2, §11.3; pola migrasi 20261120100000_privacy_consent.sql (consent_record:
-- jam server, penolak, penjaga DELETE) dan 20261208200000_participant_import_batch.sql (L modul korporat).
-- Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Ketentuan:
-- - Isolasi tenant di lapisan aplikasi (CorporateScope/akun pemanggil), TANPA RLS (ADR-012 butir 5, ADR-028 butir 1).
--   Baris diikat FK komposit ke undangan (perusahaan, pesanan, peserta sama) dan FK ke jawaban undangan (penautan
--   ada). Jawaban harus `accepted` (penautan, bukan penolakan) ditegakkan aplikasi: CHECK lintas tabel tidak dipakai
--   (pola DD A1.2).
-- - Hanya rujukan ID dan kode; tanpa data pribadi teks, sehingga tanpa kolom "Anonimkan". Kategori retensi menunggu
--   PT-24: penanda "pending_pt_24" dan daftar end_action kosong, sehingga semua DELETE ditolak penjaga (pola
--   consent_record).
-- - created_at dipaksa jam server (clock_timestamp) oleh trigger: bukti tidak dapat diisi mundur/maju (pola
--   consent_record) dan urutannya mengikuti urutan penulisan di bawah kunci penautan.
-- - Index: satu, untuk status terkini per penautan (AC1, AC2) dan pencarian bukti per penautan (hak subjek data);
--   FK lain tidak diindeks (§4.1 butir 4).
-- - Kunci (§11.3): ALTER consent_text_version mengambil ACCESS EXCLUSIVE sesaat (tabel kecil) di bawah lock_timeout 5
--   detik; sisanya CREATE TABLE/INDEX/FUNCTION/TRIGGER baru.
-- - Alias (§1.2): corp_share_consent.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217600000) THEN
    RAISE EXCEPTION 'migration order: version 20261217600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A3.1: jenis teks persetujuan berbagi ringkasan hasil peserta korporat.
ALTER TABLE app.consent_text_version
  DROP CONSTRAINT ck_consent_text_version_consent_type,
  ADD CONSTRAINT ck_consent_text_version_consent_type CHECK (consent_type IN
    ('patient_data_processing','family_adult_statement','guardian_consent','corporate_hr_registration',
     'corporate_result_sharing'));

-- 2. Seed versi teks DRAF (US-1913 AC4). Isi `content` berformat `rs-consent-text/1` dengan `draft_notice`: production
-- menolak menyajikan dan menerima persetujuan atas versi draf (DraftPolicy::Reject, KEPUTUSAN-289). Seluruh isi bagian
-- dan label butir adalah penanda DRAF, bukan teks hukum. Kalimat penarikan diambil dari PRD US-1913 AC2/AC4 dan ADR-028
-- butir 3. effective_from = now() + 1 detik supaya penerbitan di transaksi yang sama lolos effective_lock (alasan di
-- seed 20261126200000). Butir tunggal bertanda wajib: artinya kotak itu yang dicentang untuk memberi persetujuan;
-- tidak mencentang = tidak berbagi (bawaan, AC1). Butir bukan butir utama (US-1601 AC2 tidak berlaku untuknya).
INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from)
VALUES (
  '01a2008d-7400-7000-8000-000000000d01',
  'corporate_result_sharing',
  '0.1-draf',
  $json${
  "format": "rs-consent-text/1",
  "draft_notice": "DRAF: teks persetujuan berbagi ringkasan hasil menunggu L-18 (tim legal) dan Petugas PDP; jenis ringkasan menunggu PT-65; retensi dan jangka waktu pemrosesan menunggu PT-24. Versi final wajib terbit sebagai versi baru sebelum go-live.",
  "sections": [
    {"code": "legal_basis", "title": "(a) Dasar hukum pemrosesan", "body": "[DRAF] Teks bagian ini menunggu L-18 (tim legal)."},
    {"code": "purpose", "title": "(b) Tujuan pemrosesan", "body": "[DRAF] Membagikan ringkasan hasil pemeriksaan Anda kepada perusahaan yang memesan layanan ini. Teks final menunggu L-18 dan Petugas PDP."},
    {"code": "data_types", "title": "(c) Jenis dan relevansi data yang diproses", "body": "[DRAF] Jenis ringkasan yang dibagikan menunggu PT-65. Hasil lengkap tidak dibagikan kepada perusahaan."},
    {"code": "document_retention", "title": "(d) Jangka waktu retensi dokumen yang memuat data pribadi", "body": "[DRAF] Teks bagian ini menunggu PT-24."},
    {"code": "collected_information", "title": "(e) Rincian informasi yang dikumpulkan", "body": "[DRAF] Teks bagian ini menunggu L-18 dan Petugas PDP."},
    {"code": "processing_period", "title": "(f) Jangka waktu pemrosesan", "body": "[DRAF] Teks bagian ini menunggu PT-24."},
    {"code": "subject_rights", "title": "(g) Hak subjek data", "body": "[DRAF] Anda dapat menarik persetujuan ini kapan saja. Penarikan berlaku ke depan dan tidak menarik ekspor yang sudah diunduh HR. Teks final menunggu L-18 dan Petugas PDP."}
  ],
  "contact": {"title": "Kontak Ruang Sehat", "body": "[DRAF] Kontak Ruang Sehat menunggu penetapan sebelum go-live."}
}$json$,
  now() + interval '1 second'
);

INSERT INTO app.consent_item (id, consent_text_version_id, item_code, label, is_primary, is_required, sort_order)
VALUES (
  '01a2008d-7400-7000-8000-000000000d02',
  '01a2008d-7400-7000-8000-000000000d01',
  'corporate_result_sharing',
  '[DRAF] Saya setuju ringkasan hasil pemeriksaan saya dibagikan kepada perusahaan pemesan layanan ini.',
  false,
  true,
  1
);

UPDATE app.consent_text_version
   SET published_at = now(), updated_at = now()
 WHERE id = '01a2008d-7400-7000-8000-000000000d01';

-- 3. corporate_share_consent_record (L): bukti beri/tarik persetujuan berbagi ringkasan oleh peserta tertaut.
CREATE TABLE app.corporate_share_consent_record (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  corporate_client_id      uuid        NOT NULL,
  corporate_order_id       uuid        NOT NULL,
  corporate_participant_id uuid        NOT NULL,
  corporate_invitation_id  uuid        NOT NULL,
  consent_text_version_id  uuid        NOT NULL,
  action                   text        NOT NULL,
  channel                  text        NOT NULL,
  correlation_id           uuid        NOT NULL,
  CONSTRAINT pk_corporate_share_consent_record PRIMARY KEY (id),
  -- Undangan yang diterima peserta: perusahaan, pesanan, dan peserta sama dengan undangan (tenant tidak tertukar).
  CONSTRAINT fk_corp_share_consent_invitation_client_order_participant
    FOREIGN KEY (corporate_invitation_id, corporate_client_id, corporate_order_id, corporate_participant_id)
    REFERENCES app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id),
  -- Penautan ada (satu jawaban per undangan); keputusan `accepted` ditegakkan aplikasi.
  CONSTRAINT fk_corp_share_consent_invitation_response
    FOREIGN KEY (corporate_invitation_id) REFERENCES app.corporate_invitation_response (corporate_invitation_id),
  CONSTRAINT fk_corp_share_consent_consent_text_version_id
    FOREIGN KEY (consent_text_version_id) REFERENCES app.consent_text_version (id),
  CONSTRAINT ck_corp_share_consent_action CHECK (action IN ('granted','withdrawn')),
  -- Hanya peserta tertaut lewat aplikasi pasien (ADR-028 butir 3: HR dan admin tidak dapat memberi atau menarik).
  CONSTRAINT ck_corp_share_consent_channel CHECK (channel IN ('patient_app'))
);
-- Status terkini per penautan (US-1913 AC1, AC2) dan bukti per penautan (hak subjek data).
CREATE INDEX ix_corp_share_consent_invitation_created_at
  ON app.corporate_share_consent_record (corporate_invitation_id, created_at DESC, id DESC);
COMMENT ON TABLE app.corporate_share_consent_record IS
  'class:L module:korporat alias:corp_share_consent log_category:pending_pt_24';

REVOKE ALL ON app.corporate_share_consent_record FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_share_consent_record TO rs_app;
GRANT SELECT (id, created_at, corporate_invitation_id) ON app.corporate_share_consent_record TO rs_privacy_worker;
GRANT DELETE ON app.corporate_share_consent_record TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_corporate_share_consent_record_reject_update
  BEFORE UPDATE ON app.corporate_share_consent_record
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_share_consent_record_reject_truncate
  BEFORE TRUNCATE ON app.corporate_share_consent_record
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
-- Waktu bukti = jam server saat INSERT untuk semua role (pola fn_consent_record_server_time), memakai clock_timestamp()
-- dan bukan now(): aplikasi mengunci penautan lebih dulu lalu menulis, sehingga waktu dinding saat INSERT mengikuti
-- urutan keputusan; now() (awal transaksi) dapat membuat keputusan yang menunggu kunci tampak lebih tua dari keputusan
-- yang mendahuluinya (pola usulan TD-545).
CREATE FUNCTION app.fn_corporate_share_consent_record_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := clock_timestamp();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corporate_share_consent_record_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corporate_share_consent_record_server_time() IS
  'Waktu bukti persetujuan berbagi ringkasan selalu jam server saat INSERT (US-1913 AC2)';
CREATE TRIGGER tg_corporate_share_consent_record_server_time
  BEFORE INSERT ON app.corporate_share_consent_record
  FOR EACH ROW EXECUTE FUNCTION app.fn_corporate_share_consent_record_server_time();
CREATE TRIGGER tg_corporate_share_consent_record_guard_delete
  BEFORE DELETE ON app.corporate_share_consent_record
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');
