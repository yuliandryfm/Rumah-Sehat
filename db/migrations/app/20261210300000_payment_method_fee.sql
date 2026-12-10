-- db/migrations/app/20261210300000_payment_method_fee.sql
-- CR-057 Paket 1C (ADR-036 butir 5, US-1927 AC1-AC4; KEPUTUSAN-1622, KEPUTUSAN-1629, KEPUTUSAN-1647). Tarif biaya
-- layanan pembayaran per metode, berlaku-mulai, diatur Keuangan (DD A6.4, kelas M, modul Pembayaran menurut
-- docs/04-arsitektur.md §3 "Pembayaran -> A6 (... tarif metode)").
--
-- Catatan rancangan: docs/05-physical-schema.md §16.1 baris 1C mengandaikan tabel A6.4 sudah ada (ADD COLUMN segment
-- ... DEFAULT 'patient' lalu ganti UQp). Tabel itu belum pernah dimigrasi (pembayaran pasien A12 belum dibangun,
-- TD-126/TD-127), sehingga migrasi ini MEMBUAT tabelnya langsung dengan bentuk akhir CR-057: kolom segment wajib
-- tanpa nilai bawaan (tidak ada baris lama; penyisipan tanpa segmen ditolak alih-alih diam-diam menjadi segmen pasien)
-- dan UQp (segment, method_code, effective_from).
--
-- Ketentuan:
-- - Tanpa nilai awal: daftar metode, besaran, dan biaya aktual DOKU [TIDAK DIKETAHUI] sampai PT-36. Metode tanpa tarif
--   berlaku untuk segmen korporat tidak ditawarkan ke HR (US-1927 AC3, gagal tertutup).
-- - charged_to: segmen patient -> (patient, partner_share) sesuai DD A6.4 asal; segmen corporate -> payer untuk metode
--   non-QRIS dan partner_share untuk QRIS (ADR-036 butir 5, AB-12 varian korporat). QRIS di segmen apa pun hanya
--   partner_share: MDR QRIS tidak boleh dibebankan ke konsumen [SRC-24], [USER] Q1 = B.
-- - Metode segmen corporate dibatasi pada tiga kelompok yang diputuskan pemilik [USER] P3 (KEPUTUSAN-1610): virtual
--   account (VIRTUAL_ACCOUNT_*), QRIS, kartu kredit (CREDIT_CARD); kode mengikuti nilai payment.payment_method_types
--   DOKU Checkout [SRC-1947].
-- - Rumus (fungsi murni di apps/rs-backend/src/modules/payment/fee.rs): biaya = fixed_idr + pembulatan setengah ke atas
--   (dasar x percent_bp / 10000) ke Rupiah penuh (pola KEPUTUSAN-673/676).
-- - Hak: M rs_app S, I, U tanpa DELETE + pekerja privasi S (pola §4.2 (3), sama dengan tax_rate).
-- - Kunci (§11.3): CREATE TABLE baru, tanpa tabel yang sudah ada disentuh.
--
-- Modul kritis T1 (harga dan pembayaran ADR-015, migrasi ADR-008): review DBA. Sumber: DD A6.4; docs/05-physical-schema.md
-- §4.2, §16.1 (1C); ADR-036 butir 5. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261210300000) THEN
    RAISE EXCEPTION 'migration order: version 20261210300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE TABLE app.payment_method_fee (
  id             uuid        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  created_by     uuid        NULL,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  updated_by     uuid        NULL,
  deleted_at     timestamptz NULL,
  deleted_by     uuid        NULL,
  delete_reason  text        NULL,
  segment        text        NOT NULL,
  method_code    text        NOT NULL,
  display_name   text        NOT NULL,
  fee_type       text        NOT NULL,
  fixed_idr      bigint      NULL,
  percent_bp     integer     NULL,
  charged_to     text        NOT NULL,
  effective_from timestamptz NOT NULL,
  CONSTRAINT pk_payment_method_fee PRIMARY KEY (id),
  CONSTRAINT fk_payment_method_fee_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_payment_method_fee_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_payment_method_fee_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT ck_payment_method_fee_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_payment_method_fee_reason_length CHECK (delete_reason IS NULL OR char_length(delete_reason) <= 500),
  CONSTRAINT ck_payment_method_fee_segment CHECK (segment IN ('patient','corporate')),
  -- Kode metode penyedia (huruf besar, angka, garis bawah), misalnya QRIS, CREDIT_CARD, VIRTUAL_ACCOUNT_BCA [SRC-1947].
  CONSTRAINT ck_payment_method_fee_method_code CHECK (method_code ~ '^[A-Z][A-Z0-9_]{1,63}$'),
  CONSTRAINT ck_payment_method_fee_display_name CHECK (
    char_length(display_name) BETWEEN 1 AND 100 AND display_name = btrim(display_name)),
  CONSTRAINT ck_payment_method_fee_fee_type CHECK (fee_type IN ('none','fixed','percent','fixed_plus_percent')),
  CONSTRAINT ck_payment_method_fee_fixed_idr CHECK (fixed_idr IS NULL OR fixed_idr BETWEEN 0 AND 999999999999),
  CONSTRAINT ck_payment_method_fee_percent_bp CHECK (percent_bp IS NULL OR percent_bp BETWEEN 0 AND 10000),
  -- Komponen terisi tepat sesuai jenis tarif (tanpa komponen "kosong berarti nol").
  CONSTRAINT ck_payment_method_fee_components CHECK (
    (fee_type = 'none' AND fixed_idr IS NULL AND percent_bp IS NULL)
    OR (fee_type = 'fixed' AND fixed_idr IS NOT NULL AND percent_bp IS NULL)
    OR (fee_type = 'percent' AND fixed_idr IS NULL AND percent_bp IS NOT NULL)
    OR (fee_type = 'fixed_plus_percent' AND fixed_idr IS NOT NULL AND percent_bp IS NOT NULL)),
  CONSTRAINT ck_payment_method_fee_charged_to CHECK (charged_to IN ('patient','partner_share','payer')),
  -- Konsistensi pembebanan per segmen (DD A6.4 CR-057).
  CONSTRAINT ck_payment_method_fee_segment_charged_to CHECK (
    (segment = 'patient' AND charged_to IN ('patient','partner_share'))
    OR (segment = 'corporate' AND charged_to IN ('payer','partner_share'))),
  -- MDR QRIS tidak dibebankan ke pembayar di segmen apa pun [SRC-24], [USER] Q1 = B.
  CONSTRAINT ck_payment_method_fee_qris_charged_to CHECK (method_code <> 'QRIS' OR charged_to = 'partner_share'),
  -- Korporat: biaya metode non-QRIS hanya ke pembayar (ADR-036 butir 5); potongan bagian klinik hanya MDR QRIS (butir 1).
  CONSTRAINT ck_payment_method_fee_corporate_non_qris CHECK (
    segment <> 'corporate' OR method_code = 'QRIS' OR charged_to = 'payer'),
  -- Korporat: hanya VA, QRIS, kartu kredit [USER] P3 (KEPUTUSAN-1610).
  CONSTRAINT ck_payment_method_fee_corporate_method CHECK (
    segment <> 'corporate' OR method_code IN ('QRIS','CREDIT_CARD') OR method_code ~ '^VIRTUAL_ACCOUNT_[A-Z0-9_]+$')
);
-- Satu tarif per segmen per metode per waktu berlaku (DD A6.4 CR-057, pengganti UQp (method_code, effective_from)).
CREATE UNIQUE INDEX uqp_payment_method_fee_segment_method_code_effective_from
  ON app.payment_method_fee (segment, method_code, effective_from) WHERE deleted_at IS NULL;   -- [SRC-33]
COMMENT ON TABLE app.payment_method_fee IS 'class:M module:pembayaran';

REVOKE ALL ON app.payment_method_fee FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.payment_method_fee TO rs_app;    -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.payment_method_fee TO rs_privacy_worker;

CREATE TRIGGER tg_payment_method_fee_effective_lock
  BEFORE UPDATE ON app.payment_method_fee
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_lock();
CREATE TRIGGER tg_payment_method_fee_no_backdate
  BEFORE INSERT ON app.payment_method_fee
  FOR EACH ROW EXECUTE FUNCTION util.fn_effective_row_no_backdate('rs_migration');
