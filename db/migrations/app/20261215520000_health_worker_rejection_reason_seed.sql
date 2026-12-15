-- db/migrations/app/20261215520000_health_worker_rejection_reason_seed.sql
-- US-203 AC3: migrasi DATA daftar alasan penolakan verifikasi tenaga kesehatan (A6.7 reason_code, konteks
-- health_worker_rejection yang sudah ada di ck_reason_code_context sejak 20261119120000). DML saja, tanpa DDL
-- (docs/05-physical-schema.md §11.3). Tanpa perubahan hak role.
--
-- Modul kritis T1 (ADR-008, ADR-021 butir 4): review DBA.
-- Sumber: PRD US-203 AC1 (yang diperiksa Verifikator: dokumen izin dan konfirmasi afiliasi klinik), AC3 (penolakan
-- dengan alasan agar tenaga kesehatan dapat memperbaiki), US-202 AC1 (dokumen wajib: STR, SIP, dokumen penugasan dari
-- klinik); KEPUTUSAN-93 (data acuan memakai UUID literal, sama di semua lingkungan; ID tetap UUIDv7, ADR-002).
--
-- STATUS DAFTAR: DRAF. PRD tidak menyebut daftar alasan penolakan tenaga kesehatan; kelima kode adalah usulan penyusun
-- US-203 yang diturunkan dari isi pemeriksaan US-203 AC1 dan dokumen US-202 AC1, `[TIDAK DIKETAHUI]` apakah disetujui
-- user. Penggantian kode atau label kelak lewat migrasi data baru (soft delete baris lama + sisip baris baru, atau
-- UPDATE label), bukan layar admin; daftar tertutup di kode (`practitioner::review_domain::RejectionReason`)
-- diperbarui di task yang sama.
--
-- Ketentuan:
-- - Idempoten: baris yang sudah ada (ID sama, atau kode aktif yang sama di konteks yang sama) tidak disisipkan ulang
--   (`ON CONFLICT DO NOTHING`).
-- - Tanpa kode `other`: keputusan (tabel T health_worker_verification_decision) tidak menyimpan teks bebas, sehingga
--   "Lainnya" tanpa keterangan tidak dapat ditindaklanjuti tenaga kesehatan.
-- - Label tidak memuat nomor STR/SIP atau nama orang (pesan dibaca tenaga kesehatan).
-- - created_by NULL: aktor = migrasi (DD STD-M, kolom aktor boleh NULL untuk sistem).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261215520000) THEN
    RAISE EXCEPTION 'migration order: version 20261215520000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

INSERT INTO app.reason_code (id, context, code, label) VALUES
  ('01a274b5-c100-7a6a-8539-05efa4830c96', 'health_worker_rejection', 'str_document_invalid',
   'Dokumen STR tidak terbaca, tidak sah, atau tidak sesuai nomor STR yang diisi'),
  ('01a274b5-c101-74bd-8f01-d1bcc5d9d509', 'health_worker_rejection', 'sip_document_invalid',
   'Dokumen SIP tidak terbaca, tidak sah, atau tidak sesuai nomor dan tanggal berakhir SIP yang diisi'),
  ('01a274b5-c102-7df1-bdad-a40c942147b9', 'health_worker_rejection', 'assignment_letter_invalid',
   'Dokumen penugasan dari klinik tidak ada, tidak terbaca, atau tidak sesuai'),
  ('01a274b5-c103-72c4-be1b-c93ce7c8e7a3', 'health_worker_rejection', 'affiliation_not_confirmed',
   'Klinik penaung tidak mengonfirmasi afiliasi Anda'),
  ('01a274b5-c104-7c02-b708-b738837f9e08', 'health_worker_rejection', 'personal_data_mismatch',
   'Data diri tidak sesuai dengan dokumen')
ON CONFLICT DO NOTHING;
