-- db/migrations/app/20261226510000_ordering_status_event_reason_code_index.sql
-- TD-1622 (US-811 AC1 dan AC3, laporan transaksi pasien Keuangan): index pencarian transisi konfirmasi pembayaran
-- (`reason_code = 'payment_captured'`) menurut waktu. Laporan membaca app.order_status_event dengan saringan
-- `reason_code` + `to_status` dan rentang `created_at`, terbaru dulu (`ORDER BY created_at DESC, id DESC`,
-- ordering/finance_report_repo.rs). Tanpa index ini PostgreSQL memindai seluruh riwayat status (semua pesanan, semua
-- transisi) di setiap halaman, ringkasan, dan ekspor; dengan index, pemindaian mundur hanya menyentuh event
-- `payment_captured` di rentang yang diminta. Bukti EXPLAIN (ANALYZE), data sintetis 300.000 pesanan, 935.286 event,
-- 209.641 `payment_captured` (TD-1622): halaman pertama 116 ms -> 1,5 ms, satu bulan 85 ms -> 1,3 ms, pindai ekspor
-- 501 baris satu minggu 121 ms -> 18 ms; ukuran index 33 MB (tabel 158 MB).
--
-- Modul kritis T1 (migrasi ADR-008; laporan keuangan ADR-015): review DBA. Hanya CREATE INDEX: tanpa perubahan kolom,
-- hak, atau trigger; tabel R immutable tidak disentuh isinya (ADR-004).
-- Kunci (§11.3): CREATE INDEX (bukan CONCURRENTLY, sqlx menjalankan berkas dalam transaksi) mengambil SHARE pada
-- app.order_status_event selama index dibangun: INSERT transisi status tertahan sesaat. Saat ini tabel masih kecil
-- (belum go-live); bila tabel sudah besar saat diterapkan, terapkan di jendela pemeliharaan NFR-AVL-03 (§11.3).
-- lock_timeout 5 detik membatalkan migrasi daripada menahan antrean tulis.
-- Sumber: DD A8.2 (order_status_event); docs/05-physical-schema.md §1 (penamaan ix_), §11.2 (penjaga), §11.3. Maju
-- saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261226510000) THEN
    RAISE EXCEPTION 'migration order: version 20261226510000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

CREATE INDEX ix_order_status_event_reason_code_created_at ON app.order_status_event (reason_code, created_at);
