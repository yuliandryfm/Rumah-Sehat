-- db/migrations/app/20261209500000_partner_settlement_account.sql
-- CR-057 Paket 1A (ADR-036 butir 9, US-1923; KEPUTUSAN-1633, KEPUTUSAN-1641). Tiga tabel modul katalog:
-- 1. partner_bank_account (M, DD A5.4 dengan tambahan CR-057): rekening settlement DOKU klinik. Nomor rekening
--    terenkripsi per wadah `partner_bank_account` (ADR-013, KEPUTUSAN-43; wadah sudah ada di ck_data_key_container_type),
--    hanya 4 digit terakhir yang dapat tampil. gateway_recipient_ref = bank_account_settlement_id DOKU [SRC-1946].
-- 2. partner_bank_account_decision (T, DD A5.5 dengan tambahan CR-057): keputusan Verifikator yang BUKAN pemasuk
--    data, ditegakkan FK komposit (partner_bank_account_id, entered_by) -> partner_bank_account (id, created_by) dan
--    CHECK created_by <> entered_by (aplikasi menjawab 3154 lebih dulu).
-- 3. partner_corporate_agreement (M, berlaku-mulai): penanda "perjanjian korporat berlaku" per klinik
--    (KEPUTUSAN-1641, prasyarat production Q6 = B KEPUTUSAN-1640). Dibaca penjaga pembayaran Paket 3; tabel ini hanya
--    menyimpan penanda, bukan naskah perjanjian.
--
-- Modul kritis T1 (rekening dan kewajiban rekanan ADR-015, enkripsi ADR-013, berkas ADR-018, migrasi ADR-008):
-- review DBA. Sumber: DD A5.4, A5.5, §0.3-§0.8; docs/05-physical-schema.md §1.2, §4.1, §4.2, §4.10, §11.2, §11.3, §16;
-- ADR-036 butir 9, 12. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Satu rekening Aktif per klinik (UQp DD A5.4) dan satu ID settlement Aktif tidak dipakai dua klinik (UQp DD A5.4
--   CR-057). Satu rekening Menunggu persetujuan per klinik (UQp tambahan, usulan DBA paket ini): pengajuan berikutnya
--   menunggu keputusan yang pertama, supaya Verifikator tidak memutuskan dua rekening yang saling menggantikan.
-- - approval_status hanya berubah bersama keputusan (DD A5.4 "Diubah hanya bersama partner_bank_account_decision"):
--   trigger tg_partner_bank_account_guard menolak perubahan kolom identitas/nomor/ID settlement/dokumen, perubahan nama
--   pemilik selain oleh pekerja privasi (anonimisasi), dan transisi status yang tidak didukung keputusan:
--   pending_approval -> active (keputusan approved), pending_approval -> rejected (keputusan rejected),
--   active -> superseded (ada rekening lain klinik yang sama, masih pending_approval, dengan keputusan approved; yaitu
--   rekening pengganti yang diaktifkan di transaksi yang sama). Status lain terminal. Hapus lunak satu arah (tanpa
--   pemulihan deleted_at -> NULL, ADR-003) dan tidak berlaku untuk rekening Aktif: rekening Aktif hanya berakhir lewat
--   penggantian yang disetujui, supaya klinik tidak kehilangan rekening Aktif tanpa keputusan Verifikator.
-- - Rekening tanpa ID settlement tidak dapat Aktif (CHECK DD A5.4). Dokumen kepemilikan = stored_file kategori
--   partner_bank_document (ADR-018); jenis dokumen yang wajib [TIDAK DIKETAHUI] (PT-82), satu berkas satu rekening.
-- - Kolom "Anonimkan": account_holder_name (DD A5.4, dapat milik perorangan); pekerja privasi mendapat UPDATE per kolom.
-- - Hak: M rs_app S, I, U tanpa DELETE (ADR-003); T rs_app S, I + trigger penolak (ADR-004); pekerja privasi S untuk M.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261209500000) THEN
    RAISE EXCEPTION 'migration order: version 20261209500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. partner_bank_account (M).
