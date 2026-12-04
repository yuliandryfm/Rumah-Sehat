-- db/migrations/app/20261204300000_corporate_access_recovery.sql
-- A32-T13a (ADR-032 butir 7.3 dan 12; KEPUTUSAN-900–919): pemulihan akses HR korporat lewat tiket. Delapan tabel:
-- corporate_access_recovery_request (T) beserta _status_event (R) dan _state (P), _verification (T), _approval (T),
-- _peer_response (T), _proof_view (T), _cancel_token (O). Ditambah sasaran FK di corporate_member dan
-- corporate_client_document, dan wadah DEK baru `corporate_access_recovery` di data_key.
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant; enkripsi; ADR-003, ADR-004, ADR-008, ADR-013):
-- review DBA + keamanan. Sumber: cadangan/review/a32t13-rancangan.md Revisi 1–3; ADR-032 butir 12; DD §0.2–§0.7;
-- docs/05-physical-schema.md §4.1, §4.5–§4.7, §11.2, §11.3. Keputusan user: Q-01 = A [USER] Telegram 2026-12-04 12:22
-- (KEPUTUSAN-920). Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya jaring pengaman: kode mengisi dari Clock
--   (KEPUTUSAN-131). FK tanpa CASCADE; FK aktor tidak diindeks (§4.1 butir 3-4).
-- - Semua hak ke rs_app (api dan worker berbagi role, KEPUTUSAN-305; penyimpangan dari tabel hak ADR-032 butir 12.2
--   dicatat, KEPUTUSAN-913). T dan R: SELECT, INSERT + trigger penolak (ADR-004); P: tanpa DELETE; O: S, I, U, D.
-- - Aturan dua orang dan tenant ditegakkan FK komposit dan CHECK (ADR-032 butir 12.4-12.5; KEPUTUSAN-906, -912):
--   * created_by_key = coalesce(created_by, UUID nol): kunci FK pencatat permintaan yang tidak pernah NULL, sehingga
--     verifikasi/persetujuan tidak dapat melewati CHECK "bukan pencatat" dengan mengisi NULL (MATCH SIMPLE).
--     UUID nol bukan ID akun (ADR-002 UUIDv7).
--   * persetujuan menunjuk verifikasi (rute, hasil confirmed) dan, untuk J3, pembukaan bukti oleh penyetuju sendiri.
-- - Kolom *_enc: CHECK amplop v1 (§4.1 butir 5, KEPUTUSAN-104), DEK wadah = permintaan (KEPUTUSAN-903).
-- - Status: new, awaiting_verification, verified, approved, executed, rejected, cancelled, expired, closed_abuse.
-- - Nama > 60 byte memakai alias tabel di komentar (§1.2): car_request, car_status_event, car_state,
--   car_verification, car_approval, car_peer_response, car_proof_view, car_cancel_token.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261204300000) THEN
    RAISE EXCEPTION 'migration order: version 20261204300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Perluasan (expand §11.3): wadah DEK satu permintaan pemulihan (DD §0.7, KEPUTUSAN-903). Hanya menambah nilai.
ALTER TABLE app.data_key
  DROP CONSTRAINT ck_data_key_container_type,
  ADD CONSTRAINT ck_data_key_container_type CHECK (container_type IN
    ('consultation_chat','consultation_clinical','lab_result','identity_document','claim',
     'integration_client','partner_bank_account','complaint_ticket','data_subject_request','status_note',
     'corporate_access_recovery'));

-- Sasaran FK komposit keanggotaan (KEPUTUSAN-902): UNIQUE (account_id, corporate_client_id) tidak mungkin karena
-- keanggotaan dapat dihapus lunak lalu disisipkan ulang untuk pasangan yang sama.
ALTER TABLE app.corporate_member
  ADD CONSTRAINT uq_corporate_member_id_account_id_corporate_client_id UNIQUE (id, account_id, corporate_client_id);
-- Sasaran FK komposit dokumen per perusahaan (W2, KEPUTUSAN-912).
ALTER TABLE app.corporate_client_document
  ADD CONSTRAINT uq_corp_client_doc_id_corporate_client_id UNIQUE (id, corporate_client_id);

