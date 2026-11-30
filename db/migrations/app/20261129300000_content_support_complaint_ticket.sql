-- db/migrations/app/20261129300000_content_support_complaint_ticket.sql
-- US-1103 (bagian backend) dan US-1104 (CR-047): tabel A16 layanan pelanggan (complaint_ticket beserta
-- _status_event dan _state, complaint_ticket_message, complaint_ticket_forward) + hak role.
--
-- Modul kritis T1 untuk bagian isolasi data pasien dan hak role (ADR-008, ADR-012, ADR-013, ADR-021 butir 4):
-- review DBA + keamanan. Sumber: docs/04-data-dictionary.md §0.2-§0.7 (STD-T, STD-R, STD-P, hak §0.6 A) dan A16.1-A16.6;
-- docs/05-physical-schema.md §1.2 (alias), §4.1 butir 5 (CHECK amplop *_enc), §4.5-§4.7 (templat T, R, P), §8
-- (nomor tiket, KEPUTUSAN-107), §11.2, §11.3; PRD US-1103, US-1104, US-1203; KEPUTUSAN-43, -53, -54, -560, -561.
-- Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya sebagai jaring pengaman: kode selalu mengisi
--   waktu dari Clock server (KEPUTUSAN-131, KEPUTUSAN-562), supaya batas 7 hari pembukaan kembali (US-1104 AC3)
--   dapat diuji deterministik. FK tanpa CASCADE; FK aktor tidak diindeks; index FK hanya yang ada di DD.
-- - Hak hanya ke role grup (§4.1 butir 7); TRUNCATE tidak diberikan. Transaksi dan Riwayat hanya SELECT, INSERT
--   dengan trigger penolak (ADR-004); Proyeksi SELECT, INSERT, UPDATE tanpa DELETE (ADR-008).
-- - Tabel A16.5 complaint_ticket_attachment (lampiran foto, US-1103 AC1 opsional) BELUM dibuat: alur unggah foto
--   tiket (bucket claim_evidence) menjadi AC bertahap (KEPUTUSAN-564). Ditambahkan migrasi tersendiri (expand, §11.3).
-- - complaint_ticket.patient_order_id (FK->patient_order) BELUM dibuat: tabel pesanan belum ada di Fase 1
--   (preseden actor_partner_id di migrasi F1-T18). Ditambahkan (NULL) oleh migrasi yang membuat patient_order.
-- - complaint_ticket_forward.partner_id adalah uuid tanpa FK ke partner untuk sementara: tabel partner (A5) belum
--   ada di cabang ini. FK ditambahkan (NOT VALID lalu VALIDATE, §11.3) oleh migrasi yang membuat partner (TD-94).
-- - complaint_ticket_message.visible_to_partner: pesan pasien TIDAK PERNAH terlihat rekanan (CHECK), karena dapat
--   memuat data kesehatan (KEPUTUSAN-53). Rekanan hanya melihat pesan yang ditulis Layanan Pelanggan untuk
--   rekanan atau catatan tanggapan rekanan.
-- - Kolom *_enc: CHECK amplop v1 (§4.1 butir 5, KEPUTUSAN-104); diperiksa generik oleh T-20 (db/test/lib.sql).
-- - Pekerja privasi: Transaksi = SELECT kolom ID, created_at, FK subjek, data_key_id; Riwayat = SELECT id,
--   note_data_key_id (DD §0.6 A). Penghapusan data pasien lewat crypto-shredding wadah complaint_ticket (KEPUTUSAN-43).
-- - Nama > 60 byte memakai alias tabel di komentar (§1.2): ct_status_event, ct_state, ct_message, ct_forward.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261129300000) THEN
    RAISE EXCEPTION 'migration order: version 20261129300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A16.1 complaint_ticket (T): satu tiket keluhan milik satu pasien. Tanpa teks bebas dan tanpa data pribadi
