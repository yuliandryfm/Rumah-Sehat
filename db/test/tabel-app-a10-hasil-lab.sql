-- db/test/tabel-app-a10-hasil-lab.sql: test tabel US-901 slice 1 / US-902 (migrasi 20261223990000) di database ruang_sehat:
-- lab_result dan lab_result_version (T, DD A10.7, A10.8) serta upload_slot.owner_partner_id (DD A19.5). Didahului
-- db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas T generik di db/test/kelas-app.sql. Berkas ini
-- memeriksa struktur khusus dan perilaku dengan role sungguhan: hasil hanya untuk pendaftaran LAB milik rekanan
-- pengirim (FK komposit), rantai versi lurus tanpa lubang (ADR-004), koreksi wajib beralasan, satu berkas satu versi,
-- dan satu pemilik slot. Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Migrasi 20261227410000 (US-1915): sasaran kedua peserta pesanan korporat (FK komposit ke peserta beku pesanan,
-- ck_lab_result_target tepat satu sasaran, UQ per peserta, penjaga rekanan pelaksana tg_lab_result_corporate_guard).
-- Migrasi 20261228520000 (TD-2701): penanda rilis lab_result_release_notice, satu baris per hasil; TD-2815: trigger
-- penolak UPDATE/DELETE/TRUNCATE diuji sebagai pemilik tabel dan sebagai role aplikasi dengan hak keliru.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A10 US-901: komentar kelas T, hak persis, FK persis, CHECK/UQ persis, index persis, trigger persis',
  ARRAY(SELECT format('komentar %s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM unnest(ARRAY['app.lab_result', 'app.lab_result_version']) t
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:hasil_lab'
        UNION ALL
        SELECT format('hak tabel %s: %s', t, coalesce(a.k, '<kosong>'))
          FROM unnest(ARRAY['app.lab_result', 'app.lab_result_version']) t,
               LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                          ',' ORDER BY 1) AS k
                          FROM pg_class c, aclexplode(c.relacl) x
                         WHERE c.oid = t::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak kolom %s: %s', t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.lab_result', 'rs_privacy_worker:corporate_client_id:SELECT,rs_privacy_worker:corporate_order_id:SELECT,rs_privacy_worker:corporate_participant_id:SELECT,rs_privacy_worker:created_at:SELECT,rs_privacy_worker:data_key_id:SELECT,rs_privacy_worker:id:SELECT,rs_privacy_worker:patient_order_id:SELECT'),
                       ('app.lab_result_version', 'rs_privacy_worker:created_at:SELECT,rs_privacy_worker:id:SELECT,rs_privacy_worker:lab_result_id:SELECT,rs_privacy_worker:pdf_file_id:SELECT')) v(t, harap),
               LATERAL (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || a.attname || ':' || x.privilege_type, ',' ORDER BY a.attname, x.privilege_type) AS k
                          FROM pg_attribute a, aclexplode(a.attacl) x
                         WHERE a.attrelid = v.t::regclass AND a.attnum > 0 AND NOT a.attisdropped) a
         WHERE a.k IS DISTINCT FROM v.harap
        UNION ALL
        SELECT format('FK %s: %s', t, coalesce(f.x, '<kosong>'))
          FROM (VALUES ('app.lab_result',
                        'fk_lab_result_corporate_order_participant=FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id) REFERENCES app.corporate_order_participant(corporate_order_id, corporate_participant_id, corporate_client_id);'
                        || 'fk_lab_result_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
                        || 'fk_lab_result_data_key=FOREIGN KEY (data_key_id, id) REFERENCES app.data_key(id, container_id);'
                        || 'fk_lab_result_patient_order_kind_partner=FOREIGN KEY (patient_order_id, order_kind, partner_id) REFERENCES app.patient_order(id, order_kind, partner_id)'),
                       ('app.lab_result_version',
                        'fk_lab_result_version_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
                        || 'fk_lab_result_version_lab_result_id=FOREIGN KEY (lab_result_id) REFERENCES app.lab_result(id);'
                        || 'fk_lab_result_version_pdf_file_id=FOREIGN KEY (pdf_file_id) REFERENCES app.stored_file(id);'
                        || 'fk_lab_result_version_previous=FOREIGN KEY (lab_result_id, previous_version) REFERENCES app.lab_result_version(lab_result_id, version)')) v(t, harap),
               LATERAL (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                         WHERE conrelid = v.t::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM v.harap
        UNION ALL
        SELECT format('CHECK/UQ %s: %s', t, coalesce(k.x, '<kosong>'))
          FROM (VALUES ('app.lab_result',
                        'ck_lab_result_external_result_id,ck_lab_result_order_kind,ck_lab_result_target,uq_lab_result_corporate_participant_external_result_id,uq_lab_result_data_key_id,uq_lab_result_patient_order_id_external_result_id'),
                       ('app.lab_result_version',
                        'ck_lab_result_version_content,ck_lab_result_version_correction_reason,ck_lab_result_version_correction_reason_enc_format,ck_lab_result_version_payload_enc_format,ck_lab_result_version_payload_schema_version,ck_lab_result_version_version,uq_lab_result_version_lab_result_id_version,uq_lab_result_version_pdf_file_id')) v(t, harap),
               LATERAL (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                         WHERE conrelid = v.t::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM v.harap
        UNION ALL
        SELECT pg_temp.uji_indeks('app.lab_result', ARRAY[
          'CREATE UNIQUE INDEX pk_lab_result ON app.lab_result USING btree (id)',
          'CREATE UNIQUE INDEX uq_lab_result_corporate_participant_external_result_id ON app.lab_result USING btree (corporate_order_id, corporate_participant_id, external_result_id)',
          'CREATE UNIQUE INDEX uq_lab_result_data_key_id ON app.lab_result USING btree (data_key_id)',
          'CREATE UNIQUE INDEX uq_lab_result_patient_order_id_external_result_id ON app.lab_result USING btree (patient_order_id, external_result_id)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.lab_result_version', ARRAY[
          'CREATE UNIQUE INDEX pk_lab_result_version ON app.lab_result_version USING btree (id)',
          'CREATE UNIQUE INDEX uq_lab_result_version_lab_result_id_version ON app.lab_result_version USING btree (lab_result_id, version)',
          'CREATE UNIQUE INDEX uq_lab_result_version_pdf_file_id ON app.lab_result_version USING btree (pdf_file_id)'])
        UNION ALL
        SELECT format('trigger %s: %s', t, coalesce(s.x, '<kosong>'))
          FROM unnest(ARRAY['app.lab_result', 'app.lab_result_version']) t,
               LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                         WHERE tgrelid = t::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM CASE t WHEN 'app.lab_result' THEN 'tg_lab_result_corporate_guard,' ELSE '' END
                                   || format('tg_%s_reject_truncate,tg_%s_reject_ud', split_part(t, '.', 2), split_part(t, '.', 2))
        UNION ALL
        SELECT 'fungsi penjaga hasil korporat bukan SECURITY INVOKER, search_path tidak tetap, atau dapat dieksekusi PUBLIC'
          FROM pg_proc p WHERE p.oid = 'app.fn_lab_result_corporate_guard()'::regprocedure
           AND (p.prosecdef OR has_function_privilege('public', p.oid, 'EXECUTE')
                OR p.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp'])
        UNION ALL
        SELECT format('upload_slot: %s', x)
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.upload_slot'::regclass AND conname IN ('fk_upload_slot_owner_partner_id', 'ck_upload_slot_owner')) u
         WHERE u.x IS DISTINCT FROM
           'ck_upload_slot_owner=CHECK ((num_nonnulls(owner_account_id, owner_partner_id) <= 1));'
           || 'fk_upload_slot_owner_partner_id=FOREIGN KEY (owner_partner_id) REFERENCES app.partner(id)'));

-- 2. Perilaku. Fixture (superuser, session_replication_role = replica supaya riwayat status tidak perlu lengkap):
-- R1 lab, R2 lab lain; O1 pendaftaran lab R1, O2 pendaftaran klinik R1; DEK wadah H1 dan H2; berkas F1-F3.
BEGIN;
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a1001', 'patient', 'pasien', 'sub-a10-hasil', 'a10-hasil@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES
  ('00000000-0000-7000-8000-0000000a1002', '00000000-0000-7000-8000-0000000a1001', 'normal', now());
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) VALUES
  ('00000000-0000-7000-8000-0000000a1003', '00000000-0000-7000-8000-0000000a1002', true, 'Pasien Hasil Sintetis', DATE '1990-01-01', 'female');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a1011', 'PT Lab Hasil Sintetis', 'Lab Hasil', 'lab', 'Jl. Uji 10', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now()),
  ('00000000-0000-7000-8000-0000000a1012', 'PT Lab Lain Sintetis', 'Lab Lain', 'lab', 'Jl. Uji 11', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES
  ('00000000-0000-7000-8000-0000000a1021', '00000000-0000-7000-8000-0000000a1001', 'RS-060401-A10H01', 'lab_registration',
   '00000000-0000-7000-8000-0000000a1002', '00000000-0000-7000-8000-0000000a1003', '00000000-0000-7000-8000-0000000a1011', gen_random_uuid()),
  ('00000000-0000-7000-8000-0000000a1022', '00000000-0000-7000-8000-0000000a1001', 'RS-060401-A10H02', 'clinic_registration',
   '00000000-0000-7000-8000-0000000a1002', '00000000-0000-7000-8000-0000000a1003', '00000000-0000-7000-8000-0000000a1011', gen_random_uuid());
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a1031', 'lab_result', '00000000-0000-7000-8000-0000000a1041', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a1032', 'lab_result', '00000000-0000-7000-8000-0000000a1042', '\x0102', 'uji-kek:v1');
INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, container_type, container_id, mime_type, size_bytes, sha256, validated_at)
SELECT f, 'clinical', 'files/a10-' || right(f::text, 4), 'lab_result_pdf', '00000000-0000-7000-8000-0000000a1001',
       'lab_result', '00000000-0000-7000-8000-0000000a1041', 'application/pdf', 100, '\x00', now()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a1051', '00000000-0000-7000-8000-0000000a1052',
                    '00000000-0000-7000-8000-0000000a1053']::uuid[]) f;
