-- db/migrations/audit/20261207300000_audit_subject_corporate_participant.sql
-- CR-051 P3, TD-510 (ADR-028 butir 7, DD B3): jenis subjek data audit `corporate_participant` untuk event yang
-- menyangkut peserta perusahaan sebelum tertaut ke akun pasien. Pustaka audit (`audit::Subject::corporate_participant`)
-- mulai mengisinya; relay menulis subjek kedua dan seterusnya ke audit_event_subject (DD B1 subject_count), sehingga
-- CHECK subject_kind diperluas di sini sebelum kode yang memakainya dideploy (expand, §11.3).
--
-- Modul kritis T1 (database audit, ADR-009; file migrasi, ADR-008): review DBA dan keamanan (§11.5). Berlaku untuk
-- kedua database audit (ruang_sehat_audit dan rme_audit; nilai baru tidak dipakai RME, CHECK hanya diperluas).
-- Tidak menyentuh trigger penolak, hak, atau baris yang ada. Maju saja (ADR-019).
--
-- Kunci (§11.3): ALTER TABLE pada induk berpartisi mengambil ACCESS EXCLUSIVE pada induk dan semua partisi, dan
-- ADD CONSTRAINT CHECK memindai baris yang ada untuk validasi. Nilai yang sudah ada (care_recipient, rme_patient)
-- tetap sah, jadi validasi tidak dapat gagal. Relay menunggu paling lama lock_timeout lalu mencoba ulang; saat
-- go-live tabel masih kecil. Partisi baru (§6.2) mewarisi CHECK induk.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-audit.sql.
DO $$
BEGIN
  IF current_user <> util.fn_audit_role('audit_migration') THEN
    RAISE EXCEPTION 'migration must run as %, got % (session %)', util.fn_audit_role('audit_migration'), current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM audit._sqlx_migrations WHERE version > 20261207300000) THEN
    RAISE EXCEPTION 'migration order: version 20261207300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

ALTER TABLE audit.audit_event_subject
  DROP CONSTRAINT ck_audit_event_subject_subject_kind,
  ADD CONSTRAINT ck_audit_event_subject_subject_kind
    CHECK (subject_kind IN ('care_recipient', 'rme_patient', 'corporate_participant'));
