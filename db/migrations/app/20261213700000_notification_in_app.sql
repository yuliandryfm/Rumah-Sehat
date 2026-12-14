-- db/migrations/app/20261213700000_notification_in_app.sql
-- US-1001 slice 3 (AC1 kanal "di dalam aplikasi", AC4 kotak notifikasi; CR-007): tabel DD A15.1 in_app_notification
-- dan A15.2 in_app_notification_read (keduanya kelas L) + hak role.
--
-- Modul kritis T1 (file migrasi skema dan hak role, ADR-008): review DBA. Sumber: docs/04-data-dictionary.md §0.3
-- (STD-L), §0.6 A (hak kelas L), A15.1, A15.2; docs/05-physical-schema.md §1.2, §4.1, §4.9 (templat L), §11.2,
-- §11.3; ADR-016 butir 5 (isi kotak notifikasi kelas Log, status dibaca di tabel terpisah); KEPUTUSAN-42 (kode
-- templat dan parameter, bukan teks jadi); PRD US-1001 AC2 (AB-73), AC4. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002, dibuat aplikasi); created_at DEFAULT now() hanya jaring pengaman: kode mengisi
--   jam server dari Clock (KEPUTUSAN-131). Urutan kotak notifikasi = created_at DESC, id DESC.
-- - params hanya objek JSON berisi ID dan nilai non-pribadi, tanpa data kesehatan rinci (AB-73, US-1001 AC2); dijaga
--   di aplikasi (kejadian dari daftar tertutup) dan dibatasi ukurannya di sini sebagai pengaman.
-- - Kode kejadian, templat, dan jenis tujuan dibatasi format kode (huruf kecil, angka, garis bawah), bukan daftar
--   tertutup: daftar kejadian matriks EP-10 bertambah per slice tanpa migrasi; daftar tertutupnya di kode
--   (notification::domain). Tujuan ketuk (target_type, target_id) keduanya terisi atau keduanya kosong.
-- - Status dibaca = baris baru di in_app_notification_read (UQ per notifikasi; ADR-016 butir 5), tidak pernah UPDATE.
--   Kepemilikan dibaca lewat notifikasinya (recipient_account_id), sehingga tabel baca tidak menyimpan akun.
-- - Kelas L (DD §0.6 A, pola consent_record): rs_app S, I; UPDATE dan TRUNCATE ditolak trigger; DELETE hanya pekerja
--   privasi lewat penjaga retensi. Kategori retensi menunggu PT-24 (log_category:pending_pt_24), sehingga selama
--   kebijakan belum ada semua DELETE ditolak. Pekerja privasi: SELECT id, created_at, dan FK subjek saja.
-- - Index DD A15.1 ix (recipient_account_id, created_at DESC) diperluas dengan id DESC (pemecah seri cursor, pola
--   A16.1). FK in_app_notification_read -> in_app_notification tercakup UQ-nya.
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER baru; FK ke account mengambil SHARE ROW EXCLUSIVE sesaat pada
--   tabel induk (tanpa pemindaian).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261213700000) THEN
    RAISE EXCEPTION 'migration order: version 20261213700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A15.1 in_app_notification (L): isi kotak notifikasi satu akun penerima.
CREATE TABLE app.in_app_notification (
  id                   uuid        NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  recipient_account_id uuid        NOT NULL,
  event_type           text        NOT NULL,
  template_code        text        NOT NULL,
  params               jsonb       NOT NULL,
  target_type          text        NULL,
  target_id            uuid        NULL,
  CONSTRAINT pk_in_app_notification PRIMARY KEY (id),
  CONSTRAINT fk_in_app_notification_recipient_account_id
    FOREIGN KEY (recipient_account_id) REFERENCES app.account (id),
  CONSTRAINT ck_in_app_notification_event_type CHECK (event_type ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_in_app_notification_template_code CHECK (template_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_in_app_notification_target_type CHECK (target_type IS NULL OR target_type ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_in_app_notification_target CHECK ((target_type IS NULL) = (target_id IS NULL)),
  -- Hanya ID dan nilai non-pribadi (AB-73): objek kecil, bukan teks bebas.
  CONSTRAINT ck_in_app_notification_params CHECK (jsonb_typeof(params) = 'object' AND octet_length(params::text) <= 1024)
);
CREATE INDEX ix_in_app_notification_recipient_account_id_created_at
  ON app.in_app_notification (recipient_account_id, created_at DESC, id DESC);
COMMENT ON TABLE app.in_app_notification IS 'class:L module:notifikasi log_category:pending_pt_24';

REVOKE ALL ON app.in_app_notification FROM PUBLIC;
GRANT SELECT, INSERT ON app.in_app_notification TO rs_app;
GRANT SELECT (id, created_at, recipient_account_id) ON app.in_app_notification TO rs_privacy_worker;
GRANT DELETE ON app.in_app_notification TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_in_app_notification_reject_update
  BEFORE UPDATE ON app.in_app_notification
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_in_app_notification_reject_truncate
  BEFORE TRUNCATE ON app.in_app_notification
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_in_app_notification_guard_delete
  BEFORE DELETE ON app.in_app_notification
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');

-- A15.2 in_app_notification_read (L): penanda sudah dibaca; created_at = waktu dibaca.
CREATE TABLE app.in_app_notification_read (
  id                     uuid        NOT NULL,
  created_at             timestamptz NOT NULL DEFAULT now(),
  in_app_notification_id uuid        NOT NULL,
  CONSTRAINT pk_in_app_notification_read PRIMARY KEY (id),
  CONSTRAINT fk_in_app_notification_read_in_app_notification_id
    FOREIGN KEY (in_app_notification_id) REFERENCES app.in_app_notification (id),
  CONSTRAINT uq_in_app_notification_read_in_app_notification_id UNIQUE (in_app_notification_id)
);
COMMENT ON TABLE app.in_app_notification_read IS 'class:L module:notifikasi log_category:pending_pt_24';

REVOKE ALL ON app.in_app_notification_read FROM PUBLIC;
GRANT SELECT, INSERT ON app.in_app_notification_read TO rs_app;
GRANT SELECT (id, created_at, in_app_notification_id) ON app.in_app_notification_read TO rs_privacy_worker;
GRANT DELETE ON app.in_app_notification_read TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_in_app_notification_read_reject_update
  BEFORE UPDATE ON app.in_app_notification_read
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_in_app_notification_read_reject_truncate
  BEFORE TRUNCATE ON app.in_app_notification_read
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_in_app_notification_read_guard_delete
  BEFORE DELETE ON app.in_app_notification_read
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');
