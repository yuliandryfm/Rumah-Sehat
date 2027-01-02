-- db/migrations/app/20261231411000_claim_rejection_reason_seed.sql
-- US-807 bagian 2 (AC4): migrasi DATA daftar alasan penolakan klaim refund (A6.7 reason_code, konteks claim_rejection,
-- sudah ada di CHECK ck_reason_code_context sejak 20261119120000). DML saja, tanpa DDL (docs/05-physical-schema.md
-- §11.3). Tanpa perubahan hak role.
--
-- Modul kritis T1 (klaim ADR-015; ADR-008, ADR-021 butir 4): review DBA.
-- Sumber: PRD US-807 AC4 (penolakan wajib alasan; pasien diberi tahu alasannya), §3.5 RF-07 ("layanan gagal karena
-- gangguan platform Ruang Sehat"); DD A14.7 (reason_code + note_enc wajib untuk penolakan); KEPUTUSAN-93 (data acuan
-- memakai UUID literal, sama di semua lingkungan; ID tetap UUIDv7, ADR-002).
--
-- STATUS DAFTAR: ditetapkan owner (KEPUTUSAN-4034, opsi A: dua kode ini dulu). PRD tidak menyebut daftar alasan. `not_platform_failure`
-- diturunkan dari definisi RF-07 (satu-satunya kasus klaim yang dapat diajukan saat ini); `other` tersedia karena setiap
-- penolakan wajib membawa keterangan bebas yang dibaca pasien (DD A14.7 `note_enc`), sehingga "Alasan lain" selalu
-- dapat ditindaklanjuti. Penggantian kode atau label kelak lewat migrasi data baru (soft delete baris lama + sisip baris
-- baru, atau UPDATE label); aplikasi membaca daftar aktif dari tabel (bukan daftar tertutup di kode).
--
-- Ketentuan:
-- - Idempoten: baris yang sudah ada (ID sama, atau kode aktif yang sama di konteks yang sama) tidak disisipkan ulang
--   (`ON CONFLICT DO NOTHING`).
-- - Label tanpa data pasien, rekanan, atau nominal.
-- - created_by NULL: aktor = migrasi (DD STD-M, kolom aktor boleh NULL untuk sistem).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261231411000) THEN
    RAISE EXCEPTION 'migration order: version 20261231411000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

INSERT INTO app.reason_code (id, context, code, label) VALUES
  ('01a2cbf8-a600-713d-8478-2de6bf4144dd', 'claim_rejection', 'not_platform_failure',
   'Kejadian bukan gangguan platform Ruang Sehat'),
  ('01a2cbf8-a600-7f61-865c-e84e2d7e3412', 'claim_rejection', 'other',
   'Alasan lain (lihat keterangan)')
ON CONFLICT DO NOTHING;
