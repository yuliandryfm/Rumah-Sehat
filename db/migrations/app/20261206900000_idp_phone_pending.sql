-- db/migrations/app/20261206900000_idp_phone_pending.sql
-- CR-048 B48-T5 (ADR-032 butir 12 bagian 1, KEPUTUSAN-659, KEPUTUSAN-1350, KEPUTUSAN-1351, KEPUTUSAN-1352):
-- tabel penyangga umum nomor WhatsApp yang belum terverifikasi, pengganti rancangan `corporate_hr_phone_pending`.
-- `api` menyisipkan satu baris per niat `create_user` di transaksi pendaftaran yang sama (nomor sudah dinormalisasi
-- +62 dan dienkripsi OpenBao Transit langsung dengan kunci turunan `idp-phone`, context = intent_id); `worker` pada
-- `idp_create_user` mendekripsi, menulis atribut `rs_wa_phone_pending` saat membuat pengguna Keycloak, lalu
-- menghapus baris. Baris niat yang gagal, batal, atau kedaluwarsa dihapus penyapu worker (batch, `expires_at`).
--
-- Kelas O (Operasional), modul identitas. Hak menyempit dari STD-O (DD §0.6 A): rs_app hanya SELECT, INSERT, DELETE,
-- tanpa UPDATE (baris tidak pernah diubah; kelas O tanpa trigger util, §4.11, sama dengan
-- corporate_access_recovery_notice_delivery). Pemisahan api (hanya tulis)
-- dan worker (hanya baca dan hapus) tidak dapat ditegakkan di database karena keduanya role rs_app (KEPUTUSAN-305);
-- yang memisahkan adalah policy OpenBao (api hanya `encrypt`, worker hanya `decrypt`), sehingga api yang membaca
-- baris tidak dapat membuka nomornya. Pekerja privasi tidak diberi hak: baris berumur paling lama 48 jam dan
-- dihapus worker, bukan retensi. Tanpa PII terbuka: ciphertext saja.
--
-- Modul kritis T1 (file migrasi skema dan hak role): review DBA. Maju saja (ADR-019); tidak mengubah data. Kode versi
-- sebelumnya tetap berjalan (tabel baru tidak dibaca kode lama). Kunci (§11.3): CREATE TABLE baru; REFERENCES mengambil
-- SHARE ROW EXCLUSIVE sesaat pada idp_provisioning_intent, di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206900000) THEN
    RAISE EXCEPTION 'migration order: version 20261206900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A1.9 idp_phone_pending (O): STD-O.
CREATE TABLE app.idp_phone_pending (
  id          uuid        NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  intent_id   uuid        NOT NULL,
  ciphertext  text        NOT NULL,
  key_version integer     NOT NULL,
  expires_at  timestamptz NOT NULL,
  CONSTRAINT pk_idp_phone_pending PRIMARY KEY (id),
  CONSTRAINT uq_idp_phone_pending_intent_id UNIQUE (intent_id),
  CONSTRAINT fk_idp_phone_pending_intent_id FOREIGN KEY (intent_id)
    REFERENCES app.idp_provisioning_intent (id),
  CONSTRAINT ck_idp_phone_pending_ciphertext CHECK (ciphertext ~ '^vault:v[1-9][0-9]*:' AND length(ciphertext) <= 512),
  CONSTRAINT ck_idp_phone_pending_key_version CHECK (key_version >= 1),
  CONSTRAINT ck_idp_phone_pending_expires_at CHECK (expires_at > created_at)
);
CREATE INDEX ix_idp_phone_pending_expires_at ON app.idp_phone_pending (expires_at);
COMMENT ON TABLE app.idp_phone_pending IS 'class:O module:identitas';

REVOKE ALL ON app.idp_phone_pending FROM PUBLIC;
GRANT SELECT, INSERT, DELETE ON app.idp_phone_pending TO rs_app;   -- tanpa UPDATE (KEPUTUSAN-1352)

