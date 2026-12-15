-- db/migrations/app/20261216100000_integration_gateway_outbound.sql
-- US-1403 (pengiriman pesanan dan pembatalan ke rekanan) dan pemeriksaan sinkron sebelum bayar (ADR-014 butir 2-5, AB-15,
-- KEPUTUSAN-62): infrastruktur keluar gateway integrasi.
-- 1. partner_endpoint (M, DD A18.2, modul gateway integrasi): URL webhook dan URL pemeriksaan ketersediaan sinkron milik
--    rekanan. HTTPS wajib (ADR-014 butir 3); pemeriksaan SSRF lengkap (alamat hasil resolve publik, koneksi diikat ke
--    alamat tervalidasi, redirect tidak diikuti) ada di aplikasi saat disimpan dan saat dipanggil (M-19, INT-09).
-- 2. integration_outbox (O, DD A19.2, modul platform; coding-standards §1.3 "outbox integrasi lewat modul platform"):
--    pesan keluar ke rekanan, minimal sekali dengan event_id unik (ADR-014 butir 4). Isi pesan TIDAK disimpan: hanya
--    rujukan (jenis pesan + entitas, coding-standards §5.2; review DBA B04), disusun saat pengiriman. Penyimpangan dari
--    DD A19.2 (usulan): (a) tanpa patient_order_id, payload_enc, dan data_key_id: app.patient_order belum ada dan belum
--    ada jenis pesan yang perlu isi beku; ditambahkan task pemakai pertama (US-402) bila diperlukan; (b) tambahan
--    correlation_id (coding-standards §4.2: ID korelasi ikut tersimpan di baris outbox dan header panggilan keluar).
--    Baris delivered/abandoned dipertahankan sampai job pembersih (usulan TD) supaya pemanggil dapat membaca hasil akhir.
-- 3. outbound_delivery_attempt (L, DD A18.5, modul gateway integrasi): setiap percobaan pengiriman, tanpa isi pesan.
--    Tanpa patient_order_id (app.patient_order belum ada; ditambahkan bersama US-402).
--
-- Modul kritis T1 (gateway Partner Integration API ADR-014, migrasi dan hak role ADR-008): review DBA. Sumber: DD §0.3-
-- §0.6 A, A18.2, A18.5, A19.2; docs/05-physical-schema.md §1.2, §4.1, §4.9, §11.2, §11.3. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at/updated_at DEFAULT now() hanya jaring pengaman, kode mengisi jam server
--   dari Clock (KEPUTUSAN-131); FK tanpa CASCADE; FK aktor tanpa index.
-- - Hak: M rs_app S, I, U tanpa DELETE (ADR-003), pekerja privasi S; O rs_app S, I, U, D (tanpa data pribadi); L rs_app
--   S, I + trigger penolak, pekerja privasi S kolom ID/created_at/FK subjek dan D lewat penjaga retensi (PT-24).
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261216100000) THEN
    RAISE EXCEPTION 'migration order: version 20261216100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A18.2 partner_endpoint (M): satu URL aktif per rekanan per jenis.
CREATE TABLE app.partner_endpoint (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  partner_id    uuid        NOT NULL,
  endpoint_kind text        NOT NULL,
  url           text        NOT NULL,
  is_active     boolean     NOT NULL,
  CONSTRAINT pk_partner_endpoint PRIMARY KEY (id),
  CONSTRAINT fk_partner_endpoint_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_endpoint_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_endpoint_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_endpoint_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_partner_endpoint_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_endpoint_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_endpoint_endpoint_kind CHECK (endpoint_kind IN ('webhook','availability_check')),
  -- HTTPS wajib, tanpa spasi/kontrol, tanpa info pengguna dan fragmen (ADR-014 butir 3); sisanya diperiksa aplikasi.
  CONSTRAINT ck_partner_endpoint_url CHECK (
    char_length(url) BETWEEN 9 AND 2048 AND url ~ '^https://[!-~]+$' AND position('@' IN url) = 0
    AND position('#' IN url) = 0)
);
-- Satu URL per rekanan per jenis (DD A18.2); juga pelayan FK partner_id.
CREATE UNIQUE INDEX uqp_partner_endpoint_partner_id_endpoint_kind
  ON app.partner_endpoint (partner_id, endpoint_kind) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.partner_endpoint IS 'class:M module:gateway_integrasi';

