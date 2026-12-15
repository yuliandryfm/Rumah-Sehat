-- db/migrations/app/20261215900000_integration_gateway_partner_slot.sql
-- US-1401 (kontrak Partner Integration API v1) dan US-1402 (sinkronisasi data rekanan), ADR-014 butir 3, 4, 6:
-- 1. integration_client (M, DD A18.1, modul gateway integrasi): pemetaan client_id realm Keycloak `integrasi` ke
--    rekanan, beserta rahasia penandatangan webhook terenkripsi per wadah `integration_client` (ADR-013; wadah sudah
--    ada di ck_data_key_container_type). ID rekanan selalu dari klien terautentikasi, bukan dari isi pesan (ADR-012).
-- 2. inbound_idempotency_key (O, DD A18.3): kunci idempotensi pesan masuk 7 hari bersama hash SHA-256 permintaan dan
--    respons yang dikembalikan (KEPUTUSAN-126). Kunci sama + isi sama = respons sama; isi berbeda = 3006.
-- 3. integration_error_log (L, DD A18.4): galat pesan masuk rekanan terautentikasi, tanpa nilai dari pesan rekanan
--    (detail hanya nama isian dan kode aturan). Kolom patient_order_id DD A18.4 belum dibuat: app.patient_order belum
--    ada; ditambahkan (nullable, FK) oleh task penerimaan status US-1404.
-- 4. partner_slot (M, DD A7.4, modul katalog): slot dan kuota dari sistem rekanan. USULAN (menunggu keputusan TD-90):
--    slot dikunci ke layanan rekanan lewat service_external_id (ID layanan di sistem rekanan) tanpa FK, bukan
--    partner_service_id FK->partner_service seperti DD A7.4, supaya tidak memutuskan TD-90 (A7.1 partner_service vs
--    A7.9 partner_service_offer). Pemetaan ke salah satunya ditambahkan setelah TD-90 diputuskan.
--
-- Modul kritis T1 (gateway Partner Integration API ADR-014, enkripsi ADR-013, migrasi dan hak role ADR-008): review
-- DBA. Sumber: DD §0.3-§0.6 A, A7 (kolom bersama), A7.4, A18.1, A18.3, A18.4; docs/05-physical-schema.md §1.2, §4.1,
-- §4.9, §11.2, §11.3. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at/updated_at DEFAULT now() hanya jaring pengaman, kode mengisi jam server
--   dari Clock (KEPUTUSAN-131); FK tanpa CASCADE; FK aktor tanpa index.
-- - partner_slot ditulis oleh integrasi: created_by/updated_by/deleted_by NULL (DD §0.3: pelaku integrasi), jenis
--   pelaku tercatat sebagai rekanan pengirim. Data yang dihapus rekanan di-soft delete dengan
--   delete_reason = 'removed_by_partner' (DD A7). time_zone = zona rekanan (partner.time_zone, AB-40) diisi server.
-- - external_id dan service_external_id dibatasi ke karakter aman path (huruf, angka, . _ : -), 1..64, supaya dapat
--   dipakai di path kontrak tanpa pengodean.
-- - Hak: M rs_app S, I, U tanpa DELETE (ADR-003), pekerja privasi S; O rs_app S, I, U, D (tanpa data pribadi, jadi tanpa
--   hak pekerja privasi); L rs_app S, I + trigger penolak, pekerja privasi S kolom ID/created_at/FK subjek dan D lewat
--   penjaga retensi (kategori menunggu PT-24).
-- - Kunci (§11.3): hanya CREATE TABLE/INDEX/TRIGGER baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215900000) THEN
    RAISE EXCEPTION 'migration order: version 20261215900000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. A18.1 integration_client (M): satu klien realm `integrasi` per rekanan (termasuk setiap fasyankes RME).
