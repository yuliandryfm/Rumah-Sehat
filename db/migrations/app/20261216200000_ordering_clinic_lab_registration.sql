-- db/migrations/app/20261216200000_ordering_clinic_lab_registration.sql
-- US-402 (Pesan pendaftaran klinik atau lab), bagian sebelum pembayaran: modul Pemesanan (`ordering`, kode modul 06,
-- docs/04-arsitektur.md §3 "Pemesanan -> A8, A10"). Tujuh tabel:
-- 1. order_status_transition (M acuan, DD A8.13): tabel transisi PRD §3.6, diisi migrasi; hanya baris pendaftaran klinik
--    dan lab (transisi bersama + "Pendaftaran klinik dan lab"). Jenis pesanan lain diisi story masing-masing.
-- 2. patient_order (T, DD A8.1).
-- 3. order_status_event (R, DD A8.2) dan 4. order_state (P, DD A8.3).
-- 5. appointment (T, DD A10.1): detail pendaftaran klinik/lab beserta kode check-in.
-- 6. order_price_quote (T, USULAN di luar DD): harga yang disetujui pasien saat pesanan dibuat. Harga terkunci DD A8.6
--    dibuat saat pembayaran dibuat (AB-17) dan menuntut tarif metode bayar (payment_method_fee, PT-36) sehingga belum
--    dapat dibuat; kolom pajak masih tertahan (KEPUTUSAN-669, TD-123): `tax_pending` selalu true, tanpa baris PPN.
-- 7. inventory_hold (O, DD A8.9): penahanan slot rekanan (KEPUTUSAN-62: ID penahanan dari rekanan).
--
-- Penyimpangan dari DD (USULAN, menunggu keputusan; TD-90 belum diputuskan):
-- - appointment.partner_service_id (FK A7.1) diganti partner_service_offer_id (A7.9, pilihan layanan yang diteruskan
--   US-601/US-602, KEPUTUSAN-1768) + partner_service_external_id dan partner_slot_external_id (ID di sistem rekanan dari
--   slot A7.4 dan pemeriksaan sinkron), tanpa FK ke A7.1 dan tanpa partner_slot_id.
-- - inventory_hold hanya jenis `partner_slot` (consultation_slot dan product belum ada); target = partner_id +
--   partner_slot_external_id + partner_hold_ref (NOT NULL), bukan partner_slot_id.
-- - order_status_event dan order_status_transition memakai kolom terhitung tersimpan from_status_key =
--   coalesce(from_status, '_start') sebagai bagian FK ke tabel transisi (docs/05-physical-schema.md §D.4 butir (e)),
--   sehingga transisi awal juga diperiksa database.
-- - patient_order punya UQ (id, order_kind, partner_id) sebagai sasaran FK komposit appointment (jenis dan rekanan
--   detail selalu sama dengan pesanannya).
--
-- Modul kritis T1 (harga, ADR-015; migrasi dan hak role, ADR-008): review DBA. Sumber: DD §0.3, §0.4 STD-T/R/P/O/M,
-- §0.9, A8.1-A8.3, A8.9, A8.13, A10.1; docs/05-physical-schema.md §4.1, §4.3, §4.7, §4.11, §8, §11.2, §11.3; PRD §3.6,
-- AB-15, AB-17, KU-05, KU-09, PB-07. Pola riwayat/proyeksi dari 20261206200000_corporate_order.sql
-- (KEPUTUSAN-1031/1032). Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); baris acuan memakai literal UUIDv7 tetap (§2.1 butir 5). created_at DEFAULT now()
--   jaring pengaman; FK tanpa CASCADE; FK aktor tidak diindeks (§4.1 butir 3-4).
-- - Hak: T dan R rs_app S, I + trigger penolak (ADR-004); P rs_app S, I, U tanpa DELETE + trigger maju saja; O rs_app S,
--   I, U, D; acuan order_status_transition rs_app S + pekerja privasi S (DD A8.13, §4.3). rs_privacy_worker hanya
--   SELECT (id, note_data_key_id) riwayat (catatan terenkripsi wadah status_note, DD §0.7). Data pribadi penerima
--   (snapshot A8.4) belum dibuat (L-08), jadi tabel ini tanpa kolom PII.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261216200000) THEN
    RAISE EXCEPTION 'migration order: version 20261216200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. order_status_transition (M acuan, DD A8.13).
