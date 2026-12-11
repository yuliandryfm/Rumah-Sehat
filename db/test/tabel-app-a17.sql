-- db/test/tabel-app-a17.sql: test tabel A17.1-A17.3 permintaan hak subjek data (data_subject_request, _status_event,
-- _state; US-1602) di database ruang_sehat. Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan
-- kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas
-- ini memeriksa struktur khusus (komentar kelas, hak persis, trigger penolak, index) dan perilaku dengan role
-- sungguhan (positif dan negatif). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A17.1-A17.3; docs/05-physical-schema.md §4.5-§4.7, §8, §12;
-- PRD US-1602 AC1, US-1603 AC1/AC4; ADR-004, ADR-008, ADR-011 butir 9, ADR-013.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A17 komentar kelas: T (permintaan), R (riwayat), P (proyeksi), modul privasi',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.data_subject_request', 'class:T module:privasi'),
                       ('app.data_subject_request_status_event', 'class:R module:privasi alias:dsr_status_event'),
                       ('app.data_subject_request_state', 'class:P module:privasi alias:dsr_state')) v(t, harap)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM harap));
SELECT pg_temp.uji_nol('A17 hak tabel persis: T dan R rs_app S,I; P rs_app S,I,U (tanpa DELETE); tanpa relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.data_subject_request', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.data_subject_request_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.data_subject_request_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                               ',' ORDER BY 1) AS k
                               FROM pg_class c, aclexplode(c.relacl) x
                              WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A17 hak per kolom pekerja privasi persis: permintaan (id, created_at, patient_id, care_recipient_id, data_key_id), riwayat (id, note_data_key_id); tanpa UPDATE per kolom',
  ARRAY(SELECT format('%s %s %s: %s', att.attrelid::regclass, x.privilege_type, pg_get_userbyid(x.grantee),
                      string_agg(att.attname::text, ',' ORDER BY att.attname))
          FROM pg_attribute att, aclexplode(att.attacl) x
         WHERE att.attrelid = ANY (ARRAY['app.data_subject_request', 'app.data_subject_request_status_event',
                                         'app.data_subject_request_state']::regclass[]::oid[])
           AND att.attnum > 0 AND NOT att.attisdropped
         GROUP BY att.attrelid, x.privilege_type, x.grantee
        HAVING NOT (x.privilege_type = 'SELECT' AND pg_get_userbyid(x.grantee) = 'rs_privacy_worker'
                    AND ((att.attrelid = 'app.data_subject_request'::regclass
                          AND string_agg(att.attname::text, ',' ORDER BY att.attname) = 'care_recipient_id,created_at,data_key_id,id,patient_id')
                      OR (att.attrelid = 'app.data_subject_request_status_event'::regclass
                          AND string_agg(att.attname::text, ',' ORDER BY att.attname) = 'id,note_data_key_id')))));
SELECT pg_temp.uji_nol('A17 trigger penolak UPDATE/DELETE dan TRUNCATE pada T dan R; proyeksi tanpa trigger',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<kosong>'))
          FROM (VALUES ('app.data_subject_request', 'tg_data_subject_request_reject_truncate,tg_data_subject_request_reject_ud'),
                       ('app.data_subject_request_status_event', 'tg_dsr_status_event_reject_truncate,tg_dsr_status_event_reject_ud'),
                       ('app.data_subject_request_state', NULL)) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = v.t::regclass AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A17.1 index persis: pk, nomor, DEK, batas waktu (DD), daftar milik pasien',
  ARRAY(SELECT pg_temp.uji_indeks('app.data_subject_request', ARRAY[
    'CREATE UNIQUE INDEX pk_data_subject_request ON app.data_subject_request USING btree (id)',
    'CREATE UNIQUE INDEX uq_data_subject_request_request_number ON app.data_subject_request USING btree (request_number)',
    'CREATE UNIQUE INDEX uq_data_subject_request_data_key_id ON app.data_subject_request USING btree (data_key_id)',
    'CREATE INDEX ix_data_subject_request_due_at ON app.data_subject_request USING btree (due_at)',
    'CREATE INDEX ix_data_subject_request_patient_id_created_at ON app.data_subject_request USING btree (patient_id, created_at DESC)'])));
