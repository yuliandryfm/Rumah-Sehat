-- db/migrations/app/20261221900000_practitioner_consultation_rate_slot.sql
-- US-303 (cari dan pilih tenaga kesehatan, aplikasi pasien; BR-010, BR-011, BR-012, BR-014, AB-54): model baca minimal
-- tarif dan slot konsultasi yang dibutuhkan pencarian pasien. Tiga tabel modul Tenaga kesehatan (`practitioner`, kode
-- modul 03, docs/04-arsitektur.md §3 "Tenaga kesehatan → A4"), persis DD:
-- 1. consultation_rate (M berlaku-mulai, DD A4.5): tarif dan durasi per tenaga kesehatan dan per jenis (US-301).
-- 2. practice_schedule (M, DD A4.6): aturan jadwal praktik online mingguan (US-302); dibuat sekarang karena dirujuk FK
--    consultation_slot.practice_schedule_id, supaya US-302 tidak perlu mengubah tabel slot.
-- 3. consultation_slot (M, DD A4.8): slot konsultasi sebagai instan UTC (ADR-017 butir 3); "slot terdekat" US-303 AC2.
--
-- Penulis ketiga tabel (menu tarif portal klinik US-301, jadwal tenaga kesehatan US-302) BELUM dibangun (jalur nakes
-- ditunda); task ini hanya membaca. practice_schedule_exception (DD A4.7) tidak dibutuhkan pembaca dan dibuat US-302.
--
-- Modul kritis T1 (file migrasi skema dan hak role ADR-008; harga ADR-015): review DBA. Sumber: DD A4.5, A4.6, A4.8,
-- §0.4 STD-M, §0.6 A, §0.8; docs/05-physical-schema.md §1, §4.1, §4.2 (3)/(3b), §11.2, §11.3, §12 (T-06, T-07, T-08),
-- §13 (b); PRD US-301 AC1-AC3, US-302 AC1-AC3, US-303 AC1-AC2. Maju saja (ADR-019).
--
-- Ketentuan:
-- - consultation_rate memakai pola berlaku-mulai §0.8: perubahan tarif = baris baru; baris yang sudah berlaku tidak
--   dapat diubah atau dihapus lunak (util.fn_effective_row_lock) dan baris baru tidak boleh ditanggalmundurkan
--   (util.fn_effective_row_no_backdate), sehingga "pembayaran sesudah perubahan memakai tarif baru" (US-301 AC3)
--   dapat ditelusuri tanpa audit. Batas atas tarif 999999999999 = batas nilai Rupiah pustaka audit (preseden
--   partner_service_price), bukan angka bisnis. Durasi kelipatan 5 menit 10-120 (DD A4.5, UP-29).
-- - practice_schedule.time_zone dan pemeriksaan tumpang tindih jadwal (US-302 AC2, AB-52) ditegakkan aplikasi
--   US-302 (DD A4.6); di sini hanya bentuk (1-64 karakter, preseden partner/appointment).
-- - consultation_slot: satu slot paling banyak satu pesanan terbayar lewat `booked_order_id` unik (DD A4.8, AB-52,
--   KEPUTUSAN-47); slot yang sudah dipesan tidak dapat dihapus lunak (CHECK, US-302 AC3/AC5). Pencegahan tumpang
--   tindih rentang waktu di database (exclusion constraint, physical-schema §13 (b)) masih terbuka dan ditegakkan
--   aplikasi US-302; di sini tidak menambah ekstensi.
-- - Tanpa kolom data pribadi (DD A4.5/A4.6/A4.8 sensitivitas "—"): pekerja privasi hanya SELECT (§0.6 A).
-- - Hak (T-06/T-07): rs_app S, I, U tanpa DELETE (ADR-003); rs_privacy_worker S.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada account,
--   health_worker, patient_order.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261221900000) THEN
    RAISE EXCEPTION 'migration order: version 20261221900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. consultation_rate (M, berlaku-mulai).
