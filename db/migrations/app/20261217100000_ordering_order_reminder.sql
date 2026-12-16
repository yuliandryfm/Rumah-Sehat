-- Migrasi US-1002 (Pengingat jadwal; BR-050, PB-08, matriks EP-10 baris "Pengingat jadwal (PB-08)"): catatan pengingat
-- jadwal per pesanan terjadwal. Modul Pemesanan (`ordering`, kode modul 06).
--
-- Tabel baru:
--   order_reminder (T, USULAN di luar DD): satu baris per pesanan dan lingkup PB-08 (`reminder_1`, `reminder_2`, sama
--   dengan lingkup A6.3 business_parameter) yang sudah diputuskan pekerja pengingat: `sent` (pengingat dikirim lewat
--   notification::api::notify_patient di transaksi yang sama) atau `skipped` (waktunya terlewat saat pengingat lain yang
--   lebih dekat ke jadwal dikirim, sehingga pasien tidak menerima dua pengingat sekaligus).
--
-- Ketentuan:
-- - Kunci deduplikasi: UQ (patient_order_id, reminder_key). Pekerja menyisipkan dengan ON CONFLICT DO NOTHING dan hanya
--   memberi tahu bila baris `sent` benar-benar tersisip, jadi pengingat tidak pernah terkirim dua kali walau beberapa
--   instans worker berjalan (job wajib idempoten, ADR-007).
-- - due_at = jadwal mulai dikurangi nilai PB-08 lingkup itu; business_parameter_id = baris PB-08 yang dipakai (DD §0.8
--   butir 4: pemakai menyalin ID nilai parameter).
-- - Tanpa data pribadi dan tanpa isi notifikasi (AB-73); penerima dibaca dari pesanan.
-- - created_by selalu NULL (pelaku sistem).
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95). Retensi mengikuti pesanan
--   (PT-24, belum ditetapkan).
-- - Kunci (§11.3): CREATE TABLE baru, tanpa perubahan tabel lama.
--
-- Modul kritis T1 (file migrasi ADR-008): review DBA. Maju saja (ADR-019).

DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261217100000) THEN
    RAISE EXCEPTION 'migration order: version 20261217100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. order_reminder (T).
CREATE TABLE app.order_reminder (
  id                    uuid        NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  created_by            uuid        NULL,
  patient_order_id      uuid        NOT NULL,
  reminder_key          text        NOT NULL,
  outcome               text        NOT NULL,
  due_at                timestamptz NOT NULL,
  business_parameter_id uuid        NOT NULL,
  CONSTRAINT pk_order_reminder PRIMARY KEY (id),
  CONSTRAINT fk_order_reminder_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_reminder_patient_order_id FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT fk_order_reminder_business_parameter_id
    FOREIGN KEY (business_parameter_id) REFERENCES app.business_parameter (id),
  CONSTRAINT uq_order_reminder_patient_order_id_reminder_key UNIQUE (patient_order_id, reminder_key),
  CONSTRAINT ck_order_reminder_reminder_key CHECK (reminder_key IN ('reminder_1', 'reminder_2')),
  CONSTRAINT ck_order_reminder_outcome CHECK (outcome IN ('sent', 'skipped')),
  CONSTRAINT ck_order_reminder_created_by CHECK (created_by IS NULL)
);
CREATE INDEX ix_order_reminder_business_parameter_id ON app.order_reminder (business_parameter_id);
COMMENT ON TABLE app.order_reminder IS 'class:T module:pemesanan';

REVOKE ALL ON app.order_reminder FROM PUBLIC;
GRANT SELECT, INSERT ON app.order_reminder TO rs_app;

CREATE TRIGGER tg_order_reminder_reject_ud
  BEFORE UPDATE OR DELETE ON app.order_reminder
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_reminder_reject_truncate
  BEFORE TRUNCATE ON app.order_reminder
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
