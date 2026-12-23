-- db/migrations/app/20261224600000_ordering_consultation_booking.sql
-- US-304 (pesan sesi konsultasi), paket implementasi 1 menurut ADR-038 (Diterima 2026-12-22, revisi 1-2): skema saja
-- (DDL; transisi status konsultasi diisi berkas data sesudahnya, 20261224610000). Memperluas rancangan fisik US-402
-- (20261216200000) dan US-802 slice 2 (20261217900000) supaya kanal konsultasi memakai tabel pesanan, harga terkunci,
-- percobaan bayar, dan penahanan yang sama (ADR-038 butir 1, 3, 4, 5; "Rancangan fisik").
--
-- Perubahan:
-- 1. consultation_tax_treatment (M, baru, ADR-038 butir 4, KEPUTUSAN-2025): tanda PPN tarif konsultasi per profesi diisi
--    Keuangan (layar Back Office TD-1203). NULL/taxable/exempt; hanya exempt yang dapat dipesan dan dibayar
--    (gagal-tertutup, pola service_type.tax_treatment KEPUTUSAN-1140). Milik modul katalog.
-- 2. consultation_slot (M): UQ (id, health_worker_id, consultation_mode) sasaran FK komposit sesi, dan trigger
--    tg_consultation_slot_booking_guard (ADR-038 butir 3.7): booked_order_id NULL -> X hanya untuk pesanan konsultasi
--    "Terkonfirmasi" yang sesinya merujuk slot ini pada jam yang sama, X -> NULL hanya untuk pesanan yang dibatalkan,
--    X -> Y ditolak; jam, tenaga kesehatan, jenis, dan hapus lunak ditolak selama slot dipesan atau masih punya baris
--    penahanan (butir 3.6).
-- 3. consultation_session (T, baru, DD A9.1): detail 1:1 pesanan konsultasi, dibuat saat memesan (milik modul Konsultasi).
--    Waktu dan durasi disalin dari slot (ADR-038 butir 1). Dua wadah DEK (consultation_chat, consultation_clinical) lewat
--    FK komposit (data_key_id, id) -> data_key (id, container_id) + trigger tg_consultation_session_container_guard yang
--    memeriksa jenis wadah (KEPUTUSAN-2291 usulan ADR).
-- 4. inventory_hold (O): jenis consultation_slot (DD A8.9). Kolom rekanan menjadi NULL-able, CHECK target per jenis,
--    FK komposit (patient_order_id, consultation_slot_id) -> consultation_session sehingga penahanan selalu atas slot sesi
--    pesanannya, UQp per slot (KU-09: hanya satu pasien dapat menahan slot terakhir).
-- 5. order_price_quote, order_price_lock (T): sumber harga consultation_rate_id (DD A8.6), CHECK sumber tunggal, dan
--    trigger penjaga jenis pesanan (tarif milik tenaga kesehatan dan jenis sesi; harga rekanan hanya klinik/lab).
-- 6. order_parameter_snapshot (T, baru, DD A8.8): nilai PB-01 (lingkup consultation), PB-02, PB-03 yang berlaku saat
--    harga terkunci dibuat (AB-17, US-812 AC2). PB-07 tidak disimpan: batas bayar sudah instan di inventory_hold dan
--    payment_attempt (ADR-038 butir 4).
-- 7. fn_payment_attempt_order_guard: CREATE OR REPLACE (fungsi penjaga, trigger tidak dilepas): pesanan consultation
--    tanpa penahanan ditolak ck_payment_attempt_within_hold (invarian penahanan, ADR-038 butir 3.5). Klinik/lab tidak
--    berubah.
--
-- Ketentuan:
-- - Tabel T rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004); M rs_app S, I, U tanpa DELETE (ADR-003) +
--   pekerja privasi S; O tetap S, I, U, D. consultation_session tanpa kolom "Anonimkan": rs_privacy_worker hanya SELECT
--   (id, chat_data_key_id, clinical_data_key_id) untuk menemukan wadah saat pemusnahan (§0.6 A kelas T).
-- - chief_complaint_enc dienkripsi aplikasi dengan DEK consultation_chat (amplop v1, skema fisik §7.1); format diperiksa
--   CHECK (T-20).
-- - Kunci (§11.3): tabel yang diubah masih kecil; ALTER COLUMN DROP NOT NULL dan ADD COLUMN NULL hanya metadata. CHECK
--   baru ditambah langsung (tervalidasi): sqlx menjalankan satu berkas dalam satu transaksi, sehingga NOT VALID +
--   VALIDATE di berkas yang sama tidak mengurangi kunci (review DBA ADR-038 putaran 2). Baris lama memenuhi semua CHECK
--   baru (partner_slot dengan kolom rekanan terisi; harga dengan partner_service_price_id terisi).
--
-- Modul kritis T1 (migrasi dan hak role ADR-008; harga dan pembayaran ADR-015; enkripsi ADR-013): review DBA. Sumber:
-- ADR-038; DD A4.8, A8.6, A8.8, A8.9, A9.1, §0.2, §0.6 A; docs/05-physical-schema.md §4.1, §7.1, §11.2-§11.4. Maju saja
-- (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261224600000) THEN
    RAISE EXCEPTION 'migration order: version 20261224600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. consultation_tax_treatment (M).
