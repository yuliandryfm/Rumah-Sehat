-- db/migrations/app/20261227410000_lab_result_corporate_participant.sql
-- US-1915 (Hasil lengkap untuk peserta korporat; BR-143, UP-87 `[USER] C21-P4`, ADR-028 butir 2-3): hasil lab peserta
-- pesanan korporat disimpan di wadah hasil lab yang sama dengan US-901 (`lab_result`, `lab_result_version`, DEK wadah
-- `lab_result`, PDF di bucket `clinical`), dan kehadiran peserta mencatat konfirmasi identitas di lokasi layanan
-- (DD A20 `corporate_attendance_record`: "konfirmasi identitas di lokasi (UP-87)").
--
-- Perubahan:
-- 1. lab_result: sasaran kedua selain pendaftaran lab pasien. Kolom corporate_order_id, corporate_participant_id,
--    corporate_client_id (NULL untuk hasil pendaftaran lab) dengan FK komposit ke peserta beku pesanan
--    (uq_co_participant_order_participant_client): hasil tidak pernah dapat menunjuk peserta pesanan atau perusahaan
--    lain (ADR-028 butir 1). patient_order_id dan order_kind menjadi NULL-able; ck_lab_result_target mewajibkan TEPAT
--    SATU sasaran utuh (semua kolom pendaftaran lab, atau semua kolom korporat). FK komposit pendaftaran lab lama
--    (MATCH SIMPLE) tidak berlaku untuk baris korporat karena kolomnya NULL; baris pendaftaran lab tetap persis seperti
--    sebelumnya. UQ (pesanan, peserta, external_result_id) = satu wadah per ID hasil rekanan per peserta (pola DD
--    A10.7), sekaligus index pelayan FK dan daftar hasil peserta.
--    Penjaga tg_lab_result_corporate_guard: baris korporat hanya dari rekanan pelaksana pesanan
--    (corporate_order.partner_id = partner_id; ADR-014 butir 3, US-1917 AC3), hanya untuk pesanan Terjadwal/Selesai,
--    dan tidak untuk peserta beku yang dihapus atau dianonimkan. Aplikasi memeriksa hal yang sama lebih
--    dulu (jawaban 422 seragam); ini lapis kedua, pola tg_co_attendance_guard.
-- 2. corporate_order_attendance.identity_confirmed: klinik pelaksana atau Layanan Pelanggan menyatakan identitas peserta
--    sudah dicocokkan di lokasi layanan (US-1915 AC4, UP-87). Hanya untuk status `attended`
--    (ck_co_attendance_identity_confirmed). Baris lama = false (belum dikonfirmasi = hasil ditahan, gagal-tertutup).
--    Cara pencocokan (mis. KTP) `[TIDAK DIKETAHUI]` (PT-66); kolom hanya mencatat pernyataan pencatat.
--
-- Ketentuan:
-- - Kelas tidak berubah: kedua tabel tetap T (rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE tetap, ADR-004).
-- - rs_privacy_worker mendapat SELECT kolom FK subjek korporat lab_result (§0.6 A kelas T: ID, FK subjek/wadah,
--   created_at), cukup untuk menemukan wadah hasil peserta saat pemusnahan.
-- - Hasil peserta yang belum tertaut ke akun pasien `[TIDAK DIKETAHUI]` (PT-71): aplikasi menolak menerimanya (bawaan
--   aman, tanpa data kesehatan bagi orang tanpa akun); skema tidak mengunci pilihan itu.
-- - Kunci (§11.3): sqlx menjalankan seluruh berkas dalam SATU transaksi, jadi semua kunci ditahan sampai COMMIT.
--   ALTER TABLE lab_result dan corporate_order_attendance (DROP NOT NULL, ADD COLUMN, ADD CONSTRAINT UNIQUE/CHECK)
--   mengambil ACCESS EXCLUSIVE pada kedua tabel itu sampai COMMIT (baca dan tulis tertahan); ADD CONSTRAINT UNIQUE
--   membangun index di bawah ACCESS EXCLUSIVE (SHARE hanya untuk CREATE INDEX terpisah). ADD FOREIGN KEY menahan
--   SHARE ROW EXCLUSIVE pada corporate_order_participant sampai COMMIT. Pola NOT VALID lalu VALIDATE dipertahankan
--   demi keseragaman, tetapi di transaksi yang sama tidak memberi keuntungan kunci. Aman karena kedua tabel masih kecil
--   (belum go-live); ADD COLUMN NULL / boolean DEFAULT konstanta tanpa tulis ulang tabel. lock_timeout 5 detik
--   membatalkan migrasi daripada menahan antrean tulis. Pola pengganti setelah go-live (tabel besar): CREATE UNIQUE
--   INDEX CONCURRENTLY di berkas migrasi tersendiri (tanpa transaksi), lalu ADD CONSTRAINT ... UNIQUE USING INDEX; FK
--   dan CHECK NOT VALID di satu berkas dan VALIDATE di berkas berikutnya; terapkan di jendela pemeliharaan NFR-AVL-03.
--
-- Modul kritis T1 (migrasi ADR-008; berkas klinis ADR-018; isolasi tenant ADR-028; gateway ADR-014): review DBA +
-- keamanan. Sumber: DD A10.7, A10.8, A20; docs/05-physical-schema.md §0.6, §4.1, §11.2, §11.3. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261227410000) THEN
    RAISE EXCEPTION 'migration order: version 20261227410000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. lab_result: sasaran peserta pesanan korporat.
