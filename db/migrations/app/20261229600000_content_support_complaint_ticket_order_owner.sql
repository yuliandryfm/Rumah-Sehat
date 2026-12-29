-- db/migrations/app/20261229600000_content_support_complaint_ticket_order_owner.sql
-- US-1103 AC1 ("pesanan terkait (opsional)", KU-03), TD-1042 (review DBA US-1103): pesanan terkait tiket keluhan
-- wajib milik pasien yang sama dengan tiket, ditegakkan database, bukan hanya aplikasi
-- (`ordering::api::patient_order_ref` tetap memeriksa lebih dulu dan menjawab 404 `3001`).
--
-- 1. A8.1 patient_order: UNIQUE (id, patient_id) sebagai sasaran FK komposit (pola `uq_patient_order_id_order_kind`).
--    Secara logika tidak menambah batasan (id sudah PK); hanya menambah index unik.
-- 2. A16.1 complaint_ticket: FK satu kolom `fk_complaint_ticket_patient_order_id` diganti FK komposit
--    (patient_order_id, patient_id) -> patient_order (id, patient_id). MATCH SIMPLE (bawaan): tiket tanpa pesanan
--    terkait (patient_order_id NULL) tidak diperiksa, sama dengan sebelumnya. FK komposit mencakup FK lama (pesanan
--    yang tidak ada tetap ditolak 23503), jadi FK lama dibuang agar tidak ada dua pemeriksaan.
--
-- Ketentuan:
-- - Kedua tabel kelas T (immutable, trigger penolak UPDATE/DELETE tidak disentuh); `patient_id` di kedua tabel tidak
--   pernah berubah sesudah INSERT, sehingga pasangan yang lolos saat INSERT tetap benar.
-- - FK tanpa CASCADE (§4.1 butir 4) dan tanpa index di sisi tiket (DD A16.1; belum ada kueri tiket per pesanan, TD-1042).
-- - Hak tidak berubah (rs_app S, I pada kedua tabel; pekerja privasi tetap tanpa kolom patient_order_id).
-- - Kunci (§11.3): ADD CONSTRAINT UNIQUE membangun index di bawah ACCESS EXCLUSIVE pada patient_order; ADD FOREIGN KEY
--   mengambil SHARE ROW EXCLUSIVE pada kedua tabel dan memvalidasi baris tiket yang patient_order_id-nya terisi. Sebelum
--   go-live tabel kecil, di bawah lock_timeout 5 detik. Bila baris lama melanggar (tidak semestinya, aplikasi sudah
--   memeriksa), migrasi gagal dan tidak mengubah apa pun.
-- - Kode versi sebelumnya tetap berjalan: aplikasi hanya pernah menulis pesanan milik pasien tiket; nama constraint
--   tidak dipetakan kode (pelanggaran = 500, tidak terjadi karena diperiksa lebih dulu).
--
-- Modul kritis T1 (file migrasi ADR-008, isolasi data ADR-012): review DBA. Maju saja (ADR-019); tidak mengubah data.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229600000) THEN
    RAISE EXCEPTION 'migration order: version 20261229600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Sasaran FK komposit kepemilikan pesanan.
ALTER TABLE app.patient_order
  ADD CONSTRAINT uq_patient_order_id_patient_id UNIQUE (id, patient_id);

-- 2. Pesanan terkait tiket = pesanan milik pasien tiket (KU-03).
ALTER TABLE app.complaint_ticket
  DROP CONSTRAINT fk_complaint_ticket_patient_order_id,
  ADD CONSTRAINT fk_complaint_ticket_patient_order_id_patient_id
    FOREIGN KEY (patient_order_id, patient_id) REFERENCES app.patient_order (id, patient_id);
