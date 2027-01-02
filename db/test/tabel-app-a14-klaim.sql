-- db/test/tabel-app-a14-klaim.sql: test tabel A14 klaim refund pasien (claim, claim_status_event, claim_state; US-807)
-- dan A6.5 kalender hari kerja (workday_calendar) di database ruang_sehat. Didahului db/test/lib.sql; dijalankan
-- superuser setelah migrasi. Aturan kelas generik di db/test/kelas-app.sql, T-01/T-20 generik di db/test/katalog.sql
-- (daftar kolom terenkripsi T-20 di db/test/tabel-app-a2.sql). Berkas ini memeriksa struktur khusus (komentar kelas, hak
-- persis, trigger, index) dan perilaku dengan role sungguhan (positif dan negatif, SQLSTATE dan pesan). Satu transaksi
-- yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.6 A, A6.5, A14.6-A14.8; docs/05-physical-schema.md §4, §11; PRD §3.5 (RF-07,
-- AB-36), US-807 AC1, AC2, AC4; ADR-004, ADR-008; KEPUTUSAN-50, KEPUTUSAN-58. Migrasi 20261229410000.
-- US-807 bagian 2 (migrasi 20261231410000): rantai versi riwayat (A14.7) dan A14.10 claim_escalation (AB-33, AC5).
-- US-807 sisa TD-2892 (migrasi 20270102100000): A14.9 claim_evidence dan penjaga berkas/status tg_claim_evidence_guard.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A14 klaim komentar kelas: klaim T, riwayat R, proyeksi P modul pembayaran; kalender M platform',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.claim', 'class:T module:pembayaran'),
                       ('app.claim_status_event', 'class:R module:pembayaran'),
                       ('app.claim_state', 'class:P module:pembayaran'),
                       ('app.claim_escalation', 'class:T module:pembayaran'),
                       ('app.claim_evidence', 'class:T module:pembayaran'),
                       ('app.workday_calendar', 'class:M module:platform')) v(t, harap)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM harap));
SELECT pg_temp.uji_nol('A14 klaim hak tabel persis: T dan R rs_app S,I; P rs_app S,I,U; M rs_app S,I,U + pekerja privasi S',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.claim', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.claim_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.claim_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'),
                       ('app.claim_escalation', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.claim_evidence', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.workday_calendar', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                               ',' ORDER BY 1) AS k
                               FROM pg_class c, aclexplode(c.relacl) x
                              WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A14 klaim hak kolom pekerja privasi persis (DD §0.6 A: ID, waktu, FK, kunci data; tanpa isi terenkripsi)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.claim', 'created_at,data_key_id,id,patient_id,patient_order_id'),
                       ('app.claim_status_event', 'id,note_data_key_id'),
                       ('app.claim_evidence', 'claim_id,created_at,file_id,id')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(attname::text, ',' ORDER BY attname) AS k
                               FROM pg_attribute p, aclexplode(p.attacl) x
                              WHERE p.attrelid = v.t::regclass AND p.attnum > 0 AND NOT p.attisdropped
                                AND x.grantee = 'rs_privacy_worker'::regrole AND x.privilege_type = 'SELECT') a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A14 klaim trigger persis (penolak UPDATE/DELETE dan TRUNCATE untuk T dan R, rantai versi R, penjaga eskalasi; P dan M tanpa trigger)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<tanpa trigger>'))
          FROM (VALUES
            ('claim', 'tg_claim_reject_truncate,tg_claim_reject_ud'),
            ('claim_status_event', 'tg_claim_status_event_chain,tg_claim_status_event_reject_truncate,tg_claim_status_event_reject_ud'),
            ('claim_escalation', 'tg_claim_escalation_guard,tg_claim_escalation_reject_truncate,tg_claim_escalation_reject_ud'),
            ('claim_evidence', 'tg_claim_evidence_guard,tg_claim_evidence_reject_truncate,tg_claim_evidence_reject_ud'),
            ('claim_state', NULL),
            ('workday_calendar', NULL)) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A14 klaim index persis (UQ pesanan KEPUTUSAN-50, UQ DEK, daftar milik pasien, eskalasi PB-05)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.claim'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_claim ON app.claim USING btree (id)',
          'CREATE UNIQUE INDEX uq_claim_patient_order_id ON app.claim USING btree (patient_order_id)',
          'CREATE UNIQUE INDEX uq_claim_data_key_id ON app.claim USING btree (data_key_id)',
          'CREATE UNIQUE INDEX uq_claim_id_patient_order_id_claim_case ON app.claim USING btree (id, patient_order_id, claim_case)',
          'CREATE INDEX ix_claim_patient_id_created_at_id ON app.claim USING btree (patient_id, created_at DESC, id DESC)',
          'CREATE INDEX ix_claim_decision_due_at ON app.claim USING btree (decision_due_at)'])));