-- 1. corporate_access_recovery_request (T): satu permintaan pemulihan atas satu akun HR.
CREATE TABLE app.corporate_access_recovery_request (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  created_by_key      uuid        GENERATED ALWAYS AS (coalesce(created_by, '00000000-0000-0000-0000-000000000000'::uuid)) STORED,
  corporate_client_id uuid        NOT NULL,
  hr_account_id       uuid        NOT NULL,
  corporate_member_id uuid        NOT NULL,
  channel             text        NOT NULL,
  reason_code         text        NOT NULL,
  requester_name_enc  bytea       NOT NULL,
  note_enc            bytea       NULL,
  data_key_id         uuid        NOT NULL,
  CONSTRAINT pk_corporate_access_recovery_request PRIMARY KEY (id),
  CONSTRAINT fk_car_request_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_car_request_member_account_client
    FOREIGN KEY (corporate_member_id, hr_account_id, corporate_client_id)
    REFERENCES app.corporate_member (id, account_id, corporate_client_id),
  CONSTRAINT fk_car_request_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_car_request_data_key_id UNIQUE (data_key_id),
  CONSTRAINT uq_car_request_id_hr_account_id UNIQUE (id, hr_account_id),
  CONSTRAINT uq_car_request_id_corporate_client_id UNIQUE (id, corporate_client_id),
  CONSTRAINT uq_car_request_id_created_by_key UNIQUE (id, created_by_key),
  CONSTRAINT ck_car_request_channel CHECK (channel IN ('public_form','staff_phone','staff_email')),
  -- Pengajuan publik tanpa pencatat; pengajuan petugas selalu dengan pencatat.
  CONSTRAINT ck_car_request_channel_created_by CHECK ((channel = 'public_form') = (created_by IS NULL)),
  CONSTRAINT ck_car_request_reason_code CHECK (reason_code IN ('lost_number','changed_number','other')),
  CONSTRAINT ck_car_request_requester_name_enc_format CHECK (requester_name_enc IS NULL
    OR (octet_length(requester_name_enc) >= 29 AND get_byte(requester_name_enc, 0) = 1)),
  CONSTRAINT ck_car_request_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1))
);
-- Kuota per akun (3 per 30 hari) dan riwayat per akun.
CREATE INDEX ix_car_request_hr_account_id_created_at
  ON app.corporate_access_recovery_request (hr_account_id, created_at);
COMMENT ON TABLE app.corporate_access_recovery_request IS 'class:T module:korporat alias:car_request';

REVOKE ALL ON app.corporate_access_recovery_request FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_request TO rs_app;
GRANT SELECT (id, created_at, hr_account_id, data_key_id) ON app.corporate_access_recovery_request TO rs_privacy_worker;

