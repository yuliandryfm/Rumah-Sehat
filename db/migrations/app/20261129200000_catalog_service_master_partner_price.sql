-- db/migrations/app/20261129200000_catalog_service_master_partner_price.sql
-- CR-047 C8 (CR-023, KEPUTUSAN-547/548): master jenis layanan, pilihan layanan oleh rekanan, dan harga rekanan per
-- layanan yang diisi staf Ruang Sehat lewat Backoffice. Tabel: partner (A5.1), margin_rule (A6.1) sebagai dependensi,
-- service_type, partner_service_offer, partner_service_price (A7.8-A7.10, baru).
--
-- Modul kritis T1 (harga dan margin, file migrasi skema dan hak role database; ADR-003, ADR-008, ADR-012,
-- ADR-015): review DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md §0.3-§0.6 A, §0.8 (pola berlaku-mulai), A5.1, A6.1, A7.8-A7.10 (task ini);
-- docs/05-physical-schema.md §1, §4.1, §4.2, §4.11, §11.2; PRD US-205 AC1, US-809 AC1/AC3, US-1905 AC1-AC3, AB-10,
-- AB-11a, AB-80; docs/cr/CR-047-bo-korporat-fase-1.md §18. Maju saja (ADR-019).
--
-- Ketentuan:
-- - id tanpa nilai bawaan (ADR-002); created_at/updated_at DEFAULT now(); FK tanpa CASCADE; FK aktor tanpa index.
-- - Hak hanya ke role grup; Master tanpa DELETE (ADR-003), TRUNCATE tidak diberikan.
-- - partner dibuat persis A5.1 (ditambah anonymized_at untuk kolom "Anonimkan" contact_phone/contact_email, pola
--   corporate_member). Pendaftaran rekanan (US-205) menulis tabel ini di task-nya; C8 hanya membaca.
-- - margin_rule dibuat persis A6.1 dengan pola §0.8 (trigger kunci baris berlaku dan larangan menanggalmundurkan).
--   Tidak ada nilai awal: besaran margin [TIDAK DIKETAHUI] (PT-17, PT-62); tanpa baris = rekanan tidak tampil
--   di katalog (US-809 AC3, gagal-tertutup). Endpoint tulis milik US-809.
-- - partner_service_price memakai pola §0.8: perubahan harga = baris baru; baris yang sudah berlaku tidak dapat
--   diubah atau dihapus lunak (trigger); riwayat tersedia tanpa membaca audit. Harga rekanan per paket (KEPUTUSAN-575);
--   peserta minimum dan maksimum per paket ada di baris yang sama (KEPUTUSAN-576), berubah bersama harga.
-- - Harga dibatasi 0 .. 999999999999 (batas nilai Rupiah di pustaka audit, supaya E-14 dapat mencatat nilainya).
-- - package_kind NULL = bukan paket korporat; nilai non-NULL dari DD A20 corporate_package.package_kind.
-- - Expand murni (§11.3): hanya tabel baru.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261129200000) THEN
    RAISE EXCEPTION 'migration order: version 20261129200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A5.1 partner (M): klinik, lab, toko kecantikan, toko alat kesehatan, atau apotek rekanan.
