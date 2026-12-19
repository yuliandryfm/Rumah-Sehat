-- db/migrations/app/20261219600000_partner_reverification.sql
-- US-205 / TD-764 (KEPUTUSAN-1832, owner jawaban B): Verifikator boleh mengubah nama badan usaha atau jenis rekanan
-- Aktif; rekanan lalu kembali ke Menunggu verifikasi (`active -> pending_verification`) dan dokumen izin yang
-- Disetujui diperiksa ulang. Kolom penanda waktu rekanan terakhir kali dikembalikan ke verifikasi.
--
-- Ketentuan:
-- - Expand murni (§11.3): satu kolom NULL tanpa nilai bawaan. Baris lama tetap NULL: transisi kembali ke verifikasi
--   belum pernah ada sebelum migrasi ini, sehingga tidak ada rekanan yang pernah dikembalikan (bukan tebakan).
-- - Diisi aplikasi di transaksi ubah data yang sama dengan perubahan status (onboarding_edit.rs) dan tidak pernah
--   dikosongkan: rekanan yang pernah Aktif tidak boleh dihapus lunak lewat jalur hapus pendaftaran (tetap memiliki
--   pesanan, layanan, dan riwayat), sekalipun kemudian Ditolak; sumber sistemnya tetap terkunci selama verifikasi ulang.
-- - CHECK `lifecycle_status` tidak berubah: transisi status rekanan tidak dijaga trigger (tabel kelas M, transisi
--   dijaga use case dengan kunci baris FOR UPDATE; jejak status ada di audit E-10).
-- - Tanpa COMMENT kolom: komentar kolom tabel katalog dicadangkan untuk penanda `anonymize` (db/test/tabel-app-a5.sql).
-- - Hak tidak berubah: rs_app sudah S,I,U tabel utuh (kelas M). rs_privacy_worker tidak memerlukan kolom ini.
-- - Kunci (§11.3): ADD COLUMN NULL tanpa default hanya mengubah katalog (ACCESS EXCLUSIVE sesaat, tanpa tulis ulang
--   tabel) di bawah lock_timeout 5 detik.
--
-- Modul kritis T1 (file migrasi skema, ADR-008): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261219600000) THEN
    RAISE EXCEPTION 'migration order: version 20261219600000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.partner ADD COLUMN reverification_requested_at timestamptz NULL;
