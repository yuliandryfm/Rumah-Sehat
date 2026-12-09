-- db/migrations/app/20261209100000_corporate_legal_change.sql
-- CR-054 paket 2 Bagian B (adendum ADR-028 2026-12-09; jawaban pemilik Q3 KEPUTUSAN-1599, Q4 KEPUTUSAN-1600). Tiga
-- perubahan modul korporat:
-- 1. Tabel baru corporate_legal_change_request (T) + corporate_legal_change_document (T) +
--    corporate_legal_change_decision (T): pengajuan perubahan nama badan usaha, NIB, dan/atau NPWP oleh Super Admin HR
--    beserta dokumen pendukung baru, dan keputusan Verifikator. Data master corporate_client hanya berubah saat
--    disetujui (UPDATE di transaksi keputusan); selama menunggu perusahaan tetap Aktif dan data lama berlaku (Q4).
-- 2. Tabel baru corporate_super_admin_assignment (T): penetapan Super Admin HR oleh Verifikator dari Back Office
--    beserta kode alasan dan berkas bukti kewenangan (Q3).
-- 3. ck_corp_member_role_event_reason diperluas dengan alasan 'verifier_assigned' (hr -> super_admin, aktor wajib).
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; ADR-003, ADR-004, ADR-008, ADR-012,
-- ADR-018, ADR-028): review DBA. Sumber: DD A20; docs/05-physical-schema.md §1.2, §4.1, §11.2, §11.3. Maju saja
-- (ADR-019).
--
-- Ketentuan:
-- - Ketiga tabel pengajuan dan tabel penetapan adalah Transaksi (ADR-004): rs_app S, I; trigger penolak UPDATE/DELETE
--   (statement) dan TRUNCATE. Status pengajuan diturunkan dari ada/tidaknya baris keputusan (UQ request_id: keputusan
--   pertama menang, AB-36), pola corporate_verification_decision; tanpa pasangan _status_event/_state.
-- - "Satu pengajuan terbuka per perusahaan" ditegakkan aplikasi di transaksi yang mengunci baris corporate_client
--   (FOR UPDATE; pengajuan dan keputusan mengunci baris yang sama), pola KEPUTUSAN-290. Database tidak dapat
--   menyatakan "tanpa baris keputusan" di index unik parsial lintas tabel.
-- - Nilai baru: NULL = field tidak diubah; minimal satu terisi. NIB tepat 13 angka dan NPWP tepat 16 angka
--   (KEPUTUSAN-325, sama dengan validasi aplikasi). NPWP baru berklasifikasi Terbatas seperti corporate_client.npwp
--   (DD A20): disimpan apa adanya seperti kolom master, tidak pernah ke log atau payload audit.
-- - Keputusan menyimpan nilai sebelumnya field yang berubah saat disetujui (nama lengkap, NIB/NPWP hanya 4 karakter
--   terakhir; pola corporate_client_correction, KEPUTUSAN-443), sehingga riwayat data master tidak bergantung pada
--   audit. Penolakan wajib reason_code; persetujuan tanpa reason_code.
-- - FK komposit (request, perusahaan) dan (keanggotaan, akun, perusahaan) supaya dokumen, keputusan, dan pengaju tidak
--   pernah menunjuk perusahaan lain (pola KEPUTUSAN-902).
-- - Berkas: stored_file kategori corporate_document (ADR-018), satu berkas satu baris (UQ stored_file_id), lintas
--   tabel dokumen perusahaan dijaga aplikasi (slot unggah sekali pakai).
-- - Kunci (§11.3): tabel baru CREATE TABLE/INDEX/TRIGGER; FK mengambil SHARE ROW EXCLUSIVE sesaat pada tabel induk.
--   Penggantian CHECK riwayat peran: DROP + ADD CONSTRAINT mengambil ACCESS EXCLUSIVE dan memindai
--   corporate_member_role_event (kecil) di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261209100000) THEN
    RAISE EXCEPTION 'migration order: version 20261209100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. corporate_legal_change_request (T).