CREATE TABLE app.consultation_rate (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  created_by        uuid        NULL,
  updated_at        timestamptz NOT NULL DEFAULT now(),
  updated_by        uuid        NULL,
  deleted_at        timestamptz NULL,
  deleted_by        uuid        NULL,
  delete_reason     text        NULL,
  health_worker_id  uuid        NOT NULL,
  consultation_mode text        NOT NULL,
  fee_idr           bigint      NOT NULL,
  duration_minutes  integer     NOT NULL,
  effective_from    timestamptz NOT NULL,
  CONSTRAINT pk_consultation_rate PRIMARY KEY (id),
  CONSTRAINT fk_consultation_rate_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_rate_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_rate_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_rate_health_worker_id FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  CONSTRAINT ck_consultation_rate_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_consultation_rate_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_consultation_rate_consultation_mode CHECK (consultation_mode IN ('chat','video')),
  -- DD A4.5, US-301 AC1: Rupiah lebih dari 0.
  CONSTRAINT ck_consultation_rate_fee_idr CHECK (fee_idr > 0 AND fee_idr <= 999999999999),
  -- DD A4.5, UP-29: kelipatan 5 menit, 10-120 menit.
  CONSTRAINT ck_consultation_rate_duration_minutes CHECK (
    duration_minutes BETWEEN 10 AND 120 AND duration_minutes % 5 = 0)
);
-- DD A4.5: satu tarif per waktu berlaku per tenaga kesehatan dan jenis; juga pencarian tarif berlaku.
CREATE UNIQUE INDEX uqp_consultation_rate_health_worker_id_mode_effective_from
  ON app.consultation_rate (health_worker_id, consultation_mode, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
-- Pelayan FK health_worker_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_consultation_rate_health_worker_id ON app.consultation_rate (health_worker_id);
COMMENT ON TABLE app.consultation_rate IS 'class:M module:tenaga_kesehatan';

REVOKE ALL ON app.consultation_rate FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.consultation_rate TO rs_app;          -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.consultation_rate TO rs_privacy_worker;

CREATE TRIGGER tg_consultation_rate_effective_lock
  BEFORE UPDATE ON app.consultation_rate
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_consultation_rate_no_backdate
  BEFORE INSERT ON app.consultation_rate
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- 2. practice_schedule (M).
CREATE TABLE app.practice_schedule (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  created_by        uuid        NULL,
  updated_at        timestamptz NOT NULL DEFAULT now(),
  updated_by        uuid        NULL,
  deleted_at        timestamptz NULL,
  deleted_by        uuid        NULL,
  delete_reason     text        NULL,
  health_worker_id  uuid        NOT NULL,
  consultation_mode text        NOT NULL,
  day_of_week       smallint    NOT NULL,
  local_start_time  time        NOT NULL,
  local_end_time    time        NOT NULL,
  time_zone         text        NOT NULL,
  valid_from        date        NOT NULL,
  valid_until       date        NULL,
  CONSTRAINT pk_practice_schedule PRIMARY KEY (id),
  CONSTRAINT fk_practice_schedule_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_practice_schedule_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_practice_schedule_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_practice_schedule_health_worker_id FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  CONSTRAINT ck_practice_schedule_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_practice_schedule_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_practice_schedule_consultation_mode CHECK (consultation_mode IN ('chat','video')),
  -- DD A4.6: 1 = Senin.
  CONSTRAINT ck_practice_schedule_day_of_week CHECK (day_of_week BETWEEN 1 AND 7),
  CONSTRAINT ck_practice_schedule_local_time CHECK (local_end_time > local_start_time),
  CONSTRAINT ck_practice_schedule_time_zone CHECK (char_length(time_zone) BETWEEN 1 AND 64),
  CONSTRAINT ck_practice_schedule_valid_range CHECK (valid_until IS NULL OR valid_until >= valid_from)
);
-- Aturan hidup per tenaga kesehatan dan hari (pemeriksaan tumpang tindih US-302 dan pembentukan slot).
CREATE INDEX ix_practice_schedule_health_worker_id_day_of_week
  ON app.practice_schedule (health_worker_id, day_of_week) WHERE deleted_at IS NULL;
-- Pelayan FK health_worker_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_practice_schedule_health_worker_id ON app.practice_schedule (health_worker_id);
COMMENT ON TABLE app.practice_schedule IS 'class:M module:tenaga_kesehatan';

REVOKE ALL ON app.practice_schedule FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.practice_schedule TO rs_app;          -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.practice_schedule TO rs_privacy_worker;

-- 3. consultation_slot (M).
CREATE TABLE app.consultation_slot (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  created_by           uuid        NULL,
  updated_at           timestamptz NOT NULL DEFAULT now(),
  updated_by           uuid        NULL,
  deleted_at           timestamptz NULL,
  deleted_by           uuid        NULL,
  delete_reason        text        NULL,
  health_worker_id     uuid        NOT NULL,
  practice_schedule_id uuid        NULL,
  consultation_mode    text        NOT NULL,
  start_at             timestamptz NOT NULL,
  end_at               timestamptz NOT NULL,
  booked_order_id      uuid        NULL,
  CONSTRAINT pk_consultation_slot PRIMARY KEY (id),
  CONSTRAINT fk_consultation_slot_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_slot_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_slot_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_slot_health_worker_id FOREIGN KEY (health_worker_id) REFERENCES app.health_worker (id),
  CONSTRAINT fk_consultation_slot_practice_schedule_id
    FOREIGN KEY (practice_schedule_id) REFERENCES app.practice_schedule (id),
  CONSTRAINT fk_consultation_slot_booked_order_id FOREIGN KEY (booked_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT ck_consultation_slot_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_consultation_slot_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_consultation_slot_consultation_mode CHECK (consultation_mode IN ('chat','video')),
  CONSTRAINT ck_consultation_slot_range CHECK (end_at > start_at),
  -- DD A4.8, US-302 AC3/AC5: slot yang sudah dipesan tidak dapat dihapus lunak (batalkan sesinya dulu, US-307 AC4).
  CONSTRAINT ck_consultation_slot_booked_not_deleted CHECK (deleted_at IS NULL OR booked_order_id IS NULL)
);
-- DD A4.8: satu slot hidup per tenaga kesehatan dan waktu mulai.
CREATE UNIQUE INDEX uqp_consultation_slot_health_worker_id_start_at
  ON app.consultation_slot (health_worker_id, start_at) WHERE deleted_at IS NULL;   -- [SRC-33]
-- DD A4.8, AB-52: satu pesanan paling banyak satu slot; juga pelayan FK booked_order_id.
CREATE UNIQUE INDEX uqp_consultation_slot_booked_order_id
  ON app.consultation_slot (booked_order_id) WHERE booked_order_id IS NOT NULL;     -- [SRC-33]
-- DD A4.8: slot terdekat yang masih kosong (US-303 AC2).
CREATE INDEX ix_consultation_slot_health_worker_id_start_at_open
  ON app.consultation_slot (health_worker_id, start_at) WHERE deleted_at IS NULL AND booked_order_id IS NULL;
-- Pelayan FK health_worker_id dan practice_schedule_id untuk semua baris (termasuk terhapus).
CREATE INDEX ix_consultation_slot_health_worker_id ON app.consultation_slot (health_worker_id);
CREATE INDEX ix_consultation_slot_practice_schedule_id
  ON app.consultation_slot (practice_schedule_id) WHERE practice_schedule_id IS NOT NULL;
COMMENT ON TABLE app.consultation_slot IS 'class:M module:tenaga_kesehatan';

REVOKE ALL ON app.consultation_slot FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.consultation_slot TO rs_app;          -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.consultation_slot TO rs_privacy_worker;
