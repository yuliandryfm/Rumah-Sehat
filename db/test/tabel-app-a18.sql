-- db/test/tabel-app-a18.sql: test tabel A18.1 integration_client, A18.3 inbound_idempotency_key, A18.4
-- integration_error_log (modul gateway integrasi) dan A7.4 partner_slot (modul katalog) di database ruang_sehat
-- (US-1401, US-1402; migrasi 20261215900000). Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan
-- kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini
-- memeriksa struktur khusus (komentar kelas, hak persis, kolom, index, FK) dan perilaku dengan role sungguhan (positif
-- dan negatif). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A7.4, A18.1, A18.3, A18.4; ADR-014 butir 3-4; ADR-003; ADR-013.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A18/A7.4 komentar kelas dan modul',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.integration_client', 'class:M module:gateway_integrasi'),
                       ('app.inbound_idempotency_key', 'class:O module:gateway_integrasi alias:inbound_idem_key'),
                       ('app.integration_error_log', 'class:L module:gateway_integrasi alias:integration_err_log log_category:pending_pt_24'),
                       ('app.partner_slot', 'class:M module:katalog')) v(t, c)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM c));
SELECT pg_temp.uji_nol('A18/A7.4 hak tabel persis (M: rs_app S,I,U + pekerja privasi S; O: rs_app S,I,U,D; L: rs_app S,I + pekerja privasi D)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.integration_client', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'),
                       ('app.inbound_idempotency_key', 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'),
                       ('app.integration_error_log', 'rs_app:INSERT,rs_app:SELECT,rs_privacy_worker:DELETE'),
                       ('app.partner_slot', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT')) v(t, h),
               LATERAL (SELECT string_agg(g, ',' ORDER BY g) AS k
                          FROM (SELECT CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type AS g
                                  FROM pg_class c, aclexplode(c.relacl) x
                                 WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) h) a
         WHERE a.k IS DISTINCT FROM v.h
        UNION ALL
        SELECT format('hak per kolom %s.%s', att.attrelid::regclass, att.attname) FROM pg_attribute att
         WHERE att.attrelid IN ('app.integration_client'::regclass, 'app.inbound_idempotency_key'::regclass,
                                'app.integration_error_log'::regclass, 'app.partner_slot'::regclass)
           AND att.attnum > 0 AND att.attacl IS NOT NULL
           AND NOT (att.attrelid = 'app.integration_error_log'::regclass AND att.attname IN ('id', 'created_at', 'partner_id'))));
SELECT pg_temp.uji_nol('A18/A7.4 kolom persis (STD + DD A18.1, A18.3, A18.4 tanpa patient_order_id, A7.4 dengan service_external_id)',
  ARRAY(SELECT format('kolom %s: %s', v.t, x)
          FROM (VALUES
            ('app.integration_client',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
             || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
             || 'partner_id:uuid:nn,idp_client_id:text:nn,webhook_signing_secret_enc:bytea:nn,data_key_id:uuid:nn,'
             || 'secret_rotated_at:timestamp with time zone:nn,status:text:nn'),
            ('app.inbound_idempotency_key',
             'id:uuid:nn,created_at:timestamp with time zone:nn,expires_at:timestamp with time zone:nn,'
             || 'integration_client_id:uuid:nn,idempotency_key:text:nn,request_hash:bytea:nn,response_status:smallint:nn,'
             || 'response_body:jsonb:n'),
            ('app.integration_error_log',
             'id:uuid:nn,created_at:timestamp with time zone:nn,partner_id:uuid:n,direction:text:nn,message_type:text:nn,'
             || 'error_code:text:nn,http_status:smallint:n,detail:jsonb:n,correlation_id:uuid:nn'),
            ('app.partner_slot',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
             || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
             || 'partner_id:uuid:nn,service_external_id:text:nn,external_id:text:nn,start_at:timestamp with time zone:nn,'
             || 'end_at:timestamp with time zone:nn,time_zone:text:nn,capacity:integer:n,available_count:integer:n,'
             || 'synced_at:timestamp with time zone:nn')) v(t, harap),
          LATERAL (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                     ',' ORDER BY attnum) AS x
                     FROM pg_attribute WHERE attrelid = v.t::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A18.1 index persis: pk, uq DEK, uqp satu klien per rekanan, uqp client_id',
  ARRAY(SELECT pg_temp.uji_indeks('app.integration_client', ARRAY[
    'CREATE UNIQUE INDEX pk_integration_client ON app.integration_client USING btree (id)',
    'CREATE UNIQUE INDEX uq_integration_client_data_key_id ON app.integration_client USING btree (data_key_id)',
    'CREATE UNIQUE INDEX uqp_integration_client_partner_id ON app.integration_client USING btree (partner_id) WHERE (deleted_at IS NULL)',
    'CREATE UNIQUE INDEX uqp_integration_client_idp_client_id ON app.integration_client USING btree (idp_client_id) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A18.3 index persis: pk, uq (klien, kunci), ix kedaluwarsa',
  ARRAY(SELECT pg_temp.uji_indeks('app.inbound_idempotency_key', ARRAY[
    'CREATE UNIQUE INDEX pk_inbound_idempotency_key ON app.inbound_idempotency_key USING btree (id)',
    'CREATE UNIQUE INDEX uq_inbound_idempotency_key_client_id_key ON app.inbound_idempotency_key USING btree (integration_client_id, idempotency_key)',
    'CREATE INDEX ix_inbound_idempotency_key_expires_at ON app.inbound_idempotency_key USING btree (expires_at)'])));
SELECT pg_temp.uji_nol('A18.4 index persis: pk, ix (rekanan, waktu)',
  ARRAY(SELECT pg_temp.uji_indeks('app.integration_error_log', ARRAY[
    'CREATE UNIQUE INDEX pk_integration_error_log ON app.integration_error_log USING btree (id)',
    'CREATE INDEX ix_integration_error_log_partner_id_created_at ON app.integration_error_log USING btree (partner_id, created_at)'])));
SELECT pg_temp.uji_nol('A7.4 index persis: pk, uqp (rekanan, ID rekanan), ix (rekanan, layanan, mulai)',
  ARRAY(SELECT pg_temp.uji_indeks('app.partner_slot', ARRAY[
    'CREATE UNIQUE INDEX pk_partner_slot ON app.partner_slot USING btree (id)',
    'CREATE UNIQUE INDEX uqp_partner_slot_partner_id_external_id ON app.partner_slot USING btree (partner_id, external_id) WHERE (deleted_at IS NULL)',
    'CREATE INDEX ix_partner_slot_partner_id_service_external_id_start_at ON app.partner_slot USING btree (partner_id, service_external_id, start_at) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A18/A7.4 FK persis tanpa CASCADE (wadah DEK komposit)',
  ARRAY(SELECT x FROM (VALUES
      ('app.integration_client', 'fk_integration_client_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('app.integration_client', 'fk_integration_client_updated_by', 'FOREIGN KEY (updated_by) REFERENCES app.account(id)'),
      ('app.integration_client', 'fk_integration_client_deleted_by', 'FOREIGN KEY (deleted_by) REFERENCES app.account(id)'),
      ('app.integration_client', 'fk_integration_client_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)'),
      ('app.integration_client', 'fk_integration_client_data_key_id_id', 'FOREIGN KEY (data_key_id, id) REFERENCES app.data_key(id, container_id)'),
      ('app.inbound_idempotency_key', 'fk_inbound_idempotency_key_integration_client_id', 'FOREIGN KEY (integration_client_id) REFERENCES app.integration_client(id)'),
      ('app.integration_error_log', 'fk_integration_error_log_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)'),
      ('app.partner_slot', 'fk_partner_slot_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('app.partner_slot', 'fk_partner_slot_updated_by', 'FOREIGN KEY (updated_by) REFERENCES app.account(id)'),
      ('app.partner_slot', 'fk_partner_slot_deleted_by', 'FOREIGN KEY (deleted_by) REFERENCES app.account(id)'),
      ('app.partner_slot', 'fk_partner_slot_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s', count(*)) FROM pg_constraint
         WHERE conrelid IN ('app.integration_client'::regclass, 'app.inbound_idempotency_key'::regclass,
                            'app.integration_error_log'::regclass, 'app.partner_slot'::regclass) AND contype = 'f'
        HAVING count(*) <> 11));
SELECT pg_temp.uji_nol('A18.1/A18.3/A7.4 tanpa trigger (kelas M dan O, §4.11)',
  ARRAY(SELECT format('%s.%s', tgrelid::regclass, tgname) FROM pg_trigger
         WHERE tgrelid IN ('app.integration_client'::regclass, 'app.inbound_idempotency_key'::regclass, 'app.partner_slot'::regclass)
           AND NOT tgisinternal));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                         system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a1801', 'PT Klinik Sintetis A18', 'Klinik A18', 'clinic', 'Jl. Uji 18', 'DKI Jakarta',
          'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'testing', now()),
         ('00000000-0000-7000-8000-0000000a1802', 'PT Lab Sintetis A18', 'Lab A18', 'lab', 'Jl. Uji 18b', 'Sulawesi Selatan',
          'Makassar', 'Asia/Makassar', 'own_system', 'active', 'testing', now());
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
  VALUES ('00000000-0000-7000-8000-0000000a1811', 'integration_client', '00000000-0000-7000-8000-0000000a1821', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
         ('00000000-0000-7000-8000-0000000a1812', 'integration_client', '00000000-0000-7000-8000-0000000a1822', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
         ('00000000-0000-7000-8000-0000000a1813', 'integration_client', '00000000-0000-7000-8000-0000000a1823', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
RESET ROLE;

-- A18.1
SELECT pg_temp.uji_boleh('A18.1 rs_api mendaftarkan klien rekanan dengan rahasia amplop v1 di wadahnya', 'rs_api',
  'INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, secret_rotated_at, status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1821'', ''00000000-0000-7000-8000-0000000a1801'', ''rekanan-klinik-a18'', '
  || 'decode(''01'' || repeat(''00'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a1811'', now(), ''active'')', 1);
SELECT pg_temp.uji_tolak('A18.1 NEG klien kedua untuk rekanan yang sama', 'rs_api',
  'INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, secret_rotated_at, status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1822'', ''00000000-0000-7000-8000-0000000a1801'', ''rekanan-klinik-a18-b'', '
  || 'decode(''01'' || repeat(''00'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a1812'', now(), ''active'')',
  '23505', 'uqp_integration_client_partner_id');
SELECT pg_temp.uji_tolak('A18.1 NEG client_id Keycloak dipakai dua rekanan', 'rs_api',
  'INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, secret_rotated_at, status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1822'', ''00000000-0000-7000-8000-0000000a1802'', ''rekanan-klinik-a18'', '
  || 'decode(''01'' || repeat(''00'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a1812'', now(), ''active'')',
  '23505', 'uqp_integration_client_idp_client_id');
SELECT pg_temp.uji_tolak('A18.1 NEG DEK milik wadah lain (FK komposit wadah)', 'rs_api',
  'INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, secret_rotated_at, status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1822'', ''00000000-0000-7000-8000-0000000a1802'', ''rekanan-lab-a18'', '
  || 'decode(''01'' || repeat(''00'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a1813'', now(), ''active'')',
  '23503', 'fk_integration_client_data_key_id_id');
SELECT pg_temp.uji_tolak('A18.1 NEG rahasia bukan amplop v1', 'rs_api',
  'INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, secret_rotated_at, status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1822'', ''00000000-0000-7000-8000-0000000a1802'', ''rekanan-lab-a18'', '
  || 'decode(''02'' || repeat(''00'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a1812'', now(), ''active'')',
  '23514', 'ck_integration_client_webhook_signing_secret_enc_format');
SELECT pg_temp.uji_tolak('A18.1 NEG status di luar daftar', 'rs_api',
  'INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, secret_rotated_at, status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1822'', ''00000000-0000-7000-8000-0000000a1802'', ''rekanan-lab-a18'', '
  || 'decode(''01'' || repeat(''00'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a1812'', now(), ''testing'')',
  '23514', 'ck_integration_client_status');
SELECT pg_temp.uji_tolak('A18.1 NEG rs_api DELETE klien (ADR-003)', 'rs_api',
  'DELETE FROM app.integration_client WHERE id = ''00000000-0000-7000-8000-0000000a1821''', '42501', 'permission denied for table integration_client');

-- A18.3
SELECT pg_temp.uji_boleh('A18.3 rs_api menyimpan kunci idempotensi dengan hash 32 byte dan respons', 'rs_api',
  'INSERT INTO app.inbound_idempotency_key (id, created_at, expires_at, integration_client_id, idempotency_key, request_hash, response_status, response_body) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1831'', now(), now() + interval ''7 days'', ''00000000-0000-7000-8000-0000000a1821'', ''kunci-a18-1'', '
  || 'decode(repeat(''ab'', 32), ''hex''), 200, ''{"upserted_count": 1}'')', 1);
SELECT pg_temp.uji_tolak('A18.3 NEG kunci sama untuk klien yang sama', 'rs_api',
  'INSERT INTO app.inbound_idempotency_key (id, created_at, expires_at, integration_client_id, idempotency_key, request_hash, response_status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1832'', now(), now() + interval ''7 days'', ''00000000-0000-7000-8000-0000000a1821'', ''kunci-a18-1'', '
  || 'decode(repeat(''cd'', 32), ''hex''), 200)',
  '23505', 'uq_inbound_idempotency_key_client_id_key');
SELECT pg_temp.uji_tolak('A18.3 NEG hash bukan 32 byte', 'rs_api',
  'INSERT INTO app.inbound_idempotency_key (id, created_at, expires_at, integration_client_id, idempotency_key, request_hash, response_status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1832'', now(), now() + interval ''7 days'', ''00000000-0000-7000-8000-0000000a1821'', ''kunci-a18-2'', '
  || 'decode(repeat(''cd'', 31), ''hex''), 200)',
  '23514', 'ck_inbound_idempotency_key_request_hash');
SELECT pg_temp.uji_tolak('A18.3 NEG kunci berisi spasi', 'rs_api',
  'INSERT INTO app.inbound_idempotency_key (id, created_at, expires_at, integration_client_id, idempotency_key, request_hash, response_status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1832'', now(), now() + interval ''7 days'', ''00000000-0000-7000-8000-0000000a1821'', ''kunci a18'', '
  || 'decode(repeat(''cd'', 32), ''hex''), 200)',
  '23514', 'ck_inbound_idempotency_key_idempotency_key');
SELECT pg_temp.uji_tolak('A18.3 NEG isi respons bukan objek', 'rs_api',
  'INSERT INTO app.inbound_idempotency_key (id, created_at, expires_at, integration_client_id, idempotency_key, request_hash, response_status, response_body) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1832'', now(), now() + interval ''7 days'', ''00000000-0000-7000-8000-0000000a1821'', ''kunci-a18-2'', '
  || 'decode(repeat(''cd'', 32), ''hex''), 200, ''"teks"'')',
  '23514', 'ck_inbound_idempotency_key_response_body');
SELECT pg_temp.uji_boleh('A18.3 rs_api menghapus kunci kedaluwarsa (kelas O)', 'rs_api',
  'DELETE FROM app.inbound_idempotency_key WHERE id = ''00000000-0000-7000-8000-0000000a1831''', 1);

-- A18.4
SELECT pg_temp.uji_boleh('A18.4 rs_api mencatat galat masuk tanpa nilai pesan', 'rs_api',
  'INSERT INTO app.integration_error_log (id, partner_id, direction, message_type, error_code, http_status, detail, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1841'', ''00000000-0000-7000-8000-0000000a1801'', ''inbound'', ''slot_changes'', ''1001'', 422, '
  || '''{"fields": [{"field": "upserts[0].end_at", "code": "invalid_range"}]}'', ''00000000-0000-7000-8000-0000000a18f1'')', 1);
SELECT pg_temp.uji_tolak('A18.4 NEG kode galat bukan 4 digit', 'rs_api',
  'INSERT INTO app.integration_error_log (id, direction, message_type, error_code, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1842'', ''inbound'', ''slot_changes'', ''4090002'', ''00000000-0000-7000-8000-0000000a18f1'')',
  '23514', 'ck_integration_error_log_error_code');
SELECT pg_temp.uji_tolak('A18.4 NEG arah di luar daftar', 'rs_api',
  'INSERT INTO app.integration_error_log (id, direction, message_type, error_code, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1842'', ''sideways'', ''slot_changes'', ''1001'', ''00000000-0000-7000-8000-0000000a18f1'')',
  '23514', 'ck_integration_error_log_direction');
SELECT pg_temp.uji_tolak('A18.4 NEG rs_api UPDATE log galat (kelas L)', 'rs_api',
  'UPDATE app.integration_error_log SET error_code = ''9001'' WHERE id = ''00000000-0000-7000-8000-0000000a1841''', '42501', 'permission denied for table integration_error_log');
SELECT pg_temp.uji_tolak('A18.4 NEG rs_api DELETE log galat (kelas L)', 'rs_api',
  'DELETE FROM app.integration_error_log WHERE id = ''00000000-0000-7000-8000-0000000a1841''', '42501', 'permission denied for table integration_error_log');
SELECT pg_temp.uji_tolak('A18.4 NEG pekerja privasi membaca detail', 'rs_privacy_worker_login',
  'SELECT detail FROM app.integration_error_log', '42501', 'permission denied for table integration_error_log');

-- A7.4
SELECT pg_temp.uji_boleh('A7.4 rs_api menyimpan slot rekanan dengan pelaku integrasi (aktor NULL)', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, capacity, available_count, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1851'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-umum'', ''slot-1'', '
  || '''2027-03-01T09:00:00+07:00'', ''2027-03-01T09:30:00+07:00'', ''Asia/Jakarta'', 10, 3, now()), '
  || '(''00000000-0000-7000-8000-0000000a1852'', ''00000000-0000-7000-8000-0000000a1802'', ''svc-umum'', ''slot-1'', '
  || '''2027-03-01T09:00:00+08:00'', ''2027-03-01T09:30:00+08:00'', ''Asia/Makassar'', NULL, NULL, now())', 2);
SELECT pg_temp.uji_tolak('A7.4 NEG ID slot rekanan ganda (aktif)', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1853'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-lain'', ''slot-1'', '
  || '''2027-03-02T09:00:00+07:00'', ''2027-03-02T09:30:00+07:00'', ''Asia/Jakarta'', now())',
  '23505', 'uqp_partner_slot_partner_id_external_id');
SELECT pg_temp.uji_boleh('A7.4 rs_api menghapus lunak slot yang dihapus rekanan', 'rs_api',
  'UPDATE app.partner_slot SET deleted_at = now(), delete_reason = ''removed_by_partner'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a1851''', 1);
SELECT pg_temp.uji_boleh('A7.4 ID slot yang sudah dihapus lunak dapat dipakai lagi', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1853'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-umum'', ''slot-1'', '
  || '''2027-03-02T09:00:00+07:00'', ''2027-03-02T09:30:00+07:00'', ''Asia/Jakarta'', now())', 1);
SELECT pg_temp.uji_tolak('A7.4 NEG selesai tidak setelah mulai', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1854'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-umum'', ''slot-2'', '
  || '''2027-03-02T09:00:00+07:00'', ''2027-03-02T09:00:00+07:00'', ''Asia/Jakarta'', now())',
  '23514', 'ck_partner_slot_period');
SELECT pg_temp.uji_tolak('A7.4 NEG sisa melebihi kuota', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, capacity, available_count, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1854'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-umum'', ''slot-2'', '
  || '''2027-03-02T09:00:00+07:00'', ''2027-03-02T10:00:00+07:00'', ''Asia/Jakarta'', 2, 3, now())',
  '23514', 'ck_partner_slot_available_within_capacity');
SELECT pg_temp.uji_tolak('A7.4 NEG kuota negatif', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, capacity, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1854'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-umum'', ''slot-2'', '
  || '''2027-03-02T09:00:00+07:00'', ''2027-03-02T10:00:00+07:00'', ''Asia/Jakarta'', -1, now())',
  '23514', 'ck_partner_slot_capacity');
SELECT pg_temp.uji_tolak('A7.4 NEG ID slot berisi garis miring (tidak aman di path)', 'rs_api',
  'INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, synced_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1854'', ''00000000-0000-7000-8000-0000000a1801'', ''svc-umum'', ''slot/2'', '
  || '''2027-03-02T09:00:00+07:00'', ''2027-03-02T10:00:00+07:00'', ''Asia/Jakarta'', now())',
  '23514', 'ck_partner_slot_external_id');
SELECT pg_temp.uji_tolak('A7.4 NEG rs_api DELETE slot (ADR-003)', 'rs_api',
  'DELETE FROM app.partner_slot WHERE id = ''00000000-0000-7000-8000-0000000a1852''', '42501', 'permission denied for table partner_slot');
SELECT pg_temp.uji_tolak('A7.4 NEG relay audit membaca slot', 'rs_audit_relay_login',
  'SELECT id FROM app.partner_slot', '42501', 'permission denied for table partner_slot');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.integration_client) OR EXISTS (SELECT 1 FROM app.inbound_idempotency_key)
     OR EXISTS (SELECT 1 FROM app.integration_error_log) OR EXISTS (SELECT 1 FROM app.partner_slot)
     OR EXISTS (SELECT 1 FROM app.partner WHERE id IN ('00000000-0000-7000-8000-0000000a1801', '00000000-0000-7000-8000-0000000a1802')) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a18: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a18: tidak ada data uji tersisa (ROLLBACK)';
END $$;