CREATE TRIGGER tg_car_request_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_request_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. corporate_access_recovery_request_status_event (R): STD-R. Catatan dienkripsi DEK wadah permintaan.
CREATE TABLE app.corporate_access_recovery_request_status_event (
  id               uuid        NOT NULL,
  request_id       uuid        NOT NULL,
  version          integer     NOT NULL,
  from_status      text        NULL,
  to_status        text        NOT NULL,
  reason_code      text        NULL,
  note_enc         bytea       NULL,
  note_data_key_id uuid        NULL,
  actor_type       text        NOT NULL,
  actor_account_id uuid        NULL,
  correlation_id   uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_access_recovery_request_status_event PRIMARY KEY (id),
  CONSTRAINT fk_car_status_event_request_id FOREIGN KEY (request_id) REFERENCES app.corporate_access_recovery_request (id),
  CONSTRAINT fk_car_status_event_note_data_key_id_request_id
    FOREIGN KEY (note_data_key_id, request_id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT fk_car_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_car_status_event_request_id_version UNIQUE (request_id, version),
  CONSTRAINT uq_car_status_event_request_id_version_to_status UNIQUE (request_id, version, to_status),
  CONSTRAINT ck_car_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_car_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_car_status_event_version_new CHECK ((version = 1) = (to_status = 'new')),
  CONSTRAINT ck_car_status_event_to_status CHECK (to_status IN
    ('new','awaiting_verification','verified','approved','executed','rejected','cancelled','expired','closed_abuse')),
  CONSTRAINT ck_car_status_event_from_status_value CHECK (from_status IS NULL OR from_status IN
    ('new','awaiting_verification','verified','approved')),
  CONSTRAINT ck_car_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_car_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  CONSTRAINT ck_car_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_car_status_event_actor_type CHECK (actor_type IN ('corporate_admin','rs_admin','anonymous','system')),
  CONSTRAINT ck_car_status_event_actor_account CHECK (
    (actor_type IN ('corporate_admin','rs_admin')) = (actor_account_id IS NOT NULL))
);
COMMENT ON TABLE app.corporate_access_recovery_request_status_event IS 'class:R module:korporat alias:car_status_event';

REVOKE ALL ON app.corporate_access_recovery_request_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_request_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.corporate_access_recovery_request_status_event TO rs_privacy_worker;

CREATE TRIGGER tg_car_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_request_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_status_event_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_request_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. corporate_access_recovery_request_state (P): STD-P + FK komposit ke riwayat (KEPUTUSAN-142).
CREATE TABLE app.corporate_access_recovery_request_state (
  request_id          uuid        NOT NULL,
  status              text        NOT NULL,
  version             integer     NOT NULL,
  hr_account_id       uuid        NOT NULL,
  corporate_client_id uuid        NOT NULL,
  approved_at         timestamptz NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_access_recovery_request_state PRIMARY KEY (request_id),
  CONSTRAINT fk_car_state_request_id_version_status
    FOREIGN KEY (request_id, version, status)
    REFERENCES app.corporate_access_recovery_request_status_event (request_id, version, to_status),
  CONSTRAINT fk_car_state_request_id_hr_account_id
    FOREIGN KEY (request_id, hr_account_id) REFERENCES app.corporate_access_recovery_request (id, hr_account_id),
  CONSTRAINT fk_car_state_request_id_corporate_client_id
    FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_access_recovery_request (id, corporate_client_id),
  CONSTRAINT ck_car_state_status CHECK (status IN
    ('new','awaiting_verification','verified','approved','executed','rejected','cancelled','expired','closed_abuse')),
  CONSTRAINT ck_car_state_version CHECK (version >= 1),
  CONSTRAINT ck_car_state_approved_at CHECK ((approved_at IS NOT NULL) = (status IN ('approved','executed'))
    OR (approved_at IS NOT NULL AND status = 'cancelled'))
);
-- ADR-032 butir 12.3: satu permintaan terbuka per akun HR.
CREATE UNIQUE INDEX uqp_car_state_open_hr_account_id
  ON app.corporate_access_recovery_request_state (hr_account_id)
  WHERE status IN ('new','awaiting_verification','verified','approved');   -- [SRC-33]
-- Antrean staf (cursor nilai) dan batas 3 terbuka per perusahaan.
CREATE INDEX ix_car_state_status_updated_at_request_id
  ON app.corporate_access_recovery_request_state (status, updated_at, request_id);
CREATE INDEX ix_car_state_open_corporate_client_id
  ON app.corporate_access_recovery_request_state (corporate_client_id)
  WHERE status IN ('new','awaiting_verification','verified','approved');
COMMENT ON TABLE app.corporate_access_recovery_request_state IS 'class:P module:korporat alias:car_state';

REVOKE ALL ON app.corporate_access_recovery_request_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_access_recovery_request_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- 4. corporate_access_recovery_peer_response (T): jawaban HR rekan (J1). Syarat saksi ditegakkan aplikasi
-- (KEPUTUSAN-905); di sini: satu jawaban per rekan, bukan pemohon, rekan dari perusahaan yang sama.
CREATE TABLE app.corporate_access_recovery_peer_response (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  request_id           uuid        NOT NULL,
  requester_account_id uuid        NOT NULL,
  hr_account_id        uuid        NOT NULL,
  corporate_member_id  uuid        NOT NULL,
  corporate_client_id  uuid        NOT NULL,
  response             text        NOT NULL,
  CONSTRAINT pk_corporate_access_recovery_peer_response PRIMARY KEY (id),
  CONSTRAINT fk_car_peer_response_request_id_corporate_client_id
    FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_access_recovery_request (id, corporate_client_id),
  CONSTRAINT fk_car_peer_response_request_id_requester
    FOREIGN KEY (request_id, requester_account_id) REFERENCES app.corporate_access_recovery_request (id, hr_account_id),
  CONSTRAINT fk_car_peer_response_member_account_client
    FOREIGN KEY (corporate_member_id, hr_account_id, corporate_client_id)
    REFERENCES app.corporate_member (id, account_id, corporate_client_id),
  CONSTRAINT uq_car_peer_response_request_id_hr_account_id UNIQUE (request_id, hr_account_id),
  CONSTRAINT uq_car_peer_response_id_request_id_response UNIQUE (id, request_id, response),
  CONSTRAINT ck_car_peer_response_response CHECK (response IN ('confirm','reject')),
  CONSTRAINT ck_car_peer_response_not_requester CHECK (hr_account_id <> requester_account_id)
);
COMMENT ON TABLE app.corporate_access_recovery_peer_response IS 'class:T module:korporat alias:car_peer_response';

REVOKE ALL ON app.corporate_access_recovery_peer_response FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_peer_response TO rs_app;

CREATE TRIGGER tg_car_peer_response_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_peer_response
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_peer_response_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_peer_response
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 5. corporate_access_recovery_verification (T): catatan verifikasi Layanan Pelanggan (berhasil atau gagal).
CREATE TABLE app.corporate_access_recovery_verification (
  id                            uuid        NOT NULL,
  created_at                    timestamptz NOT NULL DEFAULT now(),
  request_id                    uuid        NOT NULL,
  corporate_client_id           uuid        NOT NULL,
  requester_account_id          uuid        NOT NULL,
  request_created_by_key        uuid        NOT NULL,
  verified_by                   uuid        NOT NULL,
  route                         text        NOT NULL,
  outcome                       text        NOT NULL,
  peer_response_id              uuid        NULL,
  peer_response                 text        NULL,
  office_phone_called           boolean     NOT NULL,
  requester_confirmed_in_person boolean     NOT NULL,
  contact_name_enc              bytea       NULL,
  note_enc                      bytea       NULL,
  data_key_id                   uuid        NOT NULL,
  CONSTRAINT pk_corporate_access_recovery_verification PRIMARY KEY (id),
  CONSTRAINT fk_car_verification_request_id_corporate_client_id
    FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_access_recovery_request (id, corporate_client_id),
  CONSTRAINT fk_car_verification_request_id_requester
    FOREIGN KEY (request_id, requester_account_id) REFERENCES app.corporate_access_recovery_request (id, hr_account_id),
  CONSTRAINT fk_car_verification_request_id_created_by_key
    FOREIGN KEY (request_id, request_created_by_key) REFERENCES app.corporate_access_recovery_request (id, created_by_key),
  CONSTRAINT fk_car_verification_verified_by FOREIGN KEY (verified_by) REFERENCES app.account (id),
  -- J1 hanya dapat menunjuk KONFIRMASI rekan di permintaan yang sama.
  CONSTRAINT fk_car_verification_peer_response
    FOREIGN KEY (peer_response_id, request_id, peer_response)
    REFERENCES app.corporate_access_recovery_peer_response (id, request_id, response),
  CONSTRAINT fk_car_verification_data_key_id_request_id
    FOREIGN KEY (data_key_id, request_id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_car_verification_id_request_route_outcome UNIQUE (id, request_id, verified_by, route, outcome),
  CONSTRAINT ck_car_verification_route CHECK (route IN ('j1','j3')),
  CONSTRAINT ck_car_verification_outcome CHECK (outcome IN ('confirmed','failed')),
  CONSTRAINT ck_car_verification_j1 CHECK (route <> 'j1' OR (
    peer_response_id IS NOT NULL AND peer_response = 'confirm' AND NOT office_phone_called
    AND NOT requester_confirmed_in_person AND contact_name_enc IS NULL)),
  CONSTRAINT ck_car_verification_j3 CHECK (route <> 'j3' OR (peer_response_id IS NULL AND peer_response IS NULL)),
  -- F4: J3 berhasil = telepon balik ke nomor kantor pada berkas, pemohon sendiri mengonfirmasi, penerima dicatat.
  CONSTRAINT ck_car_verification_j3_confirmed CHECK (route <> 'j3' OR outcome <> 'confirmed'
    OR (office_phone_called AND requester_confirmed_in_person AND contact_name_enc IS NOT NULL)),
  CONSTRAINT ck_car_verification_not_requester CHECK (verified_by <> requester_account_id),
  CONSTRAINT ck_car_verification_not_intake CHECK (verified_by <> request_created_by_key),
  CONSTRAINT ck_car_verification_contact_name_enc_format CHECK (contact_name_enc IS NULL
    OR (octet_length(contact_name_enc) >= 29 AND get_byte(contact_name_enc, 0) = 1)),
  CONSTRAINT ck_car_verification_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1))
);
CREATE INDEX ix_car_verification_request_id ON app.corporate_access_recovery_verification (request_id);
COMMENT ON TABLE app.corporate_access_recovery_verification IS 'class:T module:korporat alias:car_verification';

