-- db/migrations/app/20261229700000_identity_verification_request_identity.sql
-- Temuan keamanan P-1 + review DBA k33 BLOKIR-1 dan review keamanan B-2 (TD-2849): nama lengkap dan tanggal lahir yang
-- DIAJUKAN pada setiap permintaan verifikasi identitas dipaku (salinan beku), sehingga "identitas Disetujui" berarti
-- nilai yang benar-benar dilihat dan disetujui Verifikator, bukan nilai `care_recipient` saat ini.
--
-- Celah yang ditutup: (a) Disetujui -> ajukan KTP baru (Menunggu) -> ubah nama/tanggal lahir di profil (tanpa
-- verifikasi ulang selama Menunggu) -> batalkan: penunjuk kembali ke permintaan Disetujui lama, tetapi care_recipient
-- membawa data orang lain; (b) TOCTOU: nama diubah selagi Menunggu lalu Verifikator menyetujui. Pembaca identitas
-- terverifikasi (`profile::api::verified_identities`, gerbang rilis hasil lab korporat) membaca nilai yang dipaku di
-- sini; layar/endpoint Verifikator (US-201) menampilkan nilai yang dipaku.
--
-- Bentuk: tabel baru `identity_verification_request_identity` kelas MS (master snapshot, pola
-- `corporate_order_participant`, KEPUTUSAN-1419), satu baris per permintaan, bukan kolom baru di
-- `identity_verification_request`: tabel itu kelas T (trigger penolak UPDATE tingkat pernyataan dan tanpa hak UPDATE
-- pekerja privasi, §4.2 (1), T-06/T-07/T-08), sehingga kolom berlabel Anonimkan di sana tidak dapat dianonimkan tanpa
-- mengubah aturan kelas. MS memberi rs_app S, I (tanpa UPDATE/DELETE: salinan beku) dan rs_privacy_worker S + UPDATE
-- kolom Anonimkan, `anonymized_at`, `updated_at`, `updated_by` (konsisten dengan `care_recipient`).
--
-- Ketentuan:
-- - Diisi di transaksi yang sama dengan INSERT permintaan (semua jalur: pengajuan pemilik akun dan anggota keluarga,
--   verifikasi ulang karena ubah profil, koreksi Petugas PDP), dari baris care_recipient yang sama
--   (`INSERT ... SELECT`), lewat satu fungsi repo.
-- - FK komposit (identity_verification_request_id, care_recipient_id) ke
--   uq_identity_verification_request_id_care_recipient_id: salinan tidak pernah menunjuk penerima layanan lain.
-- - UQ identity_verification_request_id: satu salinan per permintaan.
-- - Permintaan lama tanpa salinan (data demo/uji sebelum migrasi ini) TIDAK di-backfill: pembaca memperlakukannya
--   sebagai belum terverifikasi (gagal-tertutup); layar Verifikator menampilkan nilai care_recipient untuk baris lama.
-- - Batas nama sama dengan care_recipient (1-100, tanpa spasi tepi).
--
-- Kunci (§11.3): hanya CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada
-- identity_verification_request dan account. Modul kritis T1 (file migrasi dan hak role ADR-008; identitas US-201;
-- data pribadi ADR-013 butir 5; isolasi data ADR-028 butir 3): review DBA. Maju saja (ADR-019).
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229700000) THEN
    RAISE EXCEPTION 'migration order: version 20261229700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.identity_verification_request_identity (
  id                               uuid        NOT NULL,
  created_at                       timestamptz NOT NULL DEFAULT now(),
  created_by                       uuid        NULL,
  updated_at                       timestamptz NOT NULL DEFAULT now(),
  updated_by                       uuid        NULL,
  deleted_at                       timestamptz NULL,
  deleted_by                       uuid        NULL,
  delete_reason                    text        NULL,
  identity_verification_request_id uuid        NOT NULL,
  care_recipient_id                uuid        NOT NULL,
  full_name                        text        NOT NULL,
  birth_date                       date        NOT NULL,
  anonymized_at                    timestamptz NULL,
  CONSTRAINT pk_identity_verification_request_identity PRIMARY KEY (id),
  CONSTRAINT fk_identity_verification_request_identity_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_identity_verification_request_identity_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_identity_verification_request_identity_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_ivr_identity_request_id_care_recipient_id
    FOREIGN KEY (identity_verification_request_id, care_recipient_id)
    REFERENCES app.identity_verification_request (id, care_recipient_id),
  CONSTRAINT uq_ivr_identity_identity_verification_request_id UNIQUE (identity_verification_request_id),
  CONSTRAINT ck_identity_verification_request_identity_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_ivr_identity_delete_reason_length CHECK (delete_reason IS NULL
    OR char_length(btrim(delete_reason)) BETWEEN 1 AND 500),
  CONSTRAINT ck_identity_verification_request_identity_full_name CHECK (char_length(full_name) BETWEEN 1 AND 100
    AND full_name = btrim(full_name))
);
COMMENT ON TABLE app.identity_verification_request_identity IS 'class:MS module:profil alias:ivr_identity';
COMMENT ON COLUMN app.identity_verification_request_identity.full_name IS 'anonymize';
COMMENT ON COLUMN app.identity_verification_request_identity.birth_date IS 'anonymize';

REVOKE ALL ON app.identity_verification_request_identity FROM PUBLIC;
GRANT SELECT, INSERT ON app.identity_verification_request_identity TO rs_app;     -- tanpa UPDATE/DELETE [DOK: KEPUTUSAN-69]
GRANT SELECT ON app.identity_verification_request_identity TO rs_privacy_worker;
GRANT UPDATE (full_name, birth_date, anonymized_at, updated_at, updated_by)
  ON app.identity_verification_request_identity TO rs_privacy_worker;
