-- db/migrations/app/20261225810000_ordering_sweep_cursor.sql
-- TD-1380 (BE mobile US-304): kursor job acuan retensi consultation_unpaid. Job sebelumnya membaca semua pesanan
-- konsultasi "Kedaluwarsa" tiap putaran; dengan kursor, pesanan yang sudah selesai (sesi berakhir dan kedua DEK sesi
-- beracuan) tidak dibaca lagi.
--
-- Modul kritis T1 (ADR-008, ADR-013 retensi): review DBA.
-- Kelas Operasional (ADR-008 "kursor sinkronisasi"; DD §0.4 STD-O, pola app.idp_event_cursor migrasi 20261120140000):
-- rs_app S/I/U/D, tanpa trigger kelas. Tanpa data pribadi: hanya nama kursor, waktu, dan ID pesanan (UUID acak).
-- position_order_id sengaja tanpa FK: kursor hanya posisi urut (updated_at, patient_order_id) di
-- ix_order_state_status_updated_at, bukan rujukan; FK menambah kunci ke patient_order tanpa manfaat.
-- Satu baris per sweep_name; dimajukan job dengan UPSERT yang tidak pernah mundur (kode). CHECK sweep_name sengaja
-- daftar tertutup: kursor baru = migrasi baru.
-- Kunci (§11.3): hanya CREATE TABLE baru, tanpa ALTER tabel yang ada; tidak ada kunci atas tabel yang sedang dipakai.
-- Sumber: DD §0.4 (STD-O), A8.14 (tabel ini); docs/05-physical-schema.md §11.2 (penjaga). Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261225810000) THEN
    RAISE EXCEPTION 'migration order: version 20261225810000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A8.14 order_sweep_cursor (O): posisi kursor job penyapu pesanan. Semua pesanan yang dipindai job sampai posisi
-- (position_updated_at, position_order_id) sudah selesai diproses.
CREATE TABLE app.order_sweep_cursor (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  sweep_name          text        NOT NULL,
  position_updated_at timestamptz NOT NULL,
  position_order_id   uuid        NOT NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_order_sweep_cursor PRIMARY KEY (id),
  CONSTRAINT uq_order_sweep_cursor_sweep_name UNIQUE (sweep_name),
  CONSTRAINT ck_order_sweep_cursor_sweep_name CHECK (sweep_name IN ('consultation_unpaid_anchor'))
);
COMMENT ON TABLE app.order_sweep_cursor IS 'class:O module:pemesanan';

REVOKE ALL ON app.order_sweep_cursor FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.order_sweep_cursor TO rs_app;
