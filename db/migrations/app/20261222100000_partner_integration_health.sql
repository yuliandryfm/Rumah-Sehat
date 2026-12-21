-- db/migrations/app/20261222100000_partner_integration_health.sql
-- US-1405 (pemantauan dan status integrasi per rekanan; ADR-014 butir 7, NFR-INT-03):
-- 1. partner_integration_health (O, DD A18.6, modul gateway integrasi): ringkasan kesehatan integrasi per rekanan yang
--    sering berubah (sinkron terakhir berhasil, galat terakhir, awal rentetan gagal), dipisah dari `partner` supaya
--    pembaruan metrik tidak menjadi perubahan data master. Ditulis gateway setiap pesan masuk/keluar berhasil atau
--    gagal; dibaca layar Pemantauan integrasi Back Office dan pekerja penanda Terganggu (30 menit tanpa sinkron
--    berhasil sejak gagal pertama).
-- 2. partner.integration_status_reason (A5.1, kolom baru): alasan perubahan status integrasi terakhir oleh admin Ruang
--    Sehat (D-C09 "ubah status dengan alasan"), pola sama dengan `status_reason` siklus hidup. Jejak perubahan ada di
--    audit E-10 (tanpa teks alasan). Usulan tambahan DD A5.1.
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at/updated_at DEFAULT now() hanya jaring pengaman, kode mengisi jam server
--   dari Clock (KEPUTUSAN-131); FK tanpa CASCADE; satu baris per rekanan (UQ partner_id, juga pelayan FK).
-- - Hak kelas O (DD §0.6 A, T-06): rs_app S, I, U, D. Tanpa data pribadi (hanya ID dan waktu), jadi tanpa hak pekerja
--   privasi.
-- - CHECK: rentetan gagal hanya bila ada galat terakhir (`failing_since` <= `last_failure_at`).
-- - Kolom partner baru: expand murni (§11.3), NULL tanpa nilai bawaan; CHECK panjang ditambah NOT VALID lalu VALIDATE
--   (semua baris lama NULL; VALIDATE hanya SHARE UPDATE EXCLUSIVE). Hak tidak berubah (rs_app S, I, U tabel utuh kelas
--   M). Tanpa COMMENT kolom (komentar kolom tabel katalog dicadangkan untuk penanda `anonymize`,
--   db/test/tabel-app-a5.sql).
-- - Kunci (§11.3): CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada induk; ADD COLUMN NULL tanpa
--   default hanya mengubah katalog; semua di bawah lock_timeout 5 detik.
--
-- Modul kritis T1 (gateway Partner Integration API ADR-014, migrasi dan hak role ADR-008): review DBA. Sumber: DD §0.3,
-- §0.6 A, A5.1, A18.6; docs/05-physical-schema.md §4.1, §11.2, §11.3. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261222100000) THEN
    RAISE EXCEPTION 'migration order: version 20261222100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A18.6 partner_integration_health (O).
CREATE TABLE app.partner_integration_health (
  id              uuid        NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  partner_id      uuid        NOT NULL,
  last_success_at timestamptz NULL,
  last_failure_at timestamptz NULL,
  failing_since   timestamptz NULL,
  CONSTRAINT pk_partner_integration_health PRIMARY KEY (id),
  CONSTRAINT uq_partner_integration_health_partner_id UNIQUE (partner_id),
  CONSTRAINT fk_partner_integration_health_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_partner_integration_health_failing_since CHECK (
    failing_since IS NULL OR (last_failure_at IS NOT NULL AND failing_since <= last_failure_at))
);
-- Kandidat penanda Terganggu (pekerja, setiap 30 detik): rentetan gagal tertua dulu.
CREATE INDEX ix_partner_integration_health_failing_since
  ON app.partner_integration_health (failing_since) WHERE failing_since IS NOT NULL;
COMMENT ON TABLE app.partner_integration_health IS 'class:O module:gateway_integrasi';

REVOKE ALL ON app.partner_integration_health FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.partner_integration_health TO rs_app;

-- 2. A5.1 partner.integration_status_reason.
ALTER TABLE app.partner ADD COLUMN integration_status_reason text NULL;
ALTER TABLE app.partner ADD CONSTRAINT ck_partner_integration_status_reason_length CHECK (
  integration_status_reason IS NULL OR char_length(btrim(integration_status_reason)) BETWEEN 1 AND 500) NOT VALID;
ALTER TABLE app.partner VALIDATE CONSTRAINT ck_partner_integration_status_reason_length;
