-- db/migrations/app/20261206200000_corporate_order.sql
-- CR-047 Paket 2 "Kerangka pesanan korporat" (US-1906 kerangka; DD A20 baris corporate_order dan
-- corporate_order_status_event / corporate_order_state). Tiga tabel modul korporat: corporate_order (T),
-- corporate_order_status_event (R), corporate_order_state (P). Harga terkunci (corporate_order_price_lock) TIDAK dibuat
-- di sini: milik Paket 3 dan menunggu keputusan kolom pajak (D1).
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant perusahaan; ADR-004, ADR-008, ADR-027, ADR-028):
-- review DBA + keamanan. Sumber: DD A20 (revisi D3, KEPUTUSAN-1160), §0.4 STD-T/STD-R/STD-P; docs/05-physical-schema.md
-- §4.1, §4.7, §4.11, §11.2, §11.3; PRD US-1906 AC2 dan UP-80 (status); KEPUTUSAN-1031/1032 (rantai versi riwayat dan
-- proyeksi maju saja, pola A32-T14). Maju saja (ADR-019).
--
-- Ketentuan:
-- - D3 (KEPUTUSAN-1160): pesanan merujuk pilihan layanan rekanan master Ruang Sehat (partner_service_offer, CR-047 C8),
--   bukan corporate_package (model salinan rekanan lama, TD-90). partner_id disimpan bersama offer dan diikat FK
--   komposit (partner_service_offer_id, partner_id) sehingga rekanan pesanan selalu rekanan pemilik pilihan layanan.
--   Harga terkunci Paket 3 akan merujuk partner_service_price (harga berlaku saat konfirmasi).
-- - Isolasi tenant di lapisan aplikasi (CorporateScope), TANPA RLS: ADR-012 butir 5 dan ADR-028 butir 1 menolak RLS di
--   database aplikasi (alternatif ditolak "RLS untuk tabel korporat"). corporate_client_id disalin ke proyeksi dan
--   diikat FK komposit ke pesanan, sehingga daftar per perusahaan tidak dapat menunjuk pesanan perusahaan lain.
-- - id tanpa nilai bawaan (ADR-002, UUIDv7 dari aplikasi); created_at DEFAULT now() adalah jam database dan aplikasi
--   tidak mengirim nilainya (§4.1: now() = waktu awal transaksi, memenuhi "jam server" STD-R). FK tanpa CASCADE; FK aktor
--   tidak diindeks (§4.1 butir 3-4).
-- - Hak: T dan R rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004); P rs_app S, I, U tanpa DELETE
--   (ADR-008), dengan trigger maju saja yang menolak penggantian pesanan/perusahaan dan versi yang tidak naik tepat satu.
--   rs_privacy_worker hanya SELECT (id, note_data_key_id) riwayat (catatan terenkripsi wadah status_note, DD §0.7);
--   pesanan tidak memuat data pribadi (DD A20 kolom Sensitivitas "—"), jadi tanpa hak pekerja privasi.
-- - Status UP-80 (KEPUTUSAN-1162): awaiting_payment (Menunggu pembayaran), paid_awaiting_schedule (Lunas, menunggu
--   jadwal), scheduled (Terjadwal), completed (Selesai), cancelled (Dibatalkan). Versi 1 selalu awaiting_payment
--   (US-1906 AC2). Transisi lengkap menunggu PT-63, jadi database tidak mengunci status terminal; tabel transisi di
--   kode (corporate/order/domain.rs) gagal-tertutup.
-- - Alias (§1.2): co_status_event, co_state.
-- - Kunci (§11.3): ALTER TABLE partner_service_offer menambah UQ (id, partner_id) dan mengambil ACCESS EXCLUSIVE
--   sesaat untuk membangun index di bawah lock_timeout 5 detik; tabel kecil (data master onboarding).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206200000) THEN
    RAISE EXCEPTION 'migration order: version 20261206200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Sasaran FK komposit pesanan -> pilihan layanan + rekanannya (KEPUTUSAN-1160).
ALTER TABLE app.partner_service_offer
  ADD CONSTRAINT uq_partner_service_offer_id_partner_id UNIQUE (id, partner_id);

