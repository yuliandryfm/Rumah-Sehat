-- db/test/tabel-app-a17-salinan.sql: test tabel A17.5 data_export_package (berkas salinan data pribadi; US-1604) di
-- database ruang_sehat. Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik di
-- db/test/kelas-app.sql bagian A, T-01 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus (komentar
-- kelas, kolom, hak persis, trigger penolak, index) dan perilaku dengan role sungguhan (positif dan negatif). Satu
-- transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A17.5; docs/05-physical-schema.md §4.5, §12; PRD US-1604 AC1, AC2;
-- ADR-004, ADR-018.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A17.5 komentar kelas: T modul privasi',
  ARRAY(SELECT coalesce(obj_description('app.data_export_package'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.data_export_package'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:privasi'));
SELECT pg_temp.uji_nol('A17.5 kolom persis (DD A17.5)',
  ARRAY(SELECT s.x FROM (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':'
                                           || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END, ',' ORDER BY attnum) AS x
                           FROM pg_attribute WHERE attrelid = 'app.data_export_package'::regclass AND attnum > 0
                            AND NOT attisdropped) s
         WHERE s.x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,data_subject_request_id:uuid:nn,format:text:nn,file_id:uuid:nn,download_expires_at:timestamp with time zone:nn'));
SELECT pg_temp.uji_nol('A17.5 hak tabel persis: rs_app S,I; tanpa pekerja privasi (per kolom), relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT coalesce(a.k, '<kosong>')
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.data_export_package'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'));
SELECT pg_temp.uji_nol('A17.5 hak per kolom persis: pekerja privasi SELECT id, created_at, FK subjek (T-06)',
  ARRAY(SELECT coalesce(a.k, '<kosong>')
          FROM (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || x.privilege_type || ':' || att.attname, ','
                                  ORDER BY att.attname) AS k
                  FROM pg_attribute att, aclexplode(att.attacl) x
                 WHERE att.attrelid = 'app.data_export_package'::regclass AND att.attnum > 0) a
         WHERE a.k IS DISTINCT FROM
           'rs_privacy_worker:SELECT:created_at,rs_privacy_worker:SELECT:data_subject_request_id,rs_privacy_worker:SELECT:file_id,rs_privacy_worker:SELECT:id'));
SELECT pg_temp.uji_nol('A17.5 trigger penolak UPDATE/DELETE dan TRUNCATE',
  ARRAY(SELECT coalesce(g.k, '<kosong>')
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                 WHERE tgrelid = 'app.data_export_package'::regclass AND NOT tgisinternal) g
         WHERE g.k IS DISTINCT FROM 'tg_data_export_package_reject_truncate,tg_data_export_package_reject_ud'));
SELECT pg_temp.uji_nol('A17.5 index persis: pk, UQ permintaan+format (DD), UQ berkas',
  ARRAY(SELECT pg_temp.uji_indeks('app.data_export_package', ARRAY[
    'CREATE UNIQUE INDEX pk_data_export_package ON app.data_export_package USING btree (id)',
    'CREATE UNIQUE INDEX uq_data_export_package_data_subject_request_id_format ON app.data_export_package USING btree (data_subject_request_id, format)',
    'CREATE UNIQUE INDEX uq_data_export_package_file_id ON app.data_export_package USING btree (file_id)'])));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a1751', 'patient', 'pasien', 'sub-a175-pasien', 'a175-pasien@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a1752', '00000000-0000-7000-8000-0000000a1751', 'normal');
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex)
  VALUES ('00000000-0000-7000-8000-0000000a1753', '00000000-0000-7000-8000-0000000a1752', true, NULL, 'Pemilik Sintetis', '1990-01-01', 'female');
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
  VALUES ('00000000-0000-7000-8000-0000000a1754', 'data_subject_request', '00000000-0000-7000-8000-0000000a1755', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id,
                                      reauthenticated_at, due_at)
  VALUES ('00000000-0000-7000-8000-0000000a1755', '2027-03-01 03:00:00+00', 'DS-270301-B7R1KD', '00000000-0000-7000-8000-0000000a1752',
          '00000000-0000-7000-8000-0000000a1753', 'access_copy', '00000000-0000-7000-8000-0000000a1754', '2027-03-01 03:00:00+00',
          '2027-03-04 03:00:00+00');
INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, container_type, container_id, mime_type, size_bytes,
                             sha256, validated_at)
  VALUES ('00000000-0000-7000-8000-0000000a1756', 'export', 'files/00000000-0000-7000-8000-0000000a1756', 'data_export',
          '00000000-0000-7000-8000-0000000a1751', 'data_subject_request', '00000000-0000-7000-8000-0000000a1755', 'application/json', 2,
          '\x00', now()),
         ('00000000-0000-7000-8000-0000000a1757', 'export', 'files/00000000-0000-7000-8000-0000000a1757', 'data_export',
          '00000000-0000-7000-8000-0000000a1751', 'data_subject_request', '00000000-0000-7000-8000-0000000a1755', 'application/json', 2,
          '\x00', now());
RESET ROLE;

SELECT pg_temp.uji_boleh('A17.5 rs_api menulis paket salinan dapat dibaca mesin', 'rs_api',
  $q$INSERT INTO app.data_export_package (id, created_at, created_by, data_subject_request_id, format, file_id, download_expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a1758', '2027-03-02 03:00:00+00', '00000000-0000-7000-8000-0000000a1751',
               '00000000-0000-7000-8000-0000000a1755', 'machine_readable', '00000000-0000-7000-8000-0000000a1756',
               '2027-03-09 03:00:00+00')$q$, 1);
SELECT pg_temp.uji_tolak('A17.5 NEG paket kedua untuk permintaan dan format yang sama (UQ DD)', 'rs_api',
  $q$INSERT INTO app.data_export_package (id, data_subject_request_id, format, file_id, download_expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a1759', '00000000-0000-7000-8000-0000000a1755', 'machine_readable',
               '00000000-0000-7000-8000-0000000a1757', '2027-03-09 03:00:00+00')$q$,
  '23505', 'uq_data_export_package_data_subject_request_id_format');
SELECT pg_temp.uji_tolak('A17.5 NEG format di luar CHECK DD', 'rs_api',
  $q$INSERT INTO app.data_export_package (id, data_subject_request_id, format, file_id, download_expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a1759', '00000000-0000-7000-8000-0000000a1755', 'pdf',
               '00000000-0000-7000-8000-0000000a1757', '2027-03-09 03:00:00+00')$q$,
  '23514', 'ck_data_export_package_format');
SELECT pg_temp.uji_tolak('A17.5 NEG satu berkas untuk dua paket', 'rs_api',
  $q$INSERT INTO app.data_export_package (id, data_subject_request_id, format, file_id, download_expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a1759', '00000000-0000-7000-8000-0000000a1755', 'human_readable',
               '00000000-0000-7000-8000-0000000a1756', '2027-03-09 03:00:00+00')$q$,
  '23505', 'uq_data_export_package_file_id');
SELECT pg_temp.uji_tolak('A17.5 NEG rs_api UPDATE paket (Transaksi, ADR-004)', 'rs_api',
  $q$UPDATE app.data_export_package SET download_expires_at = '2027-04-01 00:00:00+00'$q$, '42501', 'permission denied for table data_export_package');
SELECT pg_temp.uji_tolak('A17.5 NEG rs_api DELETE paket', 'rs_api',
  $q$DELETE FROM app.data_export_package$q$, '42501', 'permission denied for table data_export_package');
SELECT pg_temp.uji_tolak('A17.5 NEG pemilik skema pun tidak dapat UPDATE (trigger penolak)', 'rs_migration',
  $q$UPDATE app.data_export_package SET format = 'human_readable'$q$, '42501', 'immutable_violation');
SELECT pg_temp.uji_tolak('A17.5 NEG pekerja privasi tidak dapat menulis', 'rs_privacy_worker',
  $q$INSERT INTO app.data_export_package (id, data_subject_request_id, format, file_id, download_expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a1759', '00000000-0000-7000-8000-0000000a1755', 'human_readable',
               '00000000-0000-7000-8000-0000000a1757', '2027-03-09 03:00:00+00')$q$,
  '42501', 'permission denied for table data_export_package');
SELECT pg_temp.uji_tolak('A17.5 NEG pekerja privasi tidak dapat membaca kolom selain ID/FK subjek', 'rs_privacy_worker',
  $q$SELECT download_expires_at FROM app.data_export_package$q$, '42501', 'permission denied for table data_export_package');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.data_export_package) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a17-salinan: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a17-salinan: tidak ada data uji tersisa (ROLLBACK)';
END $$;
