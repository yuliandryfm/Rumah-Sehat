-- db/migrations/app/20261229500000_consultation_attendance_event.sql
-- US-305 AC1 / US-306 AC1 (bagian aplikasi pasien): waktu bergabung peserta sesi konsultasi dicatat server saat klien
-- membuka ruang sesi lewat API, sesudah waktu mulai tiba (PRD §3.5, ADR-016 butir 3). Dasar status "Berlangsung" (pihak
-- pertama bergabung, ADR-038 tabel transisi `confirmed -> in_progress` aktor `system`) dan kelak batas ketidakhadiran
-- PB-02/PB-03 (US-307).
--
-- Isi: tabel `consultation_attendance_event` (T, DD A9.2) milik modul Konsultasi. Satu baris = satu kejadian bergabung
-- atau keluar satu peserta. `created_at` diisi aplikasi dengan jam server aplikasi yang sama dengan event status
-- pesanan (TD-2520), bukan jam perangkat. Tidak ada kolom isi chat, token, atau data pribadi selain rujukan akun.
--
-- Ketentuan:
-- - Kelas T (ADR-004): rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE. Tanpa kolom "Anonimkan" dan tanpa data
--   pribadi langsung (rujukan akun saja), sehingga pekerja privasi tidak diberi hak (DD §0.6 A kelas T: hak pekerja
--   privasi hanya untuk kolom isi).
-- - CHECK peran dan jenis kejadian sesuai DD A9.2. Peran `health_worker` dan jenis `left` sudah diizinkan skema supaya
--   bagian aplikasi tenaga kesehatan (US-305/US-306) dan keluar ruang tidak butuh ALTER, tetapi belum ditulis kode.
-- - Index `(consultation_session_id, participant_role, created_at)` (DD A9.2): "bergabung pertama per peran" dan
--   pelayan FK sesi (kolom terdepan). Index terpisah `(account_id)` = pelayan FK akun.
-- - Kunci DDL (§11.3): tabel baru, tanpa perubahan tabel lain.
--
-- Modul kritis T1 (file migrasi dan hak role ADR-008): review DBA. Maju saja (ADR-019). Sumber:
-- docs/04-data-dictionary.md A9.2, §0.2, §0.6 A; docs/05-physical-schema.md §4.1, §11.2-§11.4; ADR-016 butir 3;
-- ADR-038 butir 2.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229500000) THEN
    RAISE EXCEPTION 'migration order: version 20261229500000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.consultation_attendance_event (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  created_by              uuid        NULL,
  consultation_session_id uuid        NOT NULL,
  participant_role        text        NOT NULL,
  account_id              uuid        NOT NULL,
  event_type              text        NOT NULL,
  CONSTRAINT pk_consultation_attendance_event PRIMARY KEY (id),
  CONSTRAINT fk_consultation_attendance_event_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_consultation_attendance_event_consultation_session_id
    FOREIGN KEY (consultation_session_id) REFERENCES app.consultation_session (id),
  CONSTRAINT fk_consultation_attendance_event_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT ck_consultation_attendance_event_participant_role CHECK (participant_role IN ('patient','health_worker')),
  CONSTRAINT ck_consultation_attendance_event_event_type CHECK (event_type IN ('joined','left'))
);
CREATE INDEX ix_consultation_attendance_event_session_role_created_at
  ON app.consultation_attendance_event (consultation_session_id, participant_role, created_at);
CREATE INDEX ix_consultation_attendance_event_account_id
  ON app.consultation_attendance_event (account_id);   -- pelayan FK
COMMENT ON TABLE app.consultation_attendance_event IS 'class:T module:konsultasi';

REVOKE ALL ON app.consultation_attendance_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.consultation_attendance_event TO rs_app;

CREATE TRIGGER tg_consultation_attendance_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.consultation_attendance_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_consultation_attendance_event_reject_truncate
  BEFORE TRUNCATE ON app.consultation_attendance_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
