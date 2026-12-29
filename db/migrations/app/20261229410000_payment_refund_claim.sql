-- db/migrations/app/20261229410000_payment_refund_claim.sql
-- US-807 bagian 1 (klaim refund oleh pasien, AC1 pengajuan dan AC2 satu klaim per pesanan): tabel A14.6-A14.8
-- (claim, claim_status_event, claim_state; modul Pembayaran, kode 08) dan A6.5 workday_calendar (modul Platform),
-- dasar batas keputusan PB-05 hari kerja (UP-37, KEPUTUSAN-58).
--
-- Modul kritis T1 (klaim dan refund ADR-015; enkripsi ADR-013; file migrasi dan hak role ADR-008): review DBA +
-- keamanan. Sumber: docs/04-data-dictionary.md §0.2-§0.7 (STD-M, STD-T, STD-R, STD-P, hak §0.6 A), A6.5, A14.6-A14.8;
-- docs/05-physical-schema.md §4.1 butir 5 (CHECK amplop *_enc), §4.5-§4.7 (templat T, R, P), §11.2, §11.3; PRD US-807,
-- §3.5 (RF-06, RF-07, RF-10, RF-16, RF-17), §3.7 (PB-04, PB-05, PB-15), AB-33, AB-36; KEPUTUSAN-50, KEPUTUSAN-58.
-- Maju saja (ADR-019); koreksi lewat berkas baru (§11.1).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at DEFAULT now() hanya jaring pengaman: kode mengisi waktu dari Clock server
--   (KEPUTUSAN-131), supaya batas pengajuan PB-15 dapat diuji deterministik. FK tanpa CASCADE.
-- - claim (T): satu klaim per pesanan, UQ (patient_order_id) (KEPUTUSAN-50, US-807 AC2 KU-05, AB-36): klaim yang ditolak
--   tidak dapat diajukan ulang. Deskripsi (alasan) pasien terenkripsi DEK wadah `claim` satu per klaim (ADR-013 §3), AAD
--   = ID klaim; FK komposit (data_key_id, id) -> data_key (id, container_id).
-- - decision_due_at (DD A14.6): batas keputusan PB-05 dihitung SEKALI saat pengajuan dari nilai PB-05 yang berlaku dan
--   kalender hari kerja (workday_calendar), lalu disimpan (KEPUTUSAN-3972). Kalender yang diubah kemudian tidak
--   menggeser batas klaim yang sudah diajukan. PB-05 atau kalender belum tersedia = pengajuan ditolak 9003 tanpa efek.
--   ix_claim_decision_due_at melayani job eskalasi AB-33 (US-807 AC5).
-- - patient_id (DD A14.6, KEPUTUSAN-3973): kolom patient_id (FK patient, pola complaint_ticket A16.1) supaya modul
--   Pembayaran memeriksa kepemilikan dan menampilkan daftar klaim pasien tanpa membaca tabel pesanan milik modul
--   Pemesanan. Kesamaan dengan patient_order.patient_id dijaga aplikasi (pesanan dibaca dengan patient_id pemanggil di
--   transaksi yang sama); FK komposit menunggu UQ (id, patient_id) di patient_order (TD-1042).
-- - claim_case: hanya kasus klaim (rf_06, rf_07, rf_10, rf_16, rf_17). Aplikasi saat ini menerima rf_07 untuk pendaftaran
--   klinik/lab; kasus lain menunggu modulnya (home visit, produk). claim_subtype hanya untuk produk (US-705 AC2).
-- - claim_status_event (R): STD-R tanpa actor_partner_id (rekanan tidak memutuskan klaim). Versi 1 selalu `submitted`
--   oleh pasien; `submitted -> approved | rejected` oleh Layanan Pelanggan atau Super Admin (rs_admin); keduanya akhir.
--   Penolakan wajib kode alasan dan catatan terenkripsi (US-807 AC4; catatan memakai DEK wadah klaim yang sama).
-- - claim_state (P): STD-P + FK komposit ke riwayat (KEPUTUSAN-142). Tanpa DELETE.
-- - claim_evidence (A14.9, foto bukti) dan claim_escalation (A14.10) BELUM dibuat: menyusul bersama alur unggah foto dan
--   job eskalasi PB-05. Kolom refund.claim_id menyusul bersama keputusan klaim (US-807 AC3).
-- - workday_calendar (M, A6.5): satu baris eksplisit per tanggal, tanpa asumsi hari kerja mingguan (KEPUTUSAN-58).
--   Hak M standar (rs_app S, I, U; rs_privacy_worker S); layar Super Admin menyusul. Kalender kosong = batas keputusan
--   tidak dapat dihitung: pengajuan klaim ditolak 9003 (tanpa menebak).
-- - Pekerja privasi: claim SELECT kolom ID, created_at, FK, data_key_id; claim_status_event SELECT id, note_data_key_id
--   (DD §0.6 A). Penghapusan data lewat crypto-shredding wadah `claim` (DD §0.7 baris claim).
-- - Kunci (§11.3): CREATE TABLE baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada patient_order, data_key, account.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229410000) THEN
    RAISE EXCEPTION 'migration order: version 20261229410000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A6.5 workday_calendar (M).
