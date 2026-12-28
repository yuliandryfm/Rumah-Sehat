-- db/migrations/app/20261228620000_ordering_registration_pb01_snapshot.sql
-- TD-1608 (opsi A, keputusan orkestrator; penutup TD-659 untuk klinik/lab): nilai PB-01 yang mengikat pendaftaran
-- klinik/lab disimpan sebagai salinan di harga terkunci, `order_parameter_snapshot` (T, DD A8.8), seperti sesi
-- konsultasi (ADR-038 butir 4, KEPUTUSAN-2860). Sebelumnya pembatalan sesudah bayar membaca riwayat `business_parameter`
-- pada `order_price_lock.created_at`. Aturan bisnis tidak berubah: AB-17 dan US-812 AC2 sudah menetapkan nilai saat
-- pembayaran dibuat yang berlaku.
--
-- Berkas DML saja (§11.3: satu berkas DDL atau DML). Tabel dan kolomnya sudah ada sejak 20261224600000 (lingkup
-- `clinic_registration` dan `lab_registration` sudah diizinkan ck_order_parameter_snapshot_definition), FK komposit
-- salinan-persis sejak 20261224820000; tidak ada kolom yang perlu ditambah.
--
-- Isi: untuk setiap harga terkunci pesanan `clinic_registration`/`lab_registration` yang belum punya salinan PB-01,
-- satu baris salinan dari baris `business_parameter` PB-01 lingkup jenis pesanan yang berlaku pada `created_at` harga
-- terkunci itu. Kueri pemilihnya sama persis dengan pembaca yang diganti (`platform::business_parameter_at` ->
-- parameter_repo::effective_at: `deleted_at IS NULL AND effective_from <= t ORDER BY effective_from DESC LIMIT 1`),
-- sehingga nominal refund dan batas pembatalan pesanan lama identik sebelum dan sesudah migrasi. Harga terkunci tanpa
-- nilai PB-01 yang berlaku pada waktunya tidak diberi salinan dan tetap gagal-tertutup `9003` seperti sebelumnya.
--
-- Ketentuan:
-- - ADR-004 dan §11.4: hanya INSERT baris baru ke tabel T; tidak ada baris yang diubah atau dihapus, trigger penolak
--   tidak disentuh. Pengisian ini sekali jalan lewat migrasi; aplikasi tidak punya jalur UPDATE (rs_app S, I). Jalur
--   aplikasi menulis salinan di transaksi yang sama dengan harga terkunci (`payment_link::insert_price_lock_in_tx`).
-- - Idempoten: baris yang sudah punya salinan PB-01 lingkup yang sama dilewati (NOT EXISTS, dijaga juga
--   uq_order_parameter_snapshot_lock_param_scope).
-- - ID baris dari fungsi bawaan PostgreSQL 18 uuidv7() (ADR-002, pola 20261220500000 dan 20261208500000). created_at
--   = created_at harga terkunci (salinan berlaku sejak harga dikunci, pola 20261220500000), created_by NULL (sistem,
--   migrasi).
-- - Kunci (§11.3): INSERT ... SELECT mengambil ROW EXCLUSIVE pada order_parameter_snapshot dan ACCESS SHARE pada
--   order_price_lock, patient_order, dan business_parameter (pembaca dan penulis lain tidak terhalang). Pemeriksaan FK
--   mengambil ROW SHARE pada order_price_lock dan business_parameter serta kunci baris FOR KEY SHARE pada baris yang
--   dirujuk; keduanya tidak bentrok dengan INSERT harga terkunci baru maupun hapus lunak parameter (UPDATE kolom bukan
--   kunci). Idempoten juga lewat ON CONFLICT pada uq_order_parameter_snapshot_lock_param_scope. Berkas berjalan
--   dalam satu transaksi sqlx sehingga kunci ditahan sampai COMMIT; jumlah baris kecil (pra-go-live: lokal/demo/staging,
--   production belum berisi pesanan). lock_timeout 5 detik membatalkan migrasi daripada menahan antrean tulis.
-- - Deploy bergulir (§11.3): kode lama tidak membaca salinan ini, jadi migrasi kompatibel mundur. Harga terkunci yang
--   dibuat kode lama di antara migrasi dan selesainya deploy tidak punya salinan dan akan `9003` saat dibatalkan; tidak
--   relevan sebelum go-live (production tanpa pesanan). Sesudah go-live, perubahan sejenis wajib urutan expand (kode
--   menulis keduanya) -> pengisian -> kode membaca bentuk baru.
--
-- Modul kritis T1 (harga dan pembayaran ADR-015; file migrasi ADR-008): review DBA. Maju saja (ADR-019). Sumber:
-- docs/04-data-dictionary.md A8.6, A8.8, A6.3; docs/05-physical-schema.md §11.2-§11.4; AB-17; US-812 AC2; ADR-004;
-- TD-659, TD-1608.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261228620000) THEN
    RAISE EXCEPTION 'migration order: version 20261228620000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- pengisian-pb01-mulai (penanda dipakai test apps/rs-backend/tests/payment_refund_cancellation.rs)
INSERT INTO app.order_parameter_snapshot
       (id, created_at, created_by, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number,
        unit)
SELECT uuidv7(), l.created_at, NULL, l.id, b.id, b.param_code, b.scope_key, b.value_number, b.unit
  FROM app.order_price_lock l
  JOIN app.patient_order o ON o.id = l.patient_order_id
  JOIN LATERAL (
         SELECT p.id, p.param_code, p.scope_key, p.value_number, p.unit
           FROM app.business_parameter p
          WHERE p.param_code = 'pb_01' AND p.scope_key = o.order_kind AND p.deleted_at IS NULL
            AND p.effective_from <= l.created_at
          ORDER BY p.effective_from DESC
          LIMIT 1) b ON true
 WHERE o.order_kind IN ('clinic_registration', 'lab_registration')
   AND NOT EXISTS (SELECT 1 FROM app.order_parameter_snapshot s
                    WHERE s.order_price_lock_id = l.id AND s.param_code = 'pb_01' AND s.scope_key = o.order_kind)
    ON CONFLICT ON CONSTRAINT uq_order_parameter_snapshot_lock_param_scope DO NOTHING;
-- pengisian-pb01-selesai
