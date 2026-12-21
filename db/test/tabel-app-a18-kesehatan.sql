-- db/test/tabel-app-a18-kesehatan.sql: test tabel A18.6 partner_integration_health (modul gateway integrasi) dan kolom
-- A5.1 partner.integration_status_reason di database ruang_sehat (US-1405; migrasi 20261222100000). Didahului
-- db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql
-- bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus (komentar kelas, hak persis,
-- kolom, index, FK, CHECK) dan perilaku dengan role sungguhan (positif dan negatif). Satu transaksi yang di-ROLLBACK.
-- Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A5.1, A18.6; ADR-014 butir 7; ADR-008.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A18.6 komentar kelas dan modul',
  ARRAY(SELECT format('app.partner_integration_health: %s', coalesce(obj_description('app.partner_integration_health'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.partner_integration_health'::regclass, 'pg_class') IS DISTINCT FROM 'class:O module:gateway_integrasi'));
SELECT pg_temp.uji_nol('A18.6 hak tabel persis (O tanpa data pribadi: rs_app S,I,U,D; tanpa hak per kolom)',
  ARRAY(SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(g, ',' ORDER BY g) AS k
                  FROM (SELECT CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type AS g
                          FROM pg_class c, aclexplode(c.relacl) x
                         WHERE c.oid = 'app.partner_integration_health'::regclass AND x.grantee <> c.relowner) h) a
         WHERE a.k IS DISTINCT FROM 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'
        UNION ALL
        SELECT format('hak per kolom %s', att.attname) FROM pg_attribute att
         WHERE att.attrelid = 'app.partner_integration_health'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A18.6 kolom persis',
  ARRAY(SELECT format('kolom: %s', x)
          FROM (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                  ',' ORDER BY attnum) AS x
                  FROM pg_attribute WHERE attrelid = 'app.partner_integration_health'::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,updated_at:timestamp with time zone:nn,partner_id:uuid:nn,'
           || 'last_success_at:timestamp with time zone:n,last_failure_at:timestamp with time zone:n,'
           || 'failing_since:timestamp with time zone:n'));
SELECT pg_temp.uji_nol('A18.6 index persis: pk, uq rekanan, ix parsial rentetan gagal',
  ARRAY(SELECT pg_temp.uji_indeks('app.partner_integration_health', ARRAY[
    'CREATE UNIQUE INDEX pk_partner_integration_health ON app.partner_integration_health USING btree (id)',
    'CREATE UNIQUE INDEX uq_partner_integration_health_partner_id ON app.partner_integration_health USING btree (partner_id)',
    'CREATE INDEX ix_partner_integration_health_failing_since ON app.partner_integration_health USING btree (failing_since) WHERE (failing_since IS NOT NULL)'])));
SELECT pg_temp.uji_nol('A18.6 FK persis tanpa CASCADE; tanpa trigger (kelas O, §4.11)',
  ARRAY(SELECT format('fk: %s', coalesce(string_agg(conname || ' ' || pg_get_constraintdef(oid), ';'), '<tidak ada>'))
          FROM pg_constraint WHERE conrelid = 'app.partner_integration_health'::regclass AND contype = 'f'
        HAVING coalesce(string_agg(conname || ' ' || pg_get_constraintdef(oid), ';'), '')
               IS DISTINCT FROM 'fk_partner_integration_health_partner_id FOREIGN KEY (partner_id) REFERENCES app.partner(id)'
        UNION ALL
        SELECT format('trigger %s', tgname) FROM pg_trigger
         WHERE tgrelid = 'app.partner_integration_health'::regclass AND NOT tgisinternal));
SELECT pg_temp.uji_nol('A5.1 partner.integration_status_reason: text NULL tanpa komentar, CHECK panjang tervalidasi',
  ARRAY(SELECT 'kolom tidak sesuai' FROM pg_attribute
         WHERE attrelid = 'app.partner'::regclass AND attname = 'integration_status_reason'
           AND (format_type(atttypid, atttypmod) <> 'text' OR attnotnull OR col_description(attrelid, attnum) IS NOT NULL)
        UNION ALL
        SELECT 'kolom tidak ada' WHERE NOT EXISTS (SELECT 1 FROM pg_attribute
                                                   WHERE attrelid = 'app.partner'::regclass AND attname = 'integration_status_reason')
        UNION ALL
        SELECT 'CHECK tidak ada atau belum tervalidasi' WHERE NOT EXISTS (
          SELECT 1 FROM pg_constraint WHERE conrelid = 'app.partner'::regclass
             AND conname = 'ck_partner_integration_status_reason_length' AND convalidated)));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                         system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000b1901', 'PT Klinik Sintetis Kesehatan', 'Klinik Kesehatan', 'clinic', 'Jl. Uji 19',
          'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
RESET ROLE;

SELECT pg_temp.uji_boleh('A18.6 rs_api mencatat rentetan gagal', 'rs_api',
  'INSERT INTO app.partner_integration_health (id, partner_id, last_failure_at, failing_since) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1911'', ''00000000-0000-7000-8000-0000000b1901'', now(), now() - interval ''1 minute'')', 1);
SELECT pg_temp.uji_tolak('A18.6 NEG baris kedua untuk rekanan yang sama', 'rs_api',
  'INSERT INTO app.partner_integration_health (id, partner_id, last_success_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1912'', ''00000000-0000-7000-8000-0000000b1901'', now())',
  '23505', 'uq_partner_integration_health_partner_id');
SELECT pg_temp.uji_tolak('A18.6 NEG rentetan gagal tanpa galat terakhir', 'rs_api',
  'UPDATE app.partner_integration_health SET last_failure_at = NULL WHERE id = ''00000000-0000-7000-8000-0000000b1911''',
  '23514', 'ck_partner_integration_health_failing_since');
SELECT pg_temp.uji_tolak('A18.6 NEG rentetan gagal dimulai setelah galat terakhir', 'rs_api',
  'UPDATE app.partner_integration_health SET failing_since = last_failure_at + interval ''1 second'' WHERE id = ''00000000-0000-7000-8000-0000000b1911''',
  '23514', 'ck_partner_integration_health_failing_since');
SELECT pg_temp.uji_tolak('A18.6 NEG rekanan tidak dikenal', 'rs_api',
  'INSERT INTO app.partner_integration_health (id, partner_id, last_success_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000b1913'', ''00000000-0000-7000-8000-0000000b19ff'', now())',
  '23503', 'fk_partner_integration_health_partner_id');
SELECT pg_temp.uji_boleh('A18.6 rs_api menutup rentetan gagal saat sinkron berhasil', 'rs_api',
  'UPDATE app.partner_integration_health SET last_success_at = now(), failing_since = NULL WHERE id = ''00000000-0000-7000-8000-0000000b1911''', 1);
SELECT pg_temp.uji_tolak('A18.6 NEG pekerja privasi membaca kesehatan integrasi', 'rs_privacy_worker_login',
  'SELECT last_success_at FROM app.partner_integration_health', '42501', 'permission denied for table partner_integration_health');
SELECT pg_temp.uji_boleh('A5.1 rs_api mengubah status integrasi dengan alasan', 'rs_api',
  'UPDATE app.partner SET integration_status = ''inactive'', integration_status_reason = ''Rekanan berhenti memakai sistem'', '
  || 'integration_status_changed_at = now() WHERE id = ''00000000-0000-7000-8000-0000000b1901''', 1);
SELECT pg_temp.uji_tolak('A5.1 NEG alasan kosong setelah dipangkas', 'rs_api',
  'UPDATE app.partner SET integration_status_reason = ''   '' WHERE id = ''00000000-0000-7000-8000-0000000b1901''',
  '23514', 'ck_partner_integration_status_reason_length');
SELECT pg_temp.uji_tolak('A5.1 NEG alasan lebih dari 500 karakter', 'rs_api',
  'UPDATE app.partner SET integration_status_reason = repeat(''x'', 501) WHERE id = ''00000000-0000-7000-8000-0000000b1901''',
  '23514', 'ck_partner_integration_status_reason_length');
SELECT pg_temp.uji_boleh('A18.6 rs_api menghapus baris (kelas O)', 'rs_api',
  'DELETE FROM app.partner_integration_health WHERE id = ''00000000-0000-7000-8000-0000000b1911''', 1);
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner_integration_health WHERE partner_id = '00000000-0000-7000-8000-0000000b1901')
     OR EXISTS (SELECT 1 FROM app.partner WHERE id = '00000000-0000-7000-8000-0000000b1901') THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a18-kesehatan: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a18-kesehatan: tidak ada data uji tersisa (ROLLBACK)';
END $$;