REVOKE ALL ON app.corporate_access_recovery_verification FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_verification TO rs_app;

CREATE TRIGGER tg_car_verification_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_verification
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_verification_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_verification
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 6. corporate_access_recovery_proof_view (T): Verifikator membuka bukti kewenangan untuk satu permintaan; disisipkan
-- di transaksi yang sama dengan E-05 (W2, KEPUTUSAN-912).
CREATE TABLE app.corporate_access_recovery_proof_view (
  id                           uuid        NOT NULL,
  created_at                   timestamptz NOT NULL DEFAULT now(),
  request_id                   uuid        NOT NULL,
  corporate_client_id          uuid        NOT NULL,
  viewed_by                    uuid        NOT NULL,
  corporate_client_document_id uuid        NOT NULL,
  CONSTRAINT pk_corporate_access_recovery_proof_view PRIMARY KEY (id),
  CONSTRAINT fk_car_proof_view_request_id_corporate_client_id
    FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_access_recovery_request (id, corporate_client_id),
  CONSTRAINT fk_car_proof_view_viewed_by FOREIGN KEY (viewed_by) REFERENCES app.account (id),
  CONSTRAINT fk_car_proof_view_document_client
    FOREIGN KEY (corporate_client_document_id, corporate_client_id)
    REFERENCES app.corporate_client_document (id, corporate_client_id),
  CONSTRAINT uq_car_proof_view_id_request_id_viewed_by UNIQUE (id, request_id, viewed_by)
);
CREATE INDEX ix_car_proof_view_request_id ON app.corporate_access_recovery_proof_view (request_id);
COMMENT ON TABLE app.corporate_access_recovery_proof_view IS 'class:T module:korporat alias:car_proof_view';