-- Fixture korporat US-1915 (pola A20): HR, perusahaan C1 dan C2, pesanan O1 Terjadwal dan O2 Menunggu pembayaran
-- (pelaksana R1), peserta beku P1 di O1 dan O2, P2 di O1 dihapus, P3 di O1 dianonimkan; DEK wadah L1-L3.
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a10c1', 'corporate_admin', 'korporat', 'sub-a10-hasil-hr', 'a10-hasil-hr@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a10c2', 'PT Hasil Korporat Sintetis', '9900000000710', '9900000000000710', 'Jl. Uji Hasil 1', '0210000710', 'active', 'self_registered'),
  ('00000000-0000-7000-8000-0000000a10c3', 'PT Hasil Lain Sintetis', '9900000000711', '9900000000000711', 'Jl. Uji Hasil 2', '0210000711', 'active', 'self_registered');
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a10c4', 'mcu_hasil_a10_uji', 'MCU hasil uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a10c5', '00000000-0000-7000-8000-0000000a1011', '00000000-0000-7000-8000-0000000a10c4');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a10c6', '00000000-0000-7000-8000-0000000a10c1', '00000000-0000-7000-8000-0000000a10c2', '00000000-0000-7000-8000-0000000a10c5', '00000000-0000-7000-8000-0000000a1011', 'partner_site', 5),
  ('00000000-0000-7000-8000-0000000a10c7', '00000000-0000-7000-8000-0000000a10c1', '00000000-0000-7000-8000-0000000a10c2', '00000000-0000-7000-8000-0000000a10c5', '00000000-0000-7000-8000-0000000a1011', 'partner_site', 5);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a10c6', 'scheduled', 3, '00000000-0000-7000-8000-0000000a10c2'),
  ('00000000-0000-7000-8000-0000000a10c7', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a10c2');
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
SELECT p, '00000000-0000-7000-8000-0000000a10c2', 'Peserta Hasil ' || right(p::text, 2), 'hasil-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a10c8', '00000000-0000-7000-8000-0000000a10c9', '00000000-0000-7000-8000-0000000a10ca']::uuid[]) p;
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date, deleted_at, delete_reason, anonymized_at) VALUES
  ('00000000-0000-7000-8000-0000000a10d1', '00000000-0000-7000-8000-0000000a10c6', '00000000-0000-7000-8000-0000000a10c2', '00000000-0000-7000-8000-0000000a10c8', 'Peserta Hasil c8', 'hasil-c8@contoh.invalid', DATE '1990-01-01', NULL, NULL, NULL),
  ('00000000-0000-7000-8000-0000000a10d2', '00000000-0000-7000-8000-0000000a10c6', '00000000-0000-7000-8000-0000000a10c2', '00000000-0000-7000-8000-0000000a10c9', 'Peserta Hasil c9', 'hasil-c9@contoh.invalid', DATE '1990-01-01', now(), 'Uji hapus', NULL),
  ('00000000-0000-7000-8000-0000000a10d3', '00000000-0000-7000-8000-0000000a10c6', '00000000-0000-7000-8000-0000000a10c2', '00000000-0000-7000-8000-0000000a10ca', 'Peserta Anonim', 'anonim-ca@contoh.invalid', DATE '1990-01-01', NULL, NULL, now()),
  ('00000000-0000-7000-8000-0000000a10d4', '00000000-0000-7000-8000-0000000a10c7', '00000000-0000-7000-8000-0000000a10c2', '00000000-0000-7000-8000-0000000a10c8', 'Peserta Hasil c8', 'hasil-c8@contoh.invalid', DATE '1990-01-01', NULL, NULL, NULL);
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a10f1', 'lab_result', '00000000-0000-7000-8000-0000000a10e1', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a10f2', 'lab_result', '00000000-0000-7000-8000-0000000a10e2', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a10f3', 'lab_result', '00000000-0000-7000-8000-0000000a10e3', '\x0102', 'uji-kek:v1');
SET LOCAL session_replication_role = origin;

