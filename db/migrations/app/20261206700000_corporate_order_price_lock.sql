-- db/migrations/app/20261206700000_corporate_order_price_lock.sql
-- CR-047 Paket 3 "Ringkasan + konfirmasi + harga terkunci" (US-1906 AC1-AC4, AB-81; DD A20 baris
-- corporate_order_price_lock). Satu tabel modul korporat: corporate_order_price_lock (T), harga, margin, dan PPN yang
-- dikunci saat HR mengonfirmasi pesanan, ditulis di transaksi yang sama dengan corporate_order, riwayat status versi 1,
-- proyeksi, dan event audit E-09 (TD-354).
--
-- Modul kritis T1 (harga dan margin ADR-015, file migrasi ADR-008, isolasi tenant ADR-028): review DBA. Sumber: DD A20
-- (revisi D3 KEPUTUSAN-1160), DD §0.4 STD-T, §0.8 butir 4 (harga terkunci menyimpan ID baris DAN nilainya);
-- docs/05-physical-schema.md §4.1, §4.5, §4.11, §11.2, §11.3; KEPUTUSAN-1145 (D1 = A: kolom pajak di tabel ini saja,
-- tarif dari konfigurasi tax_rate, bukan dari skema), KEPUTUSAN-675/676 (pembagian PPN dan pembulatan setengah ke atas),
-- KEPUTUSAN-736/737 (per peserta, ditagih minimal), KEPUTUSAN-1140 (tanda kena/bebas PPN). Maju saja (ADR-019).
--
-- Ketentuan:
-- - Satu harga terkunci per pesanan (UQ corporate_order_id). quote_id (rujukan ringkasan yang disetujui HR, US-1906 AC3
--   KU-05) unik GLOBAL di tabel ini (TD-354 butir 2, KEPUTUSAN-1220): konfirmasi kedua dengan quote_id sama tidak
--   membuat pesanan kedua.
-- - FK komposit (TD-354, review DBA Paket 2 C3): (corporate_order_id, partner_service_offer_id) ke UQ pesanan, sehingga
--   harga terkunci selalu milik pilihan layanan pesanannya; (partner_service_price_id, partner_service_offer_id) ke UQ
--   baru di partner_service_price, sehingga baris harga milik pilihan layanan yang sama; (margin_rule_id, partner_id)
--   ke UQ baru di margin_rule, sehingga margin milik rekanan pelaksana; (partner_service_offer_id, partner_id) ke UQ
--   pilihan layanan (KEPUTUSAN-1160).
-- - Nilai disalin, bukan dibaca ulang (DD §0.8 butir 4): harga rekanan per peserta, margin (jenis dan nilai), margin per
--   peserta, harga per peserta untuk HR, kapasitas, jumlah ditagih, tanda PPN, tarif, dasar, PPN dan pembagiannya, total,
--   serta nama paket dan rekanan saat konfirmasi (TD-353). CHECK menurunkan setiap angka dari angka sumbernya dengan
--   aturan yang sama dengan catalog::pricing (KEPUTUSAN-676 setengah ke atas; AB-11a margin persen dibulatkan), sehingga
--   baris yang tidak konsisten ditolak database, bukan hanya aplikasi.
-- - Tanpa data pribadi (DD A20 kolom Sensitivitas "—"); tanpa hak pekerja privasi. Hak: rs_app S, I + trigger penolak
--   UPDATE/DELETE/TRUNCATE (ADR-004).
-- - Kunci (§11.3): ALTER TABLE partner_service_price dan margin_rule menambah UQ sasaran FK komposit dan mengambil
--   ACCESS EXCLUSIVE sesaat di bawah lock_timeout 5 detik; kedua tabel kecil (data master).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261206700000) THEN
    RAISE EXCEPTION 'migration order: version 20261206700000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Sasaran FK komposit harga terkunci (baris harga milik pilihan layanan; margin milik rekanan).
