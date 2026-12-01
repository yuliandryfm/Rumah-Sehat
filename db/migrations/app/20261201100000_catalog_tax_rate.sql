-- db/migrations/app/20261201100000_catalog_tax_rate.sql
-- EN-24 (CR-013, KEPUTUSAN-185): tarif pajak berlaku-mulai PB-21. Pajak dihitung dari (harga rekanan + margin)
-- setelah margin diterapkan, ditambahkan ke total, dan tampil sebagai baris terpisah (AB-10a). Tabel: tax_rate (A6.8).
--
-- Modul kritis T1 (harga dan margin, file migrasi skema dan hak role database; ADR-003, ADR-008, ADR-015): review
-- DBA + keamanan.
-- Sumber: docs/04-data-dictionary.md §0.3-§0.6 A, §0.8 (pola berlaku-mulai), A6.8 (task ini); docs/05-physical-schema.md
-- §1, §4.1, §4.2 (3), §4.11, §11.2; PRD AB-10a, AB-17, AB-27, PB-21, US-801 AC1, US-812 AC4; backlog CR-013, EN-24.
-- Maju saja (ADR-019).
--
-- Ketentuan:
-- - Jenis pajak, tarif, cara pembulatan, dasar hitung per unit atau per pesanan, dan batas nilai yang sah
--   [TIDAK DIKETAHUI] (sisa PT-28, gerbang G-10). Karena itu semuanya kolom yang diisi Keuangan, bukan angka di kode
--   (KEPUTUSAN-680, KEPUTUSAN-681). Tidak ada nilai awal: tanpa baris berlaku, ringkasan harga tidak dapat dibuat
--   (gagal-tertutup, KEPUTUSAN-682). Endpoint tulis milik US-812 AC4.
-- - Satu deret berlaku-mulai untuk seluruh platform (PB-21 satu parameter): unik per effective_from di antara baris
--   yang belum terhapus. Tarif berbeda per jenis layanan atau produk [TIDAK DIKETAHUI]; bila kelak dibutuhkan, kolom
--   lingkup ditambahkan lewat migrasi expand (TD-120).
-- - rate_bp dalam basis poin (0..10000 = 0%..100%), sama dengan margin_rule.percent_bp (A6.1). Batas 0..10000 batas
--   teknis, bukan batas bisnis (US-812 AC4 batas nilai [TIDAK DIKETAHUI]).
-- - Pola §0.8: perubahan tarif = baris baru; baris yang sudah berlaku tidak dapat diubah atau dihapus lunak (trigger
--   util.fn_effective_row_lock); tanggal mundur ditolak kecuali rs_migration (util.fn_effective_row_no_backdate).
-- - Expand murni (§11.3): hanya tabel baru.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261201100000) THEN
    RAISE EXCEPTION 'migration order: version 20261201100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A6.8 tax_rate (M, berlaku-mulai): tarif pajak PB-21 atas (harga rekanan + margin), diatur Keuangan.
CREATE TABLE app.tax_rate (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  created_by        uuid        NULL,
  updated_at        timestamptz NOT NULL DEFAULT now(),
  updated_by        uuid        NULL,
  deleted_at        timestamptz NULL,
  deleted_by        uuid        NULL,
  delete_reason     text        NULL,
  tax_code          text        NOT NULL,
  display_label     text        NOT NULL,
  rate_bp           integer     NOT NULL,
  rounding_mode     text        NOT NULL,
  calculation_basis text        NOT NULL,
  effective_from    timestamptz NOT NULL,
  CONSTRAINT pk_tax_rate PRIMARY KEY (id),
  CONSTRAINT fk_tax_rate_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_tax_rate_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_tax_rate_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_tax_rate_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_tax_rate_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  -- Kode jenis pajak untuk jurnal dan laporan (jenis pajak [TIDAK DIKETAHUI], sisa PT-28): bentuk mesin saja.
  CONSTRAINT ck_tax_rate_tax_code_format CHECK (tax_code ~ '^[a-z][a-z0-9_]{0,31}$'),
  -- Label baris pajak yang tampil di ringkasan harga (AB-10a "baris terpisah").
  CONSTRAINT ck_tax_rate_display_label_length CHECK (char_length(btrim(display_label)) BETWEEN 1 AND 60),
  CONSTRAINT ck_tax_rate_rate_bp CHECK (rate_bp BETWEEN 0 AND 10000),
  -- Cara pembulatan [TIDAK DIKETAHUI] (AB-10a): dipilih Keuangan saat mengatur tarif. Nominal pajak selalu >= 0.
  CONSTRAINT ck_tax_rate_rounding_mode CHECK (rounding_mode IN ('half_up','floor','ceiling')),
  -- Dasar hitung per unit atau per pesanan [TIDAK DIKETAHUI] (AB-10a): dipilih Keuangan saat mengatur tarif.
  CONSTRAINT ck_tax_rate_calculation_basis CHECK (calculation_basis IN ('per_unit','per_order'))
);
-- Satu tarif per waktu berlaku (§0.8 butir 3); index ini juga melayani pencarian tarif berlaku pada instan t.
CREATE UNIQUE INDEX uqp_tax_rate_effective_from
  ON app.tax_rate (effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.tax_rate IS 'class:M module:katalog';

REVOKE ALL ON app.tax_rate FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.tax_rate TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.tax_rate TO rs_privacy_worker;

CREATE TRIGGER tg_tax_rate_effective_lock
  BEFORE UPDATE ON app.tax_rate
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_tax_rate_no_backdate
  BEFORE INSERT ON app.tax_rate
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');

