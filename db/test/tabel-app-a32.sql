-- db/test/tabel-app-a32.sql: test tabel pemulihan akses HR korporat (A32-T13, ADR-032 butir 12) di database ruang_sehat:
-- corporate_access_recovery_request (T), _request_status_event (R), _request_state (P), _peer_response (T),
-- _verification (T), _proof_view (T), _approval (T), _cancel_token (O); perluasan data_key (wadah
-- `corporate_access_recovery`), corporate_member dan corporate_client_document (sasaran FK komposit).
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql, T-01/T-20 di db/test/katalog.sql. Berkas ini memeriksa struktur khusus dan perilaku dengan
-- role sungguhan, terutama aturan dua orang dan tenant yang ditegakkan DB (KEPUTUSAN-902, -906, -912). Satu
-- transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: ADR-032 butir 12; ADR-003, ADR-004, ADR-008, ADR-013; docs/05-physical-schema.md §4.5-§4.7, §12;
-- rancangan A32-T13 Revisi 1-3 (cadangan/review/a32t13-rancangan.md).

-- 1. Struktur.
SELECT pg_temp.uji_nol('A32 komentar kelas dan alias, modul korporat',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('corporate_access_recovery_request', 'class:T module:korporat alias:car_request'),
                       ('corporate_access_recovery_request_status_event', 'class:R module:korporat alias:car_status_event'),
                       ('corporate_access_recovery_request_state', 'class:P module:korporat alias:car_state'),
                       ('corporate_access_recovery_peer_response', 'class:T module:korporat alias:car_peer_response'),
                       ('corporate_access_recovery_verification', 'class:T module:korporat alias:car_verification'),
                       ('corporate_access_recovery_proof_view', 'class:T module:korporat alias:car_proof_view'),
                       ('corporate_access_recovery_approval', 'class:T module:korporat alias:car_approval'),
                       ('corporate_access_recovery_cancel_token', 'class:O module:korporat alias:car_cancel_token'),
                       ('corporate_access_recovery_execution', 'class:T module:korporat alias:car_execution'),
                       ('corporate_access_recovery_notice_delivery', 'class:O module:korporat alias:car_notice_delivery')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A32 hak tabel persis: T dan R rs_app S,I; P rs_app S,I; O rs_app S,I,D; UPDATE P dan O hanya per kolom (KEPUTUSAN-913, -932); tanpa PUBLIC, relay, rotasi kunci',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('corporate_access_recovery_request', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_request_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_request_state', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_peer_response', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_verification', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_proof_view', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_approval', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_cancel_token', 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_execution', 'rs_app:INSERT,rs_app:SELECT'),
                       ('corporate_access_recovery_notice_delivery', 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A32 hak per kolom persis: pekerja privasi S permintaan (id, created_at, hr_account_id, data_key_id) dan riwayat (id, note_data_key_id); rs_app U proyeksi (kolom status dan bukti) dan token (used_at); tabel lain tanpa hak per kolom',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT format('%s %s %s: %s', att.attrelid::regclass, x.privilege_type, pg_get_userbyid(x.grantee),
                              string_agg(att.attname::text, ',' ORDER BY att.attname)) AS k
                  FROM pg_class c JOIN pg_attribute att ON att.attrelid = c.oid, aclexplode(att.attacl) x
                 WHERE c.relnamespace = 'app'::regnamespace AND c.relname LIKE 'corporate_access_recovery_%'
                   AND att.attnum > 0 AND NOT att.attisdropped
                 GROUP BY att.attrelid, x.privilege_type, x.grantee) a
          FULL JOIN (VALUES ('app.corporate_access_recovery_request SELECT rs_privacy_worker: created_at,data_key_id,hr_account_id,id'),
                            ('app.corporate_access_recovery_request_status_event SELECT rs_privacy_worker: id,note_data_key_id'),
                            ('app.corporate_access_recovery_request_state UPDATE rs_app: approval_id,status,updated_at,verification_id,verification_outcome,version'),
                            ('app.corporate_access_recovery_cancel_token UPDATE rs_app: used_at'),
                            ('app.corporate_access_recovery_notice_delivery UPDATE rs_app: sent_at')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_nol('A32 trigger penolak UPDATE/DELETE dan TRUNCATE pada T dan R, jam server pada persetujuan; P hanya lantai masa tunggu eksekusi (A32-T13b, KEPUTUSAN-942); O token tanpa trigger, O flag jam server (KEPUTUSAN-968)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<kosong>'))
          FROM (VALUES ('corporate_access_recovery_request', 'tg_car_request_created_at_not_future,tg_car_request_reject_truncate,tg_car_request_reject_ud,tg_car_request_server_time'),
                       ('corporate_access_recovery_request_status_event', 'tg_car_status_event_reject_truncate,tg_car_status_event_reject_ud'),
                       ('corporate_access_recovery_peer_response', 'tg_car_peer_response_reject_truncate,tg_car_peer_response_reject_ud,tg_car_peer_response_witness_tenure'),
                       ('corporate_access_recovery_verification', 'tg_car_verification_reject_truncate,tg_car_verification_reject_ud'),
                       ('corporate_access_recovery_proof_view', 'tg_car_proof_view_reject_truncate,tg_car_proof_view_reject_ud'),
                       ('corporate_access_recovery_approval', 'tg_car_approval_reject_truncate,tg_car_approval_reject_ud,tg_car_approval_server_time'),
                       ('corporate_access_recovery_request_state', 'tg_car_state_execute_waiting'),
                       ('corporate_access_recovery_cancel_token', NULL),
                       ('corporate_access_recovery_flag_state', 'tg_car_flag_state_server_time'),
                       ('corporate_access_recovery_execution', 'tg_car_execution_reject_truncate,tg_car_execution_reject_ud,tg_car_execution_server_time'),
                       ('corporate_access_recovery_notice_delivery', NULL)) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
-- A32-T13b (review DBA 16e605c butir 1): struktur trigger lantai masa tunggu (tgtype 23 = ROW | BEFORE | INSERT |
-- UPDATE, UPDATE OF status) dan trigger masa keanggotaan saksi (tgtype 7, KEPUTUSAN-951).
SELECT pg_temp.uji_nol('A32 trigger lantai masa tunggu: BEFORE INSERT OR UPDATE OF status FOR EACH ROW, aktif, fungsi app.fn_car_state_execute_waiting (KEPUTUSAN-942)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.corporate_access_recovery_request_state'::regclass AND g.tgname = 'tg_car_state_execute_waiting'
       AND g.tgenabled = 'O' AND g.tgtype = 23 AND g.tgnargs = 0
       AND g.tgattr::text = (SELECT attnum::text FROM pg_attribute WHERE attrelid = 'app.corporate_access_recovery_request_state'::regclass AND attname = 'status')
       AND g.tgfoid = to_regprocedure('app.fn_car_state_execute_waiting()'))));
SELECT pg_temp.uji_nol('A32 trigger masa keanggotaan saksi: BEFORE INSERT FOR EACH ROW (syarat confirm di fungsi), aktif, fungsi app.fn_car_peer_response_witness_tenure (KEPUTUSAN-951)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.corporate_access_recovery_peer_response'::regclass AND g.tgname = 'tg_car_peer_response_witness_tenure'
       AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_car_peer_response_witness_tenure()'))));
-- tgtype 7 = ROW | BEFORE | INSERT (pola A13 jam server).
SELECT pg_temp.uji_nol('A32 trigger jam server persetujuan: BEFORE INSERT FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_car_approval_server_time (KEPUTUSAN-931)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.corporate_access_recovery_approval'::regclass AND g.tgname = 'tg_car_approval_server_time'
       AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_car_approval_server_time()'))));
SELECT pg_temp.uji_nol('A32 fungsi jam server persetujuan: plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'fungsi tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure('app.fn_car_approval_server_time()')
       AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
       AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
-- Review DBA 73186d5 butir 1b dan 3: trigger waktu permintaan dan atribut ketiga fungsi trigger pemulihan.
SELECT pg_temp.uji_nol('A32 trigger waktu permintaan tidak di masa depan: BEFORE INSERT FOR EACH ROW, aktif, fungsi app.fn_car_request_created_at_not_future (KEPUTUSAN-963)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.corporate_access_recovery_request'::regclass AND g.tgname = 'tg_car_request_created_at_not_future'
       AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_car_request_created_at_not_future()'))));
SELECT pg_temp.uji_nol('A32 fungsi trigger pemulihan (masa tunggu, masa keanggotaan saksi, waktu permintaan): plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT f FROM unnest(ARRAY['app.fn_car_state_execute_waiting()', 'app.fn_car_peer_response_witness_tenure()',
                                   'app.fn_car_request_created_at_not_future()', 'app.fn_recorded_at_server_time()',
                                   'app.fn_car_flag_state_server_time()', 'app.fn_car_execution_server_time()']) f
         WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure(f)
       AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
       AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
-- Review keamanan/DBA 44b9a51 M-1 (KEPUTUSAN-966): jam server recorded_at pada permintaan dan keanggotaan.
SELECT pg_temp.uji_nol('A32 trigger jam server recorded_at: BEFORE INSERT FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_recorded_at_server_time, pada permintaan dan keanggotaan',
  ARRAY(SELECT t FROM unnest(ARRAY['corporate_access_recovery_request:tg_car_request_server_time', 'corporate_member:tg_corporate_member_server_time']) t
         WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = to_regclass('app.' || split_part(t, ':', 1)) AND g.tgname = split_part(t, ':', 2)
       AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_recorded_at_server_time()'))));
SELECT pg_temp.uji_nol('A32 kolom recorded_at timestamptz tanpa default: NOT NULL pada keanggotaan; pada permintaan NULL hanya untuk baris lama (CHECK NOT VALID ck_car_request_recorded_at_not_null)',
  ARRAY(SELECT c FROM unnest(ARRAY['app.corporate_access_recovery_request', 'app.corporate_member']) c
         WHERE NOT EXISTS (
    SELECT 1 FROM pg_attribute a
     WHERE a.attrelid = c::regclass AND a.attname = 'recorded_at' AND NOT a.attisdropped
       AND a.attnotnull = (c = 'app.corporate_member')
       AND a.atttypid = 'timestamptz'::regtype AND NOT a.atthasdef)
        UNION ALL
        SELECT 'CHECK recorded_at permintaan tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_constraint k
     WHERE k.conrelid = 'app.corporate_access_recovery_request'::regclass AND k.conname = 'ck_car_request_recorded_at_not_null'
       AND pg_get_constraintdef(k.oid) = 'CHECK ((recorded_at IS NOT NULL)) NOT VALID')));
SELECT pg_temp.uji_nol('A32 kolom approved_at tidak ada di proyeksi: masa tunggu hanya dari approval.created_at (KEPUTUSAN-931)',
  ARRAY(SELECT 'approved_at masih ada' FROM pg_attribute
         WHERE attrelid = 'app.corporate_access_recovery_request_state'::regclass AND attname = 'approved_at' AND NOT attisdropped));
SELECT pg_temp.uji_nol('A32 index riwayat persis: pk, versi, versi + status, eksekusi harian (review DBA R1)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_access_recovery_request_status_event', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_access_recovery_request_status_event ON app.corporate_access_recovery_request_status_event USING btree (id)',
    'CREATE UNIQUE INDEX uq_car_status_event_request_id_version ON app.corporate_access_recovery_request_status_event USING btree (request_id, version)',
    'CREATE UNIQUE INDEX uq_car_status_event_request_id_version_to_status ON app.corporate_access_recovery_request_status_event USING btree (request_id, version, to_status)',
    'CREATE INDEX ix_car_status_event_created_at_executed ON app.corporate_access_recovery_request_status_event USING btree (created_at) WHERE (to_status = ''executed''::text)'])));
SELECT pg_temp.uji_nol('A32 index proyeksi persis: pk, satu terbuka per akun HR (ADR-032 butir 12.3), antrean, terbuka per perusahaan',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_access_recovery_request_state', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_access_recovery_request_state ON app.corporate_access_recovery_request_state USING btree (request_id)',
    'CREATE UNIQUE INDEX uqp_car_state_open_hr_account_id ON app.corporate_access_recovery_request_state USING btree (hr_account_id) WHERE (status = ANY (ARRAY[''new''::text, ''awaiting_verification''::text, ''verified''::text, ''approved''::text]))',
    'CREATE INDEX ix_car_state_status_updated_at_request_id ON app.corporate_access_recovery_request_state USING btree (status, updated_at, request_id)',
    'CREATE INDEX ix_car_state_open_corporate_client_id ON app.corporate_access_recovery_request_state USING btree (corporate_client_id) WHERE (status = ANY (ARRAY[''new''::text, ''awaiting_verification''::text, ''verified''::text, ''approved''::text]))'])));
