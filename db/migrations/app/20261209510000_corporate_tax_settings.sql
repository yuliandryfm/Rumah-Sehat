-- db/migrations/app/20261209510000_corporate_tax_settings.sql
-- CR-057 Paket 1B (ADR-036 butir 4, US-1926 AC1-AC3, US-1906 AC1/AC1f/AC2; KEPUTUSAN-1624, KEPUTUSAN-1628). Pajak per
-- pihak untuk pesanan korporat:
-- 1. partner_tax_profile (M, berlaku-mulai): status PKP dan NPWP klinik (DD A22).
-- 2. platform_tax_profile (M, berlaku-mulai): status PKP dan NPWP PT. Arunika (DD A22).
-- 3. corporate_fee_tax_treatment (M, berlaku-mulai): perlakuan PPN biaya platform dan biaya layanan pembayaran (DD A22).
--    Layanan klinik tetap memakai service_type.tax_treatment (KEPUTUSAN-1140).
-- 4. corporate_order_tax_lock (T, 1:1 dengan corporate_order_price_lock; keputusan DBA Paket 1B = tabel anak, rekomendasi
--    §16.3): perlakuan, status PKP, dasar, dan nominal PPN per pihak yang dikunci saat konfirmasi (AB-81).
-- 5. corporate_order_price_lock: CHECK pajak model lama (PPN atas subtotal, bagian mitra = PPN atas harga mitra) diganti.
--    Sejak CR-057 PPN dihitung per pihak: PPN bagian klinik atas harga klinik bila klinik PKP dan layanan kena PPN, PPN
--    bagian Ruang Sehat atas margin bila Ruang Sehat PKP dan biaya platform kena PPN, masing-masing dibulatkan setengah
--    ke atas (KEPUTUSAN-676). Baris lama tetap sah (diperiksa saat ditulis dan tidak dapat diubah, ADR-004); baris baru
--    wajib punya corporate_order_tax_lock (constraint trigger tertunda) yang menurunkan setiap angka pajaknya.
--
-- Modul kritis T1 (harga dan margin ADR-015, migrasi ADR-008): review DBA. Sumber: DD A22, A20, §0.8;
-- docs/05-physical-schema.md §4.2, §11.2, §11.3, §16.1 (1B), §16.3; ADR-036 butir 4. Maju saja (ADR-019).
--
-- Ketentuan:
-- - Tanpa nilai awal apa pun: status PKP, NPWP, dan perlakuan PPN [TIDAK DIKETAHUI] sampai diisi Keuangan; pengaturan
--   yang belum lengkap menolak ringkasan dan konfirmasi pesanan (3122), tidak pernah dihitung 0% (KEPUTUSAN-1628).
-- - NPWP 16 angka (sama dengan corporate_client, KEPUTUSAN-325), wajib bila PKP; berklasifikasi Terbatas (DD A22),
--   tidak pernah ke log, audit hanya 4 digit terakhir (US-1926 AC1).
-- - Arti kolom pajak corporate_order_price_lock untuk baris baru: tax_base_idr = dasar PPN klinik + dasar PPN Ruang
--   Sehat; tax_treatment = 'taxable' bila ada dasar PPN, selain itu 'exempt' (ringkasan untuk salinan invoice yang
--   sudah ada); partner_tax_idr dan platform_tax_idr = PPN per pihak; tax_idr = jumlahnya (CHECK lama tetap).
-- - Hak: M rs_app S, I, U tanpa DELETE + pekerja privasi S; T rs_app S, I + trigger penolak (ADR-004).
-- - Kunci (§11.3): CREATE TABLE baru. corporate_order_price_lock: DROP CONSTRAINT dan ADD CONSTRAINT ... NOT VALID
--   mengambil ACCESS EXCLUSIVE sesaat tanpa memindai; VALIDATE CONSTRAINT memindai dengan SHARE UPDATE EXCLUSIVE (baca
--   dan tulis tetap berjalan); trigger baru mengambil SHARE ROW EXCLUSIVE sesaat; semuanya di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261209510000) THEN
    RAISE EXCEPTION 'migration order: version 20261209510000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. partner_tax_profile (M, berlaku-mulai).
