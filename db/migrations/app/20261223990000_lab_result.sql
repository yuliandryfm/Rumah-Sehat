-- db/migrations/app/20261223990000_lab_result.sql
-- US-901 slice 1 (penerimaan hasil lab berupa PDF dari sistem lab rekanan; BR-025, BR-070, AB-73) dan US-902 (pasien
-- melihat dan mengunduh hasil lab): modul Hasil lab (`lab_result`, kode modul 09, docs/04-arsitektur.md §3 "Hasil lab →
-- A10"), ditambah kolom pemilik rekanan pada slot unggah platform (DD A19.5).
--
-- Perubahan:
-- 1. upload_slot.owner_partner_id (DD A19.5, FK→partner): slot unggah milik rekanan untuk PDF hasil lab yang diunggah
--    sistem lab lewat URL bertanda tangan (ADR-014 butir 2 "hasil lab ... PDF lewat URL unggah bertanda tangan",
--    ADR-018 butir 2). Kolom ini sengaja ditunda di F1-T17 sampai tabel partner ada (review DBA F1-T17 butir 3) dan
--    dibuat sekarang dengan pola expand §11.3: kolom NULL, FK dan CHECK NOT VALID lalu VALIDATE. Satu slot paling banyak
--    satu pemilik (akun atau rekanan): ck_upload_slot_owner.
-- 2. lab_result (T, DD A10.7): satu hasil (wadah) per (pesanan, external_result_id). Tambahan atas DD (gaya appointment,
--    US-402): kolom order_kind (selalu 'lab_registration') dan partner_id beserta FK komposit ke
--    uq_patient_order_id_order_kind_partner_id, sehingga hasil hanya dapat menunjuk pendaftaran LAB milik rekanan
--    pengirim (US-901 AC2, ADR-014 butir 3) di lapis database, bukan hanya di aplikasi. Wadah DEK sendiri (data_key
--    lab_result, DD §0.7) lewat FK komposit (data_key_id, id) → data_key (id, container_id) (DD §0.2).
-- 3. lab_result_version (T, DD A10.8): versi hasil; koreksi = versi baru (US-901 AC3, ADR-004), versi lama tetap.
--    Rantai versi lurus tanpa lubang dijaga struktural: kolom terhitung previous_version (= version - 1 untuk versi > 1)
--    ber-FK ke (lab_result_id, version) yang unik, jadi versi n hanya dapat ditulis bila versi n-1 ada (pola kolom
--    terhitung from_status_key A8.2). PDF di bucket `clinical` lewat pdf_file_id (FK stored_file), satu berkas paling
--    banyak satu versi (UQ). Nilai terstruktur (payload_enc) belum dikirim di slice ini, tetapi kolomnya dibuat persis
--    DD supaya slice nilai terstruktur tidak mengubah tabel.
--
-- Ketentuan:
-- - Data transaksi immutable (ADR-004): rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95).
-- - Kolom _enc (payload_enc, correction_reason_enc) dienkripsi aplikasi dengan DEK wadah lab_result (ADR-013).
--   Pemusnahan wadah = crypto-shredding DEK; PDF ikut dimusnahkan (DD §0.7 baris lab_result). Masa retensi hasil lab
--   `[TIDAK DIKETAHUI]`: data_key.retention_category NULL sampai kebijakan retensi ditetapkan (sama dengan wadah lain).
-- - Tanpa kolom "Anonimkan" di DD A10.7/A10.8: rs_privacy_worker hanya SELECT per kolom ID/FK/created_at (§0.6 A
--   kelas T), cukup untuk menemukan wadah DEK dan berkas PDF saat pemusnahan.
-- - Kunci (§11.3): upload_slot (kelas O, baris berumur pendek) mendapat ADD COLUMN NULL tanpa default (metadata saja)
--   dan ADD CONSTRAINT NOT VALID lalu VALIDATE (SHARE UPDATE EXCLUSIVE); tabel baru mengambil SHARE ROW EXCLUSIVE
--   sesaat pada induk FK (account, partner, patient_order, data_key, stored_file).
--
-- Modul kritis T1 (file migrasi skema dan hak role ADR-008; berkas klinis ADR-018; enkripsi ADR-013; gateway ADR-014):
-- review DBA + keamanan. Sumber: DD A10.7, A10.8, A19.5, §0.2, §0.6 A, §0.7; docs/05-physical-schema.md §4.1, §11.2,
-- §11.3. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261223990000) THEN
    RAISE EXCEPTION 'migration order: version 20261223990000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. upload_slot.owner_partner_id (DD A19.5).
ALTER TABLE app.upload_slot ADD COLUMN owner_partner_id uuid NULL;
ALTER TABLE app.upload_slot
  ADD CONSTRAINT fk_upload_slot_owner_partner_id FOREIGN KEY (owner_partner_id) REFERENCES app.partner (id) NOT VALID;
ALTER TABLE app.upload_slot VALIDATE CONSTRAINT fk_upload_slot_owner_partner_id;
-- Paling banyak satu pemilik: akun (unggahan pengguna) atau rekanan (PDF hasil lab). Slot tanpa pemilik tidak pernah
-- dapat divalidasi (aplikasi mencocokkan pemilik); `<= 1` mempertahankan baris dan test A19.5 yang ada.
ALTER TABLE app.upload_slot
  ADD CONSTRAINT ck_upload_slot_owner CHECK (num_nonnulls(owner_account_id, owner_partner_id) <= 1) NOT VALID;
ALTER TABLE app.upload_slot VALIDATE CONSTRAINT ck_upload_slot_owner;
-- Tanpa index owner_partner_id: tidak ada query per rekanan dan baris partner tidak pernah dihapus (hanya hapus lunak),
-- sehingga FK tidak butuh index pelayan (docs/05-physical-schema.md §4.1 butir 3).

