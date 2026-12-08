-- db/migrations/app/20261208200000_participant_import_batch.sql
-- CR-051 P5 "US-1907 ke daftar peserta perusahaan: backend" (DD A20 baris participant_import_batch, KEPUTUSAN-256,
-- KEPUTUSAN-1419, KEPUTUSAN-1431, KEPUTUSAN-1433). Satu tabel modul korporat: participant_import_batch (L), catatan
-- impor peserta yang DIKONFIRMASI HR: siapa, perusahaan mana, grup tujuan (opsional), dan jumlah per hasil baris.
-- Tanpa isi baris, tanpa nama berkas, tanpa ukuran berkas (US-1907 AC2, AC7; ADR-028 butir 6).
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; impor data peserta; ADR-003, ADR-008,
-- ADR-028): review DBA. Sumber: DD A20 + §0.6 A (kelas L); docs/05-physical-schema.md §1.2, §4.1, §4.11, §11.2;
-- CR-051 §6.1 ("Rujukan Pesanan diganti corporate_participant_group_id"). Maju saja (ADR-019).
--
-- Ketentuan:
-- - Rancangan DD A20 menyebut "status" dan tabel pratinjau participant_import_row (O, terenkripsi). Rancangan P5
--   (usulan, menunggu persetujuan sebagai adendum ADR-028 butir 6): pratinjau TIDAK disimpan; berkas dikirim ulang
--   saat konfirmasi dan dibandingkan lewat sidik pratinjau, sehingga baris pratinjau dan berkas mentah tidak pernah ada
--   di server. Akibatnya setiap baris tabel ini adalah impor yang sudah dikonfirmasi (tanpa kolom status) dan
--   participant_import_row tidak dibuat.
-- - id = kunci idempotensi dari klien (UUIDv7, KU-05): kiriman ulang dengan id, perusahaan, grup, dan isi yang sama
--   mendapat hasil yang sama; selain itu 409 3006. request_sha256 = SHA-256 berdomain atas grup tujuan dan byte berkas,
--   HANYA untuk pembanding kiriman ulang (bukan isi; tidak dapat dibalik menjadi data peserta).
-- - Isolasi tenant di lapisan aplikasi (CorporateScope), TANPA RLS (ADR-012 butir 5, ADR-028 butir 1). Grup tujuan
--   memakai FK komposit (grup, perusahaan) ke UQ (id, corporate_client_id) grup, sehingga batch tidak pernah dapat
--   menunjuk grup perusahaan lain (grup NULL = tanpa grup tujuan; FK komposit MATCH SIMPLE tidak diperiksa).
-- - Jumlah: row_count = baris data tidak kosong di berkas = created + matched + invalid + duplicate; added_to_group
--   hanya bila ada grup tujuan dan paling banyak created + matched; minimal ada satu perubahan (peserta baru atau
--   anggota grup baru), karena impor tanpa perubahan ditolak aplikasi.
-- - Kelas L (DD §0.6 A, pola payment_gateway_notification): rs_app S, I; UPDATE dan TRUNCATE ditolak trigger; DELETE
--   hanya pekerja privasi lewat penjaga retensi. Kategori retensi menunggu PT-24, sehingga selama kebijakan belum ada
--   semua DELETE ditolak. created_at selalu jam server saat INSERT (acuan retensi).
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/FUNCTION/TRIGGER baru; FK ke account, corporate_client, dan
--   corporate_participant_group mengambil SHARE ROW EXCLUSIVE sesaat pada tabel induk (tanpa pemindaian).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261208200000) THEN
    RAISE EXCEPTION 'migration order: version 20261208200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.participant_import_batch (
  id                             uuid        NOT NULL,
  created_at                     timestamptz NOT NULL DEFAULT now(),
  created_by                     uuid        NOT NULL,
  corporate_client_id            uuid        NOT NULL,
  corporate_participant_group_id uuid        NULL,
  request_sha256                 bytea       NOT NULL,
  row_count                      integer     NOT NULL,
  created_count                  integer     NOT NULL,
  matched_count                  integer     NOT NULL,
  added_to_group_count           integer     NOT NULL,
  invalid_count                  integer     NOT NULL,
  duplicate_count                integer     NOT NULL,
  CONSTRAINT pk_participant_import_batch PRIMARY KEY (id),
  CONSTRAINT fk_participant_import_batch_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_participant_import_batch_corporate_client_id
    FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client (id),
  -- Grup tujuan milik perusahaan yang sama (CR-051 US-1907 AC14).
  CONSTRAINT fk_participant_import_batch_group_id_client_id
    FOREIGN KEY (corporate_participant_group_id, corporate_client_id)
    REFERENCES app.corporate_participant_group (id, corporate_client_id),
  CONSTRAINT ck_participant_import_batch_request_sha256 CHECK (octet_length(request_sha256) = 32),
  CONSTRAINT ck_participant_import_batch_counts_nonnegative CHECK (row_count >= 1 AND created_count >= 0
    AND matched_count >= 0 AND added_to_group_count >= 0 AND invalid_count >= 0 AND duplicate_count >= 0),
  CONSTRAINT ck_participant_import_batch_counts_sum CHECK (
    row_count = created_count + matched_count + invalid_count + duplicate_count),
  CONSTRAINT ck_participant_import_batch_added_to_group CHECK (
    added_to_group_count <= created_count + matched_count
    AND (corporate_participant_group_id IS NOT NULL OR added_to_group_count = 0)),
  CONSTRAINT ck_participant_import_batch_has_effect CHECK (created_count + added_to_group_count >= 1)
);
-- Pelayan FK (perusahaan, pengunggah, grup tujuan).
CREATE INDEX ix_participant_import_batch_corporate_client_id
  ON app.participant_import_batch (corporate_client_id);
CREATE INDEX ix_participant_import_batch_created_by
  ON app.participant_import_batch (created_by);
CREATE INDEX ix_participant_import_batch_corporate_participant_group_id
  ON app.participant_import_batch (corporate_participant_group_id) WHERE corporate_participant_group_id IS NOT NULL;
COMMENT ON TABLE app.participant_import_batch IS 'class:L module:korporat log_category:pending_pt_24';

REVOKE ALL ON app.participant_import_batch FROM PUBLIC;
GRANT SELECT, INSERT ON app.participant_import_batch TO rs_app;
GRANT SELECT (id, created_at) ON app.participant_import_batch TO rs_privacy_worker;
GRANT DELETE ON app.participant_import_batch TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_participant_import_batch_reject_update
  BEFORE UPDATE ON app.participant_import_batch
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_participant_import_batch_reject_truncate
  BEFORE TRUNCATE ON app.participant_import_batch
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE FUNCTION app.fn_participant_import_batch_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_participant_import_batch_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_participant_import_batch_server_time() IS
  'Waktu konfirmasi impor peserta selalu jam server saat INSERT (acuan retensi, CR-051 P5)';
CREATE TRIGGER tg_participant_import_batch_server_time
  BEFORE INSERT ON app.participant_import_batch
  FOR EACH ROW EXECUTE FUNCTION app.fn_participant_import_batch_server_time();
CREATE TRIGGER tg_participant_import_batch_guard_delete
  BEFORE DELETE ON app.participant_import_batch
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');
