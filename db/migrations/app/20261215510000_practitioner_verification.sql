-- db/migrations/app/20261215510000_practitioner_verification.sql
-- US-203 (verifikasi tenaga kesehatan oleh Verifikator; BR-005, BR-102, AB-51, UP-19): dua tabel modul Tenaga
-- kesehatan (`practitioner`, kode modul 03, docs/04-arsitektur.md §3 "Tenaga kesehatan → A4"):
-- 1. health_worker_affiliation_confirmation (M, DD A4.3): konfirmasi afiliasi dari klinik penaung yang dicatat
--    Verifikator (tanggal, cara konfirmasi, nama petugas klinik; US-203 AC1). Dipisah dari keputusan karena memuat nama
--    petugas klinik (PII, DD §0.7).
-- 2. health_worker_verification_decision (T, DD A4.4): keputusan Verifikator (setuju/tolak) atas pengajuan.
--
-- Modul kritis T1 (file migrasi skema dan hak role ADR-008; data pribadi ADR-013): review DBA + keamanan. Sumber: DD
-- A4.3, A4.4, §0.4 STD-M/STD-T, §0.6 A; docs/05-physical-schema.md §1, §4.1, §4.11, §11.2, §11.3, §12 (T-06, T-07,
-- T-08); PRD US-203 AC1-AC3; migrasi 20261215200000 (health_worker). Maju saja (ADR-019).
--
-- Ketentuan:
-- - Konfirmasi afiliasi: satu baris hidup per tenaga kesehatan (uqp_hw_affil_conf_health_worker_id); pencatatan ulang
--   selama pengajuan menunggu memperbarui baris itu (kelas M; tercatat E-10 dengan nama field). Persetujuan hanya sah
--   bila konfirmasi dicatat SETELAH keputusan terakhir atas tenaga kesehatan itu (aturan aplikasi di transaksi
--   keputusan, US-203 AC2): konfirmasi putaran yang ditolak tidak terbawa ke pengajuan berikutnya.
-- - cara konfirmasi teks bebas 1-200 karakter (DD A4.3 "daftar nilai tidak ditetapkan PRD"); nama petugas klinik 1-100
--   karakter, "Anonimkan" (DD A4.3). Tanggal konfirmasi tidak boleh di masa depan (aplikasi, tanggal WIB).
-- - Keputusan (T): `created_by` = Verifikator, wajib (CHECK; DD A4.4 "created_by = Verifikator"). Persetujuan wajib
--   merujuk konfirmasi afiliasi (CHECK DD A4.4, US-203 AC2) milik tenaga kesehatan yang sama (FK komposit ke
--   uq_hw_affil_conf_id_health_worker_id). Penolakan wajib ber-kode alasan (CHECK DD A4.4, US-203 AC3) dari
--   reason_code konteks `health_worker_rejection` (keanggotaan diperiksa aplikasi, pola
--   corporate_verification_decision); persetujuan tanpa kode alasan. Tanpa teks bebas: tabel T tanpa kolom data
--   pribadi, sehingga pekerja privasi tidak mendapat hak (§0.6 A).
-- - "Keputusan pertama menang" (TC-US-203-5) dijaga aplikasi: kunci baris health_worker `FOR UPDATE` dan
--   `UPDATE ... WHERE verification_status = 'pending'` yang wajib mengubah tepat satu baris, di transaksi yang sama
--   dengan sisipan keputusan (pola keputusan rekanan US-205). health_worker belum punya kolom putaran pengajuan
--   (pengajuan ulang menunggu US-202 B2), sehingga UQ per putaran gaya corporate_verification_decision tidak dipakai.
-- - Hak (T-06/T-07/T-08): konfirmasi = M (rs_app S, I, U tanpa DELETE; rs_privacy_worker S + U kolom "Anonimkan" beserta
--   anonymized_at, updated_at, updated_by); keputusan = T (rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE).
-- - Nama > 60 byte memakai alias tabel (§1.2): hw_affil_conf, hw_verif_decision.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada account,
--   health_worker.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215510000) THEN
    RAISE EXCEPTION 'migration order: version 20261215510000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. health_worker_affiliation_confirmation (M).