CREATE TABLE app.order_status_transition (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  updated_by          uuid        NULL,
  deleted_at          timestamptz NULL,
  deleted_by          uuid        NULL,
  delete_reason       text        NULL,
  order_kind          text        NOT NULL,
  from_status         text        NULL,
  to_status           text        NOT NULL,
  allowed_actor_types text[]      NOT NULL,
  from_status_key     text        GENERATED ALWAYS AS (coalesce(from_status, '_start')) STORED,
  CONSTRAINT pk_order_status_transition PRIMARY KEY (id),
  CONSTRAINT fk_order_status_transition_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_status_transition_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_status_transition_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  -- Sasaran FK komposit riwayat (constraint penuh, bukan partial index; DD A8.13).
  CONSTRAINT uq_order_status_transition_kind_from_to UNIQUE (order_kind, from_status_key, to_status),
  CONSTRAINT ck_order_status_transition_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_order_status_transition_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_order_status_transition_order_kind CHECK (order_kind IN
    ('consultation','clinic_registration','lab_registration','home_visit','product')),
  CONSTRAINT ck_order_status_transition_from_status CHECK (from_status IS NULL OR from_status IN
    ('awaiting_payment','confirmed','paid','expired','cancelled_by_patient','cancelled_by_partner','cancelled_by_system',
     'in_progress','health_worker_no_show','patient_no_show','completed','checked_in','assigned','departed','arrived',
     'closed_unconfirmed','reported_no_show','claim_rejected','objection_filed','processing_by_outlet',
     'rejected_by_outlet','not_handed_over','shipped','delivered','delivery_failed','claim_filed','claim_approved')),
  CONSTRAINT ck_order_status_transition_to_status CHECK (to_status IN
    ('awaiting_payment','confirmed','paid','expired','cancelled_by_patient','cancelled_by_partner','cancelled_by_system',
     'in_progress','health_worker_no_show','patient_no_show','completed','checked_in','assigned','departed','arrived',
     'closed_unconfirmed','reported_no_show','claim_rejected','objection_filed','processing_by_outlet',
     'rejected_by_outlet','not_handed_over','shipped','delivered','delivery_failed','claim_filed','claim_approved')),
  -- Status awal selalu "Menunggu pembayaran" (DD A8.13: from_status NULL = status awal).
  CONSTRAINT ck_order_status_transition_initial CHECK (from_status IS NOT NULL OR to_status = 'awaiting_payment'),
  CONSTRAINT ck_order_status_transition_actor_types CHECK (
    cardinality(allowed_actor_types) >= 1
    AND allowed_actor_types <@ ARRAY['patient','health_worker','rs_admin','partner_admin','partner_system',
                                     'payment_gateway','courier','system']::text[])
);
COMMENT ON TABLE app.order_status_transition IS 'class:M module:pemesanan';

REVOKE ALL ON app.order_status_transition FROM PUBLIC;
GRANT SELECT ON app.order_status_transition TO rs_app;               -- pengecualian kelas M (DD A8.13, §4.3)
GRANT SELECT ON app.order_status_transition TO rs_privacy_worker;