SELECT pg_temp.uji_nol('A32 kolom created_by_key dihitung dari created_by (tidak pernah NULL, KEPUTUSAN-906)',
  ARRAY(SELECT format('%s.%s generated=%s notnull=%s', attrelid::regclass, attname, attgenerated, attnotnull)
          FROM pg_attribute
         WHERE attrelid = 'app.corporate_access_recovery_request'::regclass AND attname = 'created_by_key'
           AND NOT (attgenerated = 's' AND pg_get_expr((SELECT adbin FROM pg_attrdef WHERE adrelid = attrelid AND adnum = attnum), attrelid)
                    = 'COALESCE(created_by, ''00000000-0000-0000-0000-000000000000''::uuid)')
        UNION ALL
        SELECT 'created_by_key tidak ada' WHERE NOT EXISTS (
          SELECT 1 FROM pg_attribute WHERE attrelid = 'app.corporate_access_recovery_request'::regclass AND attname = 'created_by_key')));
SELECT pg_temp.uji_nol('A32 wadah DEK corporate_access_recovery terdaftar di CHECK data_key',
  ARRAY(SELECT 'ck_data_key_container_type tanpa corporate_access_recovery'
         WHERE NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'ck_data_key_container_type'
                              AND pg_get_constraintdef(oid) LIKE '%''corporate_access_recovery''%')));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a3201', 'corporate_admin', 'korporat', 'sub-a32-hr1', 'a32-hr1@contoh.invalid', 'active', now(), 'HR Pemohon'),
  ('00000000-0000-7000-8000-0000000a3202', 'corporate_admin', 'korporat', 'sub-a32-hr2', 'a32-hr2@contoh.invalid', 'active', now(), 'HR Rekan'),
  ('00000000-0000-7000-8000-0000000a3203', 'corporate_admin', 'korporat', 'sub-a32-hr3', 'a32-hr3@contoh.invalid', 'active', now(), 'HR Perusahaan Lain'),
  ('00000000-0000-7000-8000-0000000a3204', 'corporate_admin', 'korporat', 'sub-a32-hr4', 'a32-hr4@contoh.invalid', 'active', now(), 'HR Rekan Menolak'),
  ('00000000-0000-7000-8000-0000000a3211', 'rs_admin', 'admin', 'sub-a32-cs1', 'a32-cs1@contoh.invalid', 'active', now(), 'Layanan Pelanggan Satu'),
  ('00000000-0000-7000-8000-0000000a3212', 'rs_admin', 'admin', 'sub-a32-cs2', 'a32-cs2@contoh.invalid', 'active', now(), 'Layanan Pelanggan Dua'),
  ('00000000-0000-7000-8000-0000000a3213', 'rs_admin', 'admin', 'sub-a32-ver1', 'a32-ver1@contoh.invalid', 'active', now(), 'Verifikator Satu'),
  ('00000000-0000-7000-8000-0000000a3214', 'rs_admin', 'admin', 'sub-a32-ver2', 'a32-ver2@contoh.invalid', 'active', now(), 'Verifikator Dua');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a3221', 'PT Pemulihan Satu', 'NIB-A32-1', 'NPWP-A32-1', 'Jl. Uji 1', '0210003201', 'active', 'self_registered'),
  ('00000000-0000-7000-8000-0000000a3222', 'PT Pemulihan Dua', 'NIB-A32-2', 'NPWP-A32-2', 'Jl. Uji 2', '0210003202', 'active', 'self_registered');
-- Keanggotaan dibuat sehari sebelum permintaan (saksi konfirmasi wajib keanggotaan lebih dulu, KEPUTUSAN-951).
INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at) VALUES
  ('00000000-0000-7000-8000-0000000a3231', '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3221', now() - interval '1 day'),
  ('00000000-0000-7000-8000-0000000a3232', '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3221', now() - interval '1 day'),
  ('00000000-0000-7000-8000-0000000a3233', '00000000-0000-7000-8000-0000000a3203', '00000000-0000-7000-8000-0000000a3222', now() - interval '1 day'),
  ('00000000-0000-7000-8000-0000000a3234', '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3221', now() - interval '1 day');
-- recorded_at diisi jam server saat INSERT (KEPUTUSAN-966) dan seluruh berkas ini satu transaksi (now() sama), jadi
-- pemilik memundurkan recorded_at fixture lewat penonaktifan trigger penjaga sesaat (pola fixture persetujuan di bawah).
ALTER TABLE app.corporate_member DISABLE TRIGGER tg_corporate_member_identity_immutable;
UPDATE app.corporate_member SET recorded_at = created_at
 WHERE id IN ('00000000-0000-7000-8000-0000000a3231', '00000000-0000-7000-8000-0000000a3232',
              '00000000-0000-7000-8000-0000000a3233', '00000000-0000-7000-8000-0000000a3234');
ALTER TABLE app.corporate_member ENABLE TRIGGER tg_corporate_member_identity_immutable;
INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES
  ('00000000-0000-7000-8000-0000000a3241', 'identity_document', 'a32-objek-1', 'corporate_document', 'application/pdf', 10, decode(repeat('b1', 32), 'hex'), now()),
  ('00000000-0000-7000-8000-0000000a3244', 'identity_document', 'a32-objek-2', 'corporate_document', 'application/pdf', 10, decode(repeat('b2', 32), 'hex'), now());
INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES
  ('00000000-0000-7000-8000-0000000a3242', '00000000-0000-7000-8000-0000000a3221', 'authority_proof', '00000000-0000-7000-8000-0000000a3241'),
  ('00000000-0000-7000-8000-0000000a3243', '00000000-0000-7000-8000-0000000a3222', 'authority_proof', '00000000-0000-7000-8000-0000000a3244');
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a3261', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3251', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a3262', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3252', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a3263', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3253', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a3264', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3254', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
RESET ROLE;

SELECT pg_temp.uji_tolak('A32 NEG wadah DEK di luar daftar', 'rs_api',
  $q$INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
       VALUES ('00000000-0000-7000-8000-0000000a32ff', 'corporate_recovery', '00000000-0000-7000-8000-0000000a32fe', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1')$q$,
  '23514', 'ck_data_key_container_type');

-- Permintaan r1 (dicatat petugas cs1 lewat telepon), r2 (formulir publik, tanpa pencatat), r3 (pemohon hr2, J3).
SELECT pg_temp.uji_boleh('A32 rs_api mencatat permintaan petugas dan publik, riwayat versi 1, proyeksi baru', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, created_by, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'staff_phone', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3261'),
              ('00000000-0000-7000-8000-0000000a3252', NULL, '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3234', 'public_form', 'changed_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3262'),
              ('00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3232', 'staff_email', 'other',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3263');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3271', '00000000-0000-7000-8000-0000000a3251', 1, NULL, 'new', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32c1'),
              ('00000000-0000-7000-8000-0000000a3272', '00000000-0000-7000-8000-0000000a3252', 1, NULL, 'new', 'anonymous',
               NULL, '00000000-0000-7000-8000-0000000a32c2');
     INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id)
       VALUES ('00000000-0000-7000-8000-0000000a3251', 'new', 1, '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3221'),
              ('00000000-0000-7000-8000-0000000a3252', 'new', 1, '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3221')$q$);
SELECT pg_temp.uji_boleh('A32 kolom created_by_key: pencatat untuk permintaan petugas, UUID nol untuk formulir publik', 'rs_api',
  $q$SELECT 1 FROM app.corporate_access_recovery_request
      WHERE (id = '00000000-0000-7000-8000-0000000a3251' AND created_by_key = '00000000-0000-7000-8000-0000000a3211')
         OR (id = '00000000-0000-7000-8000-0000000a3252' AND created_by_key = '00000000-0000-0000-0000-000000000000')$q$, 2);

SELECT pg_temp.uji_tolak('A32 NEG formulir publik dengan pencatat', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, created_by, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'public_form', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '23514', 'ck_car_request_channel_created_by');
SELECT pg_temp.uji_tolak('A32 NEG kanal petugas tanpa pencatat', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'staff_phone', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '23514', 'ck_car_request_channel_created_by');
SELECT pg_temp.uji_tolak('A32 NEG created_by_key diisi langsung (kolom dihitung)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, created_by_key, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'public_form', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '428C9', 'created_by_key');
SELECT pg_temp.uji_tolak('A32 NEG akun HR dengan keanggotaan perusahaan lain (FK komposit tenant, KEPUTUSAN-902)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3203', '00000000-0000-7000-8000-0000000a3233', 'public_form', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '23503', 'fk_car_request_member_account_client');
SELECT pg_temp.uji_tolak('A32 NEG DEK yang sudah dipakai permintaan lain (UQ data_key_id)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'public_form', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3261')$q$,
  '23505', 'uq_car_request_data_key_id');
-- Review DBA: uji FK komposit dengan DEK yang belum dipakai siapa pun, supaya UQ tidak mendahului FK.
SELECT pg_temp.uji_tolak('A32 NEG DEK wadah lain yang belum dipakai (FK komposit data_key_id, id)', 'rs_api',
  $q$INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
       VALUES ('00000000-0000-7000-8000-0000000a3266', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3256', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
     INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'public_form', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3266')$q$,
  '23503', 'fk_car_request_data_key_id_id');
SELECT pg_temp.uji_tolak('A32 NEG alasan di luar daftar', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'public_form', 'forgot_password',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '23514', 'ck_car_request_reason_code');
SELECT pg_temp.uji_tolak('A32 NEG nama pemohon bukan amplop v1', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'public_form', 'lost_number',
               convert_to('Budi', 'UTF8'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '23514', 'ck_car_request_requester_name_enc_format');
SELECT pg_temp.uji_tolak('A32 NEG permintaan terbuka kedua untuk akun HR yang sama (ADR-032 butir 12.3)', 'rs_api',
  $q$INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
       VALUES ('00000000-0000-7000-8000-0000000a3265', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3255', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
     INSERT INTO app.corporate_access_recovery_request (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3255', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3234', 'public_form', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3265');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3274', '00000000-0000-7000-8000-0000000a3255', 1, NULL, 'new', 'anonymous',
               '00000000-0000-7000-8000-0000000a32c4');
     INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id)
       VALUES ('00000000-0000-7000-8000-0000000a3255', 'new', 1, '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3221')$q$,
  '23505', 'uqp_car_state_open_hr_account_id');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi dengan akun HR lain dari permintaannya', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3253', 1, NULL, 'new', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32c3');
     INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id)
       VALUES ('00000000-0000-7000-8000-0000000a3253', 'new', 1, '00000000-0000-7000-8000-0000000a3203', '00000000-0000-7000-8000-0000000a3221')$q$,
  '23503', 'fk_car_state_request_id_hr_account_id');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi dengan perusahaan lain dari permintaannya', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3253', 1, NULL, 'new', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32c3');
     INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id)
       VALUES ('00000000-0000-7000-8000-0000000a3253', 'new', 1, '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3222')$q$,
  '23503', 'fk_car_state_request_id_corporate_client_id');
SELECT pg_temp.uji_tolak('A32 NEG riwayat petugas tanpa akun aktor', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'awaiting_verification', 'rs_admin',
               '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_actor_account');
SELECT pg_temp.uji_tolak('A32 NEG riwayat dari status akhir', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'executed', 'cancelled', 'system',
               '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_from_status_value');
