-- db/migrations/app/20261211100000_privacy_data_subject_request.sql
-- US-1602 bagian backend (CR-047 §8.2 prasyarat maju): tabel A17.1-A17.3 permintaan hak subjek data
-- (data_subject_request beserta _status_event dan _state) + hak role.
--
-- Modul kritis T1 (persetujuan dan hak subjek data EP-16; isolasi data pasien dan hak role ADR-008, ADR-012, ADR-013):
-- review DBA + keamanan. Sumber: docs/04-data-dictionary.md §0.2-§0.7 (STD-T, STD-R, STD-P, hak §0.6 A) dan
-- A17.1-A17.3; docs/05-physical-schema.md §1.2 (alias), §4.1 butir 5 (CHECK amplop *_enc), §4.5-§4.7 (templat T, R, P),
-- §8 (nomor DS-YYMMDD-XXXXXX, KEPUTUSAN-107), §11.2, §11.3; PRD US-1602, US-1603 AC1/AC4. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya jaring pengaman: kode selalu mengisi waktu dari Clock
--   server (KEPUTUSAN-131), termasuk due_at = created_at + 3 x 24 jam (US-1603 AC1, AC4) yang dijaga CHECK di bawah.
--   FK tanpa CASCADE; FK aktor tidak diindeks.
-- - Hak hanya ke role grup (§4.1 butir 7); TRUNCATE tidak diberikan. Transaksi dan Riwayat hanya SELECT, INSERT dengan
--   trigger penolak (ADR-004); Proyeksi SELECT, INSERT, UPDATE tanpa DELETE (ADR-008).
-- - detail_enc (PII, Enc; KEPUTUSAN-43): keterangan bebas pemohon, dienkripsi DEK wadah data_subject_request (wadah =
--   permintaan ini sendiri, FK komposit). CHECK amplop v1 (§4.1 butir 5), diperiksa generik oleh T-20.
-- - Pekerja privasi: Transaksi = SELECT kolom ID, created_at, FK subjek (patient_id, care_recipient_id), data_key_id;
--   Riwayat = SELECT id, note_data_key_id (DD §0.6 A).
-- - Index ix(due_at) dari DD A17.1 (tanda mendesak 12 jam, US-1603 AC2). Index (patient_id, created_at DESC) tambahan
--   untuk daftar permintaan milik pasien (US-1602 AC2) dengan urutan terbaru lebih dulu (pola A16.1).
-- - Tabel A17.4 data_subject_request_response dan A17.5 data_export_package BELUM dibuat: milik US-1603/US-1604
--   (expand, §11.3).
-- - Nama > 60 byte memakai alias tabel di komentar (§1.2): dsr_status_event, dsr_state.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261211100000) THEN
    RAISE EXCEPTION 'migration order: version 20261211100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A17.1 data_subject_request (T): satu permintaan hak subjek data milik satu pasien (pemohon) atas satu penerima
-- layanan miliknya (subjek: diri sendiri atau anggota keluarga, US-1602 AC1).
CREATE TABLE app.data_subject_request (
  id                 uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  created_by         uuid        NULL,
  request_number     text        NOT NULL,
  patient_id         uuid        NOT NULL,
  care_recipient_id  uuid        NOT NULL,
  request_type       text        NOT NULL,
  detail_enc         bytea       NULL,
  data_key_id        uuid        NOT NULL,
  reauthenticated_at timestamptz NOT NULL,
  due_at             timestamptz NOT NULL,
  CONSTRAINT pk_data_subject_request PRIMARY KEY (id),
  CONSTRAINT fk_data_subject_request_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_data_subject_request_patient_id FOREIGN KEY (patient_id) REFERENCES app.patient (id),
  CONSTRAINT fk_data_subject_request_care_recipient_id
    FOREIGN KEY (care_recipient_id) REFERENCES app.care_recipient (id),
  -- Wadah DEK = permintaan ini sendiri (DD §0.2, A17.1): DEK permintaan lain atau wadah lain ditolak database.
  CONSTRAINT fk_data_subject_request_data_key_id_id
    FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_data_subject_request_request_number UNIQUE (request_number),
  CONSTRAINT uq_data_subject_request_data_key_id UNIQUE (data_key_id),
  -- Format nomor KEPUTUSAN-107 (alfabet 32 karakter tanpa I, L, O, U).
  CONSTRAINT ck_data_subject_request_request_number
    CHECK (request_number ~ '^DS-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  CONSTRAINT ck_data_subject_request_request_type CHECK (request_type IN
    ('information','access_copy','rectification','erasure','restriction','objection','portability')),  -- US-1602 AC1
  CONSTRAINT ck_data_subject_request_detail_enc_format CHECK (detail_enc IS NULL
    OR (octet_length(detail_enc) >= 29 AND get_byte(detail_enc, 0) = 1)),
  -- Batas 3 x 24 jam sejak permintaan (US-1603 AC1, AC4).
  CONSTRAINT ck_data_subject_request_due_at CHECK (due_at = created_at + interval '72 hours'),
  -- Autentikasi ulang tidak sesudah pengajuan (toleransi jam 60 detik, KEPUTUSAN-910) dan tidak lebih tua dari jendela
  -- 5 menit (ADR-011 butir 9; US-1602 AC1).
  CONSTRAINT ck_data_subject_request_reauthenticated_at CHECK (
    reauthenticated_at <= created_at + interval '60 seconds'
    AND reauthenticated_at >= created_at - interval '5 minutes')
);
CREATE INDEX ix_data_subject_request_due_at ON app.data_subject_request (due_at);
CREATE INDEX ix_data_subject_request_patient_id_created_at
  ON app.data_subject_request (patient_id, created_at DESC);