SELECT pg_temp.uji_nol('A17.1 kolom persis: tanpa data pribadi terbuka selain FK subjek; keterangan hanya detail_enc',
  ARRAY(SELECT format('%s kolom %s', v.t, x) FROM (VALUES
          ('app.data_subject_request',
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,request_number:text:nn,patient_id:uuid:nn,care_recipient_id:uuid:nn,request_type:text:nn,detail_enc:bytea:n,data_key_id:uuid:nn,reauthenticated_at:timestamp with time zone:nn,due_at:timestamp with time zone:nn')) v(t, harap),
        LATERAL (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                   ',' ORDER BY attnum) AS x
                   FROM pg_attribute WHERE attrelid = v.t::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE s.x IS DISTINCT FROM v.harap));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a1701', 'patient', 'pasien', 'sub-a17-pasien', 'a17-pasien@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a1711', '00000000-0000-7000-8000-0000000a1701', 'normal');
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex)
  VALUES ('00000000-0000-7000-8000-0000000a1712', '00000000-0000-7000-8000-0000000a1711', true, NULL, 'Pemilik Sintetis', '1990-01-01', 'female');
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
  VALUES ('00000000-0000-7000-8000-0000000a1721', 'data_subject_request', '00000000-0000-7000-8000-0000000a1731', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
         ('00000000-0000-7000-8000-0000000a1722', 'data_subject_request', '00000000-0000-7000-8000-0000000a1732', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
         ('00000000-0000-7000-8000-0000000a1723', 'data_subject_request', '00000000-0000-7000-8000-0000000a1733', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
RESET ROLE;

SELECT pg_temp.uji_boleh('A17 rs_api membuat permintaan, riwayat versi 1 Diterima, dan proyeksi', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, created_by, request_number, patient_id, care_recipient_id, request_type,
                                           detail_enc, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1731', '2027-03-01 03:00:00+00', '00000000-0000-7000-8000-0000000a1701', 'DS-270301-B7R1KC',
               '00000000-0000-7000-8000-0000000a1711', '00000000-0000-7000-8000-0000000a1712', 'erasure', decode(repeat('01', 30), 'hex'),
               '00000000-0000-7000-8000-0000000a1721', '2027-03-01 02:59:30+00', '2027-03-04 03:00:00+00');
     INSERT INTO app.data_subject_request_status_event (id, data_subject_request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1741', '00000000-0000-7000-8000-0000000a1731', 1, NULL, 'received', 'patient',
               '00000000-0000-7000-8000-0000000a1701', '00000000-0000-7000-8000-0000000a17c1');
     INSERT INTO app.data_subject_request_state (data_subject_request_id, status, version)
       VALUES ('00000000-0000-7000-8000-0000000a1731', 'received', 1)$q$);

-- Templat baris kedua yang sah; setiap NEG mengubah satu hal.
SELECT pg_temp.uji_tolak('A17 NEG nomor bukan format DS-YYMMDD-XXXXXX (alfabet tanpa I, L, O, U)', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-B7R1KO', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'information', '00000000-0000-7000-8000-0000000a1722', '2027-03-01 03:00:00+00', '2027-03-04 03:00:00+00')$q$,
  '23514', 'ck_data_subject_request_request_number');
SELECT pg_temp.uji_tolak('A17 NEG nomor ganda', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-B7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'information', '00000000-0000-7000-8000-0000000a1722', '2027-03-01 03:00:00+00', '2027-03-04 03:00:00+00')$q$,
  '23505', 'uq_data_subject_request_request_number');
SELECT pg_temp.uji_tolak('A17 NEG jenis di luar tujuh jenis US-1602 AC1', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-C7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'deletion', '00000000-0000-7000-8000-0000000a1722', '2027-03-01 03:00:00+00', '2027-03-04 03:00:00+00')$q$,
  '23514', 'ck_data_subject_request_request_type');
SELECT pg_temp.uji_tolak('A17 NEG batas waktu bukan 3 x 24 jam sejak pengajuan (US-1603 AC1, AC4)', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-C7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'information', '00000000-0000-7000-8000-0000000a1722', '2027-03-01 03:00:00+00', '2027-03-05 03:00:00+00')$q$,
  '23514', 'ck_data_subject_request_due_at');
SELECT pg_temp.uji_tolak('A17 NEG autentikasi ulang lebih tua dari 5 menit sebelum pengajuan (US-1602 AC1)', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-C7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'information', '00000000-0000-7000-8000-0000000a1722', '2027-03-01 02:54:59+00', '2027-03-04 03:00:00+00')$q$,
  '23514', 'ck_data_subject_request_reauthenticated_at');
SELECT pg_temp.uji_tolak('A17 NEG keterangan bukan amplop terenkripsi v1', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, detail_enc, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-C7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'information', 'teks polos tanpa amplop sama sekali'::bytea,
               '00000000-0000-7000-8000-0000000a1722', '2027-03-01 03:00:00+00', '2027-03-04 03:00:00+00')$q$,
  '23514', 'ck_data_subject_request_detail_enc_format');
