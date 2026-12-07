-- db/migrations/app/20261207300000_corporate_participant_group.sql
-- CR-051 P3 "US-1919 Kelola grup peserta: backend" (DD A20 baris corporate_participant_group dan
-- corporate_participant_group_member, KEPUTUSAN-1412, KEPUTUSAN-1419, KEPUTUSAN-1424, KEPUTUSAN-1426). Dua tabel modul
-- korporat: corporate_participant_group (M), grup peserta per perusahaan, dan corporate_participant_group_member (M),
-- keanggotaan banyak-ke-banyak peserta dalam grup. Snapshot grup pesanan (P4) TIDAK dibuat di sini.
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; ADR-003, ADR-008, ADR-028): review DBA.
-- Sumber: DD A20 + §0.4 STD-M; docs/05-physical-schema.md §1.2, §4.1, §4.3, §4.11, §11.2; CR-051 §6.1. Maju saja
-- (ADR-019).
--
-- Ketentuan:
-- - Isolasi tenant di lapisan aplikasi (CorporateScope), TANPA RLS (ADR-012 butir 5, ADR-028 butir 1, KEPUTUSAN-1163).
--   Keanggotaan memakai FK komposit (grup, perusahaan) dan (peserta, perusahaan) ke UQ (id, corporate_client_id) kedua
--   tabel induk, sehingga grup dan peserta dari perusahaan berbeda TIDAK PERNAH dapat ditautkan, juga oleh kode yang
--   salah (CR-051 §6.1).
-- - Nama grup (KEPUTUSAN-1424): 1-100 karakter tanpa spasi tepi dan tanpa karakter kontrol, unik per perusahaan tanpa
--   membedakan huruf besar-kecil di antara grup yang belum dihapus. Nama grup adalah teks bebas HR, bukan data pribadi
--   peserta, sehingga bukan kolom Anonimkan; tidak pernah masuk audit (KEPUTUSAN-1421).
-- - version (integer, mulai 1) adalah token versi ganti nama (pola KEPUTUSAN-1450): aplikasi menaikkan tepat satu pada
--   setiap ganti nama dan hapus lunak; versi lama = 409.
-- - Keanggotaan kelas M dengan hapus lunak (KEPUTUSAN-1419): mengeluarkan anggota, menghapus grup, dan menghapus
--   peserta mengakhiri keanggotaan dengan deleted_at + kode alasan tertutup (KEPUTUSAN-1500). Memasukkan lagi orang
--   yang pernah dikeluarkan = baris baru (UQ parsial hanya atas baris belum dihapus).
-- - Trigger identitas (pola corporate_participant, KEPUTUSAN-1426): id, created_at, created_by, corporate_client_id
--   (dan grup serta peserta pada keanggotaan) tidak dapat diubah dan hapus lunak tidak dapat dibalik, untuk semua role.
-- - Hak: templat kelas M (rs_app S, I, U tanpa DELETE, ADR-003; rs_privacy_worker S). Tanpa kolom Anonimkan.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/FUNCTION/TRIGGER baru; FK ke corporate_client, corporate_participant, dan
--   account mengambil SHARE ROW EXCLUSIVE sesaat pada tabel induk (tabel kecil, tanpa pemindaian).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261207300000) THEN
    RAISE EXCEPTION 'migration order: version 20261207300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.corporate_participant_group (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  created_by           uuid        NULL,
  updated_at           timestamptz NOT NULL DEFAULT now(),
  updated_by           uuid        NULL,
  deleted_at           timestamptz NULL,
  deleted_by           uuid        NULL,
  delete_reason        text        NULL,
  corporate_client_id  uuid        NOT NULL,
  name                 text        NOT NULL,
  version              integer     NOT NULL DEFAULT 1,
  CONSTRAINT pk_corporate_participant_group PRIMARY KEY (id),
  CONSTRAINT fk_corporate_participant_group_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_group_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_group_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_group_corporate_client_id
    FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client (id),
  -- Sasaran FK komposit keanggotaan (dan snapshot grup pesanan P4): tenant tetap sama.
  CONSTRAINT uq_corporate_participant_group_id_corporate_client_id UNIQUE (id, corporate_client_id),
  CONSTRAINT ck_corporate_participant_group_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_corporate_participant_group_delete_reason_length CHECK (delete_reason IS NULL
    OR char_length(btrim(delete_reason)) BETWEEN 1 AND 500),
  -- KEPUTUSAN-1424: 1-100 karakter sesudah pemangkasan aplikasi, tanpa spasi tepi dan tanpa karakter kontrol.
  CONSTRAINT ck_corporate_participant_group_name CHECK (char_length(name) BETWEEN 1 AND 100
    AND name = btrim(name) AND name !~ '[[:cntrl:]]'),
  CONSTRAINT ck_corporate_participant_group_version CHECK (version >= 1)
);
-- KEPUTUSAN-1424: nama unik per perusahaan tanpa beda huruf di antara grup yang belum dihapus; juga melayani daftar
-- grup per perusahaan urut nama (US-1919 AC1, kursor).
CREATE UNIQUE INDEX uqp_corporate_participant_group_corporate_client_id_name
  ON app.corporate_participant_group (corporate_client_id, lower(name)) WHERE deleted_at IS NULL;