CREATE TABLE app.partner_tax_profile (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  partner_id     uuid        NOT NULL,
  is_pkp         boolean     NOT NULL,
  npwp           text        NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_partner_tax_profile PRIMARY KEY (id),
  CONSTRAINT fk_partner_tax_profile_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_tax_profile_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_tax_profile_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_tax_profile_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  -- Sasaran FK komposit kunci pajak pesanan (profil milik klinik pelaksana).
  CONSTRAINT uq_partner_tax_profile_id_partner_id UNIQUE (id, partner_id),
  CONSTRAINT ck_partner_tax_profile_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_tax_profile_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_tax_profile_npwp CHECK (npwp IS NULL OR npwp ~ '^[0-9]{16}$'),
  CONSTRAINT ck_partner_tax_profile_pkp_npwp CHECK (NOT is_pkp OR npwp IS NOT NULL)
);
-- Satu baris per klinik per waktu berlaku; juga pelayan FK partner_id (§0.8 butir 3).
CREATE UNIQUE INDEX uqp_partner_tax_profile_partner_id_effective_from
  ON app.partner_tax_profile (partner_id, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.partner_tax_profile IS 'class:M module:katalog';

REVOKE ALL ON app.partner_tax_profile FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_tax_profile TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_tax_profile TO rs_privacy_worker;

CREATE TRIGGER tg_partner_tax_profile_effective_lock
  BEFORE UPDATE ON app.partner_tax_profile
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_partner_tax_profile_no_backdate
  BEFORE INSERT ON app.partner_tax_profile
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- 2. platform_tax_profile (M, berlaku-mulai).
CREATE TABLE app.platform_tax_profile (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  is_pkp         boolean     NOT NULL,
  npwp           text        NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_platform_tax_profile PRIMARY KEY (id),
  CONSTRAINT fk_platform_tax_profile_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_platform_tax_profile_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_platform_tax_profile_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_platform_tax_profile_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_platform_tax_profile_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_platform_tax_profile_npwp CHECK (npwp IS NULL OR npwp ~ '^[0-9]{16}$'),
  CONSTRAINT ck_platform_tax_profile_pkp_npwp CHECK (NOT is_pkp OR npwp IS NOT NULL)
);
CREATE UNIQUE INDEX uqp_platform_tax_profile_effective_from
  ON app.platform_tax_profile (effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.platform_tax_profile IS 'class:M module:katalog';

REVOKE ALL ON app.platform_tax_profile FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.platform_tax_profile TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.platform_tax_profile TO rs_privacy_worker;

CREATE TRIGGER tg_platform_tax_profile_effective_lock
  BEFORE UPDATE ON app.platform_tax_profile
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_platform_tax_profile_no_backdate
  BEFORE INSERT ON app.platform_tax_profile
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- 3. corporate_fee_tax_treatment (M, berlaku-mulai).
CREATE TABLE app.corporate_fee_tax_treatment (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  fee_kind       text        NOT NULL,
  tax_treatment  text        NOT NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_corporate_fee_tax_treatment PRIMARY KEY (id),
  CONSTRAINT fk_corp_fee_tax_treatment_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_fee_tax_treatment_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_fee_tax_treatment_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_corp_fee_tax_treatment_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_corp_fee_tax_treatment_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_corp_fee_tax_treatment_fee_kind CHECK (fee_kind IN ('platform_fee','payment_fee')),
  CONSTRAINT ck_corp_fee_tax_treatment_tax_treatment CHECK (tax_treatment IN ('taxable','exempt'))
);
CREATE UNIQUE INDEX uqp_corp_fee_tax_treatment_fee_kind_effective_from
  ON app.corporate_fee_tax_treatment (fee_kind, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.corporate_fee_tax_treatment IS 'class:M module:katalog alias:corp_fee_tax_treatment';

REVOKE ALL ON app.corporate_fee_tax_treatment FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_fee_tax_treatment TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.corporate_fee_tax_treatment TO rs_privacy_worker;

CREATE TRIGGER tg_corp_fee_tax_treatment_effective_lock
  BEFORE UPDATE ON app.corporate_fee_tax_treatment
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_corp_fee_tax_treatment_no_backdate
  BEFORE INSERT ON app.corporate_fee_tax_treatment
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

-- 4. corporate_order_tax_lock (T).
CREATE TABLE app.corporate_order_tax_lock (
  id                            uuid        NOT NULL,
  created_at                    timestamptz NOT NULL DEFAULT now(),
  created_by                    uuid        NULL,
  corporate_order_id            uuid        NOT NULL,
  partner_id                    uuid        NOT NULL,
  partner_tax_profile_id        uuid        NOT NULL,
  platform_tax_profile_id       uuid        NOT NULL,
  platform_fee_tax_treatment_id uuid        NOT NULL,
  partner_is_pkp                boolean     NOT NULL,
  platform_is_pkp               boolean     NOT NULL,
  partner_tax_treatment         text        NOT NULL,
  platform_tax_treatment        text        NOT NULL,
  tax_rate_id                   uuid        NOT NULL,
  tax_rate_bp                   integer     NOT NULL,
  partner_tax_base_idr          bigint      NOT NULL,
  platform_tax_base_idr         bigint      NOT NULL,
  partner_tax_idr               bigint      NOT NULL,
  platform_tax_idr              bigint      NOT NULL,
  CONSTRAINT pk_corporate_order_tax_lock PRIMARY KEY (id),
  CONSTRAINT fk_co_tax_lock_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  -- Satu kunci pajak per harga terkunci (UQ corporate_order_id harga terkunci jadi sasaran); juga pelayan FK.
  CONSTRAINT fk_co_tax_lock_corporate_order_id
    FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order_price_lock (corporate_order_id),
  CONSTRAINT uq_co_tax_lock_corporate_order_id UNIQUE (corporate_order_id),
  -- Profil pajak milik klinik pelaksana (klinik = rekanan harga terkunci, diperiksa trigger).
  CONSTRAINT fk_co_tax_lock_partner_tax_profile_id_partner_id
    FOREIGN KEY (partner_tax_profile_id, partner_id) REFERENCES app.partner_tax_profile (id, partner_id),
  CONSTRAINT fk_co_tax_lock_platform_tax_profile_id
    FOREIGN KEY (platform_tax_profile_id) REFERENCES app.platform_tax_profile (id),
  CONSTRAINT fk_co_tax_lock_platform_fee_tax_treatment_id
    FOREIGN KEY (platform_fee_tax_treatment_id) REFERENCES app.corporate_fee_tax_treatment (id),
  CONSTRAINT fk_co_tax_lock_tax_rate_id FOREIGN KEY (tax_rate_id) REFERENCES app.tax_rate (id),
  CONSTRAINT ck_co_tax_lock_partner_tax_treatment CHECK (partner_tax_treatment IN ('taxable','exempt')),
  CONSTRAINT ck_co_tax_lock_platform_tax_treatment CHECK (platform_tax_treatment IN ('taxable','exempt')),
  CONSTRAINT ck_co_tax_lock_tax_rate_bp CHECK (tax_rate_bp BETWEEN 0 AND 10000),
  -- Dasar PPN hanya untuk pihak PKP dengan perlakuan kena PPN; selain itu 0 (tidak pernah 0% diam-diam: perlakuan dan
  -- status PKP tersimpan sebagai alasan nol).
  CONSTRAINT ck_co_tax_lock_partner_base CHECK (partner_tax_base_idr >= 0
    AND ((partner_is_pkp AND partner_tax_treatment = 'taxable') OR partner_tax_base_idr = 0)),
  CONSTRAINT ck_co_tax_lock_platform_base CHECK (platform_tax_base_idr >= 0
    AND ((platform_is_pkp AND platform_tax_treatment = 'taxable') OR platform_tax_base_idr = 0)),
  -- PPN per pihak = dasar x tarif, dibulatkan ke rupiah terdekat setengah ke atas (KEPUTUSAN-676).
  CONSTRAINT ck_co_tax_lock_partner_tax CHECK (
    partner_tax_idr = floor((partner_tax_base_idr::numeric * tax_rate_bp + 5000) / 10000)::bigint),
  CONSTRAINT ck_co_tax_lock_platform_tax CHECK (
    platform_tax_idr = floor((platform_tax_base_idr::numeric * tax_rate_bp + 5000) / 10000)::bigint)
);
-- Index hanya UQ di atas (§4.1 butir 4). FK ke master profil, perlakuan, dan tarif tidak diindeks: baris master tidak
-- pernah dihapus keras (rs_app tanpa DELETE) dan belum ada pembacaan "kunci pajak per profil".
COMMENT ON TABLE app.corporate_order_tax_lock IS 'class:T module:korporat alias:co_tax_lock';

REVOKE ALL ON app.corporate_order_tax_lock FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_tax_lock TO rs_app;

CREATE TRIGGER tg_co_tax_lock_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_tax_lock
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_co_tax_lock_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_tax_lock
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]

-- Kunci pajak = salinan pengaturan yang sudah berlaku saat harga dikunci dan sama dengan angka harga terkunci (AB-81,
-- US-1926 AC2).
CREATE FUNCTION app.fn_co_tax_lock_matches_price_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  l app.corporate_order_price_lock%ROWTYPE;
  v_service_treatment text;
BEGIN
  SELECT * INTO l FROM app.corporate_order_price_lock WHERE corporate_order_id = NEW.corporate_order_id;
  SELECT st.tax_treatment INTO v_service_treatment
    FROM app.partner_service_offer o JOIN app.service_type st ON st.id = o.service_type_id
   WHERE o.id = l.partner_service_offer_id;
  IF l.id IS NULL
     OR l.partner_id IS DISTINCT FROM NEW.partner_id
     OR l.tax_rate_id IS DISTINCT FROM NEW.tax_rate_id
     OR l.tax_rate_bp IS DISTINCT FROM NEW.tax_rate_bp
     OR v_service_treatment IS DISTINCT FROM NEW.partner_tax_treatment
     -- Dasar per pihak dari harga terkunci: klinik atas harga klinik, Ruang Sehat atas margin (per peserta x ditagih).
     OR NEW.partner_tax_base_idr::numeric IS DISTINCT FROM
          (CASE WHEN NEW.partner_is_pkp AND NEW.partner_tax_treatment = 'taxable'
                THEN l.partner_unit_price_idr::numeric * l.billed_participants ELSE 0 END)
     OR NEW.platform_tax_base_idr::numeric IS DISTINCT FROM
          (CASE WHEN NEW.platform_is_pkp AND NEW.platform_tax_treatment = 'taxable'
                THEN l.unit_margin_idr::numeric * l.billed_participants ELSE 0 END)
     OR l.partner_tax_idr IS DISTINCT FROM NEW.partner_tax_idr
     OR l.platform_tax_idr IS DISTINCT FROM NEW.platform_tax_idr
     OR l.tax_base_idr IS DISTINCT FROM NEW.partner_tax_base_idr + NEW.platform_tax_base_idr
     OR l.tax_treatment IS DISTINCT FROM
          (CASE WHEN NEW.partner_tax_base_idr + NEW.platform_tax_base_idr > 0 THEN 'taxable' ELSE 'exempt' END) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_co_tax_lock_matches_price_lock',
      MESSAGE = 'ck_co_tax_lock_matches_price_lock: tax lock differs from the order price lock';
  END IF;
  -- Salinan sama dengan baris master yang dirujuk, dan baris itu sudah berlaku saat harga dikunci (priced_at). Tidak
  -- diperiksa "baris terbaru pada priced_at": baris berlaku-mulai yang disisip transaksi lain baru terlihat setelah
  -- commit, sehingga membaca ulang deret pada priced_at belum tentu menghasilkan baris yang sama (catatan
  -- corporate_quote_row); aplikasi memilih baris dari satu snapshot bersama harga, margin, dan tarif. Status hapus lunak
  -- sengaja tidak diperiksa: baris yang dirujuk boleh sudah terhapus lunak saat kunci pajak disisip (misalnya dihapus
  -- Keuangan di antara snapshot ringkasan dan commit konfirmasi), sama dengan rujukan harga terkunci ke harga, margin,
  -- dan tarif lewat FK biasa. Pemilihan baris yang berlaku tetap di query aplikasi yang memfilter baris terhapus
  -- (ADR-003); trigger ini hanya menjamin salinan sama dengan baris yang dirujuk dan baris itu sudah berlaku.
  IF NOT EXISTS (SELECT 1 FROM app.partner_tax_profile p
                  WHERE p.id = NEW.partner_tax_profile_id AND p.is_pkp = NEW.partner_is_pkp
                    AND p.effective_from <= l.priced_at)
     OR NOT EXISTS (SELECT 1 FROM app.platform_tax_profile p
                     WHERE p.id = NEW.platform_tax_profile_id AND p.is_pkp = NEW.platform_is_pkp
                       AND p.effective_from <= l.priced_at)
     OR NOT EXISTS (SELECT 1 FROM app.corporate_fee_tax_treatment f
                     WHERE f.id = NEW.platform_fee_tax_treatment_id AND f.fee_kind = 'platform_fee'
                       AND f.tax_treatment = NEW.platform_tax_treatment
                       AND f.effective_from <= l.priced_at) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_co_tax_lock_effective_settings',
      MESSAGE = 'ck_co_tax_lock_effective_settings: tax lock does not copy settings already in effect at pricing time';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_tax_lock_matches_price_lock() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_tax_lock_matches_price_lock() IS
  'Kunci pajak pesanan korporat: salinan pengaturan pajak yang berlaku saat harga dikunci dan sama dengan harga terkunci (AB-81, US-1926 AC2)';
CREATE TRIGGER tg_co_tax_lock_matches_price_lock
  BEFORE INSERT ON app.corporate_order_tax_lock
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_tax_lock_matches_price_lock();

-- 5. corporate_order_price_lock: CHECK pajak model lama diganti (lihat kepala berkas).
ALTER TABLE app.corporate_order_price_lock
  DROP CONSTRAINT ck_co_price_lock_tax_base,
  DROP CONSTRAINT ck_co_price_lock_tax,
  DROP CONSTRAINT ck_co_price_lock_partner_tax,
  ADD CONSTRAINT ck_co_price_lock_tax_base CHECK (tax_base_idr >= 0 AND tax_base_idr <= subtotal_idr) NOT VALID;
ALTER TABLE app.corporate_order_price_lock VALIDATE CONSTRAINT ck_co_price_lock_tax_base;

-- Harga terkunci baru wajib punya kunci pajak di transaksi yang sama (diperiksa saat COMMIT).
CREATE FUNCTION app.fn_co_price_lock_requires_tax_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM app.corporate_order_tax_lock t WHERE t.corporate_order_id = NEW.corporate_order_id) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_co_price_lock_tax_lock_required',
      MESSAGE = 'ck_co_price_lock_tax_lock_required: a price lock requires its tax lock in the same transaction';
  END IF;
  RETURN NULL;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_co_price_lock_requires_tax_lock() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_co_price_lock_requires_tax_lock() IS
  'Harga terkunci pesanan korporat sejak CR-057 wajib punya kunci pajak per pihak (ADR-036 butir 4)';
CREATE CONSTRAINT TRIGGER tg_co_price_lock_requires_tax_lock
  AFTER INSERT ON app.corporate_order_price_lock
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION app.fn_co_price_lock_requires_tax_lock();
