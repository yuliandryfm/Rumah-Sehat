-- db/migrations/app/20261211200000_corporate_client_status_change.sql
-- US-1916 AC2 (TD-642) dan reaktivasi (TD-51): riwayat penonaktifan dan pengaktifan kembali perusahaan oleh
-- Verifikator dari Back Office. Tabel baru corporate_client_status_change (T); kolom status corporate_client tidak
-- berubah (CHECK sudah memuat 'inactive' sejak 20261123100000).
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; ADR-003, ADR-004, ADR-008, ADR-012,
-- ADR-028): review DBA. Sumber: PRD US-1916 AC2 ("Given perusahaan dinonaktifkan, When tersimpan, Then semua akun HR
-- perusahaan itu ditolak seketika (KU-10)"); TD-51 (kriteria reaktivasi, [USER] Q22 = A: reaktivasi ditolak bila NIB
-- dipakai perusahaan Aktif lain); docs/05-physical-schema.md §1.2, §4.1, §11.2, §11.3. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Transaksi (ADR-004): rs_app S, I; trigger penolak UPDATE/DELETE (statement) dan TRUNCATE. Satu baris per perubahan
--   status; status berlaku tetap di corporate_client.status (Master), riwayat ada di sini (pola
--   corporate_client_contact_change: nilai sebelumnya disimpan di tabel T, bukan di audit saja).
-- - Hanya dua transisi yang dicatat tabel ini: active -> inactive (penonaktifan) dan inactive -> active (pengaktifan
--   kembali). Transisi verifikasi (pending_verification -> active/rejected) tetap di corporate_verification_decision.
-- - Alasan wajib berupa teks bebas petugas 1-500 karakter (pola account.status_reason penonaktifan admin): daftar kode
--   alasan penonaktifan perusahaan [TIDAK DIKETAHUI] (TD-642, pertanyaan pemilik), sehingga tidak dikarang. Teks
--   alasan tidak pernah masuk payload audit (audit hanya mencatat nama field).
-- - Pelaku wajib (created_by NOT NULL): perubahan status hanya oleh Verifikator lewat aplikasi.
-- - Kunci (§11.3): CREATE TABLE/INDEX/TRIGGER pada tabel baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada
--   corporate_client dan account di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261211200000) THEN
    RAISE EXCEPTION 'migration order: version 20261211200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.corporate_client_status_change (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  from_status         text        NOT NULL,
  to_status           text        NOT NULL,
  reason              text        NOT NULL,
  CONSTRAINT pk_corporate_client_status_change PRIMARY KEY (id),
  CONSTRAINT fk_corporate_client_status_change_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_client_status_change_corporate_client_id
    FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client (id),
  CONSTRAINT ck_corporate_client_status_change_transition CHECK (
    (from_status = 'active' AND to_status = 'inactive') OR (from_status = 'inactive' AND to_status = 'active')),
  CONSTRAINT ck_corporate_client_status_change_reason_length CHECK (char_length(btrim(reason)) BETWEEN 1 AND 500)
);
-- Pelayan FK corporate_client_id dan riwayat per perusahaan (terbaru dulu).
CREATE INDEX ix_corporate_client_status_change_corporate_client_id
  ON app.corporate_client_status_change (corporate_client_id, created_at);
COMMENT ON TABLE app.corporate_client_status_change IS 'class:T module:korporat';

REVOKE ALL ON app.corporate_client_status_change FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_client_status_change TO rs_app;

CREATE TRIGGER tg_corporate_client_status_change_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_client_status_change
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_client_status_change_reject_truncate
  BEFORE TRUNCATE ON app.corporate_client_status_change
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]