REVOKE ALL ON app.corporate_access_recovery_proof_view FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_proof_view TO rs_app;

CREATE TRIGGER tg_car_proof_view_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_proof_view
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_proof_view_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_proof_view
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 7. corporate_access_recovery_approval (T): persetujuan Verifikator (penolakan dan penutupan hanya di riwayat status,
-- KEPUTUSAN-901). Aturan dua orang: penyetuju bukan pemverifikasi, bukan pemohon, bukan pencatat permintaan.
CREATE TABLE app.corporate_access_recovery_approval (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  request_id             uuid        NOT NULL,
  corporate_client_id    uuid        NOT NULL,
  requester_account_id   uuid        NOT NULL,
  request_created_by_key uuid        NOT NULL,
  verification_id        uuid        NOT NULL,
  verified_by            uuid        NOT NULL,
  route                  text        NOT NULL,
  outcome                text        NOT NULL,
  approved_by            uuid        NOT NULL,
  registrant_match       boolean     NOT NULL,
  proof_view_id          uuid        NULL,
  CONSTRAINT pk_corporate_access_recovery_approval PRIMARY KEY (id),
  CONSTRAINT uq_car_approval_request_id UNIQUE (request_id),
  CONSTRAINT fk_car_approval_request_id_corporate_client_id
    FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_access_recovery_request (id, corporate_client_id),
  CONSTRAINT fk_car_approval_request_id_requester
    FOREIGN KEY (request_id, requester_account_id) REFERENCES app.corporate_access_recovery_request (id, hr_account_id),
  CONSTRAINT fk_car_approval_request_id_created_by_key
    FOREIGN KEY (request_id, request_created_by_key) REFERENCES app.corporate_access_recovery_request (id, created_by_key),
  CONSTRAINT fk_car_approval_verification
    FOREIGN KEY (verification_id, request_id, verified_by, route, outcome)
    REFERENCES app.corporate_access_recovery_verification (id, request_id, verified_by, route, outcome),
  CONSTRAINT fk_car_approval_proof_view
    FOREIGN KEY (proof_view_id, request_id, approved_by)
    REFERENCES app.corporate_access_recovery_proof_view (id, request_id, viewed_by),
  CONSTRAINT fk_car_approval_approved_by FOREIGN KEY (approved_by) REFERENCES app.account (id),
  CONSTRAINT ck_car_approval_route CHECK (route IN ('j1','j3')),
  CONSTRAINT ck_car_approval_outcome CHECK (outcome = 'confirmed'),
  CONSTRAINT ck_car_approval_two_person CHECK (approved_by <> verified_by AND approved_by <> requester_account_id
    AND approved_by <> request_created_by_key),
  CONSTRAINT ck_car_approval_j3_proof_view CHECK ((route = 'j3') = (proof_view_id IS NOT NULL)),
  CONSTRAINT ck_car_approval_j3_registrant CHECK (route <> 'j3' OR registrant_match)
);
COMMENT ON TABLE app.corporate_access_recovery_approval IS 'class:T module:korporat alias:car_approval';