-- 1. corporate_order (T): satu pesanan = satu paket (pilihan layanan rekanan) + satu lokasi + jumlah peserta.
CREATE TABLE app.corporate_order (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NULL,
  corporate_client_id      uuid        NOT NULL,
  partner_service_offer_id uuid        NOT NULL,
  partner_id               uuid        NOT NULL,
  location_kind            text        NOT NULL,
  onsite_address           text        NULL,
  participant_count        integer     NOT NULL,
  CONSTRAINT pk_corporate_order PRIMARY KEY (id),
  CONSTRAINT fk_corporate_order_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corporate_order_corporate_client_id
    FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client (id),
  CONSTRAINT fk_corporate_order_partner_service_offer_id_partner_id
    FOREIGN KEY (partner_service_offer_id, partner_id) REFERENCES app.partner_service_offer (id, partner_id),
  -- Sasaran FK komposit proyeksi (tenant tetap sama dengan pesanan).
  CONSTRAINT uq_corporate_order_id_corporate_client_id UNIQUE (id, corporate_client_id),
  -- Sasaran FK komposit harga terkunci Paket 3 (pesanan + pilihan layanan yang sama; review DBA C3).
  CONSTRAINT uq_corporate_order_id_partner_service_offer_id UNIQUE (id, partner_service_offer_id),
  CONSTRAINT ck_corporate_order_location_kind CHECK (location_kind IN ('onsite','partner_site')),
  -- Alamat hanya untuk on-site dan wajib di sana (US-1906 AC1); batas panjang sama dengan office_address (DD A20 K1).
  CONSTRAINT ck_corporate_order_onsite_address CHECK ((location_kind = 'onsite') = (onsite_address IS NOT NULL)),
  CONSTRAINT ck_corporate_order_onsite_address_length CHECK (onsite_address IS NULL
    OR char_length(btrim(onsite_address)) BETWEEN 1 AND 500),
  -- Batas atas sama dengan batas wajar max_participants partner_service_price (bukan angka bisnis, KEPUTUSAN-576);
  -- kapasitas paket yang berlaku ditegakkan aplikasi saat konfirmasi (TD-92, Paket 3).
  CONSTRAINT ck_corporate_order_participant_count CHECK (participant_count BETWEEN 1 AND 100000)
);
-- Daftar pesanan per perusahaan, terbaru dulu, kursor (created_at, id); juga melayani FK corporate_client_id.
CREATE INDEX ix_corporate_order_corporate_client_id_created_at_id
  ON app.corporate_order (corporate_client_id, created_at DESC, id DESC);
COMMENT ON TABLE app.corporate_order IS 'class:T module:korporat';

REVOKE ALL ON app.corporate_order FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order TO rs_app;

CREATE TRIGGER tg_corporate_order_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_order_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. corporate_order_status_event (R): STD-R. Catatan teks bebas memakai wadah status_note (DD §0.7).
CREATE TABLE app.corporate_order_status_event (
  id                 uuid        NOT NULL,
  corporate_order_id uuid        NOT NULL,
  version            integer     NOT NULL,
  from_status        text        NULL,
  to_status          text        NOT NULL,
  reason_code        text        NULL,
  note_enc           bytea       NULL,
  note_data_key_id   uuid        NULL,
  actor_type         text        NOT NULL,
  actor_account_id   uuid        NULL,
  actor_partner_id   uuid        NULL,
  correlation_id     uuid        NOT NULL,
  created_at         timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_order_status_event PRIMARY KEY (id),
  CONSTRAINT fk_co_status_event_corporate_order_id FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order (id),
  CONSTRAINT fk_co_status_event_note_data_key_id FOREIGN KEY (note_data_key_id) REFERENCES app.data_key (id),
  CONSTRAINT fk_co_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT fk_co_status_event_actor_partner_id FOREIGN KEY (actor_partner_id) REFERENCES app.partner (id),
  CONSTRAINT uq_co_status_event_corporate_order_id_version UNIQUE (corporate_order_id, version),             -- AB-36
  CONSTRAINT uq_co_status_event_corporate_order_id_version_to_status
    UNIQUE (corporate_order_id, version, to_status),                                                         -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_co_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_co_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  -- Pesanan selalu lahir "Menunggu pembayaran" (US-1906 AC2). Kembali ke status ini di versi berikutnya tidak dilarang
  -- database (mis. pembalikan alokasi pembayaran, Paket 6): aturannya di tabel transisi kode, menunggu PT-63.
  CONSTRAINT ck_co_status_event_version_initial CHECK (version <> 1 OR to_status = 'awaiting_payment'),
  CONSTRAINT ck_co_status_event_to_status CHECK (to_status IN
    ('awaiting_payment','paid_awaiting_schedule','scheduled','completed','cancelled')),
  CONSTRAINT ck_co_status_event_from_status_value CHECK (from_status IS NULL OR from_status IN
    ('awaiting_payment','paid_awaiting_schedule','scheduled','completed','cancelled')),
  CONSTRAINT ck_co_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_co_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  CONSTRAINT ck_co_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_co_status_event_actor_type CHECK (actor_type IN
    ('corporate_admin','rs_admin','partner_admin','partner_system','system')),
  -- Pelaku manusia selalu dengan akun; pelaku rekanan selalu dengan rekanan (KEPUTUSAN-1163).
  CONSTRAINT ck_co_status_event_actor_account CHECK (
    (actor_type IN ('corporate_admin','rs_admin','partner_admin')) = (actor_account_id IS NOT NULL)),
  CONSTRAINT ck_co_status_event_actor_partner CHECK (
    (actor_type IN ('partner_admin','partner_system')) = (actor_partner_id IS NOT NULL))
);
COMMENT ON TABLE app.corporate_order_status_event IS 'class:R module:korporat alias:co_status_event';

