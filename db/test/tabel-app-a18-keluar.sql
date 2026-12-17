-- db/test/tabel-app-a18-keluar.sql: test tabel A18.2 partner_endpoint, A18.5 outbound_delivery_attempt (modul gateway
-- integrasi), dan A19.2 integration_outbox (modul platform) di database ruang_sehat (US-1403; migrasi 20261216100000).
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus
-- (komentar kelas, hak persis, kolom, index, FK) dan perilaku dengan role sungguhan (positif dan negatif). Satu transaksi
-- yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A18.2, A18.5, A19.2; ADR-014 butir 3-4; ADR-003; ADR-008.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A18.2/A18.5/A19.2 komentar kelas dan modul',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.partner_endpoint', 'class:M module:gateway_integrasi'),
                       ('app.integration_outbox', 'class:O module:platform'),
                       ('app.outbound_delivery_attempt', 'class:L module:gateway_integrasi alias:outbound_attempt log_category:pending_pt_24')) v(t, c)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM c));
SELECT pg_temp.uji_nol('A18.2/A18.5/A19.2 hak tabel persis (M: rs_app S,I,U + pekerja privasi S; O: rs_app S,I,U,D; L: rs_app S,I + pekerja privasi D)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.partner_endpoint', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'),
                       ('app.integration_outbox', 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'),
                       ('app.outbound_delivery_attempt', 'rs_app:INSERT,rs_app:SELECT,rs_privacy_worker:DELETE')) v(t, h),
               LATERAL (SELECT string_agg(g, ',' ORDER BY g) AS k
                          FROM (SELECT CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type AS g
                                  FROM pg_class c, aclexplode(c.relacl) x
                                 WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) h) a
         WHERE a.k IS DISTINCT FROM v.h
        UNION ALL
        SELECT format('hak per kolom %s.%s', att.attrelid::regclass, att.attname) FROM pg_attribute att
         WHERE att.attrelid IN ('app.partner_endpoint'::regclass, 'app.integration_outbox'::regclass,
                                'app.outbound_delivery_attempt'::regclass)
           AND att.attnum > 0 AND att.attacl IS NOT NULL
           AND NOT (att.attrelid = 'app.outbound_delivery_attempt'::regclass AND att.attname IN ('id', 'created_at', 'partner_id'))));
