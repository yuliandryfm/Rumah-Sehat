-- db/migrations/app/20261222110000_content_support_complaint_ticket_order.sql
-- US-1103 AC1 ("pesanan terkait (opsional)"), sisa TD-94: kolom DD A16.1 `complaint_ticket.patient_order_id`
-- (uuid NULL, FK -> patient_order) yang ditunda migrasi 20261129300000_content_support_complaint_ticket.sql karena
-- tabel pesanan belum ada; `app.patient_order` dibuat 20261216200000_ordering_clinic_lab_registration.sql.
--
-- Ketentuan:
-- - Expand (docs/05-physical-schema.md §11.3): kolom NULL tanpa nilai bawaan (tanpa penulisan ulang tabel); baris lama
--   tetap NULL (tiket tanpa pesanan terkait). Tabel kelas T: kolom hanya diisi saat INSERT; trigger penolak
--   UPDATE/DELETE tidak disentuh.
-- - FK tanpa CASCADE (§4.1 butir 4). `patient_order` kelas T tidak pernah dihapus, dan kolom ini hanya diisi saat
--   tiket dibuat, sehingga FK tidak diberi index (DD A16.1 hanya `ix (patient_id, created_at DESC)`).
-- - Kepemilikan (pesanan milik pasien yang sama dengan tiket, KU-03) ditegakkan aplikasi lewat
--   `ordering::api::patient_order_ref` sebelum tiket ditulis; baris `patient_order` immutable (pemiliknya tidak dapat
--   berubah sesudah diperiksa).
-- - Hak tidak berubah: rs_app sudah SELECT, INSERT seluruh kolom tabel; pekerja privasi tetap tanpa kolom ini (bukan
--   FK subjek dan bukan kunci data, DD §0.6 A).
-- - Kunci: ADD COLUMN NULL + ADD CONSTRAINT FK mengambil ACCESS EXCLUSIVE singkat pada complaint_ticket dan SHARE ROW
--   EXCLUSIVE pada patient_order; FK divalidasi atas kolom yang seluruhnya NULL (tanpa pemindaian berarti).
--
-- Modul kritis T1 (file migrasi ADR-008, isolasi data ADR-012): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261222110000) THEN
    RAISE EXCEPTION 'migration order: version 20261222110000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.complaint_ticket
  ADD COLUMN patient_order_id uuid NULL;

ALTER TABLE app.complaint_ticket
  ADD CONSTRAINT fk_complaint_ticket_patient_order_id
    FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id);