-- selain FK subjek: teks ada di complaint_ticket_message.body_enc.
CREATE TABLE app.complaint_ticket (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  ticket_number text        NOT NULL,
  patient_id    uuid        NOT NULL,
  category      text        NOT NULL,
  data_key_id   uuid        NOT NULL,
  CONSTRAINT pk_complaint_ticket PRIMARY KEY (id),
  CONSTRAINT fk_complaint_ticket_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_complaint_ticket_patient_id FOREIGN KEY (patient_id) REFERENCES app.patient (id),
  -- Wadah DEK = tiket ini sendiri (DD §0.2, A16.1): DEK tiket lain atau wadah lain ditolak database.
  CONSTRAINT fk_complaint_ticket_data_key_id_id
    FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_complaint_ticket_ticket_number UNIQUE (ticket_number),
  CONSTRAINT uq_complaint_ticket_data_key_id UNIQUE (data_key_id),
  -- Format nomor KEPUTUSAN-107 (alfabet 32 karakter tanpa I, L, O, U).
  CONSTRAINT ck_complaint_ticket_ticket_number
    CHECK (ticket_number ~ '^TK-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  CONSTRAINT ck_complaint_ticket_category CHECK (category IN ('service','payment','account','other'))   -- US-1103 AC1
);
CREATE INDEX ix_complaint_ticket_patient_id_created_at ON app.complaint_ticket (patient_id, created_at DESC);
COMMENT ON TABLE app.complaint_ticket IS 'class:T module:konten';

REVOKE ALL ON app.complaint_ticket FROM PUBLIC;
GRANT SELECT, INSERT ON app.complaint_ticket TO rs_app;
GRANT SELECT (id, created_at, patient_id, data_key_id) ON app.complaint_ticket TO rs_privacy_worker;

CREATE TRIGGER tg_complaint_ticket_reject_ud
  BEFORE UPDATE OR DELETE ON app.complaint_ticket
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_complaint_ticket_reject_truncate
  BEFORE TRUNCATE ON app.complaint_ticket
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- A16.2 complaint_ticket_status_event (R): STD-R tanpa actor_partner_id (tabel partner belum ada). Pembukaan
-- kembali dalam 7 hari = closed -> in_progress (KEPUTUSAN-54).
CREATE TABLE app.complaint_ticket_status_event (
  id                  uuid        NOT NULL,
  complaint_ticket_id uuid        NOT NULL,
  version             integer     NOT NULL,
  from_status         text        NULL,
  to_status           text        NOT NULL,
  reason_code         text        NULL,
  note_enc            bytea       NULL,
  note_data_key_id    uuid        NULL,
  actor_type          text        NOT NULL,
  actor_account_id    uuid        NULL,
  correlation_id      uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_complaint_ticket_status_event PRIMARY KEY (id),
  CONSTRAINT fk_ct_status_event_complaint_ticket_id
    FOREIGN KEY (complaint_ticket_id) REFERENCES app.complaint_ticket (id),
  CONSTRAINT fk_ct_status_event_note_data_key_id FOREIGN KEY (note_data_key_id) REFERENCES app.data_key (id),
  CONSTRAINT fk_ct_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_ct_status_event_complaint_ticket_id_version
    UNIQUE (complaint_ticket_id, version),                                    -- AB-36
  CONSTRAINT uq_ct_status_event_complaint_ticket_id_version_to_status
    UNIQUE (complaint_ticket_id, version, to_status),                         -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_ct_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_ct_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  -- Setiap tiket dimulai dari Baru dan tidak pernah kembali ke Baru (KEPUTUSAN-561): versi 1 = new, selain itu bukan new.
  CONSTRAINT ck_ct_status_event_version_new CHECK ((version = 1) = (to_status = 'new')),
  CONSTRAINT ck_ct_status_event_to_status CHECK (to_status IN ('new','in_progress','awaiting_patient','closed')),
  CONSTRAINT ck_ct_status_event_from_status_value CHECK (from_status IS NULL
    OR from_status IN ('new','in_progress','awaiting_patient','closed')),
  CONSTRAINT ck_ct_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  CONSTRAINT ck_ct_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_ct_status_event_actor_type CHECK (actor_type IN
    ('patient','health_worker','rs_admin','partner_admin','partner_system','payment_gateway','courier','system'))
);
COMMENT ON TABLE app.complaint_ticket_status_event IS 'class:R module:konten alias:ct_status_event';

REVOKE ALL ON app.complaint_ticket_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.complaint_ticket_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.complaint_ticket_status_event TO rs_privacy_worker;

CREATE TRIGGER tg_ct_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.complaint_ticket_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_ct_status_event_reject_truncate
  BEFORE TRUNCATE ON app.complaint_ticket_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- A16.3 complaint_ticket_state (P): STD-P + FK komposit ke riwayat (KEPUTUSAN-142). updated_at diisi kode dari
-- Clock saat transisi; untuk status closed, updated_at = waktu penutupan (dasar jendela 7 hari, US-1104 AC3).
CREATE TABLE app.complaint_ticket_state (
  complaint_ticket_id uuid        NOT NULL,
  status              text        NOT NULL,
  version             integer     NOT NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_complaint_ticket_state PRIMARY KEY (complaint_ticket_id),
  CONSTRAINT fk_ct_state_complaint_ticket_id FOREIGN KEY (complaint_ticket_id) REFERENCES app.complaint_ticket (id),
  CONSTRAINT fk_ct_state_complaint_ticket_id_version_status
    FOREIGN KEY (complaint_ticket_id, version, status)
    REFERENCES app.complaint_ticket_status_event (complaint_ticket_id, version, to_status),
  CONSTRAINT ck_ct_state_status CHECK (status IN ('new','in_progress','awaiting_patient','closed')),
  CONSTRAINT ck_ct_state_version CHECK (version >= 1)
);
-- Antrean Layanan Pelanggan (US-1104 AC1), urutan (updated_at, complaint_ticket_id) dengan cursor nilai:
-- filter satu status memakai index pertama; antrean bawaan (semua yang belum Selesai) memakai index parsial.
CREATE INDEX ix_ct_state_status_updated_at_id ON app.complaint_ticket_state (status, updated_at, complaint_ticket_id);
CREATE INDEX ix_ct_state_open_updated_at_id ON app.complaint_ticket_state (updated_at, complaint_ticket_id)
  WHERE status <> 'closed';
COMMENT ON TABLE app.complaint_ticket_state IS 'class:P module:konten alias:ct_state';

REVOKE ALL ON app.complaint_ticket_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.complaint_ticket_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- A16.4 complaint_ticket_message (T): pesan pasien, balasan Layanan Pelanggan, dan tanggapan rekanan yang
-- dicatat Layanan Pelanggan. body_enc dienkripsi dengan DEK wadah tiket, AAD = ID baris pesan.
CREATE TABLE app.complaint_ticket_message (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  complaint_ticket_id uuid        NOT NULL,
  author_type         text        NOT NULL,
  author_account_id   uuid        NOT NULL,
  body_enc            bytea       NOT NULL,
  visible_to_partner  boolean     NOT NULL,
  data_key_id         uuid        NOT NULL,
  CONSTRAINT pk_complaint_ticket_message PRIMARY KEY (id),
  CONSTRAINT fk_ct_message_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_ct_message_complaint_ticket_id FOREIGN KEY (complaint_ticket_id) REFERENCES app.complaint_ticket (id),
  CONSTRAINT fk_ct_message_author_account_id FOREIGN KEY (author_account_id) REFERENCES app.account (id),
  CONSTRAINT fk_ct_message_data_key_id_complaint_ticket_id
    FOREIGN KEY (data_key_id, complaint_ticket_id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT ck_ct_message_author_type CHECK (author_type IN ('patient','rs_admin','partner_response_record')),
  -- KEPUTUSAN-53: pesan pasien (dapat memuat data kesehatan) tidak pernah dapat ditandai untuk rekanan.
  CONSTRAINT ck_ct_message_patient_not_partner_visible CHECK (author_type <> 'patient' OR NOT visible_to_partner),
  -- Bentuk aman TD-07 yang dikenali T-20 (kolom NOT NULL tetap memakai `IS NULL OR`; NOT NULL menolak NULL).
  CONSTRAINT ck_ct_message_body_enc_format CHECK (body_enc IS NULL
    OR (octet_length(body_enc) >= 29 AND get_byte(body_enc, 0) = 1))
);
CREATE INDEX ix_ct_message_complaint_ticket_id_created_at
  ON app.complaint_ticket_message (complaint_ticket_id, created_at);
COMMENT ON TABLE app.complaint_ticket_message IS 'class:T module:konten alias:ct_message';

REVOKE ALL ON app.complaint_ticket_message FROM PUBLIC;
GRANT SELECT, INSERT ON app.complaint_ticket_message TO rs_app;
GRANT SELECT (id, created_at, complaint_ticket_id, data_key_id) ON app.complaint_ticket_message TO rs_privacy_worker;

CREATE TRIGGER tg_ct_message_reject_ud
  BEFORE UPDATE OR DELETE ON app.complaint_ticket_message
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_ct_message_reject_truncate
  BEFORE TRUNCATE ON app.complaint_ticket_message
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- A16.6 complaint_ticket_forward (T): penanda penerusan tiket ke rekanan (US-1104 AC2). Rekanan melihat tiket di
-- portal (US-1203) hanya bila ada baris ini; portalnya di luar cakupan (KEPUTUSAN-532). created_by = Layanan Pelanggan.
CREATE TABLE app.complaint_ticket_forward (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  complaint_ticket_id uuid        NOT NULL,
  partner_id          uuid        NOT NULL,
  CONSTRAINT pk_complaint_ticket_forward PRIMARY KEY (id),
  CONSTRAINT fk_ct_forward_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_ct_forward_complaint_ticket_id FOREIGN KEY (complaint_ticket_id) REFERENCES app.complaint_ticket (id),
  CONSTRAINT uq_ct_forward_complaint_ticket_id_partner_id UNIQUE (complaint_ticket_id, partner_id)
);
CREATE INDEX ix_ct_forward_partner_id_created_at ON app.complaint_ticket_forward (partner_id, created_at);
COMMENT ON TABLE app.complaint_ticket_forward IS 'class:T module:konten alias:ct_forward';

REVOKE ALL ON app.complaint_ticket_forward FROM PUBLIC;
GRANT SELECT, INSERT ON app.complaint_ticket_forward TO rs_app;

CREATE TRIGGER tg_ct_forward_reject_ud
  BEFORE UPDATE OR DELETE ON app.complaint_ticket_forward
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_ct_forward_reject_truncate
  BEFORE TRUNCATE ON app.complaint_ticket_forward
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