SELECT pg_temp.uji_tolak('A32 NEG versi riwayat ganda', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3252', 1, NULL, 'new', 'anonymous',
               '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23505', 'uq_car_status_event_request_id_version');
SELECT pg_temp.uji_tolak('A32 NEG catatan riwayat dengan DEK permintaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, note_enc, note_data_key_id, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'awaiting_verification',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3262', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23503', 'fk_car_status_event_note_data_key_id_request_id');
-- Pelaku per status tujuan (review DBA R5, KEPUTUSAN-933).
SELECT pg_temp.uji_tolak('A32 NEG persetujuan oleh sistem', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'verified', 'approved', 'system',
               '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_actor_type_to_status');
SELECT pg_temp.uji_tolak('A32 NEG eksekusi oleh staf', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'approved', 'executed', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_actor_type_to_status');
SELECT pg_temp.uji_tolak('A32 NEG verifikasi oleh HR korporat', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'awaiting_verification', 'verified', 'corporate_admin',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_actor_type_to_status');
SELECT pg_temp.uji_tolak('A32 NEG penolakan oleh pengaju anonim', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'rejected', 'anonymous',
               '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_actor_type_to_status');
SELECT pg_temp.uji_tolak('A32 NEG pengajuan oleh HR korporat', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3253', 1, NULL, 'new', 'corporate_admin',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a32c3')$q$,
  '23514', 'ck_car_status_event_actor_type_to_status');
-- Proyeksi terikat bukti (KEPUTUSAN-931): status Baru tanpa bukti apa pun.
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Baru dengan verifikasi', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_request_state
        SET verification_id = '00000000-0000-7000-8000-0000000a3291', verification_outcome = 'confirmed'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23514', 'ck_car_state_evidence');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Terverifikasi tanpa verifikasi', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'verified', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state SET status = 'verified', version = 2
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23514', 'ck_car_state_evidence');
SELECT pg_temp.uji_tolak('A32 NEG rs_api mengubah kolom tenant proyeksi (UPDATE hanya per kolom, KEPUTUSAN-932)', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_request_state SET hr_account_id = '00000000-0000-7000-8000-0000000a3202'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '42501', 'permission denied for table corporate_access_recovery_request_state');

-- Jawaban rekan (J1).
SELECT pg_temp.uji_boleh('A32 rekan perusahaan sama mengonfirmasi, rekan lain menolak permintaan r1', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3281', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3232', '00000000-0000-7000-8000-0000000a3221', 'confirm'),
              ('00000000-0000-7000-8000-0000000a3282', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3234', '00000000-0000-7000-8000-0000000a3221', 'reject')$q$, 2);
-- KEPUTUSAN-951 (review keamanan 16e605c H-1, Q-06; dipertajam review DBA 73186d5 butir 3) dan KEPUTUSAN-966 (jam
-- server di kedua sisi, review keamanan/DBA 44b9a51 M-1): rekan yang BELUM menjawab dengan keanggotaan yang tercatat
-- sama dengan atau sesudah permintaan ditolak trigger untuk konfirmasi lewat rs_api; penolakan tetap boleh.
SELECT pg_temp.uji_boleh('A32 fixture: pemilik membuat HR baru hr5 di perusahaan 1; recorded_at keanggotaan = jam server transaksi = recorded_at permintaan r1', 'rs_migration',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
       VALUES ('00000000-0000-7000-8000-0000000a3205', 'corporate_admin', 'korporat', 'sub-a32-hr5', 'a32-hr5@contoh.invalid', 'active', now(), 'HR Baru');
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at)
       VALUES ('00000000-0000-7000-8000-0000000a3235', '00000000-0000-7000-8000-0000000a3205', '00000000-0000-7000-8000-0000000a3221', now() - interval '30 days')$q$);
SELECT pg_temp.uji_nol('A32 recorded_at keanggotaan hr5 sama dengan recorded_at permintaan r1 (jam server, created_at mundur diabaikan)',
  ARRAY(SELECT 'recorded_at berbeda' WHERE NOT EXISTS (
    SELECT 1 FROM app.corporate_member m, app.corporate_access_recovery_request r
     WHERE m.id = '00000000-0000-7000-8000-0000000a3235' AND r.id = '00000000-0000-7000-8000-0000000a3251'
       AND m.recorded_at = r.recorded_at AND m.recorded_at = now())));
SELECT pg_temp.uji_tolak('A32 NEG konfirmasi dari keanggotaan yang tercatat TEPAT pada waktu permintaan walau created_at dimundurkan (batas, rs_api)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3289', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3205', '00000000-0000-7000-8000-0000000a3235', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', '^ck_car_peer_response_witness_tenure:');
SELECT pg_temp.uji_boleh('A32 fixture: pemilik membuat HR baru hr6 dengan keanggotaan tercatat satu detik sesudah permintaan r1 (penjaga dinonaktifkan sesaat)', 'rs_migration',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
       VALUES ('00000000-0000-7000-8000-0000000a3206', 'corporate_admin', 'korporat', 'sub-a32-hr6', 'a32-hr6@contoh.invalid', 'active', now(), 'HR Baru Dua');
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id)
       VALUES ('00000000-0000-7000-8000-0000000a3236', '00000000-0000-7000-8000-0000000a3206', '00000000-0000-7000-8000-0000000a3221');
     ALTER TABLE app.corporate_member DISABLE TRIGGER tg_corporate_member_identity_immutable;
     UPDATE app.corporate_member SET recorded_at = now() + interval '1 second' WHERE id = '00000000-0000-7000-8000-0000000a3236';
     ALTER TABLE app.corporate_member ENABLE TRIGGER tg_corporate_member_identity_immutable$q$);
SELECT pg_temp.uji_tolak('A32 NEG konfirmasi dari keanggotaan yang tercatat sesudah permintaan (rs_api)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3289', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3206', '00000000-0000-7000-8000-0000000a3236', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', '^ck_car_peer_response_witness_tenure:');
SELECT pg_temp.uji_tolak('A32 NEG rs_api memundurkan created_at keanggotaan saksi (trigger, KEPUTUSAN-962)', 'rs_api',
  $q$UPDATE app.corporate_member SET created_at = now() - interval '30 days' WHERE id = '00000000-0000-7000-8000-0000000a3236'$q$,
  '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A32 NEG rs_api memundurkan recorded_at keanggotaan saksi (trigger, KEPUTUSAN-966)', 'rs_api',
  $q$UPDATE app.corporate_member SET recorded_at = now() - interval '30 days' WHERE id = '00000000-0000-7000-8000-0000000a3236'$q$,
  '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_boleh('A32 penolakan dari keanggotaan yang lebih baru dari permintaan diterima (rs_api, rancangan R2.1)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3289', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3206', '00000000-0000-7000-8000-0000000a3236', '00000000-0000-7000-8000-0000000a3221', 'reject')$q$);
-- Review keamanan 44b9a51 M-1 (a): rs_api menyisipkan akun + keanggotaan dengan created_at dan recorded_at mundur.
SELECT pg_temp.uji_boleh('A32 M-1(a) rs_api menyisipkan HR hr7 + keanggotaan bertanggal mundur 30 hari', 'rs_api',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
       VALUES ('00000000-0000-7000-8000-0000000a3207', 'corporate_admin', 'korporat', 'sub-a32-hr7', 'a32-hr7@contoh.invalid', 'active', now(), 'HR Sisipan');
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at, recorded_at)
       VALUES ('00000000-0000-7000-8000-0000000a3237', '00000000-0000-7000-8000-0000000a3207', '00000000-0000-7000-8000-0000000a3221',
               now() - interval '30 days', now() - interval '30 days')$q$);
SELECT pg_temp.uji_nol('A32 M-1(a) recorded_at sisipan rs_api = jam server, bukan nilai pemanggil',
  ARRAY(SELECT 'recorded_at dari pemanggil' FROM app.corporate_member
         WHERE id = '00000000-0000-7000-8000-0000000a3237' AND recorded_at <> now()));
SELECT pg_temp.uji_tolak('A32 NEG M-1(a) konfirmasi dari keanggotaan sisipan bertanggal mundur (rs_api)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3284', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3207', '00000000-0000-7000-8000-0000000a3237', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', '^ck_car_peer_response_witness_tenure:');
-- M-1 (b): hapus lunak lalu sisip ulang bertanggal mundur.
SELECT pg_temp.uji_tolak('A32 NEG M-1(b) hapus lunak keanggotaan hr7 lalu sisip ulang bertanggal mundur, kemudian konfirmasi (rs_api)', 'rs_api',
  $q$UPDATE app.corporate_member SET deleted_at = now(), deleted_by = '00000000-0000-7000-8000-0000000a3201', delete_reason = 'uji'
      WHERE id = '00000000-0000-7000-8000-0000000a3237';
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at, recorded_at)
       VALUES ('00000000-0000-7000-8000-0000000a3239', '00000000-0000-7000-8000-0000000a3207', '00000000-0000-7000-8000-0000000a3221',
               now() - interval '60 days', now() - interval '60 days');
     INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3284', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3207', '00000000-0000-7000-8000-0000000a3239', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', '^ck_car_peer_response_witness_tenure:');
-- Review kode/DBA 44b9a51 B2 dan M-1 (c): keanggotaan lama (sah sebagai saksi) yang dihapus lunak.
SELECT pg_temp.uji_boleh('A32 fixture: pemilik membuat HR hr8 dengan keanggotaan tercatat sehari sebelum permintaan', 'rs_migration',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
       VALUES ('00000000-0000-7000-8000-0000000a3208', 'corporate_admin', 'korporat', 'sub-a32-hr8', 'a32-hr8@contoh.invalid', 'active', now(), 'HR Lama');
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at)
       VALUES ('00000000-0000-7000-8000-0000000a3238', '00000000-0000-7000-8000-0000000a3208', '00000000-0000-7000-8000-0000000a3221', now() - interval '1 day');
     ALTER TABLE app.corporate_member DISABLE TRIGGER tg_corporate_member_identity_immutable;
     UPDATE app.corporate_member SET recorded_at = created_at WHERE id = '00000000-0000-7000-8000-0000000a3238';
     ALTER TABLE app.corporate_member ENABLE TRIGGER tg_corporate_member_identity_immutable$q$);
-- Kontrol positif: konfirmasi hr8 lolos trigger (galat sesudahnya adalah pembagian nol yang disengaja, lalu dibatalkan).
SELECT pg_temp.uji_tolak('A32 kontrol: konfirmasi dari keanggotaan lama aktif lolos trigger saksi (rs_api)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3285', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3208', '00000000-0000-7000-8000-0000000a3238', '00000000-0000-7000-8000-0000000a3221', 'confirm');
     SELECT 1 / 0$q$,
  '22012', 'division by zero');
SELECT pg_temp.uji_boleh('A32 rs_api menghapus lunak keanggotaan lama hr8', 'rs_api',
  $q$UPDATE app.corporate_member SET deleted_at = now(), deleted_by = '00000000-0000-7000-8000-0000000a3201', delete_reason = 'uji dicabut'
      WHERE id = '00000000-0000-7000-8000-0000000a3238'$q$, 1);
SELECT pg_temp.uji_tolak('A32 NEG konfirmasi dari keanggotaan lama yang dihapus lunak (rs_api, review 44b9a51 B2)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3285', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3208', '00000000-0000-7000-8000-0000000a3238', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', '^ck_car_peer_response_witness_tenure:');
SELECT pg_temp.uji_tolak('A32 NEG M-1(c) rs_api memulihkan hapus lunak keanggotaan (deleted_at -> NULL)', 'rs_api',
  $q$UPDATE app.corporate_member SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL
      WHERE id = '00000000-0000-7000-8000-0000000a3238'$q$,
  '42501', '^immutable_violation: corporate_member id=\S+ soft delete cannot be reversed');
-- Review DBA 73186d5 butir 1b: waktu permintaan lebih dari 5 menit di depan jam server ditolak (KEPUTUSAN-963).
SELECT pg_temp.uji_tolak('A32 NEG permintaan bertanggal 10 menit di depan jam server', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, created_at, created_by, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3254', now() + interval '10 minutes', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'staff_phone', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264')$q$,
  '23514', '^ck_car_request_created_at_not_future:');