ALTER TABLE app.partner_service_price
  ADD CONSTRAINT uq_partner_service_price_id_partner_service_offer_id UNIQUE (id, partner_service_offer_id);
ALTER TABLE app.margin_rule
  ADD CONSTRAINT uq_margin_rule_id_partner_id UNIQUE (id, partner_id);

CREATE TABLE app.corporate_order_price_lock (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NULL,
  corporate_order_id       uuid        NOT NULL,
  quote_id                 uuid        NOT NULL,
  priced_at                timestamptz NOT NULL,
  partner_service_offer_id uuid        NOT NULL,
  partner_id               uuid        NOT NULL,
  service_name             text        NOT NULL,
  partner_name             text        NOT NULL,
  partner_service_price_id uuid        NOT NULL,
  partner_unit_price_idr   bigint      NOT NULL,
  margin_rule_id           uuid        NOT NULL,
  margin_type              text        NOT NULL,
  margin_percent_bp        integer     NULL,
  margin_fixed_idr         bigint      NULL,
  unit_margin_idr          bigint      NOT NULL,
  unit_price_idr           bigint      NOT NULL,
  min_participants         integer     NOT NULL,
  max_participants         integer     NOT NULL,
  billed_participants      integer     NOT NULL,
  subtotal_idr             bigint      NOT NULL,
  tax_treatment            text        NOT NULL,
  tax_rate_id              uuid        NOT NULL,
  tax_rate_bp              integer     NOT NULL,
  tax_base_idr             bigint      NOT NULL,
  tax_idr                  bigint      NOT NULL,
  partner_tax_idr          bigint      NOT NULL,
  platform_tax_idr         bigint      NOT NULL,
  total_idr                bigint      NOT NULL,
  CONSTRAINT pk_corporate_order_price_lock PRIMARY KEY (id),
  CONSTRAINT fk_co_price_lock_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_co_price_lock_corporate_order_id_partner_service_offer_id
    FOREIGN KEY (corporate_order_id, partner_service_offer_id)
    REFERENCES app.corporate_order (id, partner_service_offer_id),
  CONSTRAINT fk_co_price_lock_partner_service_offer_id_partner_id
    FOREIGN KEY (partner_service_offer_id, partner_id) REFERENCES app.partner_service_offer (id, partner_id),
  CONSTRAINT fk_co_price_lock_partner_service_price_offer
    FOREIGN KEY (partner_service_price_id, partner_service_offer_id)
    REFERENCES app.partner_service_price (id, partner_service_offer_id),
  CONSTRAINT fk_co_price_lock_margin_rule_id_partner_id
    FOREIGN KEY (margin_rule_id, partner_id) REFERENCES app.margin_rule (id, partner_id),
  CONSTRAINT fk_co_price_lock_tax_rate_id FOREIGN KEY (tax_rate_id) REFERENCES app.tax_rate (id),
  CONSTRAINT uq_co_price_lock_corporate_order_id UNIQUE (corporate_order_id),                 -- satu per pesanan
  CONSTRAINT uq_co_price_lock_quote_id UNIQUE (quote_id),                                     -- KU-05, TD-354
  -- Salinan nama saat konfirmasi (TD-353); batas sama dengan service_type.name dan partner.display_name.
  CONSTRAINT ck_co_price_lock_service_name CHECK (char_length(btrim(service_name)) BETWEEN 1 AND 200),
  CONSTRAINT ck_co_price_lock_partner_name CHECK (char_length(btrim(partner_name)) BETWEEN 1 AND 200),
  -- Margin: jenis dan nilai sama dengan CHECK margin_rule.
  CONSTRAINT ck_co_price_lock_margin_type_value CHECK (
    (margin_type = 'percent' AND margin_percent_bp BETWEEN 0 AND 10000 AND margin_fixed_idr IS NULL)
    OR (margin_type = 'fixed' AND margin_fixed_idr BETWEEN 0 AND 999999999999 AND margin_percent_bp IS NULL)),
  CONSTRAINT ck_co_price_lock_partner_unit_price CHECK (partner_unit_price_idr BETWEEN 0 AND 999999999999),
  -- Margin per peserta dari aturannya: persen dibulatkan ke rupiah terdekat setengah ke atas (AB-11a), nominal apa
  -- adanya (KEPUTUSAN-736).
  CONSTRAINT ck_co_price_lock_unit_margin CHECK (unit_margin_idr = CASE margin_type
    WHEN 'percent' THEN floor((partner_unit_price_idr::numeric * margin_percent_bp + 5000) / 10000)::bigint
    ELSE margin_fixed_idr END),
  CONSTRAINT ck_co_price_lock_unit_price CHECK (unit_price_idr = partner_unit_price_idr + unit_margin_idr
    AND unit_price_idr <= 999999999999),
  -- Kapasitas paket (KEPUTUSAN-576) dan jumlah ditagih = maks(diminta, minimal) <= maksimal (KEPUTUSAN-737, -1143).
  CONSTRAINT ck_co_price_lock_participants CHECK (min_participants >= 1 AND max_participants >= min_participants
    AND max_participants <= 100000 AND billed_participants BETWEEN min_participants AND max_participants),
  CONSTRAINT ck_co_price_lock_subtotal CHECK (subtotal_idr >= 0
    AND subtotal_idr::numeric = unit_price_idr::numeric * billed_participants),
  CONSTRAINT ck_co_price_lock_tax_treatment CHECK (tax_treatment IN ('taxable','exempt')),
  -- Tarif dari konfigurasi tax_rate (KEPUTUSAN-1145); batas sama dengan ck_tax_rate_rate_bp.
  CONSTRAINT ck_co_price_lock_tax_rate_bp CHECK (tax_rate_bp BETWEEN 0 AND 10000),
  -- Dasar PPN = subtotal bila kena PPN, 0 bila bebas (KEPUTUSAN-673 butir 2, KEPUTUSAN-1140).
  CONSTRAINT ck_co_price_lock_tax_base CHECK (tax_base_idr = CASE tax_treatment WHEN 'taxable' THEN subtotal_idr ELSE 0 END),
  -- Baris "Pajak PPN" dan bagian mitra masing-masing dibulatkan setengah ke atas; bagian Ruang Sehat = sisanya
  -- (KEPUTUSAN-675, KEPUTUSAN-676).
  CONSTRAINT ck_co_price_lock_tax CHECK (tax_idr = floor((tax_base_idr::numeric * tax_rate_bp + 5000) / 10000)::bigint),
  CONSTRAINT ck_co_price_lock_partner_tax CHECK (partner_tax_idr = CASE tax_treatment
    WHEN 'taxable' THEN floor((partner_unit_price_idr::numeric * billed_participants * tax_rate_bp + 5000) / 10000)::bigint
    ELSE 0 END),
  CONSTRAINT ck_co_price_lock_tax_split CHECK (partner_tax_idr >= 0 AND platform_tax_idr >= 0
    AND tax_idr = partner_tax_idr + platform_tax_idr),
  CONSTRAINT ck_co_price_lock_total CHECK (total_idr = subtotal_idr + tax_idr)
);
-- Index hanya UQ di atas (§4.1 butir 4: index FK sesuai daftar DD). FK ke master harga, margin, tarif, dan pilihan
-- layanan tidak diindeks: baris master itu tidak pernah dihapus keras (rs_app tanpa DELETE, ADR-003), dan belum ada
-- pembacaan "harga terkunci per baris harga/margin/tarif". Pencarian per pesanan dan per quote_id dilayani UQ.
COMMENT ON TABLE app.corporate_order_price_lock IS 'class:T module:korporat alias:co_price_lock';

REVOKE ALL ON app.corporate_order_price_lock FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_order_price_lock TO rs_app;

CREATE TRIGGER tg_co_price_lock_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_order_price_lock
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_co_price_lock_reject_truncate
  BEFORE TRUNCATE ON app.corporate_order_price_lock
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