SELECT pg_temp.uji_nol('A14.10 eskalasi klaim index persis (satu eskalasi per klaim)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.claim_escalation'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_claim_escalation ON app.claim_escalation USING btree (id)',
          'CREATE UNIQUE INDEX uq_claim_escalation_claim_id ON app.claim_escalation USING btree (claim_id)'])));
SELECT pg_temp.uji_nol('A14.9 bukti klaim index persis (UQ berkas, daftar bukti per klaim)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.claim_evidence'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_claim_evidence ON app.claim_evidence USING btree (id)',
          'CREATE UNIQUE INDEX uq_claim_evidence_file_id ON app.claim_evidence USING btree (file_id)',
          'CREATE INDEX ix_claim_evidence_claim_id ON app.claim_evidence USING btree (claim_id)'])));
SELECT pg_temp.uji_nol('A14 klaim fungsi trigger baru: SECURITY INVOKER, search_path terkunci, tanpa EXECUTE PUBLIC',
  ARRAY(SELECT p.proname::text FROM pg_proc p
         WHERE p.oid IN ('app.fn_claim_status_chain()'::regprocedure, 'app.fn_claim_escalation_guard()'::regprocedure,
                         'app.fn_claim_evidence_guard()'::regprocedure)
           AND (p.prosecdef OR NOT coalesce(p.proconfig @> ARRAY['search_path=pg_catalog, pg_temp'], false)
                OR has_function_privilege('public', p.oid, 'EXECUTE'))));
SELECT pg_temp.uji_nol('A14 kalender hari kerja index persis (satu baris aktif per tanggal)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.workday_calendar'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_workday_calendar ON app.workday_calendar USING btree (id)',
          'CREATE UNIQUE INDEX uqp_workday_calendar_calendar_date ON app.workday_calendar USING btree (calendar_date) WHERE (deleted_at IS NULL)'])));