-- Review DBA 44b9a51: batas positif 4 menit di depan jam server diterima (galat sesudahnya disengaja, lalu dibatalkan);
-- recorded_at tetap jam server.
SELECT pg_temp.uji_tolak('A32 permintaan bertanggal 4 menit di depan jam server diterima, recorded_at = now()', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request (id, created_at, created_by, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id, recorded_at)
       VALUES ('00000000-0000-7000-8000-0000000a3254', now() + interval '4 minutes', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', 'staff_phone', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3264', now() - interval '30 days');
     SELECT 1 / (SELECT count(*)::int - 1 FROM app.corporate_access_recovery_request
                  WHERE id = '00000000-0000-7000-8000-0000000a3254' AND recorded_at = now())$q$,
  '22012', 'division by zero');
SELECT pg_temp.uji_tolak('A32 NEG pemohon menjawab permintaannya sendiri', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3283', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', 'ck_car_peer_response_not_requester');
SELECT pg_temp.uji_tolak('A32 NEG pemohon tercatat salah (bukan akun HR permintaan)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3283', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3204',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3231', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23503', 'fk_car_peer_response_request_id_requester_account_id');
SELECT pg_temp.uji_tolak('A32 NEG HR perusahaan lain menjawab (keanggotaan tidak cocok dengan perusahaan permintaan)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3283', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3203', '00000000-0000-7000-8000-0000000a3233', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23503', 'fk_car_peer_response_member_account_client');
SELECT pg_temp.uji_tolak('A32 NEG HR perusahaan lain menjawab dengan perusahaan aslinya', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3283', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3203', '00000000-0000-7000-8000-0000000a3233', '00000000-0000-7000-8000-0000000a3222', 'confirm')$q$,
  '23503', 'fk_car_peer_response_request_id_corporate_client_id');
SELECT pg_temp.uji_tolak('A32 NEG rekan menjawab dua kali', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3283', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3232', '00000000-0000-7000-8000-0000000a3221', 'reject')$q$,
  '23505', 'uq_car_peer_response_request_id_hr_account_id');

-- Verifikasi Layanan Pelanggan.
SELECT pg_temp.uji_boleh('A32 cs2 memverifikasi r1 lewat J1 (konfirmasi rekan) dan r3 lewat J3 (telepon balik terstruktur)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3291', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261');
     INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3292', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'confirmed', true, true, decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3263'),
              ('00000000-0000-7000-8000-0000000a3293', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'failed', true, false, NULL, '00000000-0000-7000-8000-0000000a3263')$q$);
SELECT pg_temp.uji_tolak('A32 NEG pencatat permintaan memverifikasi sendiri (KEPUTUSAN-906)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3211',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261')$q$,
  '23514', 'ck_car_verification_not_intake');
SELECT pg_temp.uji_tolak('A32 NEG pencatat disamarkan: kunci pencatat diisi akun lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a3211',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261')$q$,
  '23503', 'fk_car_verification_request_id_request_created_by_key');
SELECT pg_temp.uji_tolak('A32 NEG kunci pencatat NULL untuk melewati FK (MATCH SIMPLE)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', NULL, '00000000-0000-7000-8000-0000000a3211',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261')$q$,
  '23502', 'request_created_by_key');
SELECT pg_temp.uji_tolak('A32 NEG permintaan publik: kunci pencatat selain UUID nol', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'confirmed', true, true, decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3262')$q$,
  '23503', 'fk_car_verification_request_id_request_created_by_key');
SELECT pg_temp.uji_tolak('A32 NEG pemohon memverifikasi permintaannya sendiri', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3204',
               'j3', 'confirmed', true, true, decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3262')$q$,
  '23514', 'ck_car_verification_not_requester');
SELECT pg_temp.uji_tolak('A32 NEG J1 menunjuk PENOLAKAN rekan sebagai konfirmasi', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3282', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261')$q$,
  '23503', 'fk_car_verification_peer_response');
SELECT pg_temp.uji_tolak('A32 NEG J1 berlabel penolakan', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3282', 'reject', false, false, '00000000-0000-7000-8000-0000000a3261')$q$,
  '23514', 'ck_car_verification_j1');
SELECT pg_temp.uji_tolak('A32 NEG J1 tanpa jawaban rekan', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'confirmed', false, false, '00000000-0000-7000-8000-0000000a3261')$q$,
  '23514', 'ck_car_verification_j1');
SELECT pg_temp.uji_tolak('A32 NEG J1 menunjuk konfirmasi di permintaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3263')$q$,
  '23503', 'fk_car_verification_peer_response');
SELECT pg_temp.uji_tolak('A32 NEG J3 berhasil tanpa nama penerima telepon (J2 terstruktur, KEPUTUSAN-918)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'confirmed', true, true, '00000000-0000-7000-8000-0000000a3263')$q$,
  '23514', 'ck_car_verification_j3_confirmed');
SELECT pg_temp.uji_tolak('A32 NEG J3 berhasil tanpa konfirmasi pemohon sendiri', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'confirmed', true, false, decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3263')$q$,
  '23514', 'ck_car_verification_j3_confirmed');
SELECT pg_temp.uji_tolak('A32 NEG verifikasi dengan DEK permintaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'confirmed', true, true, decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3261')$q$,
  '23503', 'fk_car_verification_data_key_id_request_id');
SELECT pg_temp.uji_tolak('A32 NEG J3 dengan jawaban rekan (bentuk J1)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3294', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', true, true, decode(repeat('01', 30), 'hex'),
               '00000000-0000-7000-8000-0000000a3261')$q$,
  '23514', 'ck_car_verification_j3');
-- r1: verifikasi J1 gagal (3296) dan verifikasi J1 berhasil kedua (3297) untuk uji ikatan bukti proyeksi.
SELECT pg_temp.uji_boleh('A32 cs2 mencatat verifikasi J1 gagal dan verifikasi J1 berhasil kedua untuk r1', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3296', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'failed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261'),
              ('00000000-0000-7000-8000-0000000a3297', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3212',
               'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3281', 'confirm', false, false, '00000000-0000-7000-8000-0000000a3261')$q$, 2);

-- Pembukaan bukti kewenangan dan persetujuan.
SELECT pg_temp.uji_boleh('A32 ver1 membuka bukti kewenangan perusahaan permintaan r3', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_proof_view (id, request_id, corporate_client_id, viewed_by, corporate_client_document_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a1', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a3242')$q$, 1);
SELECT pg_temp.uji_tolak('A32 NEG membuka dokumen perusahaan lain lewat permintaan ini', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_proof_view (id, request_id, corporate_client_id, viewed_by, corporate_client_document_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a2', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a3243')$q$,
  '23503', 'fk_car_proof_view_document_client');
SELECT pg_temp.uji_boleh('A32 ver1 menyetujui r1 (J1) dan r3 (J3 dengan pembukaan bukti miliknya)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b1', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3291',
               '00000000-0000-7000-8000-0000000a3212', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3213', false);
     INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b2', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3292',
               '00000000-0000-7000-8000-0000000a3212', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a1')$q$);

-- Negatif CHECK persetujuan memakai permintaan yang sudah disetujui: PostgreSQL memeriksa CHECK baris sebelum indeks
-- unik, sehingga galat yang muncul adalah CHECK yang diuji. Negatif FK (diperiksa di akhir pernyataan, sesudah indeks
-- unik) memakai permintaan r2 yang belum punya persetujuan.
SELECT pg_temp.uji_tolak('A32 NEG penyetuju = pemverifikasi (aturan dua orang, P32-8)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3291',
               '00000000-0000-7000-8000-0000000a3212', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3212', false)$q$,
  '23514', 'ck_car_approval_two_person');
SELECT pg_temp.uji_tolak('A32 NEG penyetuju = pencatat permintaan', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3291',
               '00000000-0000-7000-8000-0000000a3212', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3211', false)$q$,
  '23514', 'ck_car_approval_two_person');
SELECT pg_temp.uji_tolak('A32 NEG penyetuju = pemohon', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3291',
               '00000000-0000-7000-8000-0000000a3212', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3201', false)$q$,
  '23514', 'ck_car_approval_two_person');
SELECT pg_temp.uji_tolak('A32 NEG persetujuan atas verifikasi gagal', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3293',
               '00000000-0000-7000-8000-0000000a3212', 'j3', 'failed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a1')$q$,
  '23514', 'ck_car_approval_outcome');
SELECT pg_temp.uji_tolak('A32 NEG persetujuan kedua untuk permintaan yang sama', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3291',
               '00000000-0000-7000-8000-0000000a3212', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3214', false)$q$,
  '23505', 'uq_car_approval_request_id');
SELECT pg_temp.uji_tolak('A32 NEG J3 tanpa pembukaan bukti (KEPUTUSAN-912)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3292',
               '00000000-0000-7000-8000-0000000a3212', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3214', true)$q$,
  '23514', 'ck_car_approval_j3_proof_view');
SELECT pg_temp.uji_tolak('A32 NEG J3 tanpa kecocokan pendaftar berkas', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3253', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3292',
               '00000000-0000-7000-8000-0000000a3212', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', false,
               '00000000-0000-7000-8000-0000000a32a1')$q$,
  '23514', 'ck_car_approval_j3_registrant');
SELECT pg_temp.uji_tolak('A32 NEG J1 dengan pembukaan bukti (bentuk J3)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b3', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3201', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3291',
               '00000000-0000-7000-8000-0000000a3212', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3214', false,
               '00000000-0000-7000-8000-0000000a32a1')$q$,
  '23514', 'ck_car_approval_j3_proof_view');

-- Negatif FK persetujuan pada permintaan r2 (formulir publik, belum ada persetujuan): verifikasi dan pembukaan bukti
-- dibuat dulu (cs1 memverifikasi J3; ver1 membuka bukti).
SELECT pg_temp.uji_boleh('A32 cs1 memverifikasi permintaan publik r2 (J3) dan ver1 membuka buktinya', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, contact_name_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3295', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3211',
               'j3', 'confirmed', true, true, decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3262');
     INSERT INTO app.corporate_access_recovery_proof_view (id, request_id, corporate_client_id, viewed_by, corporate_client_document_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a3242')$q$);
SELECT pg_temp.uji_tolak('A32 NEG J3 dengan pembukaan bukti milik Verifikator lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b4', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3295',
               '00000000-0000-7000-8000-0000000a3211', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3214', true,
               '00000000-0000-7000-8000-0000000a32a3')$q$,
  '23503', 'fk_car_approval_proof_view_id_request_id_approved_by');
SELECT pg_temp.uji_tolak('A32 NEG J3 dengan pembukaan bukti permintaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b4', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3295',
               '00000000-0000-7000-8000-0000000a3211', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a1')$q$,
  '23503', 'fk_car_approval_proof_view_id_request_id_approved_by');
SELECT pg_temp.uji_tolak('A32 NEG persetujuan dengan pemverifikasi yang disamarkan', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b4', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3295',
               '00000000-0000-7000-8000-0000000a3212', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a3')$q$,
  '23503', 'fk_car_approval_verification');
SELECT pg_temp.uji_tolak('A32 NEG persetujuan dengan rute berbeda dari verifikasinya', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match)
       VALUES ('00000000-0000-7000-8000-0000000a32b4', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3295',
               '00000000-0000-7000-8000-0000000a3211', 'j1', 'confirmed', '00000000-0000-7000-8000-0000000a3213', false)$q$,
  '23503', 'fk_car_approval_verification');
SELECT pg_temp.uji_tolak('A32 NEG persetujuan publik dengan kunci pencatat bukan UUID nol', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b4', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a3295',
               '00000000-0000-7000-8000-0000000a3211', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a3')$q$,
  '23503', 'fk_car_approval_request_id_request_created_by_key');