REVOKE ALL ON app.partner_endpoint FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_endpoint TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_endpoint TO rs_privacy_worker;

-- 2. A19.2 integration_outbox (O): pesan keluar ke rekanan, minimal sekali (ADR-014 butir 4).
CREATE TABLE app.integration_outbox (
  id              uuid        NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  event_id        uuid        NOT NULL,
  partner_id      uuid        NOT NULL,
  message_type    text        NOT NULL,
  entity_type     text        NOT NULL,
  entity_id       uuid        NOT NULL,
  available_at    timestamptz NOT NULL,
  attempt_count   smallint    NOT NULL,
  deadline_at     timestamptz NULL,
  first_failed_at timestamptz NULL,
  status          text        NOT NULL,
  correlation_id  uuid        NOT NULL,
  CONSTRAINT pk_integration_outbox PRIMARY KEY (id),
  CONSTRAINT uq_integration_outbox_event_id UNIQUE (event_id),
  CONSTRAINT fk_integration_outbox_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_integration_outbox_message_type CHECK (message_type ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_integration_outbox_entity_type CHECK (entity_type ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_integration_outbox_attempt_count CHECK (attempt_count >= 0),
  CONSTRAINT ck_integration_outbox_status CHECK (status IN ('pending','delivered','abandoned'))
);
-- Pengambilan pesan jatuh tempo (DD A19.2).
CREATE INDEX ix_integration_outbox_status_available_at ON app.integration_outbox (status, available_at);
-- Pelayan FK partner_id (§4.9).
CREATE INDEX ix_integration_outbox_partner_id ON app.integration_outbox (partner_id);
COMMENT ON TABLE app.integration_outbox IS 'class:O module:platform';

REVOKE ALL ON app.integration_outbox FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.integration_outbox TO rs_app;

-- 3. A18.5 outbound_delivery_attempt (L): setiap percobaan pengiriman keluar, tanpa isi pesan.
CREATE TABLE app.outbound_delivery_attempt (
  id           uuid        NOT NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  event_id     uuid        NOT NULL,
  partner_id   uuid        NOT NULL,
  message_type text        NOT NULL,
  attempt_no   smallint    NOT NULL,
  outcome      text        NOT NULL,
  http_status  smallint    NULL,
  CONSTRAINT pk_outbound_delivery_attempt PRIMARY KEY (id),
  CONSTRAINT fk_outbound_delivery_attempt_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_outbound_delivery_attempt_message_type CHECK (message_type ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_outbound_delivery_attempt_attempt_no CHECK (attempt_no >= 1),
  CONSTRAINT ck_outbound_delivery_attempt_outcome CHECK (outcome IN ('delivered','rejected','timeout','error')),
  CONSTRAINT ck_outbound_delivery_attempt_http_status CHECK (http_status IS NULL OR http_status BETWEEN 100 AND 599)
);
CREATE INDEX ix_outbound_delivery_attempt_event_id ON app.outbound_delivery_attempt (event_id);
CREATE INDEX ix_outbound_delivery_attempt_partner_id_created_at
  ON app.outbound_delivery_attempt (partner_id, created_at);
COMMENT ON TABLE app.outbound_delivery_attempt IS 'class:L module:gateway_integrasi alias:outbound_attempt log_category:pending_pt_24';

REVOKE ALL ON app.outbound_delivery_attempt FROM PUBLIC;
GRANT SELECT, INSERT ON app.outbound_delivery_attempt TO rs_app;
GRANT SELECT (id, created_at, partner_id) ON app.outbound_delivery_attempt TO rs_privacy_worker;
GRANT DELETE ON app.outbound_delivery_attempt TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_outbound_delivery_attempt_reject_update
  BEFORE UPDATE ON app.outbound_delivery_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_outbound_delivery_attempt_reject_truncate
  BEFORE TRUNCATE ON app.outbound_delivery_attempt
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_outbound_delivery_attempt_guard_delete
  BEFORE DELETE ON app.outbound_delivery_attempt
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');