-- PRD §3.6 `[UP-10]`: transisi bersama semua pesanan + "Pendaftaran klinik dan lab". Kolom Aktor: Pasien = patient,
-- Sistem = system, Rekanan (lewat integrasi) = partner_system, admin RS = rs_admin. Pembuatan pesanan (versi 1) oleh
-- pasien.
INSERT INTO app.order_status_transition (id, order_kind, from_status, to_status, allowed_actor_types) VALUES
  ('019b2700-0000-7000-8000-000000000401', 'clinic_registration', NULL,                'awaiting_payment',     ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000402', 'clinic_registration', 'awaiting_payment',  'confirmed',            ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000403', 'clinic_registration', 'awaiting_payment',  'expired',              ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000404', 'clinic_registration', 'awaiting_payment',  'cancelled_by_patient', ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000405', 'clinic_registration', 'expired',           'confirmed',            ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000406', 'clinic_registration', 'confirmed',         'cancelled_by_patient', ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000407', 'clinic_registration', 'confirmed',         'cancelled_by_partner', ARRAY['partner_system','rs_admin']),
  ('019b2700-0000-7000-8000-000000000408', 'clinic_registration', 'confirmed',         'cancelled_by_system',  ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000409', 'clinic_registration', 'confirmed',         'checked_in',           ARRAY['partner_system']),
  ('019b2700-0000-7000-8000-00000000040a', 'clinic_registration', 'confirmed',         'patient_no_show',      ARRAY['system']),
  ('019b2700-0000-7000-8000-00000000040b', 'clinic_registration', 'checked_in',        'completed',            ARRAY['partner_system','system']),
  ('019b2700-0000-7000-8000-000000000411', 'lab_registration',    NULL,                'awaiting_payment',     ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000412', 'lab_registration',    'awaiting_payment',  'confirmed',            ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000413', 'lab_registration',    'awaiting_payment',  'expired',              ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000414', 'lab_registration',    'awaiting_payment',  'cancelled_by_patient', ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000415', 'lab_registration',    'expired',           'confirmed',            ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000416', 'lab_registration',    'confirmed',         'cancelled_by_patient', ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000417', 'lab_registration',    'confirmed',         'cancelled_by_partner', ARRAY['partner_system','rs_admin']),
  ('019b2700-0000-7000-8000-000000000418', 'lab_registration',    'confirmed',         'cancelled_by_system',  ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000419', 'lab_registration',    'confirmed',         'checked_in',           ARRAY['partner_system']),
  ('019b2700-0000-7000-8000-00000000041a', 'lab_registration',    'confirmed',         'patient_no_show',      ARRAY['system']),
  ('019b2700-0000-7000-8000-00000000041b', 'lab_registration',    'checked_in',        'completed',            ARRAY['partner_system','system']);

-- 2. patient_order (T, DD A8.1).
CREATE TABLE app.patient_order (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  created_by        uuid        NULL,
  order_number      text        NOT NULL,
  order_kind        text        NOT NULL,
  patient_id        uuid        NOT NULL,
  care_recipient_id uuid        NULL,
  partner_id        uuid        NOT NULL,
  client_request_id uuid        NOT NULL,
  CONSTRAINT pk_patient_order PRIMARY KEY (id),
  CONSTRAINT fk_patient_order_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_patient_order_patient_id FOREIGN KEY (patient_id) REFERENCES app.patient (id),
  CONSTRAINT fk_patient_order_care_recipient_id FOREIGN KEY (care_recipient_id) REFERENCES app.care_recipient (id),
  CONSTRAINT fk_patient_order_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT uq_patient_order_order_number UNIQUE (order_number),
  -- KU-05: satu pesanan per kunci idempotensi per pasien.
  CONSTRAINT uq_patient_order_patient_id_client_request_id UNIQUE (patient_id, client_request_id),
  -- Sasaran FK komposit riwayat (DD A8.2) dan detail appointment.
  CONSTRAINT uq_patient_order_id_order_kind UNIQUE (id, order_kind),
  CONSTRAINT uq_patient_order_id_order_kind_partner_id UNIQUE (id, order_kind, partner_id),
  CONSTRAINT ck_patient_order_order_number CHECK (order_number ~ '^RS-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'),
  CONSTRAINT ck_patient_order_order_kind CHECK (order_kind IN
    ('consultation','clinic_registration','lab_registration','home_visit','product')),
  CONSTRAINT ck_patient_order_care_recipient CHECK (order_kind = 'product' OR care_recipient_id IS NOT NULL)
);
-- Riwayat per pasien (US-406, US-706), terbaru dulu, kursor (created_at, id); juga melayani FK patient_id.
CREATE INDEX ix_patient_order_patient_id_created_at_id ON app.patient_order (patient_id, created_at DESC, id DESC);
CREATE INDEX ix_patient_order_partner_id_created_at ON app.patient_order (partner_id, created_at);
CREATE INDEX ix_patient_order_care_recipient_id_created_at ON app.patient_order (care_recipient_id, created_at DESC);
COMMENT ON TABLE app.patient_order IS 'class:T module:pemesanan';

REVOKE ALL ON app.patient_order FROM PUBLIC;
GRANT SELECT, INSERT ON app.patient_order TO rs_app;

CREATE TRIGGER tg_patient_order_reject_ud
  BEFORE UPDATE OR DELETE ON app.patient_order
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_patient_order_reject_truncate
  BEFORE TRUNCATE ON app.patient_order
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. order_status_event (R, DD A8.2): STD-R + order_kind.
CREATE TABLE app.order_status_event (
  id               uuid        NOT NULL,
  patient_order_id uuid        NOT NULL,
  order_kind       text        NOT NULL,
  version          integer     NOT NULL,
  from_status      text        NULL,
  to_status        text        NOT NULL,
  reason_code      text        NULL,
  note_enc         bytea       NULL,
  note_data_key_id uuid        NULL,
  actor_type       text        NOT NULL,
  actor_account_id uuid        NULL,
  actor_partner_id uuid        NULL,
  correlation_id   uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  from_status_key  text        GENERATED ALWAYS AS (coalesce(from_status, '_start')) STORED,
  CONSTRAINT pk_order_status_event PRIMARY KEY (id),
  CONSTRAINT fk_order_status_event_patient_order_id_order_kind
    FOREIGN KEY (patient_order_id, order_kind) REFERENCES app.patient_order (id, order_kind),
  -- Hanya transisi PRD §3.6 yang dapat disimpan, termasuk transisi awal (DD A8.2, review DBA S05).
  CONSTRAINT fk_order_status_event_order_kind_from_status_key_to_status
    FOREIGN KEY (order_kind, from_status_key, to_status)
    REFERENCES app.order_status_transition (order_kind, from_status_key, to_status),
  CONSTRAINT fk_order_status_event_note_data_key_id FOREIGN KEY (note_data_key_id) REFERENCES app.data_key (id),
  CONSTRAINT fk_order_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT fk_order_status_event_actor_partner_id FOREIGN KEY (actor_partner_id) REFERENCES app.partner (id),
  CONSTRAINT uq_order_status_event_patient_order_id_version UNIQUE (patient_order_id, version),          -- AB-36
  CONSTRAINT uq_order_status_event_patient_order_id_version_to_status
    UNIQUE (patient_order_id, version, to_status),                                                     -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_order_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_order_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_order_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_order_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  CONSTRAINT ck_order_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_order_status_event_actor_type CHECK (actor_type IN
    ('patient','health_worker','rs_admin','partner_admin','partner_system','payment_gateway','courier','system')),
  -- Pelaku manusia selalu dengan akun; pelaku rekanan selalu dengan rekanan (pola KEPUTUSAN-1163).
  CONSTRAINT ck_order_status_event_actor_account CHECK (
    (actor_type IN ('patient','health_worker','rs_admin','partner_admin')) = (actor_account_id IS NOT NULL)),
  CONSTRAINT ck_order_status_event_actor_partner CHECK (
    (actor_type IN ('partner_admin','partner_system')) = (actor_partner_id IS NOT NULL))
);
COMMENT ON TABLE app.order_status_event IS 'class:R module:pemesanan';

REVOKE ALL ON app.order_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.order_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.order_status_event TO rs_privacy_worker;

CREATE TRIGGER tg_order_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.order_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_status_event_reject_truncate
  BEFORE TRUNCATE ON app.order_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi ketat (pola KEPUTUSAN-1031): versi yang sudah ada diputuskan UQ / ON CONFLICT (AB-36); event pertama
-- versi 1; versi baru = max+1 dengan from_status = to_status versi max. Selain itu 23514
-- ck_order_status_event_version_chain.
CREATE FUNCTION app.fn_order_status_event_version_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.order_status_event e
              WHERE e.patient_order_id = NEW.patient_order_id
                AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.order_status_event e
   WHERE e.patient_order_id = NEW.patient_order_id
   ORDER BY e.version DESC
   LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status)) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_order_status_event_version_chain',
      MESSAGE = 'ck_order_status_event_version_chain: order status event does not follow the latest version';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_order_status_event_version_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_order_status_event_version_chain() IS
  'Riwayat status pesanan pasien: versi yang sudah ada diputuskan UQ/ON CONFLICT (AB-36); versi baru = max+1 dengan from_status = to_status pendahulu, event pertama versi 1 (pola KEPUTUSAN-1031)';