-- Review DBA: persetujuan yang MENGAKU confirmed tetapi menunjuk verifikasi gagal ditolak FK (bukan hanya CHECK hasil).
SELECT pg_temp.uji_boleh('A32 cs1 mencatat verifikasi J3 gagal untuk r2', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_verification (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, outcome, office_phone_called, requester_confirmed_in_person, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a3298', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3211',
               'j3', 'failed', true, false, '00000000-0000-7000-8000-0000000a3262')$q$, 1);
SELECT pg_temp.uji_tolak('A32 NEG persetujuan berlabel confirmed atas verifikasi gagal', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b4', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3298',
               '00000000-0000-7000-8000-0000000a3211', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a3')$q$,
  '23503', 'fk_car_approval_verification');
-- Jam server (KEPUTUSAN-931): created_at persetujuan yang dimundurkan pemanggil diganti waktu transaksi.
SELECT pg_temp.uji_boleh('A32 ver1 menyetujui r2 dengan created_at mundur dari pemanggil', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_approval (id, created_at, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, verified_by, route, outcome, approved_by, registrant_match, proof_view_id)
       VALUES ('00000000-0000-7000-8000-0000000a32b5', '2020-01-01 00:00:00+00', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-0000-0000-000000000000', '00000000-0000-7000-8000-0000000a3295',
               '00000000-0000-7000-8000-0000000a3211', 'j3', 'confirmed', '00000000-0000-7000-8000-0000000a3213', true,
               '00000000-0000-7000-8000-0000000a32a3')$q$, 1);
SELECT pg_temp.uji_boleh('A32 created_at persetujuan = jam server transaksi, bukan nilai pemanggil', 'rs_api',
  $q$SELECT 1 FROM app.corporate_access_recovery_approval
      WHERE id = '00000000-0000-7000-8000-0000000a32b5' AND created_at = now()$q$, 1);

-- Proyeksi terikat bukti (KEPUTUSAN-931, review DBA S1) pada r1: verifikasi J1 berhasil 3291 dan 3297, gagal 3296,
-- persetujuan 32b1 (atas 3291). Negatif dijalankan di sub-transaksi uji_tolak (versi 2 tidak tersimpan).
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Terverifikasi menunjuk verifikasi gagal', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'verified', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 2,
            verification_id = '00000000-0000-7000-8000-0000000a3296', verification_outcome = 'confirmed'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23503', 'fk_car_state_verification_id_request_id_verification_outcome');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi dengan hasil verifikasi selain confirmed', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'verified', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 2,
            verification_id = '00000000-0000-7000-8000-0000000a3296', verification_outcome = 'failed'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23514', 'ck_car_state_verification_outcome');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Terverifikasi menunjuk verifikasi permintaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'verified', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 2,
            verification_id = '00000000-0000-7000-8000-0000000a3292', verification_outcome = 'confirmed'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23503', 'fk_car_state_verification_id_request_id_verification_outcome');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Disetujui tanpa persetujuan', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'approved', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'approved', version = 2,
            verification_id = '00000000-0000-7000-8000-0000000a3291', verification_outcome = 'confirmed'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23514', 'ck_car_state_evidence');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Disetujui dengan persetujuan tanpa verifikasi (MATCH SIMPLE)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'approved', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'approved', version = 2, approval_id = '00000000-0000-7000-8000-0000000a32b1'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23514', 'ck_car_state_approval_verification');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Disetujui menunjuk persetujuan permintaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'approved', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'approved', version = 2,
            verification_id = '00000000-0000-7000-8000-0000000a3291', verification_outcome = 'confirmed',
            approval_id = '00000000-0000-7000-8000-0000000a32b2'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23503', 'fk_car_state_approval_id_request_id_verification_id');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Disetujui dengan verifikasi lain dari yang disetujui', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3273', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'approved', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32c3');
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'approved', version = 2,
            verification_id = '00000000-0000-7000-8000-0000000a3297', verification_outcome = 'confirmed',
            approval_id = '00000000-0000-7000-8000-0000000a32b1'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$,
  '23503', 'fk_car_state_approval_id_request_id_verification_id');
SELECT pg_temp.uji_boleh('A32 rantai sah r1: ambil, terverifikasi (3291), disetujui (32b1), dibatalkan rekan; bukti tetap di proyeksi', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a3275', '00000000-0000-7000-8000-0000000a3251', 2, 'new', 'awaiting_verification', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c5'),
              ('00000000-0000-7000-8000-0000000a3276', '00000000-0000-7000-8000-0000000a3251', 3, 'awaiting_verification', 'verified', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3212', '00000000-0000-7000-8000-0000000a32c6'),
              ('00000000-0000-7000-8000-0000000a3277', '00000000-0000-7000-8000-0000000a3251', 4, 'verified', 'approved', 'rs_admin',
               '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32c7'),
              ('00000000-0000-7000-8000-0000000a3278', '00000000-0000-7000-8000-0000000a3251', 5, 'approved', 'cancelled', 'corporate_admin',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a32c8');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3,
            verification_id = '00000000-0000-7000-8000-0000000a3291', verification_outcome = 'confirmed'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b1'
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251';
     UPDATE app.corporate_access_recovery_request_state SET status = 'cancelled', version = 5
      WHERE request_id = '00000000-0000-7000-8000-0000000a3251'$q$);

-- Token batal (O) dan imutabilitas.
SELECT pg_temp.uji_boleh('A32 token batal: simpan hash, tandai terpakai, hapus', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_cancel_token (id, created_at, request_id, token_hash, expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a32d1', now(), '00000000-0000-7000-8000-0000000a3251', decode(repeat('c1', 32), 'hex'), now() + interval '7 days');
     UPDATE app.corporate_access_recovery_cancel_token SET used_at = now()
      WHERE token_hash = decode(repeat('c1', 32), 'hex') AND used_at IS NULL;
     DELETE FROM app.corporate_access_recovery_cancel_token WHERE id = '00000000-0000-7000-8000-0000000a32d1'$q$);
SELECT pg_temp.uji_tolak('A32 NEG token batal bukan hash 32 byte', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_cancel_token (id, request_id, token_hash, expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a32d2', '00000000-0000-7000-8000-0000000a3251', decode(repeat('c2', 31), 'hex'), now() + interval '7 days')$q$,
  '23514', 'ck_car_cancel_token_token_hash');
SELECT pg_temp.uji_boleh('A32 token batal kedua: simpan, pakai sekali', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_cancel_token (id, created_at, request_id, token_hash, expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a32d3', now(), '00000000-0000-7000-8000-0000000a3252', decode(repeat('c3', 32), 'hex'), now() + interval '7 days');
     UPDATE app.corporate_access_recovery_cancel_token SET used_at = now()
      WHERE token_hash = decode(repeat('c3', 32), 'hex') AND used_at IS NULL AND expires_at > now()$q$, 1);
SELECT pg_temp.uji_boleh('A32 token batal yang sudah dipakai tidak dapat dipakai lagi (0 baris)', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_cancel_token SET used_at = now()
      WHERE token_hash = decode(repeat('c3', 32), 'hex') AND used_at IS NULL AND expires_at > now()$q$, 0);
SELECT pg_temp.uji_tolak('A32 NEG token batal berakhir sebelum dibuat', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_cancel_token (id, created_at, request_id, token_hash, expires_at)
       VALUES ('00000000-0000-7000-8000-0000000a32d4', now(), '00000000-0000-7000-8000-0000000a3252', decode(repeat('c4', 32), 'hex'), now())$q$,
  '23514', 'ck_car_cancel_token_expires_at');
SELECT pg_temp.uji_tolak('A32 NEG token batal dipakai sebelum dibuat', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_cancel_token SET used_at = created_at - interval '1 second'
      WHERE id = '00000000-0000-7000-8000-0000000a32d3'$q$,
  '23514', 'ck_car_cancel_token_used_at');
SELECT pg_temp.uji_tolak('A32 NEG rs_api mengubah hash atau masa berlaku token (UPDATE hanya used_at, KEPUTUSAN-932)', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_cancel_token SET expires_at = now() + interval '30 days'
      WHERE id = '00000000-0000-7000-8000-0000000a32d3'$q$,
  '42501', 'permission denied for table corporate_access_recovery_cancel_token');
SELECT pg_temp.uji_tolak('A32 NEG rs_api UPDATE permintaan (Transaksi, ADR-004)', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_request SET reason_code = 'other'$q$, '42501', 'permission denied for table corporate_access_recovery_request');
SELECT pg_temp.uji_tolak('A32 NEG rs_api DELETE persetujuan', 'rs_api',
  $q$DELETE FROM app.corporate_access_recovery_approval$q$, '42501', 'permission denied for table corporate_access_recovery_approval');
SELECT pg_temp.uji_tolak('A32 NEG rs_api DELETE proyeksi (tanpa DELETE, ADR-008)', 'rs_api',
  $q$DELETE FROM app.corporate_access_recovery_request_state$q$, '42501', 'permission denied for table corporate_access_recovery_request_state');
SELECT pg_temp.uji_tolak('A32 NEG pemilik UPDATE persetujuan ditolak trigger', 'rs_migration',
  $q$UPDATE app.corporate_access_recovery_approval SET registrant_match = true$q$, '42501',
  '^immutable_violation: UPDATE on app\.corporate_access_recovery_approval rejected$');
SELECT pg_temp.uji_tolak('A32 NEG pemilik DELETE verifikasi ditolak trigger', 'rs_migration',
  $q$DELETE FROM app.corporate_access_recovery_verification$q$, '42501',
  '^immutable_violation: DELETE on app\.corporate_access_recovery_verification rejected$');
SELECT pg_temp.uji_tolak('A32 NEG pemilik UPDATE jawaban rekan ditolak trigger', 'rs_migration',
  $q$UPDATE app.corporate_access_recovery_peer_response SET response = 'confirm'$q$, '42501',
  '^immutable_violation: UPDATE on app\.corporate_access_recovery_peer_response rejected$');
-- A32-T13b (KEPUTUSAN-942, review DBA putaran 2 butir 2-3): lantai masa tunggu eksekusi dan CHECK bukti.
-- r2 (3252): verifikasi J3 3295 confirmed, persetujuan 32b5 dibuat jam server transaksi ini (kurang dari 24 jam).
SELECT pg_temp.uji_tolak('A32 NEG eksekusi sebelum 24 jam sejak persetujuan (trigger lantai masa tunggu)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2'),
              ('00000000-0000-7000-8000-0000000a32e3', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f3');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e4', '00000000-0000-7000-8000-0000000a3252', 5, 'approved', 'executed', 'system', '00000000-0000-7000-8000-0000000a32f4');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b5' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'executed', version = 5 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$,
  '23514', '^ck_car_state_execute_waiting:');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi dibuat langsung berstatus executed (trigger juga BEFORE INSERT)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e5', '00000000-0000-7000-8000-0000000a3253', 1, NULL, 'new', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f5');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e6', '00000000-0000-7000-8000-0000000a3253', 2, 'new', 'executed', 'system', '00000000-0000-7000-8000-0000000a32f6');
     INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id)
       VALUES ('00000000-0000-7000-8000-0000000a3253', 'executed', 2, '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3221')$q$,
  '23514', '^ck_car_state_execute_waiting:');
-- CHECK bukti diuji dengan trigger lantai dimatikan di sub-transaksi (pemilik), supaya CHECK yang diuji, bukan trigger.
SELECT pg_temp.uji_tolak('A32 NEG proyeksi Dieksekusi tanpa persetujuan (CHECK bukti)', 'rs_migration',
  $q$ALTER TABLE app.corporate_access_recovery_request_state DISABLE TRIGGER tg_car_state_execute_waiting;
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e4', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'executed', 'system', '00000000-0000-7000-8000-0000000a32f4');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'executed', version = 4 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$,
  '23514', 'ck_car_state_evidence');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi rejected dengan approval_id (CHECK bukti)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2'),
              ('00000000-0000-7000-8000-0000000a32e3', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f3');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e5', '00000000-0000-7000-8000-0000000a3252', 5, 'approved', 'rejected', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f5');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b5' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'rejected', version = 5 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$,
  '23514', 'ck_car_state_evidence');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi expired dengan approval_id (CHECK bukti)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2'),
              ('00000000-0000-7000-8000-0000000a32e3', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f3');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e5', '00000000-0000-7000-8000-0000000a3252', 5, 'approved', 'expired', 'system', '00000000-0000-7000-8000-0000000a32f5');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b5' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'expired', version = 5 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$,
  '23514', 'ck_car_state_evidence');