-- 2. Perilaku. Semua di-ROLLBACK.
BEGIN;
SELECT pg_temp.uji_boleh('A14 klaim dasar sintetis: pasien, rekanan, pesanan, DEK wadah klaim', 'rs_api',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
       ('00000000-0000-7000-8000-0000000c1401', 'patient', 'pasien', 'uji-a14-klaim', 'uji-a14-klaim@example.com', 'active', now());
     INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
       ('00000000-0000-7000-8000-0000000c1409', 'rs_admin', 'admin', 'uji-a14-klaim-admin', 'uji-a14-klaim-admin@example.com', 'active', now(), 'Admin Uji Klaim');
     INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES
       ('00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1401', 'normal', now());
     INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) VALUES
       ('00000000-0000-7000-8000-0000000c140a', '00000000-0000-7000-8000-0000000c1402', true, 'Pasien Uji Klaim', DATE '1990-01-01', 'female');
     INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
       ('00000000-0000-7000-8000-0000000c1403', 'PT Klinik Klaim', 'Klinik Klaim', 'clinic', 'Jl. Uji 14', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
     INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES
       ('00000000-0000-7000-8000-0000000c1411', '00000000-0000-7000-8000-0000000c1401', 'RS-261229-KMNAAA', 'clinic_registration', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c140a', '00000000-0000-7000-8000-0000000c1403', '00000000-0000-7000-8000-0000000c14c1'),
       ('00000000-0000-7000-8000-0000000c1412', '00000000-0000-7000-8000-0000000c1401', 'RS-261229-KMNBBB', 'clinic_registration', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c140a', '00000000-0000-7000-8000-0000000c1403', '00000000-0000-7000-8000-0000000c14c2');
     INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
       ('00000000-0000-7000-8000-0000000c1421', 'claim', '00000000-0000-7000-8000-0000000c1431', '\x00', 'uji'),
       ('00000000-0000-7000-8000-0000000c1422', 'claim', '00000000-0000-7000-8000-0000000c1432', '\x00', 'uji'),
       ('00000000-0000-7000-8000-0000000c1423', 'complaint_ticket', '00000000-0000-7000-8000-0000000c1433', '\x00', 'uji');
     INSERT INTO app.stored_file (id, created_by, bucket, object_key, category, owner_account_id, container_type, container_id,
                                  mime_type, size_bytes, sha256, validated_at) VALUES
       ('00000000-0000-7000-8000-0000000c1471', '00000000-0000-7000-8000-0000000c1401', 'claim_evidence', 'files/00000000-0000-7000-8000-0000000c1471',
        'claim_evidence_photo', '00000000-0000-7000-8000-0000000c1401', 'claim', '00000000-0000-7000-8000-0000000c1431', 'image/jpeg', 1024, decode(repeat('ab', 32), 'hex'), now()),
       ('00000000-0000-7000-8000-0000000c1472', '00000000-0000-7000-8000-0000000c1401', 'claim_evidence', 'files/00000000-0000-7000-8000-0000000c1472',
        'claim_evidence_photo', '00000000-0000-7000-8000-0000000c1401', 'claim', '00000000-0000-7000-8000-0000000c1432', 'image/jpeg', 1024, decode(repeat('ac', 32), 'hex'), now()),
       ('00000000-0000-7000-8000-0000000c1473', '00000000-0000-7000-8000-0000000c1409', 'claim_evidence', 'files/00000000-0000-7000-8000-0000000c1473',
        'claim_evidence_photo', '00000000-0000-7000-8000-0000000c1409', 'claim', '00000000-0000-7000-8000-0000000c1431', 'image/png', 1024, decode(repeat('ad', 32), 'hex'), now()),
       ('00000000-0000-7000-8000-0000000c1474', '00000000-0000-7000-8000-0000000c1401', 'identity_document', 'files/00000000-0000-7000-8000-0000000c1474',
        'ktp_photo', '00000000-0000-7000-8000-0000000c1401', 'claim', '00000000-0000-7000-8000-0000000c1431', 'image/jpeg', 1024, decode(repeat('ae', 32), 'hex'), now()),
       ('00000000-0000-7000-8000-0000000c1475', '00000000-0000-7000-8000-0000000c1401', 'claim_evidence', 'files/00000000-0000-7000-8000-0000000c1475',
        'claim_evidence_photo', '00000000-0000-7000-8000-0000000c1401', 'claim', '00000000-0000-7000-8000-0000000c1431', 'image/jpeg', 1024, decode(repeat('af', 32), 'hex'), now())$q$);

SELECT pg_temp.uji_boleh('A14 klaim RF-07 diajukan pasien: klaim, riwayat versi 1, proyeksi', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id, decision_due_at) VALUES
       ('00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1411', 'rf_07', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1421', now() + interval '3 days');
     INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000c1441', '00000000-0000-7000-8000-0000000c1431', 1, NULL, 'submitted', 'patient', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c14d1');
     INSERT INTO app.claim_state (claim_id, status, version) VALUES ('00000000-0000-7000-8000-0000000c1431', 'submitted', 1)$q$);
SELECT pg_temp.uji_boleh('A14.9 bukti klaim: foto wadah klaim milik pengaju selama klaim Diajukan', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1481', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1471')$q$);
SELECT pg_temp.uji_tolak('A14.9 bukti NEG berkas yang sama untuk bukti kedua ditolak (UQ berkas)', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1482', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1471')$q$,
  '23505', 'uq_claim_evidence_file_id');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG berkas berwadah klaim lain ditolak', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1482', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1472')$q$,
  '23514', 'ck_claim_evidence_file');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG berkas milik akun lain ditolak', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1482', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1473')$q$,
  '23514', 'ck_claim_evidence_file');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG berkas bucket selain claim_evidence ditolak', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1482', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1474')$q$,
  '23514', 'ck_claim_evidence_file');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG pencatat bukan pengaju klaim ditolak', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1482', '00000000-0000-7000-8000-0000000c1409', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1475')$q$,
  '23514', 'ck_claim_evidence_file');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG tanpa pencatat ditolak', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1482', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1475')$q$,
  '23514', 'ck_claim_evidence_created_by');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG rs_api tidak dapat menghapus bukti', 'rs_api',
  $q$DELETE FROM app.claim_evidence WHERE id = '00000000-0000-7000-8000-0000000c1481'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG pemilik skema tidak dapat menghapus bukti (trigger penolak)', 'rs_migration',
  $q$DELETE FROM app.claim_evidence WHERE id = '00000000-0000-7000-8000-0000000c1481'$q$,
  '42501', 'immutable_violation: DELETE on app.claim_evidence rejected');