CREATE TABLE app.partner_bank_account (
  id                         uuid        NOT NULL,
  created_at                 timestamptz NOT NULL DEFAULT now(),
  created_by                 uuid        NOT NULL,
  updated_at                 timestamptz NOT NULL DEFAULT now(),
  updated_by                 uuid        NULL,
  deleted_at                 timestamptz NULL,
  deleted_by                 uuid        NULL,
  delete_reason              text        NULL,
  anonymized_at              timestamptz NULL,
  partner_id                 uuid        NOT NULL,
  bank_code                  text        NOT NULL,
  account_holder_name        text        NOT NULL,
  account_number_enc         bytea       NOT NULL,
  account_number_last4       char(4)     NOT NULL,
  data_key_id                uuid        NOT NULL,
  gateway_recipient_ref      text        NULL,
  ownership_document_file_id uuid        NOT NULL,
  approval_status            text        NOT NULL,
  CONSTRAINT pk_partner_bank_account PRIMARY KEY (id),
  CONSTRAINT fk_partner_bank_account_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_bank_account_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_bank_account_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_bank_account_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  -- DEK milik wadah rekening ini (DD §0.2 FK komposit wadah); satu DEK satu rekening.
  CONSTRAINT fk_partner_bank_account_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_partner_bank_account_data_key_id UNIQUE (data_key_id),
  CONSTRAINT fk_partner_bank_account_ownership_document_file_id
    FOREIGN KEY (ownership_document_file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_partner_bank_account_ownership_document_file_id UNIQUE (ownership_document_file_id),
  -- Sasaran FK komposit keputusan (pemisahan tugas di database, US-1923 AC3).
  CONSTRAINT uq_partner_bank_account_id_created_by UNIQUE (id, created_by),
  CONSTRAINT ck_partner_bank_account_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_bank_account_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_bank_account_bank_code CHECK (char_length(btrim(bank_code)) BETWEEN 1 AND 100),
  CONSTRAINT ck_partner_bank_account_account_holder_name CHECK (char_length(btrim(account_holder_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_partner_bank_account_account_number_enc_format CHECK (
    account_number_enc IS NULL OR (octet_length(account_number_enc) >= 29 AND get_byte(account_number_enc, 0) = 1)),
  CONSTRAINT ck_partner_bank_account_account_number_last4 CHECK (account_number_last4 ~ '^[0-9]{4}$'),
  -- ID settlement DOKU: teks pendek tanpa spasi (format resmi tidak dipublikasikan, [SRC-1946]).
  CONSTRAINT ck_partner_bank_account_gateway_recipient_ref CHECK (
    gateway_recipient_ref IS NULL OR gateway_recipient_ref ~ '^[A-Za-z0-9_.:-]{1,64}$'),
  CONSTRAINT ck_partner_bank_account_approval_status CHECK (
    approval_status IN ('pending_approval','active','rejected','superseded')),
  -- Rekening tanpa ID settlement tidak dapat Aktif (DD A5.4 CR-057).
  CONSTRAINT ck_partner_bank_account_active_ref CHECK (approval_status <> 'active' OR gateway_recipient_ref IS NOT NULL)
);
-- Satu rekening Aktif per klinik (DD A5.4); juga pelayan FK partner_id dan pencarian rekening Aktif.
CREATE UNIQUE INDEX uqp_partner_bank_account_partner_id_active
  ON app.partner_bank_account (partner_id) WHERE approval_status = 'active' AND deleted_at IS NULL;   -- [SRC-33]
-- Satu rekening Menunggu persetujuan per klinik (usulan DBA paket ini).
CREATE UNIQUE INDEX uqp_partner_bank_account_partner_id_pending
  ON app.partner_bank_account (partner_id) WHERE approval_status = 'pending_approval' AND deleted_at IS NULL;
-- Satu ID settlement tidak dipakai dua rekening Aktif (DD A5.4 CR-057).
CREATE UNIQUE INDEX uqp_partner_bank_account_gateway_recipient_ref_active
  ON app.partner_bank_account (gateway_recipient_ref) WHERE approval_status = 'active' AND deleted_at IS NULL;
-- Riwayat rekening per klinik (layar Back Office) dan pelayan FK partner_id untuk semua status.
CREATE INDEX ix_partner_bank_account_partner_id_created_at
  ON app.partner_bank_account (partner_id, created_at DESC);
COMMENT ON TABLE app.partner_bank_account IS 'class:M module:katalog alias:pba';
COMMENT ON COLUMN app.partner_bank_account.account_holder_name IS 'anonymize';

REVOKE ALL ON app.partner_bank_account FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_bank_account TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_bank_account TO rs_privacy_worker;
GRANT UPDATE (account_holder_name, anonymized_at, updated_at, updated_by) ON app.partner_bank_account TO rs_privacy_worker;

-- 2. partner_bank_account_decision (T).
CREATE TABLE app.partner_bank_account_decision (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NOT NULL,
  partner_bank_account_id  uuid        NOT NULL,
  decision                 text        NOT NULL,
  reason_code              text        NULL,
  entered_by               uuid        NOT NULL,
  gateway_verified_checked boolean     NOT NULL,
  holder_mismatch_reason   text        NULL,
  CONSTRAINT pk_partner_bank_account_decision PRIMARY KEY (id),
  CONSTRAINT fk_pba_decision_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Pemasuk data disalin dan diikat ke rekening (pemisahan tugas, US-1923 AC3).
  CONSTRAINT fk_pba_decision_account_entered_by
    FOREIGN KEY (partner_bank_account_id, entered_by) REFERENCES app.partner_bank_account (id, created_by),
  -- Satu keputusan per rekening (DD A5.5, keputusan pertama menang AB-36); juga pelayan FK.
  CONSTRAINT uq_pba_decision_partner_bank_account_id UNIQUE (partner_bank_account_id),
  CONSTRAINT ck_pba_decision_decision CHECK (decision IN ('approved','rejected')),
  CONSTRAINT ck_pba_decision_four_eyes CHECK (created_by <> entered_by),
  CONSTRAINT ck_pba_decision_gateway_checked CHECK (decision <> 'approved' OR gateway_verified_checked),
  -- Penolakan wajib kode alasan; persetujuan tanpa kode alasan. Alasan nama berbeda hanya pada persetujuan.
  CONSTRAINT ck_pba_decision_reason CHECK (
    (decision = 'rejected' AND reason_code IS NOT NULL AND holder_mismatch_reason IS NULL)
    OR (decision = 'approved' AND reason_code IS NULL)),
  CONSTRAINT ck_pba_decision_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_pba_decision_holder_mismatch_reason CHECK (
    holder_mismatch_reason IS NULL OR char_length(btrim(holder_mismatch_reason)) BETWEEN 1 AND 500)
);
COMMENT ON TABLE app.partner_bank_account_decision IS 'class:T module:katalog alias:pba_decision';

REVOKE ALL ON app.partner_bank_account_decision FROM PUBLIC;
GRANT SELECT, INSERT ON app.partner_bank_account_decision TO rs_app;

CREATE TRIGGER tg_pba_decision_reject_ud
  BEFORE UPDATE OR DELETE ON app.partner_bank_account_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_pba_decision_reject_truncate
  BEFORE TRUNCATE ON app.partner_bank_account_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]

-- Penjaga perubahan rekening (lihat ketentuan di kepala berkas).
CREATE FUNCTION app.fn_partner_bank_account_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.created_by IS DISTINCT FROM OLD.created_by
     OR NEW.partner_id IS DISTINCT FROM OLD.partner_id
     OR NEW.bank_code IS DISTINCT FROM OLD.bank_code
     OR NEW.account_number_enc IS DISTINCT FROM OLD.account_number_enc
     OR NEW.account_number_last4 IS DISTINCT FROM OLD.account_number_last4
     OR NEW.data_key_id IS DISTINCT FROM OLD.data_key_id
     OR NEW.gateway_recipient_ref IS DISTINCT FROM OLD.gateway_recipient_ref
     OR NEW.ownership_document_file_id IS DISTINCT FROM OLD.ownership_document_file_id THEN
    RAISE EXCEPTION 'immutable_violation: partner_bank_account id=% column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF NEW.account_holder_name IS DISTINCT FROM OLD.account_holder_name
     AND NOT pg_has_role('rs_privacy_worker', 'MEMBER') THEN
    RAISE EXCEPTION 'immutable_violation: partner_bank_account id=% holder name only anonymized', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_pba_soft_delete_guard',
      MESSAGE = 'ck_pba_soft_delete_guard: a soft-deleted account is not restored';
  END IF;
  IF OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL
     AND (OLD.approval_status = 'active' OR NEW.approval_status = 'active') THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_pba_soft_delete_guard',
      MESSAGE = 'ck_pba_soft_delete_guard: an active account ends only by an approved replacement';
  END IF;
  IF NEW.approval_status IS DISTINCT FROM OLD.approval_status THEN
    IF OLD.approval_status = 'pending_approval' AND NEW.approval_status IN ('active', 'rejected') THEN
      IF NOT EXISTS (SELECT 1 FROM app.partner_bank_account_decision d
                      WHERE d.partner_bank_account_id = NEW.id
                        AND d.decision = CASE NEW.approval_status WHEN 'active' THEN 'approved' ELSE 'rejected' END) THEN
        RAISE EXCEPTION USING
          ERRCODE = 'check_violation',
          CONSTRAINT = 'ck_pba_status_requires_decision',
          MESSAGE = 'ck_pba_status_requires_decision: approval status changes only with a matching decision';
      END IF;
    ELSIF OLD.approval_status = 'active' AND NEW.approval_status = 'superseded' THEN
      IF NOT EXISTS (SELECT 1 FROM app.partner_bank_account x
                       JOIN app.partner_bank_account_decision d ON d.partner_bank_account_id = x.id
                      WHERE x.partner_id = OLD.partner_id AND x.id <> OLD.id
                        AND x.approval_status = 'pending_approval' AND x.deleted_at IS NULL
                        AND d.decision = 'approved') THEN
        RAISE EXCEPTION USING
          ERRCODE = 'check_violation',
          CONSTRAINT = 'ck_pba_status_requires_decision',
          MESSAGE = 'ck_pba_status_requires_decision: an active account is superseded only by an approved replacement';
      END IF;
    ELSE
      RAISE EXCEPTION USING
        ERRCODE = 'check_violation',
        CONSTRAINT = 'ck_pba_status_transition',
        MESSAGE = format('ck_pba_status_transition: %s -> %s not allowed', OLD.approval_status, NEW.approval_status);
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_partner_bank_account_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_partner_bank_account_guard() IS
  'Rekening settlement klinik: kolom identitas tetap, status hanya berubah bersama keputusan Verifikator (DD A5.4, US-1923)';
CREATE TRIGGER tg_partner_bank_account_guard
  BEFORE UPDATE ON app.partner_bank_account
  FOR EACH ROW EXECUTE FUNCTION app.fn_partner_bank_account_guard();

-- 3. partner_corporate_agreement (M, berlaku-mulai).
CREATE TABLE app.partner_corporate_agreement (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  partner_id     uuid        NOT NULL,
  in_effect      boolean     NOT NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_partner_corporate_agreement PRIMARY KEY (id),
  CONSTRAINT fk_partner_corp_agreement_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_corp_agreement_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_corp_agreement_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_corp_agreement_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_partner_corp_agreement_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_corp_agreement_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500)
);
-- Satu baris per klinik per waktu berlaku; juga pelayan FK partner_id (§0.8 butir 3).
CREATE UNIQUE INDEX uqp_partner_corp_agreement_partner_id_effective_from
  ON app.partner_corporate_agreement (partner_id, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.partner_corporate_agreement IS 'class:M module:katalog alias:partner_corp_agreement';

REVOKE ALL ON app.partner_corporate_agreement FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_corporate_agreement TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_corporate_agreement TO rs_privacy_worker;

CREATE TRIGGER tg_partner_corp_agreement_effective_lock
  BEFORE UPDATE ON app.partner_corporate_agreement
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_partner_corp_agreement_no_backdate
  BEFORE INSERT ON app.partner_corporate_agreement
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');