COMMENT ON TABLE app.data_subject_request IS 'class:T module:privasi';

REVOKE ALL ON app.data_subject_request FROM PUBLIC;
GRANT SELECT, INSERT ON app.data_subject_request TO rs_app;
GRANT SELECT (id, created_at, patient_id, care_recipient_id, data_key_id) ON app.data_subject_request
  TO rs_privacy_worker;

CREATE TRIGGER tg_data_subject_request_reject_ud
  BEFORE UPDATE OR DELETE ON app.data_subject_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_data_subject_request_reject_truncate
  BEFORE TRUNCATE ON app.data_subject_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- A17.2 data_subject_request_status_event (R): STD-R. Setiap permintaan lahir "Diterima" (US-1602 AC1); penolakan
-- wajib berkode alasan (DD A17.2).
CREATE TABLE app.data_subject_request_status_event (
  id                      uuid        NOT NULL,
  data_subject_request_id uuid        NOT NULL,
  version                 integer     NOT NULL,
  from_status             text        NULL,
  to_status               text        NOT NULL,
  reason_code             text        NULL,
  note_enc                bytea       NULL,
  note_data_key_id        uuid        NULL,
  actor_type              text        NOT NULL,
  actor_account_id        uuid        NULL,
  actor_partner_id        uuid        NULL,
  correlation_id          uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_data_subject_request_status_event PRIMARY KEY (id),
  CONSTRAINT fk_dsr_status_event_data_subject_request_id
    FOREIGN KEY (data_subject_request_id) REFERENCES app.data_subject_request (id),
  CONSTRAINT fk_dsr_status_event_note_data_key_id FOREIGN KEY (note_data_key_id) REFERENCES app.data_key (id),
  CONSTRAINT fk_dsr_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT fk_dsr_status_event_actor_partner_id FOREIGN KEY (actor_partner_id) REFERENCES app.partner (id),
  CONSTRAINT uq_dsr_status_event_data_subject_request_id_version
    UNIQUE (data_subject_request_id, version),                                -- AB-36
  CONSTRAINT uq_dsr_status_event_dsr_id_version_to_status
    UNIQUE (data_subject_request_id, version, to_status),                     -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_dsr_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_dsr_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  -- Setiap permintaan dimulai dari Diterima dan tidak pernah kembali ke Diterima.
  CONSTRAINT ck_dsr_status_event_version_received CHECK ((version = 1) = (to_status = 'received')),
  CONSTRAINT ck_dsr_status_event_to_status CHECK (to_status IN ('received','in_progress','completed','rejected')),
  CONSTRAINT ck_dsr_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('received','in_progress','completed','rejected')),
  CONSTRAINT ck_dsr_status_event_rejected_reason CHECK (to_status <> 'rejected' OR reason_code IS NOT NULL),
  CONSTRAINT ck_dsr_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_dsr_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  CONSTRAINT ck_dsr_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_dsr_status_event_actor_type CHECK (actor_type IN
    ('patient','health_worker','rs_admin','partner_admin','partner_system','payment_gateway','courier','system'))
);
COMMENT ON TABLE app.data_subject_request_status_event IS 'class:R module:privasi alias:dsr_status_event';

REVOKE ALL ON app.data_subject_request_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.data_subject_request_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.data_subject_request_status_event TO rs_privacy_worker;

CREATE TRIGGER tg_dsr_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.data_subject_request_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_dsr_status_event_reject_truncate
  BEFORE TRUNCATE ON app.data_subject_request_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- A17.3 data_subject_request_state (P): STD-P + FK komposit ke riwayat (KEPUTUSAN-142).
CREATE TABLE app.data_subject_request_state (
  data_subject_request_id uuid        NOT NULL,
  status                  text        NOT NULL,
  version                 integer     NOT NULL,
  updated_at              timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_data_subject_request_state PRIMARY KEY (data_subject_request_id),
  CONSTRAINT fk_dsr_state_data_subject_request_id
    FOREIGN KEY (data_subject_request_id) REFERENCES app.data_subject_request (id),
  CONSTRAINT fk_dsr_state_dsr_id_version_status
    FOREIGN KEY (data_subject_request_id, version, status)
    REFERENCES app.data_subject_request_status_event (data_subject_request_id, version, to_status),
  CONSTRAINT ck_dsr_state_status CHECK (status IN ('received','in_progress','completed','rejected')),
  CONSTRAINT ck_dsr_state_version CHECK (version >= 1)
);
COMMENT ON TABLE app.data_subject_request_state IS 'class:P module:privasi alias:dsr_state';

REVOKE ALL ON app.data_subject_request_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.data_subject_request_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]