SELECT pg_temp.uji_nol('A18.2/A18.5/A19.2 kolom persis (A18.5 dan A19.2 tanpa patient_order_id; A19.2 tanpa payload_enc/data_key_id, dengan correlation_id)',
  ARRAY(SELECT format('kolom %s: %s', v.t, x)
          FROM (VALUES
            ('app.partner_endpoint',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
             || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
             || 'partner_id:uuid:nn,endpoint_kind:text:nn,url:text:nn,is_active:boolean:nn'),
            ('app.integration_outbox',
             'id:uuid:nn,created_at:timestamp with time zone:nn,updated_at:timestamp with time zone:nn,event_id:uuid:nn,'
             || 'partner_id:uuid:nn,message_type:text:nn,entity_type:text:nn,entity_id:uuid:nn,'
             || 'available_at:timestamp with time zone:nn,attempt_count:smallint:nn,deadline_at:timestamp with time zone:n,'
             || 'first_failed_at:timestamp with time zone:n,status:text:nn,correlation_id:uuid:nn'),
            ('app.outbound_delivery_attempt',
             'id:uuid:nn,created_at:timestamp with time zone:nn,event_id:uuid:nn,partner_id:uuid:nn,message_type:text:nn,'
             || 'attempt_no:smallint:nn,outcome:text:nn,http_status:smallint:n')) v(t, harap),
          LATERAL (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                     ',' ORDER BY attnum) AS x
                     FROM pg_attribute WHERE attrelid = v.t::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A18.2 index persis: pk, uqp (rekanan, jenis)',
  ARRAY(SELECT pg_temp.uji_indeks('app.partner_endpoint', ARRAY[
    'CREATE UNIQUE INDEX pk_partner_endpoint ON app.partner_endpoint USING btree (id)',
    'CREATE UNIQUE INDEX uqp_partner_endpoint_partner_id_endpoint_kind ON app.partner_endpoint USING btree (partner_id, endpoint_kind) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A19.2 index persis: pk, uq event_id, ix (status, jatuh tempo), ix rekanan, ix entitas (KEPUTUSAN-1791)',
  ARRAY(SELECT pg_temp.uji_indeks('app.integration_outbox', ARRAY[
    'CREATE UNIQUE INDEX pk_integration_outbox ON app.integration_outbox USING btree (id)',
    'CREATE UNIQUE INDEX uq_integration_outbox_event_id ON app.integration_outbox USING btree (event_id)',
    'CREATE INDEX ix_integration_outbox_status_available_at ON app.integration_outbox USING btree (status, available_at)',
    'CREATE INDEX ix_integration_outbox_partner_id ON app.integration_outbox USING btree (partner_id)',
    'CREATE INDEX ix_integration_outbox_entity_type_entity_id_created_at ON app.integration_outbox USING btree (entity_type, entity_id, created_at)'])));
SELECT pg_temp.uji_nol('A18.5 index persis: pk, ix event_id, ix (rekanan, waktu)',
  ARRAY(SELECT pg_temp.uji_indeks('app.outbound_delivery_attempt', ARRAY[
    'CREATE UNIQUE INDEX pk_outbound_delivery_attempt ON app.outbound_delivery_attempt USING btree (id)',
    'CREATE INDEX ix_outbound_delivery_attempt_event_id ON app.outbound_delivery_attempt USING btree (event_id)',
    'CREATE INDEX ix_outbound_delivery_attempt_partner_id_created_at ON app.outbound_delivery_attempt USING btree (partner_id, created_at)'])));
SELECT pg_temp.uji_nol('A18.2/A18.5/A19.2 FK persis tanpa CASCADE',
  ARRAY(SELECT x FROM (VALUES
      ('app.partner_endpoint', 'fk_partner_endpoint_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('app.partner_endpoint', 'fk_partner_endpoint_updated_by', 'FOREIGN KEY (updated_by) REFERENCES app.account(id)'),
      ('app.partner_endpoint', 'fk_partner_endpoint_deleted_by', 'FOREIGN KEY (deleted_by) REFERENCES app.account(id)'),
      ('app.partner_endpoint', 'fk_partner_endpoint_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)'),
      ('app.integration_outbox', 'fk_integration_outbox_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)'),
      ('app.outbound_delivery_attempt', 'fk_outbound_delivery_attempt_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s', count(*)) FROM pg_constraint
         WHERE conrelid IN ('app.partner_endpoint'::regclass, 'app.integration_outbox'::regclass,
                            'app.outbound_delivery_attempt'::regclass) AND contype = 'f'
        HAVING count(*) <> 6));
SELECT pg_temp.uji_nol('A18.2/A19.2 tanpa trigger (kelas M dan O, §4.11)',
  ARRAY(SELECT format('%s.%s', tgrelid::regclass, tgname) FROM pg_trigger
         WHERE tgrelid IN ('app.partner_endpoint'::regclass, 'app.integration_outbox'::regclass) AND NOT tgisinternal));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                         system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000b1801', 'PT Klinik Sintetis Keluar', 'Klinik Keluar', 'clinic', 'Jl. Uji 18', 'DKI Jakarta',
          'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'testing', now());
RESET ROLE;

-- A18.2
SELECT pg_temp.uji_boleh('A18.2 rs_api menyimpan URL webhook dan URL pemeriksaan HTTPS', 'rs_api',
  'INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1821'', ''00000000-0000-7000-8000-0000000b1801'', ''webhook'', ''https://rekanan.example/rs/webhook'', true), '
  || '(''00000000-0000-7000-8000-0000000b1822'', ''00000000-0000-7000-8000-0000000b1801'', ''availability_check'', ''https://rekanan.example:8443/cek?v=1'', true)', 2);
SELECT pg_temp.uji_tolak('A18.2 NEG URL kedua untuk jenis yang sama', 'rs_api',
  'INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1823'', ''00000000-0000-7000-8000-0000000b1801'', ''webhook'', ''https://lain.example/'', true)',
  '23505', 'uqp_partner_endpoint_partner_id_endpoint_kind');
SELECT pg_temp.uji_tolak('A18.2 NEG URL http', 'rs_api',
  'INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1823'', ''00000000-0000-7000-8000-0000000b1801'', ''webhook'', ''http://rekanan.example/'', true)',
  '23514', 'ck_partner_endpoint_url');
SELECT pg_temp.uji_tolak('A18.2 NEG URL dengan info pengguna', 'rs_api',
  'INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1823'', ''00000000-0000-7000-8000-0000000b1801'', ''webhook'', ''https://u:p@rekanan.example/'', true)',
  '23514', 'ck_partner_endpoint_url');
SELECT pg_temp.uji_tolak('A18.2 NEG jenis di luar daftar', 'rs_api',
  'INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1823'', ''00000000-0000-7000-8000-0000000b1801'', ''callback'', ''https://rekanan.example/'', true)',
  '23514', 'ck_partner_endpoint_endpoint_kind');
SELECT pg_temp.uji_tolak('A18.2 NEG rs_api DELETE URL (ADR-003)', 'rs_api',
  'DELETE FROM app.partner_endpoint WHERE id = ''00000000-0000-7000-8000-0000000b1821''', '42501', 'permission denied for table partner_endpoint');

-- A19.2
SELECT pg_temp.uji_boleh('A19.2 rs_api menulis pesan keluar berisi rujukan saja', 'rs_api',
  'INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, available_at, attempt_count, status, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1831'', ''00000000-0000-7000-8000-0000000b1841'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''order_paid'', ''patient_order'', ''00000000-0000-7000-8000-0000000b1851'', now(), 0, ''pending'', ''00000000-0000-7000-8000-0000000b18f1'')', 1);
SELECT pg_temp.uji_tolak('A19.2 NEG event_id ganda', 'rs_api',
  'INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, available_at, attempt_count, status, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1832'', ''00000000-0000-7000-8000-0000000b1841'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''order_cancelled'', ''patient_order'', ''00000000-0000-7000-8000-0000000b1851'', now(), 0, ''pending'', ''00000000-0000-7000-8000-0000000b18f1'')',
  '23505', 'uq_integration_outbox_event_id');
SELECT pg_temp.uji_tolak('A19.2 NEG status di luar daftar', 'rs_api',
  'INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, available_at, attempt_count, status, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1832'', ''00000000-0000-7000-8000-0000000b1842'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''order_paid'', ''patient_order'', ''00000000-0000-7000-8000-0000000b1851'', now(), 0, ''sent'', ''00000000-0000-7000-8000-0000000b18f1'')',
  '23514', 'ck_integration_outbox_status');
SELECT pg_temp.uji_tolak('A19.2 NEG jenis pesan bukan kode', 'rs_api',
  'INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, available_at, attempt_count, status, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1832'', ''00000000-0000-7000-8000-0000000b1842'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''Order Paid'', ''patient_order'', ''00000000-0000-7000-8000-0000000b1851'', now(), 0, ''pending'', ''00000000-0000-7000-8000-0000000b18f1'')',
  '23514', 'ck_integration_outbox_message_type');
SELECT pg_temp.uji_boleh('A19.2 rs_api menjadwalkan ulang dan menghapus pesan (kelas O)', 'rs_api',
  'UPDATE app.integration_outbox SET attempt_count = 1, available_at = now() + interval ''1 minute'' WHERE id = ''00000000-0000-7000-8000-0000000b1831''', 1);

-- A18.5
SELECT pg_temp.uji_boleh('A18.5 rs_api mencatat percobaan tanpa isi pesan', 'rs_api',
  'INSERT INTO app.outbound_delivery_attempt (id, event_id, partner_id, message_type, attempt_no, outcome, http_status) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1861'', ''00000000-0000-7000-8000-0000000b1841'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''order_paid'', 1, ''timeout'', NULL)', 1);
SELECT pg_temp.uji_tolak('A18.5 NEG hasil di luar daftar', 'rs_api',
  'INSERT INTO app.outbound_delivery_attempt (id, event_id, partner_id, message_type, attempt_no, outcome) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1862'', ''00000000-0000-7000-8000-0000000b1841'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''order_paid'', 2, ''lost'')',
  '23514', 'ck_outbound_delivery_attempt_outcome');
SELECT pg_temp.uji_tolak('A18.5 NEG nomor percobaan nol', 'rs_api',
  'INSERT INTO app.outbound_delivery_attempt (id, event_id, partner_id, message_type, attempt_no, outcome) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1862'', ''00000000-0000-7000-8000-0000000b1841'', ''00000000-0000-7000-8000-0000000b1801'', '
  || '''order_paid'', 0, ''error'')',
  '23514', 'ck_outbound_delivery_attempt_attempt_no');
SELECT pg_temp.uji_tolak('A18.5 NEG rs_api UPDATE percobaan (kelas L)', 'rs_api',
  'UPDATE app.outbound_delivery_attempt SET outcome = ''delivered'' WHERE id = ''00000000-0000-7000-8000-0000000b1861''', '42501', 'permission denied for table outbound_delivery_attempt');
SELECT pg_temp.uji_tolak('A18.5 NEG rs_api DELETE percobaan (kelas L)', 'rs_api',
  'DELETE FROM app.outbound_delivery_attempt WHERE id = ''00000000-0000-7000-8000-0000000b1861''', '42501', 'permission denied for table outbound_delivery_attempt');
SELECT pg_temp.uji_tolak('A18.5 NEG pekerja privasi membaca hasil', 'rs_privacy_worker_login',
  'SELECT outcome FROM app.outbound_delivery_attempt', '42501', 'permission denied for table outbound_delivery_attempt');
SELECT pg_temp.uji_boleh('A19.2 rs_api menghapus pesan selesai (kelas O)', 'rs_api',
  'DELETE FROM app.integration_outbox WHERE id = ''00000000-0000-7000-8000-0000000b1831''', 1);
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner_endpoint) OR EXISTS (SELECT 1 FROM app.integration_outbox)
     OR EXISTS (SELECT 1 FROM app.outbound_delivery_attempt)
     OR EXISTS (SELECT 1 FROM app.partner WHERE id = '00000000-0000-7000-8000-0000000b1801') THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a18-keluar: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a18-keluar: tidak ada data uji tersisa (ROLLBACK)';
END $$;