REVOKE ALL ON app.corporate_access_recovery_approval FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_access_recovery_approval TO rs_app;

CREATE TRIGGER tg_car_approval_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_access_recovery_approval
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_car_approval_reject_truncate
  BEFORE TRUNCATE ON app.corporate_access_recovery_approval
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 8. corporate_access_recovery_cancel_token (O): hanya hash SHA-256 token "Bukan saya, batalkan" (ADR-032 butir 12.7).
-- Sekali pakai: UPDATE ... SET used_at WHERE token_hash = $1 AND used_at IS NULL AND expires_at > waktu Clock.
CREATE TABLE app.corporate_access_recovery_cancel_token (
  id         uuid        NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  request_id uuid        NOT NULL,
  token_hash bytea       NOT NULL,
  expires_at timestamptz NOT NULL,
  used_at    timestamptz NULL,
  CONSTRAINT pk_corporate_access_recovery_cancel_token PRIMARY KEY (id),
  CONSTRAINT fk_car_cancel_token_request_id FOREIGN KEY (request_id) REFERENCES app.corporate_access_recovery_request (id),
  CONSTRAINT uq_car_cancel_token_token_hash UNIQUE (token_hash),
  CONSTRAINT ck_car_cancel_token_token_hash CHECK (octet_length(token_hash) = 32),
  CONSTRAINT ck_car_cancel_token_expires_at CHECK (expires_at > created_at),
  CONSTRAINT ck_car_cancel_token_used_at CHECK (used_at IS NULL OR used_at >= created_at)
);
CREATE INDEX ix_car_cancel_token_request_id ON app.corporate_access_recovery_cancel_token (request_id);
CREATE INDEX ix_car_cancel_token_expires_at ON app.corporate_access_recovery_cancel_token (expires_at);
COMMENT ON TABLE app.corporate_access_recovery_cancel_token IS 'class:O module:korporat alias:car_cancel_token';

REVOKE ALL ON app.corporate_access_recovery_cancel_token FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.corporate_access_recovery_cancel_token TO rs_app;