CREATE TABLE app.integration_client (
  id                         uuid        NOT NULL,
  created_at                 timestamptz NOT NULL DEFAULT now(),
  created_by                 uuid        NULL,
  updated_at                 timestamptz NOT NULL DEFAULT now(),
  updated_by                 uuid        NULL,
  deleted_at                 timestamptz NULL,
  deleted_by                 uuid        NULL,
  delete_reason              text        NULL,
  partner_id                 uuid        NOT NULL,
  idp_client_id              text        NOT NULL,
  webhook_signing_secret_enc bytea       NOT NULL,
  data_key_id                uuid        NOT NULL,
  secret_rotated_at          timestamptz NOT NULL,
  status                     text        NOT NULL,
  CONSTRAINT pk_integration_client PRIMARY KEY (id),
  CONSTRAINT fk_integration_client_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_integration_client_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_integration_client_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_integration_client_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  -- DEK milik wadah klien ini (DD §0.2 FK komposit wadah); satu DEK satu klien.
  CONSTRAINT fk_integration_client_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_integration_client_data_key_id UNIQUE (data_key_id),
  CONSTRAINT ck_integration_client_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_integration_client_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_integration_client_idp_client_id CHECK (idp_client_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,254}$'),
  CONSTRAINT ck_integration_client_webhook_signing_secret_enc_format CHECK (
    webhook_signing_secret_enc IS NULL
    OR (octet_length(webhook_signing_secret_enc) >= 29 AND get_byte(webhook_signing_secret_enc, 0) = 1)),
  CONSTRAINT ck_integration_client_status CHECK (status IN ('active','revoked'))
);
-- Satu klien per rekanan (DD A18.1); juga pelayan FK partner_id.
CREATE UNIQUE INDEX uqp_integration_client_partner_id
  ON app.integration_client (partner_id) WHERE deleted_at IS NULL;   -- [SRC-33]
-- Pemetaan client_id Keycloak -> rekanan di setiap permintaan (ADR-014 butir 3).
CREATE UNIQUE INDEX uqp_integration_client_idp_client_id
  ON app.integration_client (idp_client_id) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.integration_client IS 'class:M module:gateway_integrasi';

REVOKE ALL ON app.integration_client FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.integration_client TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.integration_client TO rs_privacy_worker;

-- 2. A18.3 inbound_idempotency_key (O): kunci idempotensi pesan masuk, 7 hari (ADR-014 butir 4).
CREATE TABLE app.inbound_idempotency_key (
  id                    uuid        NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  expires_at            timestamptz NOT NULL,
  integration_client_id uuid        NOT NULL,
  idempotency_key       text        NOT NULL,
  request_hash          bytea       NOT NULL,
  response_status       smallint    NOT NULL,
  response_body         jsonb       NULL,
  CONSTRAINT pk_inbound_idempotency_key PRIMARY KEY (id),
  CONSTRAINT fk_inbound_idempotency_key_integration_client_id
    FOREIGN KEY (integration_client_id) REFERENCES app.integration_client (id),
  -- Juga pelayan FK integration_client_id (DD A18.3).
  CONSTRAINT uq_inbound_idempotency_key_client_id_key UNIQUE (integration_client_id, idempotency_key),
  CONSTRAINT ck_inbound_idempotency_key_idempotency_key CHECK (idempotency_key ~ '^[!-~]{1,128}$'),
  CONSTRAINT ck_inbound_idempotency_key_request_hash CHECK (octet_length(request_hash) = 32),
  CONSTRAINT ck_inbound_idempotency_key_response_status CHECK (response_status BETWEEN 200 AND 599),
  -- Hanya objek data ADR-034 tanpa data pribadi (DD A18.3), dibatasi ukurannya sebagai pengaman.
  CONSTRAINT ck_inbound_idempotency_key_response_body CHECK (
    response_body IS NULL OR (jsonb_typeof(response_body) = 'object' AND octet_length(response_body::text) <= 16384)),
  CONSTRAINT ck_inbound_idempotency_key_expires_at CHECK (expires_at > created_at)
);
CREATE INDEX ix_inbound_idempotency_key_expires_at ON app.inbound_idempotency_key (expires_at);
COMMENT ON TABLE app.inbound_idempotency_key IS 'class:O module:gateway_integrasi alias:inbound_idem_key';

REVOKE ALL ON app.inbound_idempotency_key FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.inbound_idempotency_key TO rs_app;

