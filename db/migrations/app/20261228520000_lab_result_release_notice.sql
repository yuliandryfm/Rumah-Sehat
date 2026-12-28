-- db/migrations/app/20261228520000_lab_result_release_notice.sql
-- TD-2701 (US-1915 AC4, UP-87 `[USER] C21-P4`): pemberitahuan "hasil lab tersedia" ke akun pasien tertaut saat hasil
-- lab peserta pesanan korporat yang DITAHAN ketika diterima (kehadiran berlaku belum Hadir dengan konfirmasi
-- identitas) akhirnya dirilis karena kehadiran Hadir + identitas dikonfirmasi dicatat kemudian. Modul Hasil lab
-- (`lab_result`, kode modul 09).
--
-- Tabel baru:
--   lab_result_release_notice (T, USULAN di luar DD; pola order_reminder US-1002): satu baris per hasil lab peserta
--   korporat yang pemberitahuan rilis pertamanya sudah dijadwalkan (notification::api::notify_patient di transaksi
--   yang sama), baik saat diterima dalam keadaan sudah dirilis maupun saat rilis menyusul.
--
-- Ketentuan:
-- - Kunci deduplikasi: UQ (lab_result_id). Aplikasi menyisipkan dengan ON CONFLICT DO NOTHING dan hanya memberi tahu
--   bila baris benar-benar tersisip, jadi pasien diberi tahu tepat satu kali per hasil walau kehadiran dikoreksi
--   bolak-balik (Hadir -> Tidak hadir -> Hadir), permintaan dikirim ulang, atau dua pencatat berjalan bersamaan.
--   Notifikasi di dalam aplikasi (kelas L, dimusnahkan menurut retensi) tidak dipakai sebagai penanda karena tidak
--   permanen dan tidak dideduplikasi.
-- - Hanya ID dan waktu: tanpa data pribadi, tanpa nilai hasil, tanpa isi notifikasi (AB-73). Penerima dibaca dari
--   penautan peserta saat rilis.
-- - Aplikasi hanya menulis baris untuk hasil peserta korporat (US-1915); skema tidak membatasi sasaran karena baris
--   tidak memberi akses apa pun (akses hasil tetap dihitung saat dibaca, participant_result.rs).
-- - created_by selalu NULL (pelaku sistem: penerimaan rekanan atau pencatatan kehadiran yang sudah beraudit E-06/E-09).
-- - Hak: T rs_app S, I; trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004, KEPUTUSAN-95). rs_privacy_worker SELECT kolom
--   ID, FK wadah, created_at (§0.6 A kelas T), cukup untuk menemukan baris saat pemusnahan wadah (TD-2704).
-- - Retensi mengikuti wadah lab_result yang dirujuk (TD-2704); baris ini tidak dihapus sendiri.
-- - Kunci (§11.3): CREATE TABLE baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada lab_result dan account.
--
-- Modul kritis T1 (file migrasi ADR-008; berkas klinis ADR-018): review DBA. Maju saja (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261228520000) THEN
    RAISE EXCEPTION 'migration order: version 20261228520000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. lab_result_release_notice (T).
CREATE TABLE app.lab_result_release_notice (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  lab_result_id uuid        NOT NULL,
  CONSTRAINT pk_lab_result_release_notice PRIMARY KEY (id),
  CONSTRAINT fk_lab_result_release_notice_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_lab_result_release_notice_lab_result_id FOREIGN KEY (lab_result_id) REFERENCES app.lab_result (id),
  -- Tepat satu pemberitahuan rilis per hasil; juga pelayan FK lab_result_id.
  CONSTRAINT uq_lab_result_release_notice_lab_result_id UNIQUE (lab_result_id),
  CONSTRAINT ck_lab_result_release_notice_created_by CHECK (created_by IS NULL)
);
COMMENT ON TABLE app.lab_result_release_notice IS 'class:T module:hasil_lab';

REVOKE ALL ON app.lab_result_release_notice FROM PUBLIC;
GRANT SELECT, INSERT ON app.lab_result_release_notice TO rs_app;
GRANT SELECT (id, created_at, lab_result_id) ON app.lab_result_release_notice TO rs_privacy_worker;

CREATE TRIGGER tg_lab_result_release_notice_reject_ud
  BEFORE UPDATE OR DELETE ON app.lab_result_release_notice
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_lab_result_release_notice_reject_truncate
  BEFORE TRUNCATE ON app.lab_result_release_notice
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