ALTER TABLE app.lab_result ALTER COLUMN patient_order_id DROP NOT NULL;
ALTER TABLE app.lab_result ALTER COLUMN order_kind DROP NOT NULL;
ALTER TABLE app.lab_result ADD COLUMN corporate_order_id uuid NULL;
ALTER TABLE app.lab_result ADD COLUMN corporate_participant_id uuid NULL;
ALTER TABLE app.lab_result ADD COLUMN corporate_client_id uuid NULL;
-- Peserta beku pesanan yang sama dengan tenant yang sama (ADR-028 butir 1).
ALTER TABLE app.lab_result
  ADD CONSTRAINT fk_lab_result_corporate_order_participant
    FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id)
    REFERENCES app.corporate_order_participant (corporate_order_id, corporate_participant_id, corporate_client_id)
    NOT VALID;
ALTER TABLE app.lab_result VALIDATE CONSTRAINT fk_lab_result_corporate_order_participant;
-- Tepat satu sasaran utuh: pendaftaran lab pasien (US-901) atau peserta pesanan korporat (US-1915).
ALTER TABLE app.lab_result
  ADD CONSTRAINT ck_lab_result_target CHECK (
    (patient_order_id IS NOT NULL AND order_kind IS NOT NULL
      AND num_nulls(corporate_order_id, corporate_participant_id, corporate_client_id) = 3)
    OR (patient_order_id IS NULL AND order_kind IS NULL
      AND num_nonnulls(corporate_order_id, corporate_participant_id, corporate_client_id) = 3)) NOT VALID;
ALTER TABLE app.lab_result VALIDATE CONSTRAINT ck_lab_result_target;
-- Satu wadah per ID hasil rekanan per peserta pesanan; juga pelayan FK korporat dan daftar hasil peserta.
ALTER TABLE app.lab_result
  ADD CONSTRAINT uq_lab_result_corporate_participant_external_result_id
    UNIQUE (corporate_order_id, corporate_participant_id, external_result_id);

GRANT SELECT (corporate_order_id, corporate_participant_id, corporate_client_id) ON app.lab_result TO rs_privacy_worker;

CREATE FUNCTION app.fn_lab_result_corporate_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status text;
  v_partner_id uuid;
  v_live boolean;
BEGIN
  IF NEW.corporate_order_id IS NULL THEN
    RETURN NEW;
  END IF;
  -- Pesanan atau peserta yang tidak ada dibiarkan ke FK peserta (fk_lab_result_corporate_order_participant).
  SELECT s.status INTO v_status FROM app.corporate_order_state s WHERE s.corporate_order_id = NEW.corporate_order_id;
  IF FOUND AND v_status NOT IN ('scheduled', 'completed') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_lab_result_corporate_order_status',
      MESSAGE = 'ck_lab_result_corporate_order_status: results require the order to be scheduled or completed';
  END IF;
  SELECT o.partner_id INTO v_partner_id FROM app.corporate_order o WHERE o.id = NEW.corporate_order_id;
  IF FOUND AND v_partner_id IS DISTINCT FROM NEW.partner_id THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_lab_result_corporate_executing_partner',
      MESSAGE = 'ck_lab_result_corporate_executing_partner: only the executing partner of the order sends results';
  END IF;
  -- Tanpa FOR SHARE: rs_app tidak punya UPDATE atas corporate_order_participant (KEPUTUSAN-69), sedangkan FOR SHARE
  -- mensyaratkannya. Aplikasi memeriksa hal yang sama di transaksi penerimaan.
  SELECT p.deleted_at IS NULL AND p.anonymized_at IS NULL INTO v_live
    FROM app.corporate_order_participant p
   WHERE p.corporate_order_id = NEW.corporate_order_id AND p.corporate_participant_id = NEW.corporate_participant_id
     AND p.corporate_client_id = NEW.corporate_client_id;
  IF FOUND AND NOT v_live THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_lab_result_corporate_participant_live',
      MESSAGE = 'ck_lab_result_corporate_participant_live: results are not accepted for deleted or anonymized participants';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_lab_result_corporate_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_lab_result_corporate_guard() IS
  'Hasil lab peserta pesanan korporat hanya dari rekanan pelaksana pesanan Terjadwal/Selesai, untuk peserta beku yang tidak dihapus atau dianonimkan (US-1915, ADR-014 butir 3)';
CREATE TRIGGER tg_lab_result_corporate_guard
  BEFORE INSERT ON app.lab_result
  FOR EACH ROW EXECUTE FUNCTION app.fn_lab_result_corporate_guard();

-- 2. corporate_order_attendance.identity_confirmed (US-1915 AC4, UP-87).
ALTER TABLE app.corporate_order_attendance ADD COLUMN identity_confirmed boolean NOT NULL DEFAULT false;
ALTER TABLE app.corporate_order_attendance
  ADD CONSTRAINT ck_co_attendance_identity_confirmed CHECK (NOT identity_confirmed OR status = 'attended') NOT VALID;
ALTER TABLE app.corporate_order_attendance VALIDATE CONSTRAINT ck_co_attendance_identity_confirmed;