-- 3. A18.4 integration_error_log (L): galat integrasi, tanpa data pribadi (review DBA S09).
CREATE TABLE app.integration_error_log (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  partner_id     uuid        NULL,
  direction      text        NOT NULL,
  message_type   text        NOT NULL,
  error_code     text        NOT NULL,
  http_status    smallint    NULL,
  detail         jsonb       NULL,
  correlation_id uuid        NOT NULL,
  CONSTRAINT pk_integration_error_log PRIMARY KEY (id),
  CONSTRAINT fk_integration_error_log_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_integration_error_log_direction CHECK (
    direction IN ('inbound','outbound_webhook','outbound_sync_check')),
  CONSTRAINT ck_integration_error_log_message_type CHECK (message_type ~ '^[a-z][a-z0-9_]{0,63}$'),
  -- Kode respons ADR-034 (docs/05-response-codes.md).
  CONSTRAINT ck_integration_error_log_error_code CHECK (error_code ~ '^[0-9]{4}$'),
  CONSTRAINT ck_integration_error_log_http_status CHECK (http_status IS NULL OR http_status BETWEEN 100 AND 599),
  -- Daftar izin per error_code dijaga aplikasi (nama isian dan kode aturan, tanpa nilai); ukurannya di sini.
  CONSTRAINT ck_integration_error_log_detail CHECK (
    detail IS NULL OR (jsonb_typeof(detail) = 'object' AND octet_length(detail::text) <= 4096))
);
CREATE INDEX ix_integration_error_log_partner_id_created_at
  ON app.integration_error_log (partner_id, created_at);
COMMENT ON TABLE app.integration_error_log IS 'class:L module:gateway_integrasi alias:integration_err_log log_category:pending_pt_24';

REVOKE ALL ON app.integration_error_log FROM PUBLIC;
GRANT SELECT, INSERT ON app.integration_error_log TO rs_app;
GRANT SELECT (id, created_at, partner_id) ON app.integration_error_log TO rs_privacy_worker;
GRANT DELETE ON app.integration_error_log TO rs_privacy_worker;   -- dibatasi trigger penjaga

CREATE TRIGGER tg_integration_error_log_reject_update
  BEFORE UPDATE ON app.integration_error_log
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_integration_error_log_reject_truncate
  BEFORE TRUNCATE ON app.integration_error_log
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_integration_error_log_guard_delete
  BEFORE DELETE ON app.integration_error_log
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('pending_pt_24', 'created_at', '{}', 'rs_privacy_worker');

-- 4. A7.4 partner_slot (M): slot dan kuota dari sistem rekanan, instan + zona rekanan (ADR-017 butir 3).
CREATE TABLE app.partner_slot (
  id                  uuid        NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  updated_by          uuid        NULL,
  deleted_at          timestamptz NULL,
  deleted_by          uuid        NULL,
  delete_reason       text        NULL,
  partner_id          uuid        NOT NULL,
  service_external_id text        NOT NULL,
  external_id         text        NOT NULL,
  start_at            timestamptz NOT NULL,
  end_at              timestamptz NOT NULL,
  time_zone           text        NOT NULL,
  capacity            integer     NULL,
  available_count     integer     NULL,
  synced_at           timestamptz NOT NULL,
  CONSTRAINT pk_partner_slot PRIMARY KEY (id),
  CONSTRAINT fk_partner_slot_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_slot_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_slot_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_slot_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_partner_slot_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_slot_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_slot_external_id CHECK (external_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$'),
  CONSTRAINT ck_partner_slot_service_external_id CHECK (service_external_id ~ '^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$'),
  CONSTRAINT ck_partner_slot_period CHECK (end_at > start_at),
  CONSTRAINT ck_partner_slot_time_zone_length CHECK (char_length(time_zone) BETWEEN 1 AND 64),
  CONSTRAINT ck_partner_slot_capacity CHECK (capacity IS NULL OR capacity >= 0),
  CONSTRAINT ck_partner_slot_available_count CHECK (available_count IS NULL OR available_count >= 0),
  CONSTRAINT ck_partner_slot_available_within_capacity CHECK (
    capacity IS NULL OR available_count IS NULL OR available_count <= capacity)
);
-- Satu slot aktif per ID rekanan (DD A7.4); juga pelayan FK partner_id.
CREATE UNIQUE INDEX uqp_partner_slot_partner_id_external_id
  ON app.partner_slot (partner_id, external_id) WHERE deleted_at IS NULL;   -- [SRC-33]
-- Slot per layanan rekanan menurut waktu (pengganti ix (partner_service_id, start_at) DD A7.4 selama TD-90 terbuka);
-- juga snapshot per layanan.
CREATE INDEX ix_partner_slot_partner_id_service_external_id_start_at
  ON app.partner_slot (partner_id, service_external_id, start_at) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.partner_slot IS 'class:M module:katalog';

REVOKE ALL ON app.partner_slot FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_slot TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_slot TO rs_privacy_worker;