SELECT pg_temp.uji_tolak('A14 klaim NEG klaim kedua untuk pesanan yang sama ditolak (KEPUTUSAN-50, US-807 AC2)', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id, decision_due_at) VALUES
       ('00000000-0000-7000-8000-0000000c1432', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1411', 'rf_07', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1422', now() + interval '3 days')$q$,
  '23505', 'uq_claim_patient_order_id');
SELECT pg_temp.uji_tolak('A14 klaim NEG DEK milik wadah lain (container_id bukan ID klaim) ditolak (FK komposit wadah)', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id, decision_due_at) VALUES
       ('00000000-0000-7000-8000-0000000c1434', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1412', 'rf_07', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1423', now() + interval '3 days')$q$,
  '23503', 'fk_claim_data_key_id_id');
SELECT pg_temp.uji_tolak('A14 klaim NEG tanpa batas keputusan PB-05 ditolak (KEPUTUSAN-3972)', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id) VALUES
       ('00000000-0000-7000-8000-0000000c1432', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1412', 'rf_07', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1422')$q$,
  '23502', 'decision_due_at');
SELECT pg_temp.uji_tolak('A14 klaim NEG batas keputusan tidak sesudah pengajuan ditolak', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id, decision_due_at) VALUES
       ('00000000-0000-7000-8000-0000000c1432', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1412', 'rf_07', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1422', now())$q$,
  '23514', 'ck_claim_decision_due_at');
SELECT pg_temp.uji_tolak('A14 klaim NEG alasan bukan format terenkripsi ditolak', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id, decision_due_at) VALUES
       ('00000000-0000-7000-8000-0000000c1432', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1411', 'rf_07', convert_to('teks asli alasan klaim yang panjang', 'UTF8'), '00000000-0000-7000-8000-0000000c1422', now() + interval '3 days')$q$,
  '23514', 'ck_claim_description_enc_format');
SELECT pg_temp.uji_tolak('A14 klaim NEG subjenis untuk kasus layanan ditolak', 'rs_api',
  $q$INSERT INTO app.claim (id, created_by, patient_id, patient_order_id, claim_case, claim_subtype, description_enc, data_key_id, decision_due_at) VALUES
       ('00000000-0000-7000-8000-0000000c1432', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1402', '00000000-0000-7000-8000-0000000c1411', 'rf_07', 'damaged', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1422', now() + interval '3 days')$q$,
  '23514', 'ck_claim_claim_subtype_case');
SELECT pg_temp.uji_tolak('A14 klaim NEG keputusan oleh pasien ditolak (bentuk riwayat)', 'rs_api',
  $q$INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000c1442', '00000000-0000-7000-8000-0000000c1431', 2, 'submitted', 'approved', 'patient', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c14d2')$q$,
  '23514', 'ck_claim_status_event_shape');
SELECT pg_temp.uji_tolak('A14 klaim NEG penolakan tanpa alasan ditolak (US-807 AC4)', 'rs_api',
  $q$INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000c1442', '00000000-0000-7000-8000-0000000c1431', 2, 'submitted', 'rejected', 'rs_admin', '00000000-0000-7000-8000-0000000c1409', '00000000-0000-7000-8000-0000000c14d2')$q$,
  '23514', 'ck_claim_status_event_rejected_reason');
SELECT pg_temp.uji_tolak('A14 klaim NEG versi melompat ditolak (rantai versi)', 'rs_api',
  $q$INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id, reason_code, note_enc, note_data_key_id) VALUES
       ('00000000-0000-7000-8000-0000000c1445', '00000000-0000-7000-8000-0000000c1431', 3, 'submitted', 'rejected', 'rs_admin', '00000000-0000-7000-8000-0000000c1409', '00000000-0000-7000-8000-0000000c14d5', 'other', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1421')$q$,
  '23514', 'ck_claim_status_event_version_chain');