SELECT pg_temp.uji_tolak('A32 NEG proyeksi closed_abuse dengan approval_id (CHECK bukti)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2'),
              ('00000000-0000-7000-8000-0000000a32e3', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f3');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e5', '00000000-0000-7000-8000-0000000a3252', 5, 'approved', 'closed_abuse', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f5');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b5' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'closed_abuse', version = 5 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$,
  '23514', 'ck_car_state_evidence');
-- Review DBA 16e605c butir 1 (NEGATIF batas): persetujuan berumur 23 jam 59 menit tetap ditolak lantai masa tunggu.
SELECT pg_temp.uji_boleh('A32 fixture: pemilik memundurkan created_at persetujuan 32b5 menjadi 23 jam 59 menit lalu', 'rs_migration',
  $q$ALTER TABLE app.corporate_access_recovery_approval DISABLE TRIGGER tg_car_approval_reject_ud;
     UPDATE app.corporate_access_recovery_approval SET created_at = now() - interval '23 hours 59 minutes' WHERE id = '00000000-0000-7000-8000-0000000a32b5';
     ALTER TABLE app.corporate_access_recovery_approval ENABLE TRIGGER tg_car_approval_reject_ud$q$);
SELECT pg_temp.uji_tolak('A32 NEG eksekusi 23 jam 59 menit sesudah persetujuan (lantai 24 jam)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2'),
              ('00000000-0000-7000-8000-0000000a32e3', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f3');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e4', '00000000-0000-7000-8000-0000000a3252', 5, 'approved', 'executed', 'system', '00000000-0000-7000-8000-0000000a32f4');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b5' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'executed', version = 5 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$,
  '23514', '^ck_car_state_execute_waiting:');
-- Positif: persetujuan berumur lebih dari 24 jam (dimundurkan pemilik dengan trigger penolak dimatikan sesaat;
-- hanya fixture, aplikasi tidak dapat melakukannya) boleh dieksekusi.
SELECT pg_temp.uji_boleh('A32 fixture: pemilik memundurkan created_at persetujuan 32b5 menjadi 25 jam lalu', 'rs_migration',
  $q$ALTER TABLE app.corporate_access_recovery_approval DISABLE TRIGGER tg_car_approval_reject_ud;
     UPDATE app.corporate_access_recovery_approval SET created_at = now() - interval '25 hours' WHERE id = '00000000-0000-7000-8000-0000000a32b5';
     ALTER TABLE app.corporate_access_recovery_approval ENABLE TRIGGER tg_car_approval_reject_ud$q$);
