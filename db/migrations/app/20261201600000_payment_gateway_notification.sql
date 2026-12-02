-- US-802 slice 1 (CR-047 gelombang 1): log notifikasi payment gateway yang SUDAH terverifikasi keasliannya
-- (DD A12.4, ADR-015 butir 5, NFR-INT-04). Notifikasi dengan tanda tangan tidak valid tidak disimpan di sini,
-- tetapi dicatat di security log (ADR-010). Isi disimpan tanpa rahasia dan tanpa data pembayar (KEPUTUSAN-42):
-- hanya field dari daftar izin adaptor (KEPUTUSAN-693). Pemrosesan menjadi penerimaan dana (payment_receipt)
-- dikerjakan job di slice berikutnya; satu notifikasi paling banyak satu penerimaan.
--
-- Kelas L (DD §0.6 A): rs_app hanya SELECT + INSERT; UPDATE dan TRUNCATE ditolak trigger; DELETE hanya pekerja
-- privasi lewat penjaga retensi. Kategori retensi menunggu PT-24 (pola consent_record), sehingga selama
-- kebijakan belum ada, semua DELETE ditolak.
-- Modul kritis T1 (pembayaran; file migrasi skema dan hak role database): review DBA + keamanan. Expand murni
-- (§11.3): hanya tabel baru. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261201600000) THEN
    RAISE EXCEPTION 'migration order: version 20261201600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.payment_gateway_notification (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  gateway_event_id    text        NOT NULL,
  event_type          text        NOT NULL,
  gateway_payment_ref text        NULL,
  amount_idr          bigint      NULL,
  payload_sanitized   jsonb       NOT NULL,
  CONSTRAINT pk_payment_gateway_notification PRIMARY KEY (id),
  -- Notifikasi berulang hanya disimpan dan diproses sekali (US-802 AC2, KU-05). Nilai = awalan penyedia +
  -- ID kejadian penyedia (KEPUTUSAN-694), misalnya `doku:<Request-Id>`.
  CONSTRAINT uq_payment_gateway_notification_gateway_event_id UNIQUE (gateway_event_id),
  CONSTRAINT ck_payment_gateway_notification_gateway_event_id
    CHECK (char_length(gateway_event_id) BETWEEN 1 AND 160),
  CONSTRAINT ck_payment_gateway_notification_event_type
    CHECK (event_type IN ('payment_succeeded', 'payment_failed', 'unrecognized')),
  CONSTRAINT ck_payment_gateway_notification_gateway_payment_ref
    CHECK (gateway_payment_ref IS NULL OR char_length(gateway_payment_ref) BETWEEN 1 AND 128),
  CONSTRAINT ck_payment_gateway_notification_amount_idr CHECK (amount_idr IS NULL OR amount_idr >= 0),
  CONSTRAINT ck_payment_gateway_notification_payload_sanitized
    CHECK (jsonb_typeof(payload_sanitized) = 'object')
);
-- Pencocokan notifikasi ke percobaan pembayaran (DD A12.4).
CREATE INDEX ix_payment_gateway_notification_gateway_payment_ref
  ON app.payment_gateway_notification (gateway_payment_ref);
COMMENT ON TABLE app.payment_gateway_notification IS 'class:L module:pembayaran log_category:pending_pt_24';

REVOKE ALL ON app.payment_gateway_notification FROM PUBLIC;
GRANT SELECT, INSERT ON app.payment_gateway_notification TO rs_app;
GRANT SELECT (id, created_at) ON app.payment_gateway_notification TO rs_privacy_worker;
GRANT DELETE ON app.payment_gateway_notification TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_payment_gateway_notification_reject_update
  BEFORE UPDATE ON app.payment_gateway_notification
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_payment_gateway_notification_reject_truncate
  BEFORE TRUNCATE ON app.payment_gateway_notification
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
-- created_at = jam server saat INSERT untuk semua role (pola consent_record): acuan retensi dan rekonsiliasi
-- tidak dapat diisi mundur atau maju.
CREATE FUNCTION app.fn_payment_gateway_notification_server_time()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  NEW.created_at := now();
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_payment_gateway_notification_server_time() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_payment_gateway_notification_server_time() IS
  'Waktu terima notifikasi selalu jam server saat INSERT (review DBA US-802 slice 1)';

CREATE TRIGGER tg_payment_gateway_notification_server_time
  BEFORE INSERT ON app.payment_gateway_notification
  FOR EACH ROW EXECUTE FUNCTION app.fn_payment_gateway_notification_server_time();
CREATE TRIGGER tg_payment_gateway_notification_guard_delete
  BEFORE DELETE ON app.payment_gateway_notification
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');