SELECT pg_temp.uji_tolak('A14.10 eskalasi NEG klaim yang belum lewat batas keputusan ditolak (AB-33)', 'rs_api',
  $q$INSERT INTO app.claim_escalation (id, claim_id) VALUES
       ('00000000-0000-7000-8000-0000000c1461', '00000000-0000-7000-8000-0000000c1431')$q$,
  '23514', 'ck_claim_escalation_overdue_submitted');
SELECT pg_temp.uji_boleh('A14.10 eskalasi klaim Diajukan yang melewati batas keputusan (created_at jam aplikasi)', 'rs_api',
  $q$INSERT INTO app.claim_escalation (id, created_at, claim_id) VALUES
       ('00000000-0000-7000-8000-0000000c1462', now() + interval '4 days', '00000000-0000-7000-8000-0000000c1431')$q$);
SELECT pg_temp.uji_tolak('A14.10 eskalasi NEG eskalasi kedua untuk klaim yang sama ditolak', 'rs_api',
  $q$INSERT INTO app.claim_escalation (id, created_at, claim_id) VALUES
       ('00000000-0000-7000-8000-0000000c1463', now() + interval '4 days', '00000000-0000-7000-8000-0000000c1431')$q$,
  '23505', 'uq_claim_escalation_claim_id');
SELECT pg_temp.uji_tolak('A14.10 eskalasi NEG pencatat akun (bukan sistem) ditolak', 'rs_api',
  $q$INSERT INTO app.claim_escalation (id, created_at, created_by, claim_id) VALUES
       ('00000000-0000-7000-8000-0000000c1464', now() + interval '4 days', '00000000-0000-7000-8000-0000000c1409', '00000000-0000-7000-8000-0000000c1431')$q$,
  '23514', 'ck_claim_escalation_created_by');
SELECT pg_temp.uji_tolak('A14.10 eskalasi NEG rs_api tidak dapat menghapus eskalasi', 'rs_api',
  $q$DELETE FROM app.claim_escalation WHERE claim_id = '00000000-0000-7000-8000-0000000c1431'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A14.10 eskalasi NEG pemilik skema tidak dapat menghapus eskalasi (trigger penolak)', 'rs_migration',
  $q$DELETE FROM app.claim_escalation WHERE claim_id = '00000000-0000-7000-8000-0000000c1431'$q$,
  '42501', 'immutable_violation: DELETE on app.claim_escalation rejected');
SELECT pg_temp.uji_tolak('A14 klaim NEG versi ganda ditolak (AB-36)', 'rs_api',
  $q$INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000c1443', '00000000-0000-7000-8000-0000000c1431', 1, NULL, 'submitted', 'patient', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c14d3')$q$,
  '23505', 'uq_claim_status_event_claim_id_version');
SELECT pg_temp.uji_boleh('A14 klaim disetujui admin Ruang Sehat (versi 2) dan proyeksi maju', 'rs_api',
  $q$INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000c1444', '00000000-0000-7000-8000-0000000c1431', 2, 'submitted', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000c1409', '00000000-0000-7000-8000-0000000c14d4');
     UPDATE app.claim_state SET status = 'approved', version = 2 WHERE claim_id = '00000000-0000-7000-8000-0000000c1431'$q$);
SELECT pg_temp.uji_tolak('A14 klaim NEG keputusan kedua sesudah Disetujui ditolak (rantai versi, AB-36)', 'rs_api',
  $q$INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id, reason_code, note_enc, note_data_key_id) VALUES
       ('00000000-0000-7000-8000-0000000c1447', '00000000-0000-7000-8000-0000000c1431', 3, 'approved', 'rejected', 'rs_admin', '00000000-0000-7000-8000-0000000c1409', '00000000-0000-7000-8000-0000000c14d7', 'other', '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000c1421')$q$,
  '23514', 'ck_claim_status_event_version_chain');
SELECT pg_temp.uji_tolak('A14.9 bukti NEG klaim yang sudah diputuskan tidak menerima bukti baru', 'rs_api',
  $q$INSERT INTO app.claim_evidence (id, created_by, claim_id, file_id) VALUES
       ('00000000-0000-7000-8000-0000000c1483', '00000000-0000-7000-8000-0000000c1401', '00000000-0000-7000-8000-0000000c1431', '00000000-0000-7000-8000-0000000c1475')$q$,
  '23514', 'ck_claim_evidence_claim_submitted');
