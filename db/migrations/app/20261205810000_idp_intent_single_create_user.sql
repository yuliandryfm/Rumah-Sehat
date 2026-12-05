-- db/migrations/app/20261205810000_idp_intent_single_create_user.sql
-- A32-T14 perbaikan review T1 atas B3-B4 (6880e48): review keamanan M-1 (Sedang).
-- Satu niat create_user per akun (KEPUTUSAN-1045): partial unique index uqp_idp_intent_account_id_create_user
-- (account_id) WHERE operation = 'create_user' pada app.idp_provisioning_intent.
--
-- Masalah (review keamanan B3-B4 M-1): pengikatan akun <-> pengguna Keycloak (KEPUTUSAN-986, identity::api::bound_email
-- dan prasyarat identitas handler reset B5a) menerima niat create_user mana pun milik akun yang riwayatnya succeeded.
-- rs_app yang diretas dapat mengembalikan akun ke pending_provisioning tanpa idp_subject (CHECK ck_account_idp_subject
-- mengizinkannya) lalu menyisipkan niat create_user kedua; worker IdP membuat pengguna Keycloak baru dengan email
-- pilihan penyerang dan rs_intent_id = niat kedua, sehingga email pemberitahuan pemilik dan pengikatan reset dibelokkan.
-- Dengan indeks ini niat create_user kedua untuk akun yang sama ditolak 23505 oleh database untuk semua role (termasuk
-- pemilik), sehingga pengikatan selalu menunjuk niat pembuat yang pertama dan satu-satunya.
--
-- Jalur sah tidak terpengaruh: register_pending_account (identity/idp_service.rs) selalu membuat akun BARU bersama
-- niat create_user-nya; kegagalan penyediaan menghapus lunak akun itu (abandon_pending_account) dan pendaftaran ulang
-- membuat akun baru. Tidak ada kode yang mencatat niat create_user kedua untuk akun yang sama. CHECK pada baris baru
-- dievaluasi sebelum penyisipan indeks, sehingga test CHECK yang ada (23514) tidak berubah.
--
-- Modul kritis T1 (file migrasi skema; autentikasi/pemulihan akses): review DBA + keamanan. Maju saja (ADR-019); tidak
-- mengubah data dan hak. Data production belum ada; bila basis data lokal lama memuat dua niat create_user untuk satu
-- akun, pembangunan indeks gagal (gagal-tertutup) dan basis data lokal dibuat ulang. Kunci (§11.3): CREATE UNIQUE INDEX
-- (bukan CONCURRENTLY, tidak boleh di dalam transaksi migrasi) mengambil SHARE pada idp_provisioning_intent (menahan
-- INSERT niat selama pembangunan indeks; tabel kecil) di bawah lock_timeout 5 detik.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261205810000) THEN
    RAISE EXCEPTION 'migration order: version 20261205810000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- A1.5 idp_provisioning_intent: satu niat create_user per akun.
CREATE UNIQUE INDEX uqp_idp_intent_account_id_create_user
  ON app.idp_provisioning_intent (account_id) WHERE operation = 'create_user';
