-- db/migrations/app/20270102200000_identity_document_selfie.sql
-- KEPUTUSAN-4007 (`[USER]`, lanjutan TD-2849/KEPUTUSAN-3993): akun pasien yang terhubung ke perusahaan wajib
-- verifikasi identitas dengan swafoto memegang KTP. Swafoto adalah berkas kedua pada SATU pengajuan dokumen KTP pemilik
-- akun (US-106), dilihat Verifikator bersama foto KTP (US-201), dan menjadi syarat gerbang rilis hasil lab lengkap
-- peserta korporat (`profile::api::verified_identities` -> `corporate::order::participant_result`).
--
-- Bentuk: kolom baru `identity_document.selfie_file_id` (NULL = pengajuan tanpa swafoto), bukan tabel baru:
-- - swafoto melekat pada dokumen yang sama (satu pengajuan = satu dokumen = satu DEK/wadah `identity_document`);
--   berkasnya dicatat di `stored_file` dengan wadah `identity_document` baris ini, sama dengan foto KTP, sehingga
--   retensi dan pemusnahan per wadah (ADR-013, ADR-018) mencakup keduanya;
-- - verifikasi ulang karena ubah profil (US-105 AC3) dan koreksi Petugas PDP membuat permintaan baru atas DOKUMEN YANG
--   SAMA, sehingga swafoto ikut berlaku tanpa diunggah ulang (yang diverifikasi ulang hanya nama/tanggal lahir);
-- - tabel kelas M (hak rs_app S, I, U sudah ada di tingkat tabel; tanpa hak baru), kolom bukan data Anonimkan:
--   objek swafoto dimusnahkan bersama wadahnya, bukan ditimpa (sama dengan `file_id`).
--
-- Ketentuan:
-- - FK ke `stored_file` (berkas harus ada; validasi kategori `ktp_selfie` dan bucket di aplikasi, sama dengan foto KTP).
-- - CHECK: swafoto hanya untuk dokumen KTP (KK anak tidak pernah punya swafoto, AB-03).
-- - CHECK: swafoto bukan berkas foto KTP yang sama (satu berkas tidak boleh dihitung dua kali).
-- - Tanpa index baru: tidak ada kueri yang mencari dokumen menurut `selfie_file_id` dan `stored_file` tidak pernah
--   dihapus keras (preseden `file_id`, tanpa index).
-- - Dokumen lama tanpa swafoto TIDAK di-backfill: gerbang rilis hasil korporat membacanya sebagai belum terverifikasi
--   dengan swafoto (gagal-tertutup); layanan lain (US-107) tidak terdampak.
--
-- Kunci (§11.3): ADD COLUMN nullable tanpa default (hanya katalog) + ADD CONSTRAINT FK/CHECK dengan NOT VALID lalu
-- VALIDATE di pernyataan terpisah (ACCESS EXCLUSIVE sesaat untuk ADD, SHARE UPDATE EXCLUSIVE untuk VALIDATE; semua baris
-- lama NULL sehingga VALIDATE cepat). Modul kritis T1 (file migrasi ADR-008; berkas dokumen identitas ADR-018; isolasi
-- data ADR-028 butir 3): review DBA. Maju saja (ADR-019).
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20270102200000) THEN
    RAISE EXCEPTION 'migration order: version 20270102200000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE app.identity_document ADD COLUMN selfie_file_id uuid NULL;
ALTER TABLE app.identity_document
  ADD CONSTRAINT fk_identity_document_selfie_file_id FOREIGN KEY (selfie_file_id) REFERENCES app.stored_file (id) NOT VALID;
ALTER TABLE app.identity_document
  ADD CONSTRAINT ck_identity_document_selfie_ktp_only CHECK (selfie_file_id IS NULL
    OR (document_type = 'ktp' AND selfie_file_id <> file_id)) NOT VALID;
ALTER TABLE app.identity_document VALIDATE CONSTRAINT fk_identity_document_selfie_file_id;
ALTER TABLE app.identity_document VALIDATE CONSTRAINT ck_identity_document_selfie_ktp_only;