CREATE TRIGGER tg_order_status_event_version_chain
  BEFORE INSERT ON app.order_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_status_event_version_chain();

-- 4. order_state (P, DD A8.3).
CREATE TABLE app.order_state (
  patient_order_id uuid        NOT NULL,
  status           text        NOT NULL,
  version          integer     NOT NULL,
  updated_at       timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_order_state PRIMARY KEY (patient_order_id),
  CONSTRAINT fk_order_state_patient_order_id_version_status
    FOREIGN KEY (patient_order_id, version, status)
    REFERENCES app.order_status_event (patient_order_id, version, to_status),
  CONSTRAINT ck_order_state_status CHECK (status IN
    ('awaiting_payment','confirmed','paid','expired','cancelled_by_patient','cancelled_by_partner','cancelled_by_system',
     'in_progress','health_worker_no_show','patient_no_show','completed','checked_in','assigned','departed','arrived',
     'closed_unconfirmed','reported_no_show','claim_rejected','objection_filed','processing_by_outlet',
     'rejected_by_outlet','not_handed_over','shipped','delivered','delivery_failed','claim_filed','claim_approved')),
  CONSTRAINT ck_order_state_version CHECK (version >= 1)
);
CREATE INDEX ix_order_state_status_updated_at ON app.order_state (status, updated_at);
-- Pesanan yang belum berstatus akhir (review DBA S-N1, DD A8.3).
CREATE INDEX ix_order_state_open_status_updated_at ON app.order_state (status, updated_at)
  WHERE status NOT IN ('expired','cancelled_by_patient','cancelled_by_partner','cancelled_by_system','completed',
                       'health_worker_no_show','patient_no_show','closed_unconfirmed','claim_rejected',
                       'rejected_by_outlet','not_handed_over','delivery_failed','claim_approved');