-- 2. lab_result (T, DD A10.7).
CREATE TABLE app.lab_result (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  created_by         uuid        NULL,
  patient_order_id   uuid        NOT NULL,
  order_kind         text        NOT NULL,
  partner_id         uuid        NOT NULL,
  external_result_id text        NOT NULL,
  data_key_id        uuid        NOT NULL,
  CONSTRAINT pk_lab_result PRIMARY KEY (id),
  CONSTRAINT fk_lab_result_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- US-901 AC2: hanya pendaftaran lab milik rekanan pengirim.
  CONSTRAINT fk_lab_result_patient_order_kind_partner
    FOREIGN KEY (patient_order_id, order_kind, partner_id)
    REFERENCES app.patient_order (id, order_kind, partner_id),
  -- DD §0.2: wadah DEK milik baris ini sendiri.
  CONSTRAINT fk_lab_result_data_key FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_lab_result_data_key_id UNIQUE (data_key_id),
  -- DD A10.7; juga pelayan FK pesanan dan daftar hasil per pesanan.
  CONSTRAINT uq_lab_result_patient_order_id_external_result_id UNIQUE (patient_order_id, external_result_id),
  CONSTRAINT ck_lab_result_order_kind CHECK (order_kind = 'lab_registration'),
  -- Bentuk ID di sistem rekanan (sama dengan ID eksternal Partner Integration API lain).
  CONSTRAINT ck_lab_result_external_result_id CHECK (external_result_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$')
);
COMMENT ON TABLE app.lab_result IS 'class:T module:hasil_lab';

REVOKE ALL ON app.lab_result FROM PUBLIC;
GRANT SELECT, INSERT ON app.lab_result TO rs_app;
-- §0.6 A kelas T: pekerja privasi hanya ID, FK subjek/wadah, dan created_at (pemusnahan wadah dan PDF).
GRANT SELECT (id, created_at, patient_order_id, data_key_id) ON app.lab_result TO rs_privacy_worker;

CREATE TRIGGER tg_lab_result_reject_ud
  BEFORE UPDATE OR DELETE ON app.lab_result
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_lab_result_reject_truncate
  BEFORE TRUNCATE ON app.lab_result
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. lab_result_version (T, DD A10.8).
CREATE TABLE app.lab_result_version (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  created_by             uuid        NULL,
  lab_result_id          uuid        NOT NULL,
  version                integer     NOT NULL,
  previous_version       integer     GENERATED ALWAYS AS (CASE WHEN version > 1 THEN version - 1 END) STORED,
  payload_enc            bytea       NULL,
  pdf_file_id            uuid        NULL,
  correction_reason_enc  bytea       NULL,
  payload_schema_version smallint    NOT NULL,
  CONSTRAINT pk_lab_result_version PRIMARY KEY (id),
  CONSTRAINT fk_lab_result_version_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_lab_result_version_lab_result_id FOREIGN KEY (lab_result_id) REFERENCES app.lab_result (id),
  CONSTRAINT fk_lab_result_version_pdf_file_id FOREIGN KEY (pdf_file_id) REFERENCES app.stored_file (id),
  -- DD A10.8; juga pelayan FK lab_result_id.
  CONSTRAINT uq_lab_result_version_lab_result_id_version UNIQUE (lab_result_id, version),
  -- Rantai versi lurus: versi n > 1 hanya bila versi n-1 hasil yang sama ada.
  CONSTRAINT fk_lab_result_version_previous
    FOREIGN KEY (lab_result_id, previous_version) REFERENCES app.lab_result_version (lab_result_id, version),
  -- Satu berkas PDF paling banyak satu versi; juga pelayan FK pdf_file_id.
  CONSTRAINT uq_lab_result_version_pdf_file_id UNIQUE (pdf_file_id),
  CONSTRAINT ck_lab_result_version_version CHECK (version >= 1),
  -- DD A10.8: koreksi wajib beralasan.
  CONSTRAINT ck_lab_result_version_correction_reason CHECK (version = 1 OR correction_reason_enc IS NOT NULL),
  -- US-901 AC1: PDF dan/atau nilai terstruktur.
  CONSTRAINT ck_lab_result_version_content CHECK (payload_enc IS NOT NULL OR pdf_file_id IS NOT NULL),
  CONSTRAINT ck_lab_result_version_payload_schema_version CHECK (payload_schema_version >= 1),
  -- T-20: amplop enkripsi v1 (versi 1, panjang minimum) per kolom _enc.
  CONSTRAINT ck_lab_result_version_payload_enc_format CHECK (
    payload_enc IS NULL OR (octet_length(payload_enc) >= 29 AND get_byte(payload_enc, 0) = 1)),
  CONSTRAINT ck_lab_result_version_correction_reason_enc_format CHECK (
    correction_reason_enc IS NULL OR (octet_length(correction_reason_enc) >= 29 AND get_byte(correction_reason_enc, 0) = 1))
);
COMMENT ON TABLE app.lab_result_version IS 'class:T module:hasil_lab';

REVOKE ALL ON app.lab_result_version FROM PUBLIC;
GRANT SELECT, INSERT ON app.lab_result_version TO rs_app;
GRANT SELECT (id, created_at, lab_result_id, pdf_file_id) ON app.lab_result_version TO rs_privacy_worker;

CREATE TRIGGER tg_lab_result_version_reject_ud
  BEFORE UPDATE OR DELETE ON app.lab_result_version
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_lab_result_version_reject_truncate
  BEFORE TRUNCATE ON app.lab_result_version
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