SELECT pg_temp.uji_boleh('A10 US-901 AC1: hasil untuk pendaftaran lab milik rekanan pengirim', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1041'', ''00000000-0000-7000-8000-0000000a1021'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0001'', ''00000000-0000-7000-8000-0000000a1031'')', 1);
SELECT pg_temp.uji_tolak('A10 NEG US-901 AC2: hasil atas nama rekanan lain', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1021'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1012'', ''HSL-0002'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23503', 'fk_lab_result_patient_order_kind_partner');
SELECT pg_temp.uji_tolak('A10 NEG US-901: hasil lab untuk pendaftaran klinik', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1022'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0002'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23503', 'fk_lab_result_patient_order_kind_partner');
SELECT pg_temp.uji_tolak('A10 NEG US-901: jenis pesanan selain pendaftaran lab', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1022'', ''clinic_registration'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0002'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23514', 'ck_lab_result_order_kind');
SELECT pg_temp.uji_tolak('A10 NEG DD A10.7: external_result_id ganda dalam satu pesanan', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1021'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0001'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23505', 'uq_lab_result_patient_order_id_external_result_id');
SELECT pg_temp.uji_tolak('A10 NEG DD §0.2: DEK wadah lain', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1043'', ''00000000-0000-7000-8000-0000000a1021'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0003'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23503', 'fk_lab_result_data_key');
SELECT pg_temp.uji_tolak('A10 NEG: bentuk external_result_id', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1021'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1011'', '' spasi'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23514', 'ck_lab_result_external_result_id');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: hasil tanpa sasaran', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0002'', ''00000000-0000-7000-8000-0000000a1032'')',
  '23514', 'ck_lab_result_target');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: hasil dengan dua sasaran', 'rs_api',
  'INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1021'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0002'', ''00000000-0000-7000-8000-0000000a1032'', gen_random_uuid(), gen_random_uuid(), gen_random_uuid())',
  '23514', 'ck_lab_result_target');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: peserta pesanan korporat tak dikenal', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a1042'', ''00000000-0000-7000-8000-0000000a1011'', ''HSL-0002'', ''00000000-0000-7000-8000-0000000a1032'', gen_random_uuid(), gen_random_uuid(), gen_random_uuid())',
  '23503', 'fk_lab_result_corporate_order_participant');

-- US-1915: hasil peserta pesanan korporat (penjaga tg_lab_result_corporate_guard, FK peserta beku, UQ per peserta).
SELECT pg_temp.uji_boleh('A10 US-1915 AC1: hasil peserta dari rekanan pelaksana', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e1'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0001'', ''00000000-0000-7000-8000-0000000a10f1'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10c8'', ''00000000-0000-7000-8000-0000000a10c2'')', 1);
SELECT pg_temp.uji_tolak('A10 NEG US-1915 ADR-014: hasil peserta dari rekanan bukan pelaksana', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e2'', ''00000000-0000-7000-8000-0000000a1012'', ''MCU-0002'', ''00000000-0000-7000-8000-0000000a10f2'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10c8'', ''00000000-0000-7000-8000-0000000a10c2'')',
  '23514', 'ck_lab_result_corporate_executing_partner');
SELECT pg_temp.uji_tolak('A10 NEG US-1915 ADR-028: peserta dan pesanan sah dengan perusahaan lain', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e2'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0002'', ''00000000-0000-7000-8000-0000000a10f2'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10c8'', ''00000000-0000-7000-8000-0000000a10c3'')',
  '23503', 'fk_lab_result_corporate_order_participant');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: sasaran korporat tidak utuh', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e2'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0002'', ''00000000-0000-7000-8000-0000000a10f2'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10c8'', NULL)',
  '23514', 'ck_lab_result_target');