SELECT pg_temp.uji_tolak('A17 NEG DEK wadah lain (FK komposit data_key_id, id)', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-C7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a1712', 'information', '00000000-0000-7000-8000-0000000a1723', '2027-03-01 03:00:00+00', '2027-03-04 03:00:00+00')$q$,
  '23503', 'fk_data_subject_request_data_key_id_id');
SELECT pg_temp.uji_tolak('A17 NEG penerima layanan yang tidak ada', 'rs_api',
  $q$INSERT INTO app.data_subject_request (id, created_at, request_number, patient_id, care_recipient_id, request_type, data_key_id, reauthenticated_at, due_at)
       VALUES ('00000000-0000-7000-8000-0000000a1732', '2027-03-01 03:00:00+00', 'DS-270301-C7R1KC', '00000000-0000-7000-8000-0000000a1711',
               '00000000-0000-7000-8000-0000000a17ff', 'information', '00000000-0000-7000-8000-0000000a1722', '2027-03-01 03:00:00+00', '2027-03-04 03:00:00+00')$q$,
  '23503', 'fk_data_subject_request_care_recipient_id');
SELECT pg_temp.uji_tolak('A17 NEG riwayat versi 1 bukan Diterima', 'rs_api',
  $q$INSERT INTO app.data_subject_request_status_event (id, data_subject_request_id, version, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1742', '00000000-0000-7000-8000-0000000a1731', 1, 'completed', 'rs_admin', '00000000-0000-7000-8000-0000000a17c1')$q$,
  '23514', 'ck_dsr_status_event_version_received');
SELECT pg_temp.uji_tolak('A17 NEG ditolak tanpa kode alasan (DD A17.2)', 'rs_api',
  $q$INSERT INTO app.data_subject_request_status_event (id, data_subject_request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1742', '00000000-0000-7000-8000-0000000a1731', 2, 'received', 'rejected', 'rs_admin', '00000000-0000-7000-8000-0000000a17c1')$q$,
  '23514', 'ck_dsr_status_event_rejected_reason');
SELECT pg_temp.uji_tolak('A17 NEG riwayat versi ganda (transisi pertama menang, AB-36)', 'rs_api',
  $q$INSERT INTO app.data_subject_request_status_event (id, data_subject_request_id, version, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1742', '00000000-0000-7000-8000-0000000a1731', 1, 'received', 'patient', '00000000-0000-7000-8000-0000000a17c1')$q$,
  '23505', 'uq_dsr_status_event_data_subject_request_id_version');
SELECT pg_temp.uji_tolak('A17 NEG proyeksi menyimpang dari riwayat (FK komposit versi dan status)', 'rs_api',
  $q$UPDATE app.data_subject_request_state SET status = 'completed' WHERE data_subject_request_id = '00000000-0000-7000-8000-0000000a1731'$q$,
  '23503', 'fk_dsr_state_dsr_id_version_status');
SELECT pg_temp.uji_tolak('A17 NEG rs_api UPDATE permintaan (Transaksi, ADR-004)', 'rs_api',
  $q$UPDATE app.data_subject_request SET request_type = 'information'$q$, '42501', 'permission denied for table data_subject_request');
SELECT pg_temp.uji_tolak('A17 NEG rs_api DELETE proyeksi (tanpa DELETE, ADR-008)', 'rs_api',
  $q$DELETE FROM app.data_subject_request_state$q$, '42501', 'permission denied for table data_subject_request_state');
SELECT pg_temp.uji_tolak('A17 NEG pemilik UPDATE riwayat ditolak trigger', 'rs_migration',
  $q$UPDATE app.data_subject_request_status_event SET reason_code = 'x'$q$, '42501',
  '^immutable_violation: UPDATE on app\.data_subject_request_status_event rejected$');
SELECT pg_temp.uji_boleh('A17 pekerja privasi membaca kolom ID, FK subjek, dan DEK permintaan', 'rs_privacy_worker_login',
  $q$SELECT id, created_at, patient_id, care_recipient_id, data_key_id FROM app.data_subject_request$q$, 1);
SELECT pg_temp.uji_tolak('A17 NEG pekerja privasi membaca keterangan terenkripsi', 'rs_privacy_worker_login',
  $q$SELECT detail_enc FROM app.data_subject_request$q$, '42501', 'permission denied for table data_subject_request');
SELECT pg_temp.uji_tolak('A17 NEG relay audit membaca permintaan', 'rs_audit_relay_login',
  $q$SELECT id FROM app.data_subject_request$q$, '42501', 'permission denied for table data_subject_request');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.data_subject_request) OR EXISTS (SELECT 1 FROM app.data_subject_request_status_event)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a17: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a17: tidak ada data uji tersisa (ROLLBACK)';
END $$;
