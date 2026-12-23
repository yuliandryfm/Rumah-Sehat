-- db/migrations/app/20261224820000_ordering_parameter_snapshot_binding.sql
-- US-304 paket 2, TD-1312 (review DBA US-304): order_parameter_snapshot (T, DD A8.8) menyimpan salinan nilai parameter
-- bisnis yang berlaku saat harga terkunci dibuat (AB-17, US-812 AC2; ADR-038 butir 4), tetapi FK lama hanya mengikat
-- business_parameter_id. Snapshot dapat menyimpan param_code, scope_key, value_number, atau unit yang berbeda dari baris
-- yang dirujuknya. Berkas ini mengikat kelima kolom itu ke satu baris business_parameter yang sama persis.
--
-- Perubahan:
-- 1. business_parameter (M berlaku-mulai, DD A6.3): UQ (id, param_code, scope_key, value_number, unit) sebagai sasaran
--    FK komposit. id sudah PK, sehingga constraint ini tidak membatasi data apa pun selain menjadi sasaran FK.
-- 2. order_parameter_snapshot: FK komposit (business_parameter_id, param_code, scope_key, value_number, unit) ->
--    business_parameter (aksi bawaan NO ACTION, KEPUTUSAN-93). FK lama fk_order_parameter_snapshot_business_parameter_id
--    tetap (tambahan saja, expand; dicakup FK baru).
--
-- Mengapa aman:
-- - Snapshot hanya dibuat dari baris yang sudah berlaku (platform::api::business_parameter_at, effective_from <= now).
--   Baris yang sudah berlaku tidak dapat diubah atau dihapus lunak (util.fn_effective_row_lock, migrasi 20261210810000),
--   jadi NO ACTION pada UPDATE kolom yang dirujuk tidak menambah larangan baru bagi penulis US-812.
-- - Baris snapshot yang ada ditulis aplikasi dari baris parameter yang sama (consultation_payment.rs
--   insert_parameter_snapshot_in_tx), sehingga validasi FK di berkas ini lolos. Pemeriksaan FK dijalankan pemilik
--   tabel; rs_app tidak perlu hak REFERENCES.
-- - Kunci (§11.3): business_parameter dan order_parameter_snapshot kecil; ADD CONSTRAINT UNIQUE membangun index kecil,
--   ADD FOREIGN KEY memvalidasi langsung (sqlx menjalankan satu berkas dalam satu transaksi, §11.2).
-- - Index ix_order_parameter_snapshot_business_parameter_id (kolom pertama FK) sudah ada sebagai pelayan FK.
--
-- Modul kritis T1 (migrasi dan hak role ADR-008; harga terkunci ADR-015): review DBA. Sumber: ADR-038 butir 4;
-- DD A6.3, A8.8; docs/05-physical-schema.md §4.1, §11.2-§11.4. Maju saja (ADR-019). Tanpa perubahan hak role.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261224820000) THEN
    RAISE EXCEPTION 'migration order: version 20261224820000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. Sasaran FK komposit.
ALTER TABLE app.business_parameter
  ADD CONSTRAINT uq_business_parameter_id_definition_value UNIQUE (id, param_code, scope_key, value_number, unit);

-- 2. Snapshot = salinan persis satu baris parameter (TD-1312).
ALTER TABLE app.order_parameter_snapshot
  ADD CONSTRAINT fk_order_parameter_snapshot_business_parameter_value
  FOREIGN KEY (business_parameter_id, param_code, scope_key, value_number, unit)
  REFERENCES app.business_parameter (id, param_code, scope_key, value_number, unit);
