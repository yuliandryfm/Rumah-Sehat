-- db/migrations/app/20261229100000_order_parameter_snapshot_pb01_scope.sql
-- TD-2805 (catatan DBA M1ad atas TD-1608): penegak database bahwa salinan PB-01 di harga terkunci
-- (`order_parameter_snapshot`, T, DD A8.8) berlingkup jenis pesanan harga terkunci itu
-- (`scope_key = patient_order.order_kind`, lewat `order_price_lock.patient_order_id`). Sebelumnya hanya dijaga aplikasi
-- (`payment_link::insert_price_lock_in_tx` menyalin PB-01 lingkup `order_kind` sumber harga; konsultasi menyalin
-- lingkup `consultation`) dan pembaca gagal-tertutup (`cancel_paid::locked_pb_01` mencari lingkup jenis pesanan; tanpa
-- baris = `9003`/aturan pembatalan null). Aturan bisnis tidak berubah: AB-17 dan US-812 AC2 (nilai PB-01 lingkup
-- layanan pesanan yang berlaku saat pembayaran dibuat).
--
-- Isi: fungsi penjaga `app.fn_order_parameter_snapshot_pb01_scope()` dan trigger BEFORE INSERT FOR EACH ROW. Baris
-- `param_code = 'pb_01'` ditolak `check_violation` dengan constraint bernama
-- `ck_order_parameter_snapshot_pb01_scope` bila `scope_key` berbeda dari `order_kind` pesanan harga terkunci. Baris
-- PB-02/PB-03 (lingkup kosong) tidak disentuh. Harga terkunci yang tidak ada dibiarkan ke FK
-- `fk_order_parameter_snapshot_order_price_lock_id` (galat lebih jelas; FK tetap diperiksa di akhir pernyataan).
--
-- Mengapa aman:
-- - Semua penulis yang ada lolos: jalur aplikasi (`consultation_payment::insert_parameter_snapshot_in_tx` dari
--   `payment_link::insert_price_lock_in_tx`: PB-01 lingkup `order_kind` sumber harga `partner_service_price`, atau
--   `consultation` untuk tarif konsultasi, yang dijamin ck_order_price_source_kind sama dengan jenis pesanan) dan
--   pengisian 20261228620000 (memilih `scope_key = o.order_kind`). Baris yang sudah ada diperiksa sekali oleh blok
--   DO di akhir berkas: migrasi gagal bila ada baris lama berlingkup lain (catatan DBA M2ac N1), bukan diasumsikan.
-- - `patient_order` dan `order_price_lock` kelas T (tanpa UPDATE/DELETE), jadi `order_kind` yang dibaca tidak dapat
--   berubah sesudah pemeriksaan; tidak perlu kunci baris.
-- - SECURITY INVOKER (bawaan): role aplikasi rs_app sudah punya SELECT atas `order_price_lock` dan `patient_order`.
--   `SET search_path = pg_catalog, pg_temp` dan nama objek berskema (§6.2, CR-020). EXECUTE dicabut dari PUBLIC (T-03).
-- - Kunci DDL (§11.3): CREATE TRIGGER mengambil SHARE ROW EXCLUSIVE pada `order_parameter_snapshot` (tabel kecil,
--   penulis hanya saat harga dikunci) sampai COMMIT berkas ini; lock_timeout 5 detik membatalkan migrasi daripada
--   menahan antrean tulis. Tanpa perubahan tabel, index, maupun hak role.
-- - Deploy bergulir: kode lama dan baru menulis lingkup yang sama, jadi kompatibel dua arah.
--
-- Modul kritis T1 (harga dan pembayaran ADR-015; file migrasi ADR-008): review DBA. Maju saja (ADR-019). Sumber:
-- docs/04-data-dictionary.md A8.8; docs/05-physical-schema.md §6.2, §11.2-§11.4; AB-17; US-812 AC2; TD-1608, TD-2805.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261229100000) THEN
    RAISE EXCEPTION 'migration order: version 20261229100000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE FUNCTION app.fn_order_parameter_snapshot_pb01_scope()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_order_kind text;
BEGIN
  IF NEW.param_code <> 'pb_01' THEN
    RETURN NEW;
  END IF;
  SELECT o.order_kind INTO v_order_kind
    FROM app.order_price_lock l
    JOIN app.patient_order o ON o.id = l.patient_order_id
   WHERE l.id = NEW.order_price_lock_id;
  -- Harga terkunci tidak ada: FK fk_order_parameter_snapshot_order_price_lock_id yang menolak.
  IF v_order_kind IS NOT NULL AND NEW.scope_key IS DISTINCT FROM v_order_kind THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_order_parameter_snapshot_pb01_scope',
      MESSAGE = 'ck_order_parameter_snapshot_pb01_scope: a PB-01 snapshot is scoped to the order kind of its price lock';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_order_parameter_snapshot_pb01_scope() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_order_parameter_snapshot_pb01_scope() IS
  'Salinan PB-01 harga terkunci berlingkup jenis pesanan harga terkunci itu (scope_key = patient_order.order_kind; DD A8.8, AB-17, US-812 AC2, TD-2805)';
CREATE TRIGGER tg_order_parameter_snapshot_pb01_scope
  BEFORE INSERT ON app.order_parameter_snapshot
  FOR EACH ROW EXECUTE FUNCTION app.fn_order_parameter_snapshot_pb01_scope();

-- Validasi baris lama (catatan DBA M2ac N1): migrasi gagal bila ada salinan PB-01 yang sudah ada berlingkup lain
-- dari jenis pesanan harga terkuncinya. Dijalankan sesudah CREATE TRIGGER, sehingga kunci SHARE ROW EXCLUSIVE sudah
-- menahan sisipan baru selama pemeriksaan. Tabel kecil (pra-go-live).
DO $$
BEGIN
  IF EXISTS (
    SELECT 1
      FROM app.order_parameter_snapshot s
      JOIN app.order_price_lock l ON l.id = s.order_price_lock_id
      JOIN app.patient_order o ON o.id = l.patient_order_id
     WHERE s.param_code = 'pb_01' AND s.scope_key IS DISTINCT FROM o.order_kind
  ) THEN
    RAISE EXCEPTION 'ck_order_parameter_snapshot_pb01_scope: existing PB-01 snapshot rows are scoped differently from their order kind (TD-2805)';
  END IF;
END $$;