SELECT pg_temp.uji_tolak('A10 NEG US-1915 DD A10.7: external_result_id ganda untuk peserta yang sama', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e3'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0001'', ''00000000-0000-7000-8000-0000000a10f3'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10c8'', ''00000000-0000-7000-8000-0000000a10c2'')',
  '23505', 'uq_lab_result_corporate_participant_external_result_id');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: pesanan belum Terjadwal/Selesai', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e2'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0002'', ''00000000-0000-7000-8000-0000000a10f2'', ''00000000-0000-7000-8000-0000000a10c7'', ''00000000-0000-7000-8000-0000000a10c8'', ''00000000-0000-7000-8000-0000000a10c2'')',
  '23514', 'ck_lab_result_corporate_order_status');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: peserta beku dihapus', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e2'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0002'', ''00000000-0000-7000-8000-0000000a10f2'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10c9'', ''00000000-0000-7000-8000-0000000a10c2'')',
  '23514', 'ck_lab_result_corporate_participant_live');
SELECT pg_temp.uji_tolak('A10 NEG US-1915: peserta beku dianonimkan', 'rs_api',
  'INSERT INTO app.lab_result (id, partner_id, external_result_id, data_key_id, corporate_order_id, corporate_participant_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a10e2'', ''00000000-0000-7000-8000-0000000a1011'', ''MCU-0002'', ''00000000-0000-7000-8000-0000000a10f2'', ''00000000-0000-7000-8000-0000000a10c6'', ''00000000-0000-7000-8000-0000000a10ca'', ''00000000-0000-7000-8000-0000000a10c2'')',
  '23514', 'ck_lab_result_corporate_participant_live');