COMMENT ON TABLE app.order_state IS 'class:P module:pemesanan';

REVOKE ALL ON app.order_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.order_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Proyeksi maju saja (pola KEPUTUSAN-1032).
CREATE FUNCTION app.fn_order_state_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.version IS DISTINCT FROM 1 THEN
      RAISE EXCEPTION USING
        ERRCODE = 'check_violation',
        CONSTRAINT = 'ck_order_state_forward_only',
        MESSAGE = 'ck_order_state_forward_only: order projection must start at version 1';
    END IF;
    RETURN NEW;
  END IF;
  IF NEW.patient_order_id IS DISTINCT FROM OLD.patient_order_id
     OR NEW.version IS DISTINCT FROM OLD.version + 1 THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_order_state_forward_only',
      MESSAGE = 'ck_order_state_forward_only: order projection may only advance one version for the same order';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_order_state_forward_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_order_state_forward_only() IS
  'Proyeksi status pesanan pasien lahir di versi 1 lalu hanya maju satu versi tanpa berpindah pesanan (pola KEPUTUSAN-1032)';
CREATE TRIGGER tg_order_state_forward_only
  BEFORE INSERT OR UPDATE ON app.order_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_state_forward_only();

-- 5. appointment (T, DD A10.1; penyimpangan TD-90 di kepala berkas).
CREATE TABLE app.appointment (
  id                          uuid        NOT NULL,
  created_at                  timestamptz NOT NULL DEFAULT now(),
  created_by                  uuid        NULL,
  patient_order_id            uuid        NOT NULL,
  order_kind                  text        NOT NULL,
  partner_id                  uuid        NOT NULL,
  partner_service_offer_id    uuid        NOT NULL,
  partner_service_external_id text        NOT NULL,
  partner_slot_external_id    text        NOT NULL,
  service_name_snapshot       text        NOT NULL,
  scheduled_start_at          timestamptz NOT NULL,
  scheduled_end_at            timestamptz NOT NULL,
  time_zone                   text        NOT NULL,
  check_in_code               text        NOT NULL,
  CONSTRAINT pk_appointment PRIMARY KEY (id),
  CONSTRAINT fk_appointment_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_appointment_patient_order_id_order_kind_partner_id
    FOREIGN KEY (patient_order_id, order_kind, partner_id) REFERENCES app.patient_order (id, order_kind, partner_id),
  CONSTRAINT fk_appointment_partner_service_offer_id_partner_id
    FOREIGN KEY (partner_service_offer_id, partner_id) REFERENCES app.partner_service_offer (id, partner_id),
  CONSTRAINT uq_appointment_patient_order_id UNIQUE (patient_order_id),
  CONSTRAINT uq_appointment_check_in_code UNIQUE (check_in_code),
  CONSTRAINT ck_appointment_order_kind CHECK (order_kind IN ('clinic_registration','lab_registration')),
  CONSTRAINT ck_appointment_partner_service_external_id CHECK (partner_service_external_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$'),
  CONSTRAINT ck_appointment_partner_slot_external_id CHECK (partner_slot_external_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$'),
  CONSTRAINT ck_appointment_service_name_snapshot CHECK (char_length(service_name_snapshot) BETWEEN 1 AND 200),
  CONSTRAINT ck_appointment_schedule CHECK (scheduled_end_at > scheduled_start_at),
  -- Zona rekanan (AB-40), salinan partner.time_zone lewat slot A7.4 (batas sama dengan ck_partner_time_zone_length).
  CONSTRAINT ck_appointment_time_zone CHECK (char_length(time_zone) BETWEEN 1 AND 64),
  CONSTRAINT ck_appointment_check_in_code CHECK (check_in_code ~ '^[0-9A-HJKMNP-TV-Z]{8}$')
);
CREATE INDEX ix_appointment_scheduled_start_at ON app.appointment (scheduled_start_at);
CREATE INDEX ix_appointment_partner_service_offer_id_scheduled_start_at
  ON app.appointment (partner_service_offer_id, scheduled_start_at);
COMMENT ON TABLE app.appointment IS 'class:T module:pemesanan';

REVOKE ALL ON app.appointment FROM PUBLIC;
GRANT SELECT, INSERT ON app.appointment TO rs_app;

CREATE TRIGGER tg_appointment_reject_ud
  BEFORE UPDATE OR DELETE ON app.appointment
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_appointment_reject_truncate
  BEFORE TRUNCATE ON app.appointment
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 6. order_price_quote (T, USULAN): harga satu orang yang disetujui pasien saat pesanan dibuat (KEPUTUSAN-1766/1768),
-- tanpa PPN (tertahan KEPUTUSAN-669/TD-123), tanpa ongkos kirim dan biaya transaksi (AB-11a, AB-12).
CREATE TABLE app.order_price_quote (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NULL,
  patient_order_id         uuid        NOT NULL,
  partner_service_offer_id uuid        NOT NULL,
  partner_service_price_id uuid        NOT NULL,
  margin_rule_id           uuid        NULL,
  default_margin_id        uuid        NULL,
  margin_type              text        NOT NULL,
  margin_percent_bp        integer     NULL,
  margin_fixed_idr         bigint      NULL,
  unit_partner_price_idr   bigint      NOT NULL,
  unit_margin_idr          bigint      NOT NULL,
  unit_price_idr           bigint      NOT NULL,
  tax_pending              boolean     NOT NULL,
  CONSTRAINT pk_order_price_quote PRIMARY KEY (id),
  CONSTRAINT fk_order_price_quote_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_price_quote_patient_order_id FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT fk_order_price_quote_partner_service_offer_id
    FOREIGN KEY (partner_service_offer_id) REFERENCES app.partner_service_offer (id),
  CONSTRAINT fk_order_price_quote_partner_service_price_id
    FOREIGN KEY (partner_service_price_id) REFERENCES app.partner_service_price (id),
  CONSTRAINT fk_order_price_quote_margin_rule_id FOREIGN KEY (margin_rule_id) REFERENCES app.margin_rule (id),
  CONSTRAINT fk_order_price_quote_default_margin_id FOREIGN KEY (default_margin_id) REFERENCES app.default_margin (id),
  CONSTRAINT uq_order_price_quote_patient_order_id UNIQUE (patient_order_id),
  -- Tepat satu sumber margin (KEPUTUSAN-1310): aturan rekanan atau margin default (selalu persen).
  CONSTRAINT ck_order_price_quote_margin_source CHECK ((margin_rule_id IS NULL) <> (default_margin_id IS NULL)),
  CONSTRAINT ck_order_price_quote_margin_type CHECK (
    (margin_type = 'percent' AND margin_percent_bp BETWEEN 0 AND 10000 AND margin_fixed_idr IS NULL)
    OR (margin_type = 'fixed' AND margin_fixed_idr >= 0 AND margin_percent_bp IS NULL AND default_margin_id IS NULL)),
  CONSTRAINT ck_order_price_quote_amounts CHECK (
    unit_partner_price_idr BETWEEN 0 AND 999999999999 AND unit_margin_idr >= 0
    AND unit_price_idr = unit_partner_price_idr + unit_margin_idr AND unit_price_idr <= 999999999999),
  -- PPN belum dihitung (KEPUTUSAN-669, TD-123): satu-satunya nilai sah sampai kolom pajak diputuskan.
  CONSTRAINT ck_order_price_quote_tax_pending CHECK (tax_pending)
);
COMMENT ON TABLE app.order_price_quote IS 'class:T module:pemesanan';

REVOKE ALL ON app.order_price_quote FROM PUBLIC;
GRANT SELECT, INSERT ON app.order_price_quote TO rs_app;

CREATE TRIGGER tg_order_price_quote_reject_ud
  BEFORE UPDATE OR DELETE ON app.order_price_quote
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_price_quote_reject_truncate
  BEFORE TRUNCATE ON app.order_price_quote
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 7. inventory_hold (O, DD A8.9): penahanan slot rekanan selama PB-07 (expires_at).
CREATE TABLE app.inventory_hold (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  expires_at               timestamptz NOT NULL,
  hold_kind                text        NOT NULL,
  patient_order_id         uuid        NOT NULL,
  partner_id               uuid        NOT NULL,
  partner_slot_external_id text        NOT NULL,
  quantity                 integer     NOT NULL,
  partner_hold_ref         text        NOT NULL,
  CONSTRAINT pk_inventory_hold PRIMARY KEY (id),
  CONSTRAINT fk_inventory_hold_patient_order_id FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT fk_inventory_hold_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT uq_inventory_hold_patient_order_id UNIQUE (patient_order_id),
  CONSTRAINT ck_inventory_hold_hold_kind CHECK (hold_kind IN ('partner_slot')),
  CONSTRAINT ck_inventory_hold_quantity CHECK (quantity > 0),
  CONSTRAINT ck_inventory_hold_expires_at CHECK (expires_at > created_at),
  CONSTRAINT ck_inventory_hold_partner_slot_external_id CHECK (partner_slot_external_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$'),
  CONSTRAINT ck_inventory_hold_partner_hold_ref CHECK (partner_hold_ref ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$')
);
CREATE INDEX ix_inventory_hold_expires_at ON app.inventory_hold (expires_at);
CREATE INDEX ix_inventory_hold_partner_id ON app.inventory_hold (partner_id);
COMMENT ON TABLE app.inventory_hold IS 'class:O module:pemesanan';

REVOKE ALL ON app.inventory_hold FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.inventory_hold TO rs_app;