CREATE TABLE app.health_worker_affiliation_confirmation (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  updated_by          uuid        NULL,
  deleted_at          timestamptz NULL,
  deleted_by          uuid        NULL,
  delete_reason       text        NULL,
  health_worker_id    uuid        NOT NULL,
  confirmed_on        date        NOT NULL,
  confirmation_method text        NOT NULL,
  clinic_officer_name text        NOT NULL,
  anonymized_at       timestamptz NULL,
  CONSTRAINT pk_health_worker_affiliation_confirmation PRIMARY KEY (id),
  CONSTRAINT fk_hw_affil_conf_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_hw_affil_conf_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_hw_affil_conf_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_hw_affil_conf_health_worker_id FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  -- Sasaran FK komposit keputusan: konfirmasi yang dirujuk milik tenaga kesehatan yang sama.
  CONSTRAINT uq_hw_affil_conf_id_health_worker_id UNIQUE (id, health_worker_id),
  CONSTRAINT ck_hw_affil_conf_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_hw_affil_conf_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  -- Bentuk sesudah pemangkasan aplikasi; batas sama divalidasi aplikasi (coding-standards §5.1).
  CONSTRAINT ck_hw_affil_conf_confirmation_method CHECK (
    char_length(confirmation_method) BETWEEN 1 AND 200 AND confirmation_method = btrim(confirmation_method)),
  CONSTRAINT ck_hw_affil_conf_clinic_officer_name CHECK (
    char_length(clinic_officer_name) BETWEEN 1 AND 100 AND clinic_officer_name = btrim(clinic_officer_name))
);
-- Satu konfirmasi hidup per tenaga kesehatan.
CREATE UNIQUE INDEX uqp_hw_affil_conf_health_worker_id
  ON app.health_worker_affiliation_confirmation (health_worker_id) WHERE deleted_at IS NULL;   -- [SRC-33]
-- Pelayan FK health_worker_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_hw_affil_conf_health_worker_id ON app.health_worker_affiliation_confirmation (health_worker_id);
COMMENT ON TABLE app.health_worker_affiliation_confirmation IS 'class:M module:tenaga_kesehatan alias:hw_affil_conf';
COMMENT ON COLUMN app.health_worker_affiliation_confirmation.clinic_officer_name IS 'anonymize';

REVOKE ALL ON app.health_worker_affiliation_confirmation FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.health_worker_affiliation_confirmation TO rs_app;   -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.health_worker_affiliation_confirmation TO rs_privacy_worker;
GRANT UPDATE (clinic_officer_name, anonymized_at, updated_at, updated_by)
  ON app.health_worker_affiliation_confirmation TO rs_privacy_worker;

-- 2. health_worker_verification_decision (T).
CREATE TABLE app.health_worker_verification_decision (
  id                          uuid        NOT NULL,
  created_at                  timestamptz NOT NULL DEFAULT now(),
  created_by                  uuid        NULL,
  health_worker_id            uuid        NOT NULL,
  decision                    text        NOT NULL,
  affiliation_confirmation_id uuid        NULL,
  reason_code                 text        NULL,
  CONSTRAINT pk_health_worker_verification_decision PRIMARY KEY (id),
  CONSTRAINT fk_hw_verif_decision_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_hw_verif_decision_health_worker_id FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  CONSTRAINT fk_hw_verif_decision_affiliation_confirmation
    FOREIGN KEY (affiliation_confirmation_id, health_worker_id)
    REFERENCES app.health_worker_affiliation_confirmation (id, health_worker_id),
  -- DD A4.4: created_by = Verifikator (keputusan selalu oleh orang).
  CONSTRAINT ck_hw_verif_decision_created_by CHECK (created_by IS NOT NULL),
  CONSTRAINT ck_hw_verif_decision_decision CHECK (decision IN ('approved','rejected')),
  -- DD A4.4, US-203 AC2: persetujuan wajib merujuk konfirmasi afiliasi.
  CONSTRAINT ck_hw_verif_decision_affiliation CHECK (decision <> 'approved' OR affiliation_confirmation_id IS NOT NULL),
  -- DD A4.4, US-203 AC3: penolakan wajib ber-kode alasan; persetujuan tanpa kode alasan.
  CONSTRAINT ck_hw_verif_decision_reason_code CHECK ((decision = 'rejected') = (reason_code IS NOT NULL)),
  CONSTRAINT ck_hw_verif_decision_reason_code_shape CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$')
);
-- Riwayat keputusan per tenaga kesehatan (keputusan terakhir di detail dan aturan konfirmasi sesudah keputusan
-- terakhir); juga pelayan FK health_worker_id.
CREATE INDEX ix_hw_verif_decision_health_worker_id_created_at
  ON app.health_worker_verification_decision (health_worker_id, created_at);
-- Pelayan FK komposit konfirmasi afiliasi.
CREATE INDEX ix_hw_verif_decision_affiliation_confirmation_id
  ON app.health_worker_verification_decision (affiliation_confirmation_id, health_worker_id)
  WHERE affiliation_confirmation_id IS NOT NULL;
COMMENT ON TABLE app.health_worker_verification_decision IS 'class:T module:tenaga_kesehatan alias:hw_verif_decision';

REVOKE ALL ON app.health_worker_verification_decision FROM PUBLIC;
GRANT SELECT, INSERT ON app.health_worker_verification_decision TO rs_app;

CREATE TRIGGER tg_health_worker_verification_decision_reject_ud
  BEFORE UPDATE OR DELETE ON app.health_worker_verification_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_health_worker_verification_decision_reject_truncate
  BEFORE TRUNCATE ON app.health_worker_verification_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