CREATE TABLE app.workday_calendar (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  calendar_date date        NOT NULL,
  is_workday    boolean     NOT NULL,
  description   text        NULL,
  CONSTRAINT pk_workday_calendar PRIMARY KEY (id),
  CONSTRAINT fk_workday_calendar_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_workday_calendar_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_workday_calendar_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_workday_calendar_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_workday_calendar_description CHECK (description IS NULL OR char_length(description) BETWEEN 1 AND 200)
);
-- Satu baris aktif per tanggal (DD A6.5); juga melayani pembacaan rentang tanggal.
CREATE UNIQUE INDEX uqp_workday_calendar_calendar_date ON app.workday_calendar (calendar_date) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.workday_calendar IS 'class:M module:platform';

REVOKE ALL ON app.workday_calendar FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.workday_calendar TO rs_app;
GRANT SELECT ON app.workday_calendar TO rs_privacy_worker;

-- 2. A14.6 claim (T).
CREATE TABLE app.claim (
  id               uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  created_by       uuid        NULL,
  patient_id       uuid        NOT NULL,
  patient_order_id uuid        NOT NULL,
  claim_case       text        NOT NULL,
  claim_subtype    text        NULL,
  description_enc  bytea       NOT NULL,
  data_key_id      uuid        NOT NULL,
  decision_due_at  timestamptz NOT NULL,
  CONSTRAINT pk_claim PRIMARY KEY (id),
  CONSTRAINT fk_claim_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_claim_patient_id FOREIGN KEY (patient_id) REFERENCES app.patient (id),
  CONSTRAINT fk_claim_patient_order_id FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  -- Wadah DEK = klaim ini sendiri (DD §0.2, A14.6): DEK klaim lain atau wadah lain ditolak database.
  CONSTRAINT fk_claim_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  -- Satu klaim per pesanan (KEPUTUSAN-50, US-807 AC2, AB-36); juga pelayan FK patient_order_id.
  CONSTRAINT uq_claim_patient_order_id UNIQUE (patient_order_id),
  CONSTRAINT uq_claim_data_key_id UNIQUE (data_key_id),
  CONSTRAINT ck_claim_claim_case CHECK (claim_case IN ('rf_06','rf_07','rf_10','rf_16','rf_17')),
  CONSTRAINT ck_claim_claim_subtype CHECK (claim_subtype IS NULL
    OR claim_subtype IN ('damaged','not_as_described','missing_items','not_received')),
  -- Subjenis hanya untuk klaim produk (RF-10, RF-16; US-705 AC2).
  CONSTRAINT ck_claim_claim_subtype_case CHECK (claim_subtype IS NULL OR claim_case IN ('rf_10','rf_16')),
  -- Pengaju selalu akun pasien (STD-T created_by = pasien, DD A14.6).
  CONSTRAINT ck_claim_created_by CHECK (created_by IS NOT NULL),
  CONSTRAINT ck_claim_description_enc_format CHECK (description_enc IS NULL
    OR (octet_length(description_enc) >= 29 AND get_byte(description_enc, 0) = 1)),
  -- Batas keputusan selalu setelah pengajuan (PB-05 minimal satu hari kerja).
  CONSTRAINT ck_claim_decision_due_at CHECK (decision_due_at > created_at)
);
-- Daftar klaim milik pasien (US-807, terbaru dulu, cursor (created_at, id)); juga melayani FK patient_id.
CREATE INDEX ix_claim_patient_id_created_at_id ON app.claim (patient_id, created_at DESC, id DESC);
-- Job eskalasi klaim melewati batas keputusan PB-05 (AB-33, US-807 AC5).
CREATE INDEX ix_claim_decision_due_at ON app.claim (decision_due_at);
COMMENT ON TABLE app.claim IS 'class:T module:pembayaran';

