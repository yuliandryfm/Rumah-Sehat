-- db/migrations/app/20261208500000_corporate_member_role.sql
-- CR-054 paket 2 Bagian A "Super Admin HR + ubah alamat/telepon kantor" (adendum ADR-028 2026-12-08; KEPUTUSAN-1473,
-- KEPUTUSAN-1586 Q1, KEPUTUSAN-1587 Q2; jawaban pemilik Q4 2026-12-08 10:17 UTC). Tiga perubahan modul korporat:
-- 1. Perluasan (expand) corporate_member (M): kolom member_role ('hr' | 'super_admin', bawaan 'hr') + backfill Super
--    Admin perusahaan yang sudah ada (Q1 butir 3: HR aktif terlama).
-- 2. Tabel baru corporate_member_role_event (T): riwayat pemberian dan perubahan peran Super Admin, append-only.
-- 3. Tabel baru corporate_client_contact_change (T): nilai sebelumnya alamat/telepon kantor yang diubah Super Admin
--    langsung (tanpa pengajuan ulang); dibaca aturan J3 pemulihan akses (KEPUTUSAN-918/930) bersama
--    corporate_client_correction.
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; ADR-003, ADR-004, ADR-008, ADR-012,
-- ADR-028): review DBA. Sumber: DD A20; docs/05-physical-schema.md §1.2, §4.1, §11.2, §11.3. Maju saja (ADR-019).
--
-- Ketentuan:
-- - member_role melekat pada keanggotaan (ikut tenant, hilang bersama pencabutan keanggotaan). Bawaan 'hr' supaya kode
--   versi sebelumnya yang menyisipkan keanggotaan tanpa kolom ini tetap sah (expand §11.3, ADR-019 butir 2). Jalur
--   pendaftaran (HR pendaftar) dan perusahaan dibuatkan Verifikator (HR pertama yang diundang) menyisipkan
--   'super_admin' secara eksplisit di aplikasi (Q1 butir 1-2). Penjaga "Super Admin aktif terakhir" ada di aplikasi,
--   di transaksi berkunci tabel (KEPUTUSAN-290), sama dengan penjaga "HR aktif terakhir"; database tidak menegakkan
--   jumlah minimum lintas baris.
-- - Backfill (Q1 butir 3): per perusahaan, satu keanggotaan hidup (deleted_at IS NULL) milik akun corporate_admin belum
--   terhapus dan belum nonaktif; akun 'active' didahulukan, lalu recorded_at (jam server penyisipan, KEPUTUSAN-966)
--   terlama, lalu id. Perusahaan tanpa HR aktif mendapat keanggotaan hidup terlama yang akunnya belum aktivasi
--   (pendaftar/undangan pertama), supaya tidak ada perusahaan tanpa Super Admin (usulan KEPUTUSAN CR-054 P2). Setiap
--   baris backfill dicatat di corporate_member_role_event dengan alasan 'migration_oldest_active' dan created_by NULL
--   (sistem). updated_at/updated_by keanggotaan tidak diubah (perubahan oleh migrasi, bukan oleh pengguna). ID baris
--   riwayat backfill dibuat fungsi bawaan PostgreSQL 18 uuidv7() [SRC-32] (UUIDv7 bertipe uuid native seperti ADR-002;
--   jumlah baris tidak diketahui saat menulis migrasi sehingga literal tetap tidak mungkin; bukan nilai bawaan kolom,
--   KEPUTUSAN-93 tetap berlaku; usulan KEPUTUSAN CR-054 P2).
-- - corporate_member_role_event (T, pola corporate_client_correction): rs_app S, I; trigger penolak UPDATE/DELETE
--   (statement) dan TRUNCATE. FK komposit (keanggotaan, akun, perusahaan) ke uq_corporate_member_id_account_id_corporate_
--   client_id (KEPUTUSAN-902), sehingga riwayat tidak pernah menunjuk perusahaan lain dari keanggotaannya. Hanya pemberian
--   Super Admin dan perubahan peran yang dicatat; keanggotaan baru berperan 'hr' tanpa baris (bawaan).
-- - corporate_client_contact_change (T): previous_office_address / previous_office_phone (NULL = tidak berubah; minimal
--   satu terisi; batas panjang sama dengan corporate_client_correction). created_by wajib (Super Admin HR). Index
--   (corporate_client_id, created_at) melayani FK dan pertanyaan J3 "nomor kantor diubah sejak T".
-- - Tanpa kolom terenkripsi atau PII orang: alamat dan telepon kantor adalah data badan usaha (DD A20).
-- - Kunci (§11.3): ADD COLUMN dengan bawaan konstan dan ADD CONSTRAINT CHECK mengambil ACCESS EXCLUSIVE pada
--   corporate_member dan memindai tabel (kecil saat go-live) di bawah lock_timeout 5 detik; UPDATE backfill menyentuh
--   paling banyak satu baris per perusahaan. Tabel baru: CREATE TABLE/INDEX/TRIGGER; FK mengambil SHARE ROW EXCLUSIVE
--   sesaat pada tabel induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261208500000) THEN
    RAISE EXCEPTION 'migration order: version 20261208500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_member.member_role (expand).
ALTER TABLE app.corporate_member
  ADD COLUMN member_role text NOT NULL DEFAULT 'hr',
  ADD CONSTRAINT ck_corporate_member_member_role CHECK (member_role IN ('hr', 'super_admin'));
COMMENT ON COLUMN app.corporate_member.member_role IS
  'Peran HR di dalam perusahaan: hr | super_admin (adendum ADR-028 2026-12-08, KEPUTUSAN-1587)';