SELECT pg_temp.uji_boleh('A10 US-901 AC1: versi 1 dengan PDF', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 1, ''00000000-0000-7000-8000-0000000a1051'', 1)', 1);
SELECT pg_temp.uji_tolak('A10 NEG ADR-004: versi melompat (versi 3 tanpa versi 2)', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, correction_reason_enc, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 3, ''00000000-0000-7000-8000-0000000a1052'', ''\x0100000000000000000000000000000000000000000000000000000000'', 1)',
  '23503', 'fk_lab_result_version_previous');
SELECT pg_temp.uji_tolak('A10 NEG DD A10.8: koreksi tanpa alasan', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 2, ''00000000-0000-7000-8000-0000000a1052'', 1)',
  '23514', 'ck_lab_result_version_correction_reason');
SELECT pg_temp.uji_tolak('A10 NEG: satu berkas PDF untuk dua versi', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, correction_reason_enc, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 2, ''00000000-0000-7000-8000-0000000a1051'', ''\x0100000000000000000000000000000000000000000000000000000000'', 1)',
  '23505', 'uq_lab_result_version_pdf_file_id');
SELECT pg_temp.uji_tolak('A10 NEG US-901 AC1: versi tanpa PDF dan tanpa nilai', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, correction_reason_enc, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 2, ''\x0100000000000000000000000000000000000000000000000000000000'', 1)',
  '23514', 'ck_lab_result_version_content');