CREATE TABLE app.corporate_legal_change_request (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  corporate_member_id uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  new_legal_name      text        NULL,
  new_nib             text        NULL,
  new_npwp            text        NULL,
  CONSTRAINT pk_corporate_legal_change_request PRIMARY KEY (id),
  CONSTRAINT uq_corp_legal_chg_req_id_corporate_client_id UNIQUE (id, corporate_client_id),
  CONSTRAINT fk_corp_legal_chg_req_member_account_client
    FOREIGN KEY (corporate_member_id, created_by, corporate_client_id)
    REFERENCES app.corporate_member (id, account_id, corporate_client_id),
  CONSTRAINT ck_corp_legal_chg_req_any_field CHECK (num_nonnulls(new_legal_name, new_nib, new_npwp) >= 1),
  CONSTRAINT ck_corp_legal_chg_req_new_legal_name_length
    CHECK (new_legal_name IS NULL OR char_length(btrim(new_legal_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_corp_legal_chg_req_new_nib_format CHECK (new_nib IS NULL OR new_nib ~ '^[0-9]{13}$'),
  CONSTRAINT ck_corp_legal_chg_req_new_npwp_format CHECK (new_npwp IS NULL OR new_npwp ~ '^[0-9]{16}$')
);
-- Riwayat dan pengajuan terbuka per perusahaan; index kedua melayani FK komposit keanggotaan (kolom terdepan).
CREATE INDEX ix_corp_legal_chg_req_corporate_client_id
  ON app.corporate_legal_change_request (corporate_client_id, created_at);
CREATE INDEX ix_corp_legal_chg_req_corporate_member_id
  ON app.corporate_legal_change_request (corporate_member_id);
COMMENT ON TABLE app.corporate_legal_change_request IS 'class:T module:korporat alias:corp_legal_chg_req';

-- 2. corporate_legal_change_document (T).
CREATE TABLE app.corporate_legal_change_document (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NOT NULL,
  request_id          uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  document_kind       text        NOT NULL,
  stored_file_id      uuid        NOT NULL,
  CONSTRAINT pk_corporate_legal_change_document PRIMARY KEY (id),
  CONSTRAINT fk_corp_legal_chg_doc_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_legal_chg_doc_request_client
    FOREIGN KEY (request_id, corporate_client_id)
    REFERENCES app.corporate_legal_change_request (id, corporate_client_id),
  CONSTRAINT fk_corp_legal_chg_doc_stored_file_id FOREIGN KEY (stored_file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_corp_legal_chg_doc_stored_file_id UNIQUE (stored_file_id),
  -- Satu dokumen per jenis per pengajuan; juga melayani FK request.
  CONSTRAINT uq_corp_legal_chg_doc_request_id_document_kind UNIQUE (request_id, document_kind),
  CONSTRAINT ck_corp_legal_chg_doc_document_kind CHECK (document_kind IN ('nib','npwp','authority_proof'))
);
COMMENT ON TABLE app.corporate_legal_change_document IS 'class:T module:korporat alias:corp_legal_chg_doc';

-- 3. corporate_legal_change_decision (T).
CREATE TABLE app.corporate_legal_change_decision (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NOT NULL,
  request_id               uuid        NOT NULL,
  corporate_client_id      uuid        NOT NULL,
  decision                 text        NOT NULL,
  reason_code              text        NULL,
  previous_legal_name      text        NULL,
  previous_nib_last4       text        NULL,
  previous_npwp_last4      text        NULL,
  CONSTRAINT pk_corporate_legal_change_decision PRIMARY KEY (id),
  CONSTRAINT fk_corp_legal_chg_dec_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_legal_chg_dec_request_client
    FOREIGN KEY (request_id, corporate_client_id)
    REFERENCES app.corporate_legal_change_request (id, corporate_client_id),
  -- Keputusan pertama menang (AB-36); juga melayani FK request.
  CONSTRAINT uq_corp_legal_chg_dec_request_id UNIQUE (request_id),
  CONSTRAINT ck_corp_legal_chg_dec_decision CHECK (decision IN ('approved','rejected')),
  CONSTRAINT ck_corp_legal_chg_dec_reason CHECK (
    (decision = 'rejected' AND reason_code IS NOT NULL
       AND num_nonnulls(previous_legal_name, previous_nib_last4, previous_npwp_last4) = 0)
    OR (decision = 'approved' AND reason_code IS NULL)),
  CONSTRAINT ck_corp_legal_chg_dec_reason_code_length CHECK (reason_code IS NULL OR char_length(reason_code) BETWEEN 1 AND 64),
  CONSTRAINT ck_corp_legal_chg_dec_prev_legal_name_length
    CHECK (previous_legal_name IS NULL OR char_length(btrim(previous_legal_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_corp_legal_chg_dec_prev_nib_last4 CHECK (previous_nib_last4 IS NULL OR char_length(previous_nib_last4) BETWEEN 1 AND 4),
  CONSTRAINT ck_corp_legal_chg_dec_prev_npwp_last4 CHECK (previous_npwp_last4 IS NULL OR char_length(previous_npwp_last4) BETWEEN 1 AND 4)
);
-- Riwayat keputusan per perusahaan (Beranda staf, layar HR).
CREATE INDEX ix_corp_legal_chg_dec_corporate_client_id
  ON app.corporate_legal_change_decision (corporate_client_id, created_at);
COMMENT ON TABLE app.corporate_legal_change_decision IS 'class:T module:korporat alias:corp_legal_chg_dec';

-- 4. corporate_super_admin_assignment (T).
CREATE TABLE app.corporate_super_admin_assignment (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NOT NULL,
  corporate_member_id     uuid        NOT NULL,
  account_id              uuid        NOT NULL,
  corporate_client_id     uuid        NOT NULL,
  reason_code             text        NOT NULL,
  evidence_stored_file_id uuid        NOT NULL,
  CONSTRAINT pk_corporate_super_admin_assignment PRIMARY KEY (id),
  CONSTRAINT fk_corp_sa_assign_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_sa_assign_member_account_client
    FOREIGN KEY (corporate_member_id, account_id, corporate_client_id)
    REFERENCES app.corporate_member (id, account_id, corporate_client_id),
  CONSTRAINT fk_corp_sa_assign_evidence_stored_file_id
    FOREIGN KEY (evidence_stored_file_id) REFERENCES app.stored_file (id),
  CONSTRAINT uq_corp_sa_assign_evidence_stored_file_id UNIQUE (evidence_stored_file_id),
  -- Petugas tidak menetapkan dirinya sendiri (lapis DB; pemeriksaan email ternormalisasi ada di aplikasi).
  CONSTRAINT ck_corp_sa_assign_not_self CHECK (created_by <> account_id),
  CONSTRAINT ck_corp_sa_assign_reason_code CHECK (reason_code IN
    ('super_admin_unreachable', 'super_admin_left_company', 'no_active_super_admin'))
);
-- Pelayan FK komposit (kolom terdepan) dan riwayat per perusahaan.
CREATE INDEX ix_corp_sa_assign_corporate_member_id
  ON app.corporate_super_admin_assignment (corporate_member_id);
CREATE INDEX ix_corp_sa_assign_corporate_client_id
  ON app.corporate_super_admin_assignment (corporate_client_id, created_at);
COMMENT ON TABLE app.corporate_super_admin_assignment IS 'class:T module:korporat alias:corp_sa_assign';

-- Hak dan trigger penolak (Transaksi).
REVOKE ALL ON app.corporate_legal_change_request FROM PUBLIC;
REVOKE ALL ON app.corporate_legal_change_document FROM PUBLIC;
REVOKE ALL ON app.corporate_legal_change_decision FROM PUBLIC;
REVOKE ALL ON app.corporate_super_admin_assignment FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_legal_change_request TO rs_app;
GRANT SELECT, INSERT ON app.corporate_legal_change_document TO rs_app;
GRANT SELECT, INSERT ON app.corporate_legal_change_decision TO rs_app;
GRANT SELECT, INSERT ON app.corporate_super_admin_assignment TO rs_app;

CREATE TRIGGER tg_corporate_legal_change_request_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_legal_change_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_legal_change_request_reject_truncate
  BEFORE TRUNCATE ON app.corporate_legal_change_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]
CREATE TRIGGER tg_corporate_legal_change_document_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_legal_change_document
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_legal_change_document_reject_truncate
  BEFORE TRUNCATE ON app.corporate_legal_change_document
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_legal_change_decision_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_legal_change_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_legal_change_decision_reject_truncate
  BEFORE TRUNCATE ON app.corporate_legal_change_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_super_admin_assignment_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_super_admin_assignment
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_super_admin_assignment_reject_truncate
  BEFORE TRUNCATE ON app.corporate_super_admin_assignment
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 5. Riwayat peran: alasan baru 'verifier_assigned' (Verifikator menetapkan Super Admin, Q3).
ALTER TABLE app.corporate_member_role_event DROP CONSTRAINT ck_corp_member_role_event_reason;
ALTER TABLE app.corporate_member_role_event ADD CONSTRAINT ck_corp_member_role_event_reason CHECK (
    (reason IN ('registrant', 'first_invitee', 'invited_as_super_admin') AND previous_role IS NULL AND new_role = 'super_admin')
    OR (reason = 'migration_oldest_active' AND previous_role = 'hr' AND new_role = 'super_admin' AND created_by IS NULL)
    OR (reason IN ('promoted', 'verifier_assigned') AND previous_role = 'hr' AND new_role = 'super_admin' AND created_by IS NOT NULL)
    OR (reason IN ('demoted', 'resigned') AND previous_role = 'super_admin' AND new_role = 'hr' AND created_by IS NOT NULL));
