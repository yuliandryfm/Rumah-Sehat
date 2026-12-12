-- db/migrations/app/20261211300000_catalog_partner_fee_rule.sql
-- US-810 AC1 (BR-043, BR-063, PB-12): biaya rekanan klinik dan lab, berlaku-mulai, diatur Keuangan (DD A6.2, kelas M).
--
-- Ketentuan:
-- - Tabel dibuat persis DD A6.2 dengan pola §0.8 (trigger kunci baris berlaku dan larangan menanggalmundurkan).
-- - Modul pemilik: Katalog, sama dengan margin_rule (A6.1) yang ditulis halaman keuangan rekanan yang sama (US-809).
--   docs/04-arsitektur.md §3 memetakan A6 "biaya rekanan" ke modul Pembayaran; penyimpangan ini mengikuti margin_rule
--   yang sudah berada di modul Katalog (KEPUTUSAN usulan di laporan task).
-- - Tanpa nilai awal: nilai biaya rekanan dan cara penagihannya [TIDAK DIKETAHUI] (PT-17, AB-24, US-810 AC3). Rekanan
--   tanpa baris berlaku = belum ada pengaturan (bukan "tidak ada biaya"); jenis `none` harus diisi Keuangan secara sadar.
-- - amount_idr dibatasi 0 .. 999999999999 (batas nilai Rupiah di pustaka audit, pola margin_rule KEPUTUSAN-571) agar E-14
--   dapat mencatat nilainya. DD A6.2 hanya menyebut `>= 0`; batas atas menyamai tabel berlaku-mulai lain.
-- - Hanya klinik dan lab (US-810 AC1) diperiksa aplikasi di bawah kunci FOR SHARE baris rekanan; tabel partner tidak
--   disentuh (tanpa UNIQUE (id, partner_type) untuk FK komposit).
-- - Hak: M rs_app S, I, U tanpa DELETE + pekerja privasi S (pola §4.2 (3), sama dengan margin_rule).
-- - Kunci (§11.3): CREATE TABLE baru, tanpa tabel yang sudah ada disentuh.
--
-- Modul kritis T1 (harga dan kewajiban rekanan ADR-015, migrasi ADR-008): review DBA. Sumber: DD §0.8, A6.2;
-- docs/05-physical-schema.md §4.2 (3), §11.2; PRD US-810. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261211300000) THEN
    RAISE EXCEPTION 'migration order: version 20261211300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A6.2 partner_fee_rule (M, berlaku-mulai): biaya rekanan klinik dan lab (PB-12).
CREATE TABLE app.partner_fee_rule (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  partner_id     uuid        NOT NULL,
  fee_type       text        NOT NULL,
  amount_idr     bigint      NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_partner_fee_rule PRIMARY KEY (id),
  CONSTRAINT fk_partner_fee_rule_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_fee_rule_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_fee_rule_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_partner_fee_rule_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner (id),
  CONSTRAINT ck_partner_fee_rule_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_partner_fee_rule_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_partner_fee_rule_fee_type CHECK (fee_type IN ('none','monthly_subscription','per_registration')),
  CONSTRAINT ck_partner_fee_rule_amount_idr CHECK (amount_idr IS NULL OR amount_idr BETWEEN 0 AND 999999999999),
  -- Nilai terisi tepat bila jenisnya berbayar (DD A6.2): `none` tanpa nilai, jenis lain wajib nilai.
  CONSTRAINT ck_partner_fee_rule_type_amount CHECK ((fee_type = 'none') = (amount_idr IS NULL))
);
-- Satu baris per rekanan per waktu berlaku; index ini juga melayani FK partner_id (§0.8 butir 3).
CREATE UNIQUE INDEX uqp_partner_fee_rule_partner_id_effective_from
  ON app.partner_fee_rule (partner_id, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.partner_fee_rule IS 'class:M module:katalog';

REVOKE ALL ON app.partner_fee_rule FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.partner_fee_rule TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.partner_fee_rule TO rs_privacy_worker;

CREATE TRIGGER tg_partner_fee_rule_effective_lock
  BEFORE UPDATE ON app.partner_fee_rule
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_partner_fee_rule_no_backdate
  BEFORE INSERT ON app.partner_fee_rule
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');
