-- db/migrations/app/20261206500000_corporate_access_recovery_notice_delivery.sql
-- A32-T14 bagian B8a (rancangan A32-T14 Revisi 1 §2.3, §4.1, §4.3; review keamanan S-6; KEPUTUSAN-994, -1025):
-- Tabel app.corporate_access_recovery_notice_delivery (O, alias car_notice_delivery): satu baris per penerima per jenis
-- pemberitahuan pemulihan akses HR (`kind`) per permintaan. Handler job `corporate_recovery_notice` menyisipkan baris
-- penerima (ON CONFLICT DO NOTHING pada UNIQUE (request_id, kind, recipient_account_id)), lalu menandai `sent_at`
-- sesudah email diserahkan ke SES, sehingga percobaan ulang job tidak mengirim ulang ke penerima yang sudah terkirim
-- (at-least-once per penerima). Worker eksekusi pemulihan dan worker IdP mensyaratkan baris pemilik `request_created`
-- dan `request_approved` dengan `sent_at` terisi sebelum eksekusi dan reset (KEPUTUSAN-1025). Alamat email TIDAK
-- disimpan: alamat dibaca dari Keycloak saat dikirim (review keamanan S-6).
--
-- Modul kritis T1 (file migrasi skema dan hak role; pemulihan akses = autentikasi): review DBA. Maju saja (ADR-019);
-- tidak mengubah data. Hak baru hanya rs_app S, I, D dan UPDATE per kolom (sent_at), pola token batal A21.8
-- (KEPUTUSAN-932). DELETE untuk pembersihan bersama retensi TD-241. Sisa risiko: rs_app yang diretas dapat memalsukan
-- sent_at (review keamanan S-6 c, TD-261). Kode versi sebelumnya tetap berjalan: tabel baru tidak
-- dibaca kode lama. Kunci (§11.3): CREATE TABLE baru, REFERENCES mengambil SHARE ROW EXCLUSIVE sesaat pada
-- corporate_access_recovery_request dan account, di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206500000) THEN
    RAISE EXCEPTION 'migration order: version 20261206500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A21.11 corporate_access_recovery_notice_delivery (O).
CREATE TABLE app.corporate_access_recovery_notice_delivery (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  request_id           uuid        NOT NULL,
  kind                 text        NOT NULL,
  recipient_account_id uuid        NOT NULL,
  sent_at              timestamptz NULL,
  CONSTRAINT pk_corporate_access_recovery_notice_delivery PRIMARY KEY (id),
  CONSTRAINT uq_car_notice_delivery_request_id_kind_recipient_account_id
    UNIQUE (request_id, kind, recipient_account_id),
  CONSTRAINT fk_car_notice_delivery_request_id FOREIGN KEY (request_id)
    REFERENCES app.corporate_access_recovery_request (id),
  CONSTRAINT fk_car_notice_delivery_recipient_account_id FOREIGN KEY (recipient_account_id)
    REFERENCES app.account (id),
  CONSTRAINT ck_car_notice_delivery_kind CHECK (kind IN
    ('request_created','request_approved','request_executed','request_rejected','request_cancelled','request_expired')),
  CONSTRAINT ck_car_notice_delivery_sent_at CHECK (sent_at IS NULL OR sent_at >= created_at)
);
CREATE INDEX ix_car_notice_delivery_recipient_account_id
  ON app.corporate_access_recovery_notice_delivery (recipient_account_id);
COMMENT ON TABLE app.corporate_access_recovery_notice_delivery IS 'class:O module:korporat alias:car_notice_delivery';

REVOKE ALL ON app.corporate_access_recovery_notice_delivery FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.corporate_access_recovery_notice_delivery TO rs_app;
-- UPDATE hanya penanda terkirim (pola KEPUTUSAN-932): permintaan, jenis, dan penerima tidak dapat diubah.
GRANT UPDATE (sent_at) ON app.corporate_access_recovery_notice_delivery TO rs_app;