-- Hak tidak berubah: rs_app S, I, U tingkat tabel; pekerja privasi U hanya kolom anonymize.

-- 2. corporate_member_role_event (T).
CREATE TABLE app.corporate_member_role_event (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  corporate_member_id uuid        NOT NULL,
  account_id          uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  previous_role       text        NULL,
  new_role            text        NOT NULL,
  reason              text        NOT NULL,
  CONSTRAINT pk_corporate_member_role_event PRIMARY KEY (id),
  CONSTRAINT fk_corporate_member_role_event_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_member_role_event_member_account_client
    FOREIGN KEY (corporate_member_id, account_id, corporate_client_id)
    REFERENCES app.corporate_member (id, account_id, corporate_client_id),
  CONSTRAINT ck_corp_member_role_event_previous_role CHECK (previous_role IS NULL OR previous_role IN ('hr', 'super_admin')),
  CONSTRAINT ck_corp_member_role_event_new_role CHECK (new_role IN ('hr', 'super_admin')),
  CONSTRAINT ck_corp_member_role_event_changed CHECK (previous_role IS DISTINCT FROM new_role),
  -- Pemberian awal (previous_role NULL) hanya untuk Super Admin; perubahan selalu antara dua peran.
  CONSTRAINT ck_corp_member_role_event_reason CHECK (
    (reason IN ('registrant', 'first_invitee', 'invited_as_super_admin') AND previous_role IS NULL AND new_role = 'super_admin')
    OR (reason = 'migration_oldest_active' AND previous_role = 'hr' AND new_role = 'super_admin' AND created_by IS NULL)
    OR (reason = 'promoted' AND previous_role = 'hr' AND new_role = 'super_admin' AND created_by IS NOT NULL)
    OR (reason IN ('demoted', 'resigned') AND previous_role = 'super_admin' AND new_role = 'hr' AND created_by IS NOT NULL))
);
-- Pelayan FK komposit (kolom terdepan) dan riwayat per keanggotaan.
CREATE INDEX ix_corporate_member_role_event_corporate_member_id
  ON app.corporate_member_role_event (corporate_member_id);
-- Riwayat peran per perusahaan.
CREATE INDEX ix_corporate_member_role_event_corporate_client_id
  ON app.corporate_member_role_event (corporate_client_id, created_at);
COMMENT ON TABLE app.corporate_member_role_event IS 'class:T module:korporat alias:corp_member_role_event';

REVOKE ALL ON app.corporate_member_role_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_member_role_event TO rs_app;

CREATE TRIGGER tg_corporate_member_role_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_member_role_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_member_role_event_reject_truncate
  BEFORE TRUNCATE ON app.corporate_member_role_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]

-- 3. Backfill Super Admin perusahaan yang sudah ada (Q1 butir 3) beserta riwayatnya.
WITH chosen AS (
  SELECT DISTINCT ON (m.corporate_client_id) m.id, m.account_id, m.corporate_client_id
    FROM app.corporate_member m
    JOIN app.account a ON a.id = m.account_id
   WHERE m.deleted_at IS NULL
     AND a.deleted_at IS NULL
     AND a.account_type = 'corporate_admin'
     AND a.status <> 'inactive'
   ORDER BY m.corporate_client_id, (a.status = 'active') DESC, m.recorded_at, m.id
), promoted AS (
  UPDATE app.corporate_member m SET member_role = 'super_admin'
    FROM chosen c
   WHERE m.id = c.id
  RETURNING m.id, m.account_id, m.corporate_client_id
)
INSERT INTO app.corporate_member_role_event
  (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason)
SELECT uuidv7(), NULL, p.id, p.account_id, p.corporate_client_id, 'hr', 'super_admin', 'migration_oldest_active'
  FROM promoted p;

-- 4. corporate_client_contact_change (T).
CREATE TABLE app.corporate_client_contact_change (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NOT NULL,
  corporate_client_id     uuid        NOT NULL,
  previous_office_address text        NULL,
  previous_office_phone   text        NULL,
  CONSTRAINT pk_corporate_client_contact_change PRIMARY KEY (id),
  CONSTRAINT fk_corporate_client_contact_change_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_client_contact_chg_corporate_client_id
    FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client (id),
  CONSTRAINT ck_corp_client_contact_chg_any_field CHECK (num_nonnulls(previous_office_address, previous_office_phone) >= 1),
  CONSTRAINT ck_corp_client_contact_chg_prev_office_address_length
    CHECK (previous_office_address IS NULL OR char_length(btrim(previous_office_address)) BETWEEN 1 AND 500),
  CONSTRAINT ck_corp_client_contact_chg_prev_office_phone_length
    CHECK (previous_office_phone IS NULL OR char_length(btrim(previous_office_phone)) BETWEEN 1 AND 32)
);
-- Pelayan FK perusahaan dan pertanyaan J3 "nomor kantor diubah sejak T" (KEPUTUSAN-918).
CREATE INDEX ix_corp_client_contact_chg_corporate_client_id
  ON app.corporate_client_contact_change (corporate_client_id, created_at);
COMMENT ON TABLE app.corporate_client_contact_change IS 'class:T module:korporat alias:corp_client_contact_chg';

REVOKE ALL ON app.corporate_client_contact_change FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_client_contact_change TO rs_app;

CREATE TRIGGER tg_corporate_client_contact_change_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_client_contact_change
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_client_contact_change_reject_truncate
  BEFORE TRUNCATE ON app.corporate_client_contact_change
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]