REVOKE ALL ON app.claim FROM PUBLIC;
GRANT SELECT, INSERT ON app.claim TO rs_app;
GRANT SELECT (id, created_at, patient_id, patient_order_id, data_key_id) ON app.claim TO rs_privacy_worker;

CREATE TRIGGER tg_claim_reject_ud
  BEFORE UPDATE OR DELETE ON app.claim
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_claim_reject_truncate
  BEFORE TRUNCATE ON app.claim
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. A14.7 claim_status_event (R).
CREATE TABLE app.claim_status_event (
  id               uuid        NOT NULL,
  claim_id         uuid        NOT NULL,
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
  CONSTRAINT pk_claim_status_event PRIMARY KEY (id),
  CONSTRAINT fk_claim_status_event_claim_id FOREIGN KEY (claim_id) REFERENCES app.claim (id),
  -- Catatan penolakan memakai DEK wadah klaim yang sama (DD A14.7).
  CONSTRAINT fk_claim_status_event_note_data_key_id_claim_id
    FOREIGN KEY (note_data_key_id, claim_id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT fk_claim_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_claim_status_event_claim_id_version UNIQUE (claim_id, version),                  -- AB-36
  CONSTRAINT uq_claim_status_event_claim_id_version_to_status UNIQUE (claim_id, version, to_status), -- sasaran FK proyeksi
  CONSTRAINT ck_claim_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_claim_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_claim_status_event_to_status CHECK (to_status IN ('submitted','approved','rejected')),
  CONSTRAINT ck_claim_status_event_from_status_value CHECK (from_status IS NULL OR from_status = 'submitted'),
  -- Versi 1 = Diajukan oleh pasien; keputusan (versi 2) hanya dari Diajukan oleh admin Ruang Sehat; tidak ada versi 3.
  CONSTRAINT ck_claim_status_event_shape CHECK (
    (version = 1 AND to_status = 'submitted' AND actor_type = 'patient' AND actor_account_id IS NOT NULL)
    OR (version = 2 AND to_status IN ('approved','rejected') AND actor_type = 'rs_admin' AND actor_account_id IS NOT NULL)),
  CONSTRAINT ck_claim_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  -- Penolakan wajib alasan (US-807 AC4).
  CONSTRAINT ck_claim_status_event_rejected_reason CHECK (to_status <> 'rejected'
    OR (reason_code IS NOT NULL AND note_enc IS NOT NULL)),
  CONSTRAINT ck_claim_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_claim_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_claim_status_event_actor_type CHECK (actor_type IN ('patient','rs_admin'))
);
COMMENT ON TABLE app.claim_status_event IS 'class:R module:pembayaran';

REVOKE ALL ON app.claim_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.claim_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.claim_status_event TO rs_privacy_worker;

CREATE TRIGGER tg_claim_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.claim_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_claim_status_event_reject_truncate
  BEFORE TRUNCATE ON app.claim_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 4. A14.8 claim_state (P).
CREATE TABLE app.claim_state (
  claim_id   uuid        NOT NULL,
  status     text        NOT NULL,
  version    integer     NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_claim_state PRIMARY KEY (claim_id),
  CONSTRAINT fk_claim_state_claim_id FOREIGN KEY (claim_id) REFERENCES app.claim (id),
  CONSTRAINT fk_claim_state_claim_id_version_status
    FOREIGN KEY (claim_id, version, status) REFERENCES app.claim_status_event (claim_id, version, to_status),
  CONSTRAINT ck_claim_state_status CHECK (status IN ('submitted','approved','rejected')),
  CONSTRAINT ck_claim_state_version CHECK (version >= 1)
);
COMMENT ON TABLE app.claim_state IS 'class:P module:pembayaran';

REVOKE ALL ON app.claim_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.claim_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]