-- Pelayan FK corporate_client_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_corporate_participant_group_corporate_client_id
  ON app.corporate_participant_group (corporate_client_id);
COMMENT ON TABLE app.corporate_participant_group IS 'class:M module:korporat';

REVOKE ALL ON app.corporate_participant_group FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_participant_group TO rs_app;  -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.corporate_participant_group TO rs_privacy_worker;

CREATE TABLE app.corporate_participant_group_member (
  id                             uuid        NOT NULL,
  created_at                     timestamptz NOT NULL DEFAULT now(),
  created_by                     uuid        NULL,
  updated_at                     timestamptz NOT NULL DEFAULT now(),
  updated_by                     uuid        NULL,
  deleted_at                     timestamptz NULL,
  deleted_by                     uuid        NULL,
  delete_reason                  text        NULL,
  corporate_client_id            uuid        NOT NULL,
  corporate_participant_group_id uuid        NOT NULL,
  corporate_participant_id       uuid        NOT NULL,
  CONSTRAINT pk_corporate_participant_group_member PRIMARY KEY (id),
  CONSTRAINT fk_corporate_participant_group_member_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_group_member_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_participant_group_member_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  -- CR-051 §6.1: grup dan peserta harus milik perusahaan yang sama dengan baris keanggotaan (nama lengkap > 60 byte:
  -- alias corp_pgroup_member dan makna singkat kolom, §1.2).
  CONSTRAINT fk_corp_pgroup_member_group_id_client_id
    FOREIGN KEY (corporate_participant_group_id, corporate_client_id)
    REFERENCES app.corporate_participant_group (id, corporate_client_id),
  CONSTRAINT fk_corp_pgroup_member_participant_id_client_id
    FOREIGN KEY (corporate_participant_id, corporate_client_id)
    REFERENCES app.corporate_participant (id, corporate_client_id),
  CONSTRAINT ck_corporate_participant_group_member_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  -- KEPUTUSAN-1500: keanggotaan berakhir hanya lewat tiga jalur aplikasi, masing-masing dengan kode alasan tetap.
  CONSTRAINT ck_corporate_participant_group_member_delete_reason CHECK (delete_reason IS NULL
    OR delete_reason IN ('removed_from_group', 'group_deleted', 'participant_deleted'))
);
-- Banyak-ke-banyak (KEPUTUSAN-1412): satu keanggotaan aktif per pasangan grup-peserta (US-1919 AC5, tanpa gandaan);
-- juga melayani anggota per grup dan hitungan anggota.
CREATE UNIQUE INDEX uqp_corp_pgroup_member_group_id_participant_id
  ON app.corporate_participant_group_member (corporate_participant_group_id, corporate_participant_id)
  WHERE deleted_at IS NULL;
-- Grup per peserta (kolom grup di daftar peserta, "Tanpa grup", hapus peserta mengakhiri keanggotaannya).
CREATE INDEX ix_corp_pgroup_member_corporate_participant_id
  ON app.corporate_participant_group_member (corporate_participant_id) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.corporate_participant_group_member IS 'class:M module:korporat alias:corp_pgroup_member';

REVOKE ALL ON app.corporate_participant_group_member FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_participant_group_member TO rs_app;  -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.corporate_participant_group_member TO rs_privacy_worker;

CREATE FUNCTION app.fn_corporate_participant_group_identity_immutable()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id THEN
    RAISE EXCEPTION 'immutable_violation: corporate_participant_group id=% identity column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
    RAISE EXCEPTION 'immutable_violation: corporate_participant_group id=% soft delete cannot be reversed', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corporate_participant_group_identity_immutable() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corporate_participant_group_identity_immutable() IS
  'Kolom id, created_at, created_by, corporate_client_id grup peserta tidak dapat diubah dan hapus lunak tidak dapat dibalik (CR-051 P3, KEPUTUSAN-1426)';
CREATE TRIGGER tg_corporate_participant_group_identity_immutable
  BEFORE UPDATE ON app.corporate_participant_group
  FOR EACH ROW EXECUTE FUNCTION app.fn_corporate_participant_group_identity_immutable();

CREATE FUNCTION app.fn_corporate_participant_group_member_identity_immutable()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id
     OR NEW.corporate_participant_group_id IS DISTINCT FROM OLD.corporate_participant_group_id
     OR NEW.corporate_participant_id IS DISTINCT FROM OLD.corporate_participant_id THEN
    RAISE EXCEPTION 'immutable_violation: corporate_participant_group_member id=% identity column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
    RAISE EXCEPTION 'immutable_violation: corporate_participant_group_member id=% soft delete cannot be reversed', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corporate_participant_group_member_identity_immutable() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corporate_participant_group_member_identity_immutable() IS
  'Kolom id, created_at, created_by, corporate_client_id, grup, dan peserta keanggotaan tidak dapat diubah dan hapus lunak tidak dapat dibalik (CR-051 P3, KEPUTUSAN-1426)';
CREATE TRIGGER tg_corporate_participant_group_member_identity_immutable
  BEFORE UPDATE ON app.corporate_participant_group_member
  FOR EACH ROW EXECUTE FUNCTION app.fn_corporate_participant_group_member_identity_immutable();