SELECT pg_temp.uji_boleh('A32 eksekusi setelah 24 jam sejak persetujuan diterima trigger lantai', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e1', '00000000-0000-7000-8000-0000000a3252', 2, 'new', 'awaiting_verification', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f1'),
              ('00000000-0000-7000-8000-0000000a32e2', '00000000-0000-7000-8000-0000000a3252', 3, 'awaiting_verification', 'verified', 'rs_admin', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a32f2'),
              ('00000000-0000-7000-8000-0000000a32e3', '00000000-0000-7000-8000-0000000a3252', 4, 'verified', 'approved', 'rs_admin', '00000000-0000-7000-8000-0000000a3213', '00000000-0000-7000-8000-0000000a32f3');
     INSERT INTO app.corporate_access_recovery_request_status_event (id, request_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32e4', '00000000-0000-7000-8000-0000000a3252', 5, 'approved', 'executed', 'system', '00000000-0000-7000-8000-0000000a32f4');
     UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state
        SET status = 'verified', version = 3, verification_id = '00000000-0000-7000-8000-0000000a3295', verification_outcome = 'confirmed' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, approval_id = '00000000-0000-7000-8000-0000000a32b5' WHERE request_id = '00000000-0000-7000-8000-0000000a3252';
     UPDATE app.corporate_access_recovery_request_state SET status = 'executed', version = 5 WHERE request_id = '00000000-0000-7000-8000-0000000a3252'$q$);

-- A32-T13b: niat reset faktor WhatsApp (perluasan CHECK idp_provisioning_intent, KEPUTUSAN-908).
SELECT pg_temp.uji_boleh('A32 rs_api mencatat niat reset_wa_factor hr_access_recovery realm korporat tanpa niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a1', '00000000-0000-7000-8000-0000000a3201', 'korporat', 'reset_wa_factor', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32f6')$q$, 1);
SELECT pg_temp.uji_tolak('A32 NEG niat reset_wa_factor di realm pasien', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a2', '00000000-0000-7000-8000-0000000a3201', 'pasien', 'reset_wa_factor', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32f6')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('A32 NEG niat reset_wa_factor dengan tujuan lain', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a2', '00000000-0000-7000-8000-0000000a3201', 'korporat', 'reset_wa_factor', 'session_revocation', '00000000-0000-7000-8000-0000000a32f6')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('A32 NEG tujuan hr_access_recovery untuk operasi lain', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a2', '00000000-0000-7000-8000-0000000a3201', 'korporat', 'logout_user', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32f6')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('A32 NEG niat reset_wa_factor dengan niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a2', '00000000-0000-7000-8000-0000000a3201', 'korporat', 'reset_wa_factor', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a1', '00000000-0000-7000-8000-0000000a32f6')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');
-- A32-T14 B2 (KEPUTUSAN-985): tautan eksekusi permintaan <-> niat reset faktor. Permintaan a3252 (HR a3204) sudah
-- executed dengan persetujuan 32b5; niat a32a1 milik HR a3201, persetujuan 32b1 milik permintaan a3251.
SELECT pg_temp.uji_nol('A32-T14 trigger jam server tautan eksekusi: BEFORE INSERT FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_car_execution_server_time (KEPUTUSAN-1024)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.corporate_access_recovery_execution'::regclass AND g.tgname = 'tg_car_execution_server_time'
       AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_car_execution_server_time()'))));
SELECT pg_temp.uji_nol('A32-T14 kolom tautan eksekusi persis: id, created_at now(), request_id, hr_account_id, intent_id, approval_id (uuid NOT NULL)',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT format('%s %s %s default=%s', att.attname, format_type(att.atttypid, att.atttypmod),
                              CASE WHEN att.attnotnull THEN 'NOT NULL' ELSE 'NULL' END,
                              coalesce(pg_get_expr(d.adbin, d.adrelid), '-')) AS k
                  FROM pg_attribute att
                  LEFT JOIN pg_attrdef d ON d.adrelid = att.attrelid AND d.adnum = att.attnum
                 WHERE att.attrelid = 'app.corporate_access_recovery_execution'::regclass AND att.attnum > 0
                   AND NOT att.attisdropped) a
          FULL JOIN (VALUES ('id uuid NOT NULL default=-'),
                            ('created_at timestamp with time zone NOT NULL default=now()'),
                            ('request_id uuid NOT NULL default=-'),
                            ('hr_account_id uuid NOT NULL default=-'),
                            ('intent_id uuid NOT NULL default=-'),
                            ('approval_id uuid NOT NULL default=-')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_nol('A32-T14 index tautan eksekusi persis: pk, uq request_id, uq intent_id',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_access_recovery_execution', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_access_recovery_execution ON app.corporate_access_recovery_execution USING btree (id)',
    'CREATE UNIQUE INDEX uq_car_execution_request_id ON app.corporate_access_recovery_execution USING btree (request_id)',
    'CREATE UNIQUE INDEX uq_car_execution_intent_id ON app.corporate_access_recovery_execution USING btree (intent_id)'])));
SELECT pg_temp.uji_nol('A32-T14 FK komposit tautan eksekusi: (request_id, hr_account_id) ke permintaan, (intent_id, hr_account_id) ke niat, (approval_id, request_id) ke persetujuan',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT conname || ' ' || pg_get_constraintdef(oid) AS k FROM pg_constraint
                 WHERE conrelid = 'app.corporate_access_recovery_execution'::regclass AND contype = 'f') a
          FULL JOIN (VALUES ('fk_car_execution_request_id_hr_account_id FOREIGN KEY (request_id, hr_account_id) REFERENCES app.corporate_access_recovery_request(id, hr_account_id)'),
                            ('fk_car_execution_intent_id_hr_account_id FOREIGN KEY (intent_id, hr_account_id) REFERENCES app.idp_provisioning_intent(id, account_id)'),
                            ('fk_car_execution_approval_id_request_id FOREIGN KEY (approval_id, request_id) REFERENCES app.corporate_access_recovery_approval(id, request_id)')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_boleh('A32-T14 fixture: niat reset_wa_factor a32a3 untuk HR a3204', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'reset_wa_factor', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32f7')$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG H3: tautan ke niat milik akun lain (23503)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id)
       VALUES ('00000000-0000-7000-8000-0000000a3301', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3204',
               '00000000-0000-7000-8000-0000000a32a1', '00000000-0000-7000-8000-0000000a32b5')$q$,
  '23503', 'fk_car_execution_intent_id_hr_account_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG tautan dengan akun HR yang bukan pemilik permintaan (23503)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id)
       VALUES ('00000000-0000-7000-8000-0000000a3301', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3201',
               '00000000-0000-7000-8000-0000000a32a1', '00000000-0000-7000-8000-0000000a32b5')$q$,
  '23503', 'fk_car_execution_request_id_hr_account_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG tautan dengan persetujuan permintaan lain (23503)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id)
       VALUES ('00000000-0000-7000-8000-0000000a3301', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3204',
               '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32b1')$q$,
  '23503', 'fk_car_execution_approval_id_request_id');
SELECT pg_temp.uji_boleh('A32-T14 rs_worker mencatat tautan eksekusi a3252 -> a32a3 (created_at pemanggil 2020 diabaikan)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_execution (id, created_at, request_id, hr_account_id, intent_id, approval_id)
       VALUES ('00000000-0000-7000-8000-0000000a3301', '2020-01-01 00:00:00+00', '00000000-0000-7000-8000-0000000a3252',
               '00000000-0000-7000-8000-0000000a3204', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32b5')$q$, 1);
SELECT pg_temp.uji_nol('A32-T14 created_at tautan eksekusi = jam server',
  ARRAY(SELECT 'created_at bukan now()' FROM app.corporate_access_recovery_execution
         WHERE id = '00000000-0000-7000-8000-0000000a3301' AND created_at <> now()));
SELECT pg_temp.uji_boleh('A32-T14 fixture: niat reset_wa_factor kedua a32a4 untuk HR a3204', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a4', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'reset_wa_factor', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32f7')$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG dua niat untuk satu permintaan (23505)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id)
       VALUES ('00000000-0000-7000-8000-0000000a3302', '00000000-0000-7000-8000-0000000a3252', '00000000-0000-7000-8000-0000000a3204',
               '00000000-0000-7000-8000-0000000a32a4', '00000000-0000-7000-8000-0000000a32b5')$q$,
  '23505', 'uq_car_execution_request_id');
-- Review DBA S4: niat yang sudah terikat tidak dapat diikat ke permintaan lain. Permintaan a3251 belum bertaut;
-- indeks unik diperiksa sebelum FK (FK di akhir pernyataan), jadi galat yang muncul adalah UQ yang diuji.
SELECT pg_temp.uji_tolak('A32-T14 NEG satu niat untuk dua permintaan (23505, review DBA S4)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id)
       VALUES ('00000000-0000-7000-8000-0000000a3303', '00000000-0000-7000-8000-0000000a3251', '00000000-0000-7000-8000-0000000a3204',
               '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32b1')$q$,
  '23505', 'uq_car_execution_intent_id');
SELECT pg_temp.uji_nol('A32-T14 UNIQUE pendukung FK persetujuan ada: uq_car_approval_id_request_id UNIQUE (id, request_id) (review DBA S4)',
  ARRAY(SELECT 'uq_car_approval_id_request_id tidak ada atau berbeda' WHERE NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conrelid = 'app.corporate_access_recovery_approval'::regclass AND conname = 'uq_car_approval_id_request_id'
       AND contype = 'u' AND pg_get_constraintdef(oid) = 'UNIQUE (id, request_id)')));
SELECT pg_temp.uji_tolak('A32-T14 NEG rs_api UPDATE tautan eksekusi (T, ADR-004)', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_execution SET intent_id = '00000000-0000-7000-8000-0000000a32a4'$q$,
  '42501', 'permission denied for table corporate_access_recovery_execution');
SELECT pg_temp.uji_tolak('A32-T14 NEG rs_worker DELETE tautan eksekusi', 'rs_worker',
  $q$DELETE FROM app.corporate_access_recovery_execution$q$, '42501', 'permission denied for table corporate_access_recovery_execution');
SELECT pg_temp.uji_tolak('A32-T14 NEG rs_api TRUNCATE tautan eksekusi', 'rs_api',
  $q$TRUNCATE app.corporate_access_recovery_execution$q$, '42501', 'permission denied for table corporate_access_recovery_execution');
SELECT pg_temp.uji_tolak('A32-T14 NEG pemilik UPDATE tautan eksekusi (trigger penolak)', 'rs_migration',
  $q$UPDATE app.corporate_access_recovery_execution SET created_at = now() - interval '1 hour'$q$, '42501', '^immutable_violation: UPDATE');
SELECT pg_temp.uji_tolak('A32-T14 NEG pemilik DELETE tautan eksekusi (trigger penolak)', 'rs_migration',
  $q$DELETE FROM app.corporate_access_recovery_execution$q$, '42501', '^immutable_violation: DELETE');
SELECT pg_temp.uji_tolak('A32-T14 NEG pekerja privasi membaca tautan eksekusi', 'rs_privacy_worker_login',
  $q$SELECT id FROM app.corporate_access_recovery_execution$q$, '42501', 'permission denied for table corporate_access_recovery_execution');
-- A32-T14 B2 (KEPUTUSAN-990): niat send_wa_reenroll wajib berasal dari niat akun yang sama.
SELECT pg_temp.uji_boleh('A32-T14 rs_worker mencatat niat send_wa_reenroll dengan niat asal a32a3 (akun sama)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a5', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32f7')$q$, 1);
-- A32-T14 perbaikan review B0-B2 (review keamanan K-5, KEPUTUSAN-1033): satu niat send_wa_reenroll per niat asal.
SELECT pg_temp.uji_tolak('A32-T14 NEG niat send_wa_reenroll kedua untuk niat asal yang sama (23505)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a6', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32f7')$q$,
  '23505', 'uqp_idp_intent_origin_intent_id_send_wa_reenroll');
SELECT pg_temp.uji_tolak('A32-T14 NEG niat send_wa_reenroll kedua untuk niat asal yang sama (pemilik; indeks, bukan hak)', 'rs_migration',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a6', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32f7')$q$,
  '23505', 'uqp_idp_intent_origin_intent_id_send_wa_reenroll');
SELECT pg_temp.uji_boleh('A32-T14 niat asal yang sama tetap boleh untuk operasi lain (indeks parsial: delete_orphan dari a32a3)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a7', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'delete_orphan', 'provisioning_compensation', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32f7')$q$, 1);
SELECT pg_temp.uji_boleh('A32-T14 niat send_wa_reenroll untuk niat asal lain (a32a4) tetap boleh', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a8', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a4', '00000000-0000-7000-8000-0000000a32f7')$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG send_wa_reenroll tanpa niat asal (23514)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a6', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32f7')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');
SELECT pg_temp.uji_tolak('A32-T14 NEG send_wa_reenroll dengan niat asal milik akun lain (23503)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a6', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a1', '00000000-0000-7000-8000-0000000a32f7')$q$,
  '23503', 'fk_idp_intent_origin_intent_id_account_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG send_wa_reenroll dengan tujuan lain', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a6', '00000000-0000-7000-8000-0000000a3204', 'korporat', 'send_wa_reenroll', 'session_revocation', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32f7')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('A32-T14 NEG send_wa_reenroll di realm pasien', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a32a6', '00000000-0000-7000-8000-0000000a3204', 'pasien', 'send_wa_reenroll', 'hr_access_recovery', '00000000-0000-7000-8000-0000000a32a3', '00000000-0000-7000-8000-0000000a32f7')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_boleh('A32 pekerja privasi membaca ID, akun HR, DEK permintaan', 'rs_privacy_worker_login',
  $q$SELECT id, created_at, hr_account_id, data_key_id FROM app.corporate_access_recovery_request$q$, 3);
SELECT pg_temp.uji_tolak('A32 NEG pekerja privasi membaca nama pemohon terenkripsi', 'rs_privacy_worker_login',
  $q$SELECT requester_name_enc FROM app.corporate_access_recovery_request$q$, '42501', 'permission denied for table corporate_access_recovery_request');
SELECT pg_temp.uji_tolak('A32 NEG pekerja privasi membaca verifikasi', 'rs_privacy_worker_login',
  $q$SELECT id FROM app.corporate_access_recovery_verification$q$, '42501', 'permission denied for table corporate_access_recovery_verification');
SELECT pg_temp.uji_tolak('A32 NEG relay audit membaca permintaan', 'rs_audit_relay_login',
  $q$SELECT id FROM app.corporate_access_recovery_request$q$, '42501', 'permission denied for table corporate_access_recovery_request');
-- A32-T13b bagian 3e (KEPUTUSAN-968): status flag pemulihan, satu baris, enabled_at dari jam server.
SELECT pg_temp.uji_nol('A32 trigger jam server flag: BEFORE INSERT OR UPDATE FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_car_flag_state_server_time',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.corporate_access_recovery_flag_state'::regclass AND g.tgname = 'tg_car_flag_state_server_time'
       AND g.tgenabled = 'O' AND g.tgtype = 23 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_car_flag_state_server_time()'))));
-- Review DBA 07774a0 butir 4b: struktur pasti tabel flag (kolom, tipe, NULL, default, constraint, komentar kelas, hak).
SELECT pg_temp.uji_nol('A32 kolom flag persis: id uuid, created_at timestamptz now(), singleton boolean true, enabled boolean, enabled_at timestamptz NULL, updated_at timestamptz now()',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT format('%s %s %s default=%s', att.attname, format_type(att.atttypid, att.atttypmod),
                              CASE WHEN att.attnotnull THEN 'NOT NULL' ELSE 'NULL' END,
                              coalesce(pg_get_expr(d.adbin, d.adrelid), '-')) AS k
                  FROM pg_attribute att
                  LEFT JOIN pg_attrdef d ON d.adrelid = att.attrelid AND d.adnum = att.attnum
                 WHERE att.attrelid = 'app.corporate_access_recovery_flag_state'::regclass AND att.attnum > 0
                   AND NOT att.attisdropped) a
          FULL JOIN (VALUES ('id uuid NOT NULL default=-'),
                            ('created_at timestamp with time zone NOT NULL default=now()'),
                            ('singleton boolean NOT NULL default=true'),
                            ('enabled boolean NOT NULL default=-'),
                            ('enabled_at timestamp with time zone NULL default=-'),
                            ('updated_at timestamp with time zone NOT NULL default=now()')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_nol('A32 constraint flag persis (selain NOT NULL PG18 yang diperiksa per kolom): pk, uq_car_flag_state_singleton, ck_car_flag_state_singleton, ck_car_flag_state_enabled_at',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT format('%s: %s', conname, pg_get_constraintdef(oid)) AS k FROM pg_constraint
                 WHERE conrelid = 'app.corporate_access_recovery_flag_state'::regclass AND contype <> 'n') a
          FULL JOIN (VALUES ('pk_corporate_access_recovery_flag_state: PRIMARY KEY (id)'),
                            ('uq_car_flag_state_singleton: UNIQUE (singleton)'),
                            ('ck_car_flag_state_singleton: CHECK (singleton)'),
                            ('ck_car_flag_state_enabled_at: CHECK ((enabled = (enabled_at IS NOT NULL)))')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_nol('A32 komentar kelas flag dan hak tabel persis: class:O module:korporat alias:car_flag_state; rs_app S,I,U,D tanpa hak per kolom; tanpa PUBLIC',
  ARRAY(SELECT 'komentar: ' || coalesce(obj_description('app.corporate_access_recovery_flag_state'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.corporate_access_recovery_flag_state'::regclass, 'pg_class')
               IS DISTINCT FROM 'class:O module:korporat alias:car_flag_state'
        UNION ALL
        SELECT 'hak: ' || coalesce(k, '<kosong>') FROM (
          SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                            ',' ORDER BY CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type) AS k
            FROM pg_class c, aclexplode(c.relacl) x
           WHERE c.oid = 'app.corporate_access_recovery_flag_state'::regclass AND x.grantee <> c.relowner) g
         WHERE k IS DISTINCT FROM 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'
        UNION ALL
        SELECT 'hak per kolom: ' || att.attname FROM pg_attribute att
         WHERE att.attrelid = 'app.corporate_access_recovery_flag_state'::regclass AND att.attacl IS NOT NULL));
DELETE FROM app.corporate_access_recovery_flag_state;
SELECT pg_temp.uji_boleh('A32 rs_api menyalakan flag; enabled_at pemanggil (mundur 9 hari) diabaikan', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_flag_state (id, enabled, enabled_at)
       VALUES ('00000000-0000-7000-8000-0000000a32c1', true, now() - interval '9 days') RETURNING id$q$, 1);
SELECT pg_temp.uji_nol('A32 enabled_at flag = jam server saat dinyalakan',
  ARRAY(SELECT 'enabled_at bukan now()' FROM app.corporate_access_recovery_flag_state
         WHERE enabled_at IS DISTINCT FROM now() OR created_at <> now() OR updated_at <> now()));
SELECT pg_temp.uji_boleh('A32 rs_api memundurkan enabled_at selagi hidup: baris diperbarui tetapi nilai dipertahankan', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_flag_state SET enabled_at = now() - interval '9 days', created_at = now() - interval '9 days' WHERE singleton RETURNING id$q$, 1);
SELECT pg_temp.uji_nol('A32 enabled_at dan created_at flag tetap sesudah upaya memundurkan',
  ARRAY(SELECT 'nilai berubah' FROM app.corporate_access_recovery_flag_state
         WHERE enabled_at IS DISTINCT FROM now() OR created_at <> now()));
SELECT pg_temp.uji_tolak('A32 NEG baris flag kedua', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_flag_state (id, enabled) VALUES ('00000000-0000-7000-8000-0000000a32c2', true)$q$,
  '23505', 'uq_car_flag_state_singleton');
SELECT pg_temp.uji_tolak('A32 NEG baris flag bukan singleton', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_flag_state (id, singleton, enabled) VALUES ('00000000-0000-7000-8000-0000000a32c2', false, true)$q$,
  '23514', 'ck_car_flag_state_singleton');
SELECT pg_temp.uji_boleh('A32 rs_api mematikan flag', 'rs_api',
  $q$UPDATE app.corporate_access_recovery_flag_state SET enabled = false, enabled_at = now() WHERE singleton RETURNING id$q$, 1);
SELECT pg_temp.uji_nol('A32 flag mati: enabled_at NULL meski pemanggil mengisinya',
  ARRAY(SELECT 'enabled_at tidak NULL' FROM app.corporate_access_recovery_flag_state WHERE enabled OR enabled_at IS NOT NULL));
SELECT pg_temp.uji_tolak('A32 NEG pekerja privasi membaca flag', 'rs_privacy_worker_login',
  $q$SELECT id FROM app.corporate_access_recovery_flag_state$q$, '42501', 'permission denied for table corporate_access_recovery_flag_state');
-- A32-T14 B8a (rancangan §2.3, §4.3; KEPUTUSAN-994, -1025): pengiriman pemberitahuan per penerima. Permintaan a3251
-- (HR a3201) dan a3252 (HR a3204) dari fixture di atas.
SELECT pg_temp.uji_nol('A32-T14 kolom pengiriman pemberitahuan persis: id, created_at now(), request_id, kind, recipient_account_id, sent_at NULL',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT format('%s %s %s default=%s', att.attname, format_type(att.atttypid, att.atttypmod),
                              CASE WHEN att.attnotnull THEN 'NOT NULL' ELSE 'NULL' END,
                              coalesce(pg_get_expr(d.adbin, d.adrelid), '-')) AS k
                  FROM pg_attribute att
                  LEFT JOIN pg_attrdef d ON d.adrelid = att.attrelid AND d.adnum = att.attnum
                 WHERE att.attrelid = 'app.corporate_access_recovery_notice_delivery'::regclass AND att.attnum > 0
                   AND NOT att.attisdropped) a
          FULL JOIN (VALUES ('id uuid NOT NULL default=-'),
                            ('created_at timestamp with time zone NOT NULL default=now()'),
                            ('request_id uuid NOT NULL default=-'),
                            ('kind text NOT NULL default=-'),
                            ('recipient_account_id uuid NOT NULL default=-'),
                            ('sent_at timestamp with time zone NULL default=-')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_nol('A32-T14 index pengiriman pemberitahuan persis: pk, uq (request_id, kind, recipient_account_id), ix recipient_account_id',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_access_recovery_notice_delivery', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_access_recovery_notice_delivery ON app.corporate_access_recovery_notice_delivery USING btree (id)',
    'CREATE UNIQUE INDEX uq_car_notice_delivery_request_id_kind_recipient_account_id ON app.corporate_access_recovery_notice_delivery USING btree (request_id, kind, recipient_account_id)',
    'CREATE INDEX ix_car_notice_delivery_recipient_account_id ON app.corporate_access_recovery_notice_delivery USING btree (recipient_account_id)'])));
SELECT pg_temp.uji_nol('A32-T14 FK dan CHECK pengiriman pemberitahuan persis',
  ARRAY(SELECT coalesce(a.k, '<tidak ada> ' || h.k) || ' / ' || coalesce(h.k, '<tidak diharapkan>')
          FROM (SELECT conname || ' ' || pg_get_constraintdef(oid) AS k FROM pg_constraint
                 WHERE conrelid = 'app.corporate_access_recovery_notice_delivery'::regclass AND contype IN ('f', 'c')) a
          FULL JOIN (VALUES ('fk_car_notice_delivery_request_id FOREIGN KEY (request_id) REFERENCES app.corporate_access_recovery_request(id)'),
                            ('fk_car_notice_delivery_recipient_account_id FOREIGN KEY (recipient_account_id) REFERENCES app.account(id)'),
                            ('ck_car_notice_delivery_kind CHECK ((kind = ANY (ARRAY[''request_created''::text, ''request_approved''::text, ''request_executed''::text, ''request_rejected''::text, ''request_cancelled''::text, ''request_expired''::text])))'),
                            ('ck_car_notice_delivery_sent_at CHECK (((sent_at IS NULL) OR (sent_at >= created_at)))')) h(k) ON h.k = a.k
         WHERE a.k IS NULL OR h.k IS NULL));
SELECT pg_temp.uji_boleh('A32-T14 rs_worker mencatat penerima pemilik request_created a3251 (belum terkirim)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id)
       VALUES ('00000000-0000-7000-8000-0000000a3401', '00000000-0000-7000-8000-0000000a3251', 'request_created', '00000000-0000-7000-8000-0000000a3201')$q$, 1);
SELECT pg_temp.uji_boleh('A32-T14 penerima yang sama untuk jenis yang sama: ON CONFLICT DO NOTHING (nol baris)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id)
       VALUES ('00000000-0000-7000-8000-0000000a3402', '00000000-0000-7000-8000-0000000a3251', 'request_created', '00000000-0000-7000-8000-0000000a3201')
       ON CONFLICT (request_id, kind, recipient_account_id) DO NOTHING$q$, 0);
SELECT pg_temp.uji_tolak('A32-T14 NEG penerima ganda per jenis per permintaan (23505)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id)
       VALUES ('00000000-0000-7000-8000-0000000a3402', '00000000-0000-7000-8000-0000000a3251', 'request_created', '00000000-0000-7000-8000-0000000a3201')$q$,
  '23505', 'uq_car_notice_delivery_request_id_kind_recipient_account_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG jenis pemberitahuan di luar daftar tertutup (23514)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id)
       VALUES ('00000000-0000-7000-8000-0000000a3402', '00000000-0000-7000-8000-0000000a3251', 'request_closed_abuse', '00000000-0000-7000-8000-0000000a3201')$q$,
  '23514', 'ck_car_notice_delivery_kind');
SELECT pg_temp.uji_tolak('A32-T14 NEG permintaan tidak ada (23503)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id)
       VALUES ('00000000-0000-7000-8000-0000000a3402', '00000000-0000-7000-8000-0000000a32ff', 'request_created', '00000000-0000-7000-8000-0000000a3201')$q$,
  '23503', 'fk_car_notice_delivery_request_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG terkirim sebelum dicatat (23514)', 'rs_worker',
  $q$INSERT INTO app.corporate_access_recovery_notice_delivery (id, created_at, request_id, kind, recipient_account_id, sent_at)
       VALUES ('00000000-0000-7000-8000-0000000a3402', now(), '00000000-0000-7000-8000-0000000a3251', 'request_approved', '00000000-0000-7000-8000-0000000a3201', now() - interval '1 second')$q$,
  '23514', 'ck_car_notice_delivery_sent_at');
SELECT pg_temp.uji_boleh('A32-T14 rs_worker menandai terkirim (UPDATE sent_at)', 'rs_worker',
  $q$UPDATE app.corporate_access_recovery_notice_delivery SET sent_at = now()
       WHERE id = '00000000-0000-7000-8000-0000000a3401' AND sent_at IS NULL RETURNING id$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG rs_app mengganti penerima (hanya sent_at yang boleh diubah)', 'rs_worker',
  $q$UPDATE app.corporate_access_recovery_notice_delivery SET recipient_account_id = '00000000-0000-7000-8000-0000000a3204'
       WHERE id = '00000000-0000-7000-8000-0000000a3401'$q$,
  '42501', 'permission denied for table corporate_access_recovery_notice_delivery');
SELECT pg_temp.uji_tolak('A32-T14 NEG rs_app mengganti jenis', 'rs_worker',
  $q$UPDATE app.corporate_access_recovery_notice_delivery SET kind = 'request_approved'
       WHERE id = '00000000-0000-7000-8000-0000000a3401'$q$,
  '42501', 'permission denied for table corporate_access_recovery_notice_delivery');
SELECT pg_temp.uji_tolak('A32-T14 NEG pekerja privasi membaca pengiriman pemberitahuan', 'rs_privacy_worker_login',
  $q$SELECT id FROM app.corporate_access_recovery_notice_delivery$q$, '42501', 'permission denied for table corporate_access_recovery_notice_delivery');
SELECT pg_temp.uji_boleh('A32-T14 rs_worker menghapus baris pengiriman (retensi TD-241)', 'rs_worker',
  $q$DELETE FROM app.corporate_access_recovery_notice_delivery WHERE id = '00000000-0000-7000-8000-0000000a3401' RETURNING id$q$, 1);
-- Review DBA 07774a0 butir 4a (KEPUTUSAN-966, -984): permintaan lama tanpa recorded_at (sebelum migrasi
-- 20261205400000) tidak dapat menjadi dasar konfirmasi saksi (NULL gagal-tertutup). Baris seperti itu tidak dapat
-- dibuat lagi: CHECK NOT VALID tetap berlaku untuk baris baru, jadi fixture pemilik melepas CHECK, menonaktifkan
-- trigger jam server sesaat, lalu memasang ulang CHECK yang sama NOT VALID (seluruh berkas di-ROLLBACK).
SELECT pg_temp.uji_boleh('A32 fixture: pemilik membuat HR hr9 (keanggotaan sehari lalu) dan permintaan lama r7 tanpa recorded_at', 'rs_migration',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
       VALUES ('00000000-0000-7000-8000-0000000a3209', 'corporate_admin', 'korporat', 'sub-a32-hr9', 'a32-hr9@contoh.invalid', 'active', now(), 'HR Permintaan Lama');
     INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at)
       VALUES ('00000000-0000-7000-8000-0000000a3240', '00000000-0000-7000-8000-0000000a3209', '00000000-0000-7000-8000-0000000a3221', now() - interval '1 day');
     ALTER TABLE app.corporate_member DISABLE TRIGGER tg_corporate_member_identity_immutable;
     UPDATE app.corporate_member SET recorded_at = created_at WHERE id = '00000000-0000-7000-8000-0000000a3240';
     ALTER TABLE app.corporate_member ENABLE TRIGGER tg_corporate_member_identity_immutable;
     INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
       VALUES ('00000000-0000-7000-8000-0000000a3267', 'corporate_access_recovery', '00000000-0000-7000-8000-0000000a3257', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
     ALTER TABLE app.corporate_access_recovery_request DROP CONSTRAINT ck_car_request_recorded_at_not_null;
     ALTER TABLE app.corporate_access_recovery_request DISABLE TRIGGER tg_car_request_server_time;
     INSERT INTO app.corporate_access_recovery_request (id, created_by, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id, recorded_at)
       VALUES ('00000000-0000-7000-8000-0000000a3257', '00000000-0000-7000-8000-0000000a3211', '00000000-0000-7000-8000-0000000a3221',
               '00000000-0000-7000-8000-0000000a3209', '00000000-0000-7000-8000-0000000a3240', 'staff_phone', 'lost_number',
               decode(repeat('01', 30), 'hex'), '00000000-0000-7000-8000-0000000a3267', NULL);
     ALTER TABLE app.corporate_access_recovery_request ENABLE TRIGGER tg_car_request_server_time;
     ALTER TABLE app.corporate_access_recovery_request ADD CONSTRAINT ck_car_request_recorded_at_not_null CHECK (recorded_at IS NOT NULL) NOT VALID$q$);
SELECT pg_temp.uji_nol('A32 fixture permintaan lama: recorded_at NULL, trigger jam server aktif lagi, CHECK NOT VALID terpasang ulang sama persis',
  ARRAY(SELECT 'recorded_at r7 tidak NULL' FROM app.corporate_access_recovery_request
         WHERE id = '00000000-0000-7000-8000-0000000a3257' AND recorded_at IS NOT NULL
        UNION ALL
        SELECT 'trigger jam server tidak aktif' WHERE NOT EXISTS (
          SELECT 1 FROM pg_trigger WHERE tgrelid = 'app.corporate_access_recovery_request'::regclass
             AND tgname = 'tg_car_request_server_time' AND tgenabled = 'O')
        UNION ALL
        SELECT 'CHECK tidak sesuai' WHERE NOT EXISTS (
          SELECT 1 FROM pg_constraint WHERE conrelid = 'app.corporate_access_recovery_request'::regclass
             AND conname = 'ck_car_request_recorded_at_not_null' AND NOT convalidated
             AND pg_get_constraintdef(oid) = 'CHECK ((recorded_at IS NOT NULL)) NOT VALID')));
SELECT pg_temp.uji_tolak('A32 NEG konfirmasi saksi lama (keanggotaan sehari lalu) atas permintaan lama tanpa recorded_at (rs_api, gagal-tertutup)', 'rs_api',
  $q$INSERT INTO app.corporate_access_recovery_peer_response (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response)
       VALUES ('00000000-0000-7000-8000-0000000a3286', '00000000-0000-7000-8000-0000000a3257', '00000000-0000-7000-8000-0000000a3209',
               '00000000-0000-7000-8000-0000000a3202', '00000000-0000-7000-8000-0000000a3232', '00000000-0000-7000-8000-0000000a3221', 'confirm')$q$,
  '23514', '^ck_car_peer_response_witness_tenure:');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_access_recovery_request) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a32: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a32: tidak ada data uji tersisa (ROLLBACK)';
END $$;