CREATE TABLE app.consultation_tax_treatment (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  profession    text        NOT NULL,
  tax_treatment text        NULL,
  CONSTRAINT pk_consultation_tax_treatment PRIMARY KEY (id),
  CONSTRAINT fk_consultation_tax_treatment_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_tax_treatment_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_tax_treatment_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_consultation_tax_treatment_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_consultation_tax_treatment_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  -- Sama dengan ck_health_worker_profession (migrasi 20261215200000).
  CONSTRAINT ck_consultation_tax_treatment_profession CHECK (
    profession IN ('doctor','psychologist','physiotherapist','medical_staff')),
  -- NULL = belum ditandai Keuangan (tidak dapat dipesan, KEPUTUSAN-2025); nilai sama dengan service_type.tax_treatment.
  CONSTRAINT ck_consultation_tax_treatment_tax_treatment CHECK (
    tax_treatment IS NULL OR tax_treatment IN ('taxable','exempt'))
);
-- Satu tanda hidup per profesi.
CREATE UNIQUE INDEX uqp_consultation_tax_treatment_profession
  ON app.consultation_tax_treatment (profession) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.consultation_tax_treatment IS 'class:M module:katalog';

REVOKE ALL ON app.consultation_tax_treatment FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.consultation_tax_treatment TO rs_app;   -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.consultation_tax_treatment TO rs_privacy_worker;

-- 2a. consultation_slot: sasaran FK komposit sesi (jenis dan tenaga kesehatan sesi selalu sama dengan slotnya).
ALTER TABLE app.consultation_slot
  ADD CONSTRAINT uq_consultation_slot_id_health_worker_id_mode UNIQUE (id, health_worker_id, consultation_mode);