SELECT pg_temp.uji_tolak('A10 NEG T-20: alasan koreksi bukan amplop v1', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, correction_reason_enc, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 2, ''00000000-0000-7000-8000-0000000a1052'', ''\x01'', 1)',
  '23514', 'ck_lab_result_version_correction_reason_enc_format');
SELECT pg_temp.uji_boleh('A10 US-901 AC3: koreksi = versi 2 beralasan', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, correction_reason_enc, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 2, ''00000000-0000-7000-8000-0000000a1052'', ''\x0100000000000000000000000000000000000000000000000000000000'', 1)', 1);
SELECT pg_temp.uji_tolak('A10 NEG: dua versi 2 (koreksi bersamaan)', 'rs_api',
  'INSERT INTO app.lab_result_version (id, lab_result_id, version, pdf_file_id, correction_reason_enc, payload_schema_version) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1041'', 2, ''00000000-0000-7000-8000-0000000a1053'', ''\x0100000000000000000000000000000000000000000000000000000000'', 1)',
  '23505', 'uq_lab_result_version_lab_result_id_version');
SELECT pg_temp.uji_tolak('A10 NEG ADR-004: UPDATE versi hasil', 'rs_api',
  'UPDATE app.lab_result_version SET payload_schema_version = 2 WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a1041''',
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A10 NEG ADR-004: DELETE hasil', 'rs_api',
  'DELETE FROM app.lab_result WHERE id = ''00000000-0000-7000-8000-0000000a1041''',
  '42501', 'permission denied');