SELECT pg_temp.uji_tolak('A14.10 eskalasi NEG klaim yang sudah diputuskan ditolak (AB-33)', 'rs_api',
  $q$INSERT INTO app.claim_escalation (id, created_at, claim_id) VALUES
       ('00000000-0000-7000-8000-0000000c1465', now() + interval '5 days', '00000000-0000-7000-8000-0000000c1431')$q$,
  '23514', 'ck_claim_escalation_overdue_submitted');
SELECT pg_temp.uji_tolak('A14 klaim NEG proyeksi ke status tanpa riwayat ditolak (FK komposit)', 'rs_api',
  $q$UPDATE app.claim_state SET status = 'rejected' WHERE claim_id = '00000000-0000-7000-8000-0000000c1431'$q$,
  '23503', 'fk_claim_state_claim_id_version_status');
SELECT pg_temp.uji_tolak('A14 klaim NEG rs_api tidak dapat mengubah klaim (ADR-004)', 'rs_api',
  $q$UPDATE app.claim SET claim_case = 'rf_06' WHERE id = '00000000-0000-7000-8000-0000000c1431'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A14 klaim NEG pemilik skema tidak dapat menghapus riwayat (trigger penolak)', 'rs_migration',
  $q$DELETE FROM app.claim_status_event WHERE claim_id = '00000000-0000-7000-8000-0000000c1431'$q$,
  '42501', 'immutable_violation: DELETE on app.claim_status_event rejected');
SELECT pg_temp.uji_tolak('A14 klaim NEG pemilik skema tidak dapat mengubah klaim (trigger penolak)', 'rs_migration',
  $q$UPDATE app.claim SET claim_case = 'rf_06' WHERE id = '00000000-0000-7000-8000-0000000c1431'$q$,
  '42501', 'immutable_violation: UPDATE on app.claim rejected');

SELECT pg_temp.uji_boleh('A14 kalender hari kerja: satu baris per tanggal, hapus lunak lalu isi ulang', 'rs_api',
  $q$INSERT INTO app.workday_calendar (id, calendar_date, is_workday, description) VALUES
       ('00000000-0000-7000-8000-0000000c1451', DATE '2999-01-01', false, 'Libur uji');
     UPDATE app.workday_calendar SET deleted_at = now(), delete_reason = 'koreksi uji' WHERE id = '00000000-0000-7000-8000-0000000c1451';
     INSERT INTO app.workday_calendar (id, calendar_date, is_workday) VALUES
       ('00000000-0000-7000-8000-0000000c1452', DATE '2999-01-01', true)$q$);
SELECT pg_temp.uji_tolak('A14 kalender NEG tanggal aktif ganda ditolak', 'rs_api',
  $q$INSERT INTO app.workday_calendar (id, calendar_date, is_workday) VALUES
       ('00000000-0000-7000-8000-0000000c1453', DATE '2999-01-01', false)$q$,
  '23505', 'uqp_workday_calendar_calendar_date');
SELECT pg_temp.uji_tolak('A14 kalender NEG hapus lunak tanpa alasan ditolak', 'rs_api',
  $q$UPDATE app.workday_calendar SET deleted_at = now() WHERE id = '00000000-0000-7000-8000-0000000c1452'$q$,
  '23514', 'ck_workday_calendar_soft_delete');
SELECT pg_temp.uji_tolak('A14 kalender NEG rs_api tidak dapat DELETE (hapus lunak, ADR-003)', 'rs_api',
  $q$DELETE FROM app.workday_calendar WHERE id = '00000000-0000-7000-8000-0000000c1452'$q$,
  '42501', 'permission denied');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.claim) OR EXISTS (SELECT 1 FROM app.claim_status_event)
     OR EXISTS (SELECT 1 FROM app.claim_escalation) OR EXISTS (SELECT 1 FROM app.claim_evidence)
     OR EXISTS (SELECT 1 FROM app.claim_state) OR EXISTS (SELECT 1 FROM app.workday_calendar) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a14-klaim: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a14-klaim: tidak ada data uji tersisa (ROLLBACK)';
END $$;