REVOKE ALL ON app.corporate_order_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.corporate_order_status_event TO rs_privacy_worker;

CREATE TRIGGER tg_co_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_co_status_event_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi ketat (pola KEPUTUSAN-1031, tanpa status terminal karena PT-63 belum menjawab): versi yang sudah ada
-- diputuskan UQ / ON CONFLICT (AB-36); event pertama versi 1; versi baru = max+1 dengan from_status = to_status versi
-- max. Selain itu 23514 ck_co_status_event_version_chain.
CREATE FUNCTION app.fn_co_status_event_version_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_order_status_event e
              WHERE e.corporate_order_id = NEW.corporate_order_id
                AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.corporate_order_status_event e
   WHERE e.corporate_order_id = NEW.corporate_order_id
   ORDER BY e.version DESC
   LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status)) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_co_status_event_version_chain',
      MESSAGE = 'ck_co_status_event_version_chain: corporate order status event does not follow the latest version';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_status_event_version_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_status_event_version_chain() IS
  'Riwayat status pesanan korporat: versi yang sudah ada diputuskan UQ/ON CONFLICT (AB-36); versi baru = max+1 dengan from_status = to_status pendahulu, event pertama versi 1 (KEPUTUSAN-1163, pola KEPUTUSAN-1031)';
CREATE TRIGGER tg_co_status_event_version_chain
  BEFORE INSERT ON app.corporate_order_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_status_event_version_chain();

-- 3. corporate_order_state (P): STD-P + corporate_client_id (daftar per perusahaan) + FK komposit ke riwayat
-- (KEPUTUSAN-142) dan ke pesanan (tenant sama).
CREATE TABLE app.corporate_order_state (
  corporate_order_id  uuid        NOT NULL,
  status              text        NOT NULL,
  version             integer     NOT NULL,
  corporate_client_id uuid        NOT NULL,
  updated_at          timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_order_state PRIMARY KEY (corporate_order_id),
  CONSTRAINT fk_co_state_corporate_order_id_corporate_client_id
    FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order (id, corporate_client_id),
  CONSTRAINT fk_co_state_corporate_order_id_version_status
    FOREIGN KEY (corporate_order_id, version, status)
    REFERENCES app.corporate_order_status_event (corporate_order_id, version, to_status),
  CONSTRAINT ck_co_state_status CHECK (status IN
    ('awaiting_payment','paid_awaiting_schedule','scheduled','completed','cancelled')),
  CONSTRAINT ck_co_state_version CHECK (version >= 1)
);
COMMENT ON TABLE app.corporate_order_state IS 'class:P module:korporat alias:co_state';

REVOKE ALL ON app.corporate_order_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_order_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Proyeksi maju saja (pola KEPUTUSAN-1032): UPDATE tidak boleh mengganti pesanan atau perusahaan dan wajib menaikkan
-- versi tepat satu. FK komposit ke riwayat saja meloloskan proyeksi yang dimundurkan ke versi lama yang ada.
CREATE FUNCTION app.fn_co_state_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  -- INSERT: proyeksi lahir hanya di versi 1 (review DBA C2); UPDATE: maju tepat satu versi pada pesanan/perusahaan sama.
  IF TG_OP = 'INSERT' THEN
    IF NEW.version IS DISTINCT FROM 1 THEN
      RAISE EXCEPTION USING
        ERRCODE = 'check_violation',
        CONSTRAINT = 'ck_co_state_forward_only',
        MESSAGE = 'ck_co_state_forward_only: corporate order projection must start at version 1';
    END IF;
    RETURN NEW;
  END IF;
  IF NEW.corporate_order_id IS DISTINCT FROM OLD.corporate_order_id
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id
     OR NEW.version IS DISTINCT FROM OLD.version + 1 THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_co_state_forward_only',
      MESSAGE = 'ck_co_state_forward_only: corporate order projection may only advance one version for the same order and company';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_state_forward_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_state_forward_only() IS
  'Proyeksi status pesanan korporat lahir di versi 1 lalu hanya maju satu versi, tanpa berpindah pesanan atau perusahaan (KEPUTUSAN-1163, pola KEPUTUSAN-1032)';
CREATE TRIGGER tg_co_state_forward_only
  BEFORE INSERT OR UPDATE ON app.corporate_order_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_state_forward_only();