-- lab_result_release_notice (TD-2701, migrasi 20261228520000; T usulan di luar DD): struktur, hak, trigger, perilaku.
SELECT pg_temp.uji_nol('A10 TD-2701: penanda rilis komentar kelas, hak persis, UQ persis, trigger penolak',
  ARRAY(SELECT format('kelas: %s', coalesce(obj_description('app.lab_result_release_notice'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.lab_result_release_notice'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:hasil_lab'
        UNION ALL
        SELECT format('hak tabel: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.lab_result_release_notice'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak kolom: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || att.attname || ':' || x.privilege_type, ',' ORDER BY att.attname) AS k
                  FROM pg_attribute att, aclexplode(att.attacl) x
                 WHERE att.attrelid = 'app.lab_result_release_notice'::regclass AND att.attnum > 0 AND NOT att.attisdropped) a
         WHERE a.k IS DISTINCT FROM 'rs_privacy_worker:created_at:SELECT,rs_privacy_worker:id:SELECT,rs_privacy_worker:lab_result_id:SELECT'
        UNION ALL
        SELECT format('UQ: %s', coalesce(u.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x
                  FROM pg_constraint WHERE conrelid = 'app.lab_result_release_notice'::regclass AND contype = 'u') u
         WHERE u.x IS DISTINCT FROM 'uq_lab_result_release_notice_lab_result_id=UNIQUE (lab_result_id)'
        UNION ALL
        SELECT format('trigger: %s', coalesce(t.x, '<kosong>'))
          FROM (SELECT string_agg(tgname, ',' ORDER BY tgname) AS x
                  FROM pg_trigger WHERE tgrelid = 'app.lab_result_release_notice'::regclass AND NOT tgisinternal) t
         WHERE t.x IS DISTINCT FROM 'tg_lab_result_release_notice_reject_truncate,tg_lab_result_release_notice_reject_ud'));
SELECT pg_temp.uji_boleh('A10 TD-2701: penanda rilis pertama hasil peserta', 'rs_api',
  'INSERT INTO app.lab_result_release_notice (id, lab_result_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a10e1'')', 1);
SELECT pg_temp.uji_boleh('A10 TD-2701: penanda kedua untuk hasil sama = tanpa efek (ON CONFLICT)', 'rs_api',
  'INSERT INTO app.lab_result_release_notice (id, lab_result_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a10e1'') ON CONFLICT ON CONSTRAINT uq_lab_result_release_notice_lab_result_id DO NOTHING', 0);
SELECT pg_temp.uji_tolak('A10 NEG TD-2701: penanda kedua untuk hasil sama', 'rs_api',
  'INSERT INTO app.lab_result_release_notice (id, lab_result_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a10e1'')',
  '23505', 'uq_lab_result_release_notice_lab_result_id');
SELECT pg_temp.uji_tolak('A10 NEG TD-2701: penanda untuk hasil yang tidak ada', 'rs_api',
  'INSERT INTO app.lab_result_release_notice (id, lab_result_id) VALUES (gen_random_uuid(), gen_random_uuid())',
  '23503', 'fk_lab_result_release_notice_lab_result_id');
SELECT pg_temp.uji_tolak('A10 NEG TD-2701: penanda dengan pelaku akun (selalu sistem)', 'rs_api',
  'INSERT INTO app.lab_result_release_notice (id, created_by, lab_result_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a1001'', ''00000000-0000-7000-8000-0000000a1041'')',
  '23514', 'ck_lab_result_release_notice_created_by');
SELECT pg_temp.uji_tolak('A10 NEG ADR-004: UPDATE penanda rilis', 'rs_api',
  'UPDATE app.lab_result_release_notice SET created_at = now() WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a10e1''',
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A10 NEG ADR-004: DELETE penanda rilis', 'rs_api',
  'DELETE FROM app.lab_result_release_notice WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a10e1''',
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A10 NEG ADR-004: TRUNCATE penanda rilis', 'rs_api',
  'TRUNCATE app.lab_result_release_notice', '42501', 'permission denied');
-- TD-2815: trigger penolak sendiri (bukan hanya ketiadaan hak) menolak UPDATE/DELETE/TRUNCATE, juga oleh pemilik
-- tabel (rs_migration, yang melewati pemeriksaan hak) dan oleh role aplikasi bila hak ubah keliru diberikan. Trigger
-- harus berstatus aktif biasa ('O'): status lain berarti mati atau hanya menyala di mode replica.
SELECT pg_temp.uji_nol('A10 TD-2815: pemilik penanda rilis rs_migration, trigger penolak aktif untuk UPDATE/DELETE/TRUNCATE',
  ARRAY(SELECT format('pemilik: %s', pg_get_userbyid(relowner)) FROM pg_class
         WHERE oid = 'app.lab_result_release_notice'::regclass AND pg_get_userbyid(relowner) <> 'rs_migration'
        UNION ALL
        SELECT format('trigger: %s', coalesce(t.x, '<kosong>'))
          FROM (SELECT string_agg(tgname || ':' || tgenabled::text || ':' || p.proname || ':'
                                  || CASE WHEN tgtype & 1 = 0 THEN 'statement' ELSE 'row' END || ':'
                                  || CASE WHEN tgtype & 2 = 2 THEN 'before' ELSE 'after' END || ':'
                                  || concat_ws('/', CASE WHEN tgtype & 16 = 16 THEN 'update' END,
                                               CASE WHEN tgtype & 8 = 8 THEN 'delete' END,
                                               CASE WHEN tgtype & 32 = 32 THEN 'truncate' END,
                                               CASE WHEN tgtype & 4 = 4 THEN 'insert' END), ',' ORDER BY tgname) AS x
                  FROM pg_trigger g JOIN pg_proc p ON p.oid = g.tgfoid
                 WHERE g.tgrelid = 'app.lab_result_release_notice'::regclass AND NOT g.tgisinternal) t
         WHERE t.x IS DISTINCT FROM 'tg_lab_result_release_notice_reject_truncate:O:fn_reject_modification:statement:before:truncate,'
                                 || 'tg_lab_result_release_notice_reject_ud:O:fn_reject_modification:statement:before:update/delete'));
SELECT pg_temp.uji_tolak('A10 NEG TD-2815: pemilik UPDATE penanda rilis ditolak trigger', 'rs_migration',
  'UPDATE app.lab_result_release_notice SET created_at = now() WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a10e1''',
  '42501', '^immutable_violation: UPDATE on app\.lab_result_release_notice rejected$');
SELECT pg_temp.uji_tolak('A10 NEG TD-2815: pemilik UPDATE nol baris tetap ditolak (trigger statement)', 'rs_migration',
  'UPDATE app.lab_result_release_notice SET created_at = now() WHERE false',
  '42501', '^immutable_violation: UPDATE on app\.lab_result_release_notice rejected$');
SELECT pg_temp.uji_tolak('A10 NEG TD-2815: pemilik INSERT ON CONFLICT DO UPDATE ditolak trigger', 'rs_migration',
  'INSERT INTO app.lab_result_release_notice (id, lab_result_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a10e1'') ON CONFLICT ON CONSTRAINT uq_lab_result_release_notice_lab_result_id DO UPDATE SET created_at = now()',
  '42501', '^immutable_violation: UPDATE on app\.lab_result_release_notice rejected$');
SELECT pg_temp.uji_tolak('A10 NEG TD-2815: pemilik DELETE penanda rilis ditolak trigger', 'rs_migration',
  'DELETE FROM app.lab_result_release_notice WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a10e1''',
  '42501', '^immutable_violation: DELETE on app\.lab_result_release_notice rejected$');
SELECT pg_temp.uji_tolak('A10 NEG TD-2815: pemilik TRUNCATE penanda rilis ditolak trigger', 'rs_migration',
  'TRUNCATE app.lab_result_release_notice', '42501', '^immutable_violation: TRUNCATE on app\.lab_result_release_notice rejected$');
-- Hak ubah yang keliru diberikan ke rs_app (mis. migrasi salah) tetap tertahan trigger; GRANT dibatalkan di akhir blok.
DO $$
BEGIN
  BEGIN
    GRANT UPDATE, DELETE, TRUNCATE ON app.lab_result_release_notice TO rs_app;
    PERFORM pg_temp.uji_tolak('A10 NEG TD-2815: rs_api dengan hak UPDATE keliru tetap ditolak trigger', 'rs_api',
      'UPDATE app.lab_result_release_notice SET created_at = now() WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a10e1''',
      '42501', '^immutable_violation: UPDATE on app\.lab_result_release_notice rejected$');
    PERFORM pg_temp.uji_tolak('A10 NEG TD-2815: rs_api dengan hak DELETE keliru tetap ditolak trigger', 'rs_api',
      'DELETE FROM app.lab_result_release_notice WHERE lab_result_id = ''00000000-0000-7000-8000-0000000a10e1''',
      '42501', '^immutable_violation: DELETE on app\.lab_result_release_notice rejected$');
    PERFORM pg_temp.uji_tolak('A10 NEG TD-2815: rs_api dengan hak TRUNCATE keliru tetap ditolak trigger', 'rs_api',
      'TRUNCATE app.lab_result_release_notice', '42501', '^immutable_violation: TRUNCATE on app\.lab_result_release_notice rejected$');
    RAISE EXCEPTION USING ERRCODE = 'P0099', MESSAGE = 'batalkan GRANT';
  EXCEPTION WHEN SQLSTATE 'P0099' THEN
    NULL;
  END;
END $$;
SELECT pg_temp.uji_nol('A10 TD-2815: penanda rilis utuh sesudah semua percobaan ubah dan hak ubah keliru sudah dicabut',
  ARRAY(SELECT format('baris penanda %s (diharapkan 1)', count(*)) FROM app.lab_result_release_notice
         WHERE lab_result_id = '00000000-0000-7000-8000-0000000a10e1' HAVING count(*) <> 1
        UNION ALL
        SELECT format('hak rs_app tersisa: %s', x.privilege_type)
          FROM pg_class c, aclexplode(c.relacl) x
         WHERE c.oid = 'app.lab_result_release_notice'::regclass AND x.grantee = 'rs_app'::regrole
           AND x.privilege_type IN ('UPDATE', 'DELETE', 'TRUNCATE')));

-- upload_slot: satu pemilik.
SELECT pg_temp.uji_boleh('A19.5: slot milik rekanan', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, owner_partner_id, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (gen_random_uuid(), now() + interval ''10 minutes'', ''00000000-0000-7000-8000-0000000a1011'', ''clinical'', ''incoming/a10-1'', ''application/pdf'', 10485760)', 1);
SELECT pg_temp.uji_tolak('A19.5 NEG: slot dengan dua pemilik', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, owner_account_id, owner_partner_id, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (gen_random_uuid(), now() + interval ''10 minutes'', ''00000000-0000-7000-8000-0000000a1001'', ''00000000-0000-7000-8000-0000000a1011'', ''clinical'', ''incoming/a10-2'', ''application/pdf'', 10485760)',
  '23514', 'ck_upload_slot_owner');
ROLLBACK;