CREATE TABLE app.partner (
  id                            uuid          NOT NULL,
  created_at                    timestamptz   NOT NULL DEFAULT now(),
  created_by                    uuid          NULL,
  updated_at                    timestamptz   NOT NULL DEFAULT now(),
  updated_by                    uuid          NULL,
  deleted_at                    timestamptz   NULL,
  deleted_by                    uuid          NULL,
  delete_reason                 text          NULL,
  anonymized_at                 timestamptz   NULL,
  legal_name                    text          NOT NULL,
  display_name                  text          NOT NULL,
  partner_type                  text          NOT NULL,
  address_line                  text          NOT NULL,
  province_code                 text          NULL,
  city_code                     text          NULL,
  district_code                 text          NULL,
  province_name                 text          NOT NULL,
  city_name                     text          NOT NULL,
  postal_code                   text          NULL,
  latitude                      numeric(9,6)  NULL,
  longitude                     numeric(9,6)  NULL,
  time_zone                     text          NOT NULL,
  contact_phone                 text          NULL,
  contact_email                 text          NULL,
  system_source                 text          NOT NULL,
  lifecycle_status              text          NOT NULL,
  status_reason                 text          NULL,
  integration_status            text          NOT NULL,
  integration_status_changed_at timestamptz   NOT NULL,
  CONSTRAINT pk_partner PRIMARY KEY (id),
  CONSTRAINT fk_partner_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_partner_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_partner_type CHECK (
    partner_type IN ('clinic','lab','beauty_store','medical_device_store','pharmacy')),
  CONSTRAINT ck_partner_system_source CHECK (system_source IN ('own_system','rme_minimal')),
  CONSTRAINT ck_partner_lifecycle_status CHECK (
    lifecycle_status IN ('pending_verification','active','inactive','rejected')),
  CONSTRAINT ck_partner_integration_status CHECK (
    integration_status IN ('not_started','testing','active','disrupted','inactive')),
  CONSTRAINT ck_partner_legal_name_length CHECK (char_length(btrim(legal_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_partner_display_name_length CHECK (char_length(btrim(display_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_partner_address_line_length CHECK (char_length(btrim(address_line)) BETWEEN 1 AND 500),
  CONSTRAINT ck_partner_province_name_length CHECK (char_length(btrim(province_name)) BETWEEN 1 AND 100),
  CONSTRAINT ck_partner_city_name_length CHECK (char_length(btrim(city_name)) BETWEEN 1 AND 100),
  CONSTRAINT ck_partner_postal_code_length CHECK (postal_code IS NULL OR char_length(postal_code) BETWEEN 1 AND 16),
  CONSTRAINT ck_partner_time_zone_length CHECK (char_length(time_zone) BETWEEN 1 AND 64),
  CONSTRAINT ck_partner_contact_phone_length CHECK (contact_phone IS NULL OR char_length(contact_phone) BETWEEN 1 AND 32),
  CONSTRAINT ck_partner_contact_email_length CHECK (contact_email IS NULL OR char_length(contact_email) BETWEEN 1 AND 320),
  CONSTRAINT ck_partner_status_reason_length CHECK (status_reason IS NULL OR char_length(status_reason) <= 500),
  CONSTRAINT ck_partner_coordinates CHECK (
    (latitude IS NULL AND longitude IS NULL)
    OR (latitude IS NOT NULL AND longitude IS NOT NULL
        AND latitude BETWEEN -90 AND 90 AND longitude BETWEEN -180 AND 180))
);
CREATE INDEX ix_partner_display_name_trgm
  ON app.partner USING gin (display_name ext.gin_trgm_ops) WHERE deleted_at IS NULL;   -- [SRC-42]
CREATE INDEX ix_partner_city_name_lifecycle_status_integration_status
  ON app.partner (city_name, lifecycle_status, integration_status) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.partner IS 'class:M module:katalog';
COMMENT ON COLUMN app.partner.contact_phone IS 'anonymize';
COMMENT ON COLUMN app.partner.contact_email IS 'anonymize';

REVOKE ALL ON app.partner FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner TO rs_privacy_worker;
GRANT UPDATE (contact_phone, contact_email, anonymized_at, updated_at, updated_by) ON app.partner TO rs_privacy_worker;

-- A6.1 margin_rule (M, berlaku-mulai): margin per rekanan (PB-11). Margin = persentase dari harga rekanan.
CREATE TABLE app.margin_rule (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  partner_id     uuid        NOT NULL,
  margin_type    text        NOT NULL,
  percent_bp     integer     NULL,
  fixed_idr      bigint      NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_margin_rule PRIMARY KEY (id),
  CONSTRAINT fk_margin_rule_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_margin_rule_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_margin_rule_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_margin_rule_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_margin_rule_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_margin_rule_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_margin_rule_margin_type CHECK (margin_type IN ('percent','fixed')),
  CONSTRAINT ck_margin_rule_percent_bp CHECK (percent_bp IS NULL OR percent_bp BETWEEN 0 AND 10000),
  CONSTRAINT ck_margin_rule_fixed_idr CHECK (fixed_idr IS NULL OR fixed_idr BETWEEN 0 AND 999999999999),
  CONSTRAINT ck_margin_rule_type_value CHECK (
    (margin_type = 'percent' AND percent_bp IS NOT NULL AND fixed_idr IS NULL)
    OR (margin_type = 'fixed' AND fixed_idr IS NOT NULL AND percent_bp IS NULL))
);
-- Satu baris per rekanan per waktu berlaku; index ini juga melayani FK partner_id (§0.8 butir 3).
CREATE UNIQUE INDEX uqp_margin_rule_partner_id_effective_from
  ON app.margin_rule (partner_id, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.margin_rule IS 'class:M module:katalog';

REVOKE ALL ON app.margin_rule FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.margin_rule TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.margin_rule TO rs_privacy_worker;

CREATE TRIGGER tg_margin_rule_effective_lock
  BEFORE UPDATE ON app.margin_rule
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_margin_rule_no_backdate
  BEFORE INSERT ON app.margin_rule
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- A7.8 service_type (M): master jenis layanan Ruang Sehat (CR-023). Granularitas master [TIDAK DIKETAHUI].
CREATE TABLE app.service_type (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  code          text        NOT NULL,
  name          text        NOT NULL,
  description   text        NULL,
  package_kind  text        NULL,
  CONSTRAINT pk_service_type PRIMARY KEY (id),
  CONSTRAINT fk_service_type_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_service_type_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_service_type_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_service_type_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_service_type_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_service_type_code_format CHECK (code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_service_type_name_length CHECK (char_length(btrim(name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_service_type_description_length CHECK (description IS NULL OR char_length(description) BETWEEN 1 AND 2000),
  CONSTRAINT ck_service_type_package_kind CHECK (
    package_kind IS NULL OR package_kind IN ('mass_vaccination','mass_mcu','mass_lab'))
);
CREATE UNIQUE INDEX uqp_service_type_code ON app.service_type (code) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.service_type IS 'class:M module:katalog';

REVOKE ALL ON app.service_type FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.service_type TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.service_type TO rs_privacy_worker;

-- A7.9 partner_service_offer (M): jenis layanan master yang dipilih rekanan (saat onboarding, oleh staf).
CREATE TABLE app.partner_service_offer (
  id               uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  created_by       uuid        NULL,
  updated_at       timestamptz NOT NULL DEFAULT now(),
  updated_by       uuid        NULL,
  deleted_at       timestamptz NULL,
  deleted_by       uuid        NULL,
  delete_reason    text        NULL,
  partner_id       uuid        NOT NULL,
  service_type_id  uuid        NOT NULL,
  onsite_available boolean     NOT NULL DEFAULT false,
  CONSTRAINT pk_partner_service_offer PRIMARY KEY (id),
  CONSTRAINT fk_partner_service_offer_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_service_offer_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_service_offer_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_service_offer_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT fk_partner_service_offer_service_type_id FOREIGN KEY (service_type_id) REFERENCES app.service_type (id),
  CONSTRAINT ck_partner_service_offer_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_service_offer_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500)
);
-- Satu pilihan aktif per rekanan per jenis layanan; index ini juga melayani FK partner_id.
CREATE UNIQUE INDEX uqp_partner_service_offer_partner_id_service_type_id
  ON app.partner_service_offer (partner_id, service_type_id) WHERE deleted_at IS NULL;   -- [SRC-33]
CREATE INDEX ix_partner_service_offer_service_type_id
  ON app.partner_service_offer (service_type_id) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.partner_service_offer IS 'class:M module:katalog';

REVOKE ALL ON app.partner_service_offer FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_service_offer TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_service_offer TO rs_privacy_worker;

-- A7.10 partner_service_price (M, berlaku-mulai): harga rekanan per paket, peserta minimum dan maksimum untuk satu pilihan layanan.
CREATE TABLE app.partner_service_price (
  id                        uuid        NOT NULL,
  created_at                timestamptz NOT NULL DEFAULT now(),
  created_by                uuid        NULL,
  updated_at                timestamptz NOT NULL DEFAULT now(),
  updated_by                uuid        NULL,
  deleted_at                timestamptz NULL,
  deleted_by                uuid        NULL,
  delete_reason             text        NULL,
  partner_service_offer_id  uuid        NOT NULL,
  price_idr                 bigint      NOT NULL,
  min_participants          integer     NOT NULL,
  max_participants          integer     NOT NULL,
  effective_from            timestamptz NOT NULL,
  CONSTRAINT pk_partner_service_price PRIMARY KEY (id),
  CONSTRAINT fk_partner_service_price_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_service_price_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_service_price_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_service_price_partner_service_offer_id
    FOREIGN KEY (partner_service_offer_id) REFERENCES app.partner_service_offer (id),
  CONSTRAINT ck_partner_service_price_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_service_price_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_service_price_price_idr CHECK (price_idr BETWEEN 0 AND 999999999999),
  -- Kapasitas paket (KEPUTUSAN-576): harga per paket, peserta minimum dan maksimum per paket; berubah bersama harga
  -- sehingga ikut riwayat berlaku-mulai. Batas atas 100000 = batas wajar, bukan angka bisnis.
  CONSTRAINT ck_partner_service_price_min_participants CHECK (min_participants >= 1),
  CONSTRAINT ck_partner_service_price_max_participants CHECK (max_participants >= min_participants AND max_participants <= 100000)
);
-- Satu harga per waktu berlaku per pilihan layanan; index ini juga melayani FK dan pencarian harga berlaku.
CREATE UNIQUE INDEX uqp_partner_service_price_offer_id_effective_from
  ON app.partner_service_price (partner_service_offer_id, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.partner_service_price IS 'class:M module:katalog';

REVOKE ALL ON app.partner_service_price FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_service_price TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_service_price TO rs_privacy_worker;

CREATE TRIGGER tg_partner_service_price_effective_lock
  BEFORE UPDATE ON app.partner_service_price
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_partner_service_price_no_backdate
  BEFORE INSERT ON app.partner_service_price
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- Kolom identitas tidak dapat diubah setelah baris dibuat (review keamanan F3, KEPUTUSAN-571): pilihan layanan tidak
-- boleh dipindah ke rekanan atau jenis layanan lain lewat UPDATE (harga dan audit merujuk pasangan itu), dan kode
-- jenis layanan tetap (dirujuk konfigurasi dan sistem lain). Perubahan = hapus lunak lalu baris baru.
CREATE FUNCTION app.fn_catalog_immutable_columns()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  c text;
BEGIN
  FOREACH c IN ARRAY TG_ARGV LOOP
    -- Argumen yang bukan nama kolom (salah ketik, kolom diganti nama) menggagalkan UPDATE, bukan diam-diam tanpa jaga.
    IF NOT (to_jsonb(NEW) ? c) THEN
      RAISE EXCEPTION 'immutable_column_unknown: %.%', TG_TABLE_NAME, c
        USING ERRCODE = 'invalid_parameter_value';
    END IF;
    IF to_jsonb(NEW) -> c IS DISTINCT FROM to_jsonb(OLD) -> c THEN
      RAISE EXCEPTION 'immutable_column: %.% id=%', TG_TABLE_NAME, c, OLD.id
        USING ERRCODE = 'insufficient_privilege';
    END IF;
  END LOOP;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_catalog_immutable_columns() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_catalog_immutable_columns() IS
  'Menolak UPDATE kolom yang tercantum di argumen trigger (C8, KEPUTUSAN-571)';

CREATE TRIGGER tg_partner_service_offer_immutable_ids
  BEFORE UPDATE ON app.partner_service_offer
  FOR EACH ROW EXECUTE FUNCTION app.fn_catalog_immutable_columns('partner_id', 'service_type_id');
CREATE TRIGGER tg_service_type_immutable_code
  BEFORE UPDATE ON app.service_type
  FOR EACH ROW EXECUTE FUNCTION app.fn_catalog_immutable_columns('code');
-- Hak per kolom tidak dipakai: pemeriksa kelas (T-06/T-07) menuntut hak tabel utuh S, I, U untuk kelas M.

-- Pasangan kolom terhapus lunak ikut dijaga CHECK ck_*_soft_delete; baris partner_service_price tidak berubah.