-- 3. consultation_session (T, DD A9.1).
CREATE TABLE app.consultation_session (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  created_by           uuid        NULL,
  patient_order_id     uuid        NOT NULL,
  order_kind           text        NOT NULL,
  health_worker_id     uuid        NOT NULL,
  consultation_slot_id uuid        NOT NULL,
  consultation_mode    text        NOT NULL,
  scheduled_start_at   timestamptz NOT NULL,
  scheduled_end_at     timestamptz NOT NULL,
  duration_minutes     integer     NOT NULL,
  chief_complaint_enc  bytea       NULL,
  chat_data_key_id     uuid        NOT NULL,
  clinical_data_key_id uuid        NOT NULL,
  CONSTRAINT pk_consultation_session PRIMARY KEY (id),
  CONSTRAINT fk_consultation_session_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_session_patient_order_id_order_kind
    FOREIGN KEY (patient_order_id, order_kind) REFERENCES app.patient_order (id, order_kind),
  CONSTRAINT fk_consultation_session_health_worker_id FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  -- Slot, tenaga kesehatan, dan jenis sesi = slotnya; slot yang pernah punya sesi tidak dapat berganti tenaga kesehatan
  -- atau jenis (NO ACTION [SRC-430], ADR-038 butir 3.7).
  CONSTRAINT fk_consultation_session_slot_health_worker_mode
    FOREIGN KEY (consultation_slot_id, health_worker_id, consultation_mode)
    REFERENCES app.consultation_slot (id, health_worker_id, consultation_mode),
  -- Wadah DEK milik sesi ini (DD §0.2); jenis wadah diperiksa trigger di bawah.
  CONSTRAINT fk_consultation_session_chat_data_key_id_id
    FOREIGN KEY (chat_data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT fk_consultation_session_clinical_data_key_id_id
    FOREIGN KEY (clinical_data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_consultation_session_patient_order_id UNIQUE (patient_order_id),
  -- Sasaran FK komposit inventory_hold (penahanan atas slot sesi pesanannya).
  CONSTRAINT uq_consultation_session_patient_order_id_slot_id UNIQUE (patient_order_id, consultation_slot_id),
  CONSTRAINT uq_consultation_session_chat_data_key_id UNIQUE (chat_data_key_id),
  CONSTRAINT uq_consultation_session_clinical_data_key_id UNIQUE (clinical_data_key_id),
  CONSTRAINT ck_consultation_session_order_kind CHECK (order_kind = 'consultation'),
  CONSTRAINT ck_consultation_session_consultation_mode CHECK (consultation_mode IN ('chat','video')),
  CONSTRAINT ck_consultation_session_schedule CHECK (scheduled_end_at > scheduled_start_at),
  CONSTRAINT ck_consultation_session_duration CHECK (
    duration_minutes > 0 AND make_interval(mins => duration_minutes) = scheduled_end_at - scheduled_start_at),
  -- Amplop v1 (skema fisik §7.1): minimal 29 byte, byte pertama versi 0x01.
  CONSTRAINT ck_consultation_session_chief_complaint_enc_format CHECK (chief_complaint_enc IS NULL
    OR (octet_length(chief_complaint_enc) >= 29 AND get_byte(chief_complaint_enc, 0) = 1)),
  CONSTRAINT ck_consultation_session_data_keys_distinct CHECK (chat_data_key_id <> clinical_data_key_id)
);
-- Daftar sesi tenaga kesehatan (US-311 AC1) dan jaring pengaman batas kehadiran (DD A9.1, review DBA S-N1).
CREATE INDEX ix_consultation_session_health_worker_id_scheduled_start_at
  ON app.consultation_session (health_worker_id, scheduled_start_at);
CREATE INDEX ix_consultation_session_scheduled_start_at ON app.consultation_session (scheduled_start_at);
-- Pelayan FK komposit slot.
CREATE INDEX ix_consultation_session_consultation_slot_id ON app.consultation_session (consultation_slot_id);
COMMENT ON TABLE app.consultation_session IS 'class:T module:konsultasi';

REVOKE ALL ON app.consultation_session FROM PUBLIC;
GRANT SELECT, INSERT ON app.consultation_session TO rs_app;
GRANT SELECT (id, chat_data_key_id, clinical_data_key_id) ON app.consultation_session TO rs_privacy_worker;

CREATE TRIGGER tg_consultation_session_reject_ud
  BEFORE UPDATE OR DELETE ON app.consultation_session
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_consultation_session_reject_truncate
  BEFORE TRUNCATE ON app.consultation_session
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- FK komposit wadah tidak memeriksa jenis wadah (consultation_chat dan consultation_clinical berbagi container_id).
CREATE FUNCTION app.fn_consultation_session_container_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  -- Kunci yang tidak ada atau milik wadah lain ditolak FK komposit (data_key (id, container_id)); trigger ini hanya
  -- menolak kunci wadah sesi ini yang jenisnya salah, yang tidak diperiksa FK.
  IF EXISTS (SELECT 1 FROM app.data_key k
              WHERE k.id = NEW.chat_data_key_id AND k.container_id = NEW.id
                AND k.container_type <> 'consultation_chat')
     OR EXISTS (SELECT 1 FROM app.data_key k
                 WHERE k.id = NEW.clinical_data_key_id AND k.container_id = NEW.id
                   AND k.container_type <> 'consultation_clinical') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_consultation_session_container_type',
      MESSAGE = 'ck_consultation_session_container_type: session keys must be its consultation_chat and consultation_clinical containers';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_consultation_session_container_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_consultation_session_container_guard() IS
  'Wadah DEK sesi konsultasi: chat_data_key_id = wadah consultation_chat dan clinical_data_key_id = wadah consultation_clinical milik sesi ini (ADR-038 butir 5, DD A9.1)';
CREATE TRIGGER tg_consultation_session_container_guard
  BEFORE INSERT ON app.consultation_session
  FOR EACH ROW EXECUTE FUNCTION app.fn_consultation_session_container_guard();

-- 4. inventory_hold (O): penahanan slot konsultasi milik Ruang Sehat (DD A8.9, ADR-038 butir 3).
ALTER TABLE app.inventory_hold ADD COLUMN consultation_slot_id uuid NULL;
ALTER TABLE app.inventory_hold ALTER COLUMN partner_id DROP NOT NULL;
ALTER TABLE app.inventory_hold ALTER COLUMN partner_slot_external_id DROP NOT NULL;
ALTER TABLE app.inventory_hold ALTER COLUMN partner_hold_ref DROP NOT NULL;
ALTER TABLE app.inventory_hold DROP CONSTRAINT ck_inventory_hold_hold_kind;
ALTER TABLE app.inventory_hold
  ADD CONSTRAINT ck_inventory_hold_hold_kind CHECK (hold_kind IN ('partner_slot','consultation_slot'));
-- Tepat satu target sesuai jenis (DD A8.9).
ALTER TABLE app.inventory_hold ADD CONSTRAINT ck_inventory_hold_target CHECK (
  (hold_kind = 'partner_slot' AND consultation_slot_id IS NULL
     AND partner_id IS NOT NULL AND partner_slot_external_id IS NOT NULL AND partner_hold_ref IS NOT NULL)
  OR (hold_kind = 'consultation_slot' AND consultation_slot_id IS NOT NULL
     AND partner_id IS NULL AND partner_slot_external_id IS NULL AND partner_hold_ref IS NULL AND quantity = 1));
ALTER TABLE app.inventory_hold ADD CONSTRAINT fk_inventory_hold_consultation_slot_id
  FOREIGN KEY (consultation_slot_id) REFERENCES app.consultation_slot (id);
-- Penahanan konsultasi selalu atas slot sesi pesanannya (baris partner_slot dengan consultation_slot_id NULL tidak
-- diperiksa: MATCH SIMPLE, KEPUTUSAN-906).
ALTER TABLE app.inventory_hold ADD CONSTRAINT fk_inventory_hold_patient_order_id_slot_id
  FOREIGN KEY (patient_order_id, consultation_slot_id)
  REFERENCES app.consultation_session (patient_order_id, consultation_slot_id);
-- KU-09: satu penahanan per slot konsultasi; juga pelayan kedua FK di atas.
CREATE UNIQUE INDEX uqp_inventory_hold_consultation_slot_id
  ON app.inventory_hold (consultation_slot_id) WHERE consultation_slot_id IS NOT NULL;   -- [SRC-33]

-- 2b. Trigger penjaga slot (ADR-038 butir 3.6, 3.7). Dibuat sesudah consultation_session dan kolom penahanan.
CREATE FUNCTION app.fn_consultation_slot_booking_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  -- Dipesan dan dihapus lunak sekaligus selalu ditolak CHECK ck_consultation_slot_booked_not_deleted (dievaluasi
  -- sesudah trigger BEFORE); diserahkan ke CHECK itu supaya galatnya tetap satu nama.
  IF NEW.booked_order_id IS NOT NULL AND NEW.deleted_at IS NOT NULL THEN
    RETURN NEW;
  END IF;
  -- Pesanan yang tidak ada selalu ditolak FK fk_consultation_slot_booked_order_id (diserahkan ke FK itu).
  IF NEW.booked_order_id IS NOT NULL
     AND NOT EXISTS (SELECT 1 FROM app.patient_order o WHERE o.id = NEW.booked_order_id) THEN
    RETURN NEW;
  END IF;
  IF NEW.booked_order_id IS DISTINCT FROM OLD.booked_order_id THEN
    IF OLD.booked_order_id IS NULL THEN
      -- NULL -> X: pesanan konsultasi Terkonfirmasi yang sesinya merujuk slot ini pada jam yang sama.
      IF NOT EXISTS (
           SELECT 1 FROM app.consultation_session cs
             JOIN app.order_state s ON s.patient_order_id = cs.patient_order_id
            WHERE cs.patient_order_id = NEW.booked_order_id AND cs.consultation_slot_id = NEW.id
              AND cs.scheduled_start_at = NEW.start_at AND cs.scheduled_end_at = NEW.end_at
              AND s.status = 'confirmed') THEN
        RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_consultation_slot_booking',
          MESSAGE = 'ck_consultation_slot_booking: a slot may only be booked by its confirmed consultation order at the same time';
      END IF;
    ELSIF NEW.booked_order_id IS NULL THEN
      -- X -> NULL: hanya pembatalan (US-805 AC2, DD A4.8).
      IF NOT EXISTS (SELECT 1 FROM app.order_state s
                      WHERE s.patient_order_id = OLD.booked_order_id
                        AND s.status IN ('cancelled_by_patient','cancelled_by_partner')) THEN
        RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_consultation_slot_booking',
          MESSAGE = 'ck_consultation_slot_booking: a booked slot is only released by a cancelled order';
      END IF;
    ELSE
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_consultation_slot_booking',
        MESSAGE = 'ck_consultation_slot_booking: a booked slot cannot move to another order';
    END IF;
  END IF;
  -- Jam, tenaga kesehatan, jenis, dan hapus lunak beku selama slot dipesan atau masih ditahan (butir 3.6).
  IF (NEW.start_at IS DISTINCT FROM OLD.start_at OR NEW.end_at IS DISTINCT FROM OLD.end_at
      OR NEW.health_worker_id IS DISTINCT FROM OLD.health_worker_id
      OR NEW.consultation_mode IS DISTINCT FROM OLD.consultation_mode
      OR (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL))
     AND (OLD.booked_order_id IS NOT NULL OR NEW.booked_order_id IS NOT NULL
          OR EXISTS (SELECT 1 FROM app.inventory_hold h WHERE h.consultation_slot_id = OLD.id)) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_consultation_slot_held_frozen',
      MESSAGE = 'ck_consultation_slot_held_frozen: a booked or held slot cannot be moved or deleted';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_consultation_slot_booking_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_consultation_slot_booking_guard() IS
  'Slot konsultasi: booked_order_id hanya NULL->pesanan Terkonfirmasi berjam sama atau pesanan batal->NULL; jam, tenaga kesehatan, jenis, dan hapus lunak beku selama dipesan atau ditahan (ADR-038 butir 3.6, 3.7)';
CREATE TRIGGER tg_consultation_slot_booking_guard
  BEFORE UPDATE ON app.consultation_slot
  FOR EACH ROW EXECUTE FUNCTION app.fn_consultation_slot_booking_guard();

-- 5. Sumber harga konsultasi (DD A8.6; ADR-038 butir 4).
ALTER TABLE app.order_price_quote ADD COLUMN consultation_rate_id uuid NULL;
ALTER TABLE app.order_price_quote ALTER COLUMN partner_service_offer_id DROP NOT NULL;
ALTER TABLE app.order_price_quote ALTER COLUMN partner_service_price_id DROP NOT NULL;
ALTER TABLE app.order_price_quote ADD CONSTRAINT fk_order_price_quote_consultation_rate_id
  FOREIGN KEY (consultation_rate_id) REFERENCES app.consultation_rate (id);
ALTER TABLE app.order_price_quote ADD CONSTRAINT ck_order_price_quote_single_source
  CHECK (num_nonnulls(partner_service_price_id, consultation_rate_id) = 1);
ALTER TABLE app.order_price_quote ADD CONSTRAINT ck_order_price_quote_offer_price_pair
  CHECK ((partner_service_offer_id IS NULL) = (partner_service_price_id IS NULL));

ALTER TABLE app.order_price_lock ADD COLUMN consultation_rate_id uuid NULL;
ALTER TABLE app.order_price_lock ALTER COLUMN partner_service_price_id DROP NOT NULL;
ALTER TABLE app.order_price_lock ADD CONSTRAINT fk_order_price_lock_consultation_rate_id
  FOREIGN KEY (consultation_rate_id) REFERENCES app.consultation_rate (id);
ALTER TABLE app.order_price_lock ADD CONSTRAINT ck_order_price_lock_single_source
  CHECK (num_nonnulls(partner_service_price_id, consultation_rate_id) = 1);
-- Pelayan FK consultation_rate_id (baris konsultasi saja).
CREATE INDEX ix_order_price_quote_consultation_rate_id
  ON app.order_price_quote (consultation_rate_id) WHERE consultation_rate_id IS NOT NULL;
CREATE INDEX ix_order_price_lock_consultation_rate_id
  ON app.order_price_lock (consultation_rate_id) WHERE consultation_rate_id IS NOT NULL;

-- Satu fungsi untuk kedua tabel harga (kolom patient_order_id, partner_service_price_id, consultation_rate_id sama).
CREATE FUNCTION app.fn_order_price_source_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_kind text;
BEGIN
  SELECT o.order_kind INTO v_kind FROM app.patient_order o WHERE o.id = NEW.patient_order_id;
  IF NEW.consultation_rate_id IS NOT NULL THEN
    -- Tarif milik tenaga kesehatan dan jenis sesi pesanan konsultasi ini.
    IF v_kind IS DISTINCT FROM 'consultation' OR NOT EXISTS (
         SELECT 1 FROM app.consultation_session cs
           JOIN app.consultation_rate r ON r.health_worker_id = cs.health_worker_id
                                       AND r.consultation_mode = cs.consultation_mode
          WHERE cs.patient_order_id = NEW.patient_order_id AND r.id = NEW.consultation_rate_id) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_order_price_source_kind',
        MESSAGE = 'ck_order_price_source_kind: a consultation rate prices only its own consultation session';
    END IF;
  ELSIF NEW.partner_service_price_id IS NOT NULL
        AND v_kind IS DISTINCT FROM 'clinic_registration' AND v_kind IS DISTINCT FROM 'lab_registration' THEN
    -- Tanpa sumber sama sekali ditolak CHECK ck_order_price_*_single_source.
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_order_price_source_kind',
      MESSAGE = 'ck_order_price_source_kind: a partner service price prices only clinic or lab registrations';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_order_price_source_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_order_price_source_guard() IS
  'Sumber harga sesuai jenis pesanan: tarif konsultasi hanya untuk sesi tenaga kesehatan dan jenis yang sama, harga rekanan hanya untuk pendaftaran klinik/lab (ADR-038 butir 4)';
CREATE TRIGGER tg_order_price_quote_source_guard
  BEFORE INSERT ON app.order_price_quote
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_price_source_guard();
CREATE TRIGGER tg_order_price_lock_source_guard
  BEFORE INSERT ON app.order_price_lock
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_price_source_guard();

-- 6. order_parameter_snapshot (T, DD A8.8).
CREATE TABLE app.order_parameter_snapshot (
  id                    uuid        NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  created_by            uuid        NULL,
  order_price_lock_id   uuid        NOT NULL,
  business_parameter_id uuid        NOT NULL,
  param_code            text        NOT NULL,
  scope_key             text        NOT NULL,
  value_number          bigint      NOT NULL,
  unit                  text        NOT NULL,
  CONSTRAINT pk_order_parameter_snapshot PRIMARY KEY (id),
  CONSTRAINT fk_order_parameter_snapshot_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_parameter_snapshot_order_price_lock_id
    FOREIGN KEY (order_price_lock_id) REFERENCES app.order_price_lock (id),
  CONSTRAINT fk_order_parameter_snapshot_business_parameter_id
    FOREIGN KEY (business_parameter_id) REFERENCES app.business_parameter (id),
  CONSTRAINT uq_order_parameter_snapshot_lock_param_scope UNIQUE (order_price_lock_id, param_code, scope_key),
  -- Untuk sekarang hanya parameter yang dibaca aturan sesudah bayar konsultasi (ADR-038 butir 4).
  CONSTRAINT ck_order_parameter_snapshot_param_code CHECK (param_code IN ('pb_01','pb_02','pb_03')),
  CONSTRAINT ck_order_parameter_snapshot_definition CHECK (
    (param_code = 'pb_01' AND unit = 'hour' AND scope_key IN ('consultation','clinic_registration','lab_registration','home_visit'))
    OR (param_code IN ('pb_02','pb_03') AND unit = 'minute' AND scope_key = '')),
  CONSTRAINT ck_order_parameter_snapshot_value_number CHECK (value_number > 0)
);
CREATE INDEX ix_order_parameter_snapshot_business_parameter_id
  ON app.order_parameter_snapshot (business_parameter_id);   -- pelayan FK
COMMENT ON TABLE app.order_parameter_snapshot IS 'class:T module:pemesanan';

REVOKE ALL ON app.order_parameter_snapshot FROM PUBLIC;
GRANT SELECT, INSERT ON app.order_parameter_snapshot TO rs_app;

CREATE TRIGGER tg_order_parameter_snapshot_reject_ud
  BEFORE UPDATE OR DELETE ON app.order_parameter_snapshot
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_parameter_snapshot_reject_truncate
  BEFORE TRUNCATE ON app.order_parameter_snapshot
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 7. Penjaga percobaan bayar (ADR-038 butir 3.5): pesanan konsultasi tanpa penahanan tidak pernah mendapat instruksi.
CREATE OR REPLACE FUNCTION app.fn_payment_attempt_order_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status text;
  v_hold   timestamptz;
  v_kind   text;
BEGIN
  SELECT s.status INTO v_status FROM app.order_state s WHERE s.patient_order_id = NEW.patient_order_id FOR UPDATE;
  IF v_status IS DISTINCT FROM 'awaiting_payment' THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_payment_attempt_order_awaiting_payment',
      MESSAGE = 'ck_payment_attempt_order_awaiting_payment: a payment attempt requires an order awaiting payment';
  END IF;
  SELECT o.order_kind INTO v_kind FROM app.patient_order o WHERE o.id = NEW.patient_order_id;
  SELECT h.expires_at INTO v_hold FROM app.inventory_hold h WHERE h.patient_order_id = NEW.patient_order_id;
  IF (v_hold IS NOT NULL AND NEW.expires_at > v_hold) OR (v_hold IS NULL AND v_kind = 'consultation') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_payment_attempt_within_hold',
      MESSAGE = 'ck_payment_attempt_within_hold: an instruction must expire by the end of the slot hold (PB-07)';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_attempt_order_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_attempt_order_guard() IS
  'Percobaan pembayaran pasien hanya untuk pesanan Menunggu pembayaran dan tidak melewati penahanan slot PB-07; pesanan konsultasi wajib punya penahanan (US-802 AC1, AC4; ADR-038 butir 3.5)';
