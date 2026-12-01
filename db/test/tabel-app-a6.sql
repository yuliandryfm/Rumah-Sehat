-- db/test/tabel-app-a6.sql: test tabel tarif pajak EN-24 (CR-013) di database ruang_sehat: tax_rate (A6.8, kelas M
-- berlaku-mulai). margin_rule (A6.1) diuji di db/test/tabel-app-a5.sql bersama tabel C8.
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A (tax_rate terdaftar di daftar berlaku-mulai), T-01/T-20 generik di db/test/katalog.sql.
-- Berkas ini memeriksa struktur khusus (komentar kelas, hak tabel persis tanpa DELETE, trigger, CHECK, tanpa nilai awal)
-- dan perilaku dengan role sungguhan (positif dan negatif, SQLSTATE dan pesan). Satu transaksi yang di-ROLLBACK.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, §0.8, A6.8; docs/05-physical-schema.md §1, §4.1, §4.2 (3), §4.11,
-- §12 (T-06, T-07, T-08); ADR-003, ADR-015; PRD AB-10a, AB-17, PB-21; KEPUTUSAN-673, 676, 680-683, 738.

-- 1. Struktur.
SELECT pg_temp.uji_nol('EN-24 komentar kelas tax_rate: kelas M modul katalog',
  ARRAY(SELECT coalesce(obj_description('app.tax_rate'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.tax_rate'::regclass, 'pg_class') IS DISTINCT FROM 'class:M module:katalog'));
SELECT pg_temp.uji_nol('EN-24 tax_rate tanpa kolom anonymize dan tanpa kolom *_enc/*_bidx (bukan data pribadi)',
  ARRAY(SELECT attname::text FROM pg_attribute
         WHERE attrelid = 'app.tax_rate'::regclass AND attnum > 0 AND NOT attisdropped
           AND (col_description(attrelid, attnum) IS NOT NULL OR attname ~ '(_enc|_bidx|_bidx_key_version)$')));
SELECT pg_temp.uji_nol('EN-24 hak tabel persis (M: rs_app S,I,U + pekerja privasi S); tanpa DELETE, relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT coalesce(a.k, '<kosong>')
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY (CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type) COLLATE "C") AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.tax_rate'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'));
SELECT pg_temp.uji_nol('EN-24 tanpa hak per kolom di tax_rate',
  ARRAY(SELECT attname::text FROM pg_attribute
         WHERE attrelid = 'app.tax_rate'::regclass AND attnum > 0 AND attacl IS NOT NULL));
SELECT pg_temp.uji_nol('EN-24 trigger persis tax_rate (pola berlaku-mulai DD §0.8) dan aktif',
  ARRAY(SELECT coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '<tanpa trigger>')
          FROM pg_trigger WHERE tgrelid = 'app.tax_rate'::regclass AND NOT tgisinternal
        HAVING coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '')
               IS DISTINCT FROM 'tg_tax_rate_effective_lock,tg_tax_rate_no_backdate'));
SELECT pg_temp.uji_nol('EN-24 kolom persis (tanpa pilihan pembulatan, dasar hitung, label, dan tanda bebas; KEPUTUSAN-674, KEPUTUSAN-738)',
  ARRAY(SELECT k FROM (SELECT string_agg(attname::text, ',' ORDER BY attname::text COLLATE "C") AS k FROM pg_attribute
                        WHERE attrelid = 'app.tax_rate'::regclass AND attnum > 0 AND NOT attisdropped) z
         WHERE k IS DISTINCT FROM 'created_at,created_by,delete_reason,deleted_at,deleted_by,effective_from,id,rate_bp,tax_code,updated_at,updated_by'));
SELECT pg_temp.uji_nol('EN-24 rate_bp dan tax_code wajib dan tanpa nilai bawaan (tidak ada tarif dari kode, KEPUTUSAN-673)',
  ARRAY(SELECT attname::text FROM pg_attribute
         WHERE attrelid = 'app.tax_rate'::regclass AND attname IN ('rate_bp','tax_code','effective_from') AND (atthasdef OR NOT attnotnull)));
SELECT pg_temp.uji_nol('EN-24 CHECK tarif dan kode pajak persis',
  ARRAY(SELECT x FROM (VALUES
      ('ck_tax_rate_rate_bp', 'CHECK (((rate_bp >= 0) AND (rate_bp <= 10000)))'),
      ('ck_tax_rate_tax_code', 'CHECK ((tax_code = ''ppn''::text))')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.tax_rate'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('EN-24 index unik parsial satu tarif per waktu berlaku (§0.8 butir 3)',
  ARRAY(SELECT coalesce(pg_get_indexdef(to_regclass('app.uqp_tax_rate_effective_from')), '<tidak ada>')
         WHERE pg_get_indexdef(to_regclass('app.uqp_tax_rate_effective_from'))
               IS DISTINCT FROM 'CREATE UNIQUE INDEX uqp_tax_rate_effective_from ON app.tax_rate USING btree (effective_from) WHERE (deleted_at IS NULL)'));
-- Tarif diisi Keuangan: migrasi tidak boleh mengisi nilai awal (KEPUTUSAN-673, KEPUTUSAN-682).
SELECT pg_temp.uji_nol('EN-24 tanpa nilai awal tarif pajak (tidak ada angka karangan)',
  ARRAY(SELECT id::text FROM app.tax_rate));

-- 2. Negatif atas pemeriksa kelas, lalu perilaku. Semua di-ROLLBACK.
BEGIN;
DO $$
DECLARE
  c record;
  kelas text := $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,tax_rate,consent_text_version}')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('T-06 DELETE tarif pajak untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.tax_rate TO rs_app', kelas, 'T-06 tax_rate .*lebih rs_app:DELETE'),
      ('T-06 UPDATE tarif pajak untuk pekerja privasi', 'GRANT UPDATE ON app.tax_rate TO rs_privacy_worker', kelas, 'T-06 tax_rate .*lebih rs_privacy_worker:UPDATE'),
      ('T-08 trigger kunci tarif berlaku dilepas', 'DROP TRIGGER tg_tax_rate_effective_lock ON app.tax_rate', kelas, 'T-08 tax_rate'),
      ('T-08 trigger larangan tanggal mundur dilepas', 'DROP TRIGGER tg_tax_rate_no_backdate ON app.tax_rate', kelas, 'T-08 tax_rate'),
      ('T-08 tax_rate tidak terdaftar sebagai pola berlaku-mulai', 'SELECT 1',
       $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,consent_text_version}')$q$,
       'T-08 tax_rate: kolom effective_from tetapi tidak terdaftar')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

-- Positif oleh rs_api (role runtime): tarif berlaku segera, tarif mendatang, pembatalan tarif mendatang.
SELECT pg_temp.uji_boleh('EN-24 rs_api mengisi tarif berlaku segera dan tarif mendatang (nilai sintetis)', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a6001'', ''ppn'', 1234, now()), '
  || '(''00000000-0000-7000-8000-0000000a6002'', ''ppn'', 0, now() + interval ''1 day''), '
  || '(''00000000-0000-7000-8000-0000000a6003'', ''ppn'', 10000, now() + interval ''2 days'')', 3);
SELECT pg_temp.uji_boleh('EN-24 tarif mendatang boleh diubah selama belum berlaku', 'rs_api',
  'UPDATE app.tax_rate SET rate_bp = 500, updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6002''', 1);
SELECT pg_temp.uji_boleh('EN-24 tarif mendatang boleh dibatalkan (hapus lunak) selama belum berlaku', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), delete_reason = ''batal'' WHERE id = ''00000000-0000-7000-8000-0000000a6003''', 1);
SELECT pg_temp.uji_boleh('EN-24 waktu berlaku yang sama boleh dipakai lagi setelah baris dibatalkan (index parsial)', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a6004'', ''ppn'', 1, effective_from '
  || 'FROM app.tax_rate WHERE id = ''00000000-0000-7000-8000-0000000a6003''', 1);
SELECT pg_temp.uji_boleh('EN-24 pekerja privasi dapat membaca tarif (kelas M)', 'rs_privacy_worker_login',
  'SELECT id FROM app.tax_rate', 4);

-- Negatif: CHECK, unik, trigger berlaku-mulai, hak.
SELECT pg_temp.uji_tolak('EN-24 NEG tarif negatif', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''ppn'', -1, now() + interval ''3 days'')',
  '23514', 'ck_tax_rate_rate_bp');
SELECT pg_temp.uji_tolak('EN-24 NEG tarif di atas 100%', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''ppn'', 10001, now() + interval ''3 days'')',
  '23514', 'ck_tax_rate_rate_bp');
SELECT pg_temp.uji_tolak('EN-24 NEG kode pajak selain ppn', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''pph'', 1, now() + interval ''3 days'')',
  '23514', 'ck_tax_rate_tax_code');
SELECT pg_temp.uji_tolak('EN-24 NEG kode pajak beda huruf besar', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''PPN'', 1, now() + interval ''3 days'')',
  '23514', 'ck_tax_rate_tax_code');
SELECT pg_temp.uji_tolak('EN-24 NEG kode pajak kosong', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', '''', 1, now() + interval ''3 days'')',
  '23514', 'ck_tax_rate_tax_code');
SELECT pg_temp.uji_tolak('EN-24 NEG kode pajak NULL (NOT NULL, tanpa bawaan)', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', NULL, 1, now() + interval ''3 days'')',
  '23502', 'tax_code');
SELECT pg_temp.uji_tolak('EN-24 NEG tarif NULL (NOT NULL, tanpa bawaan; bukan 0%)', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''ppn'', now() + interval ''3 days'')',
  '23502', 'rate_bp');
SELECT pg_temp.uji_tolak('EN-24 NEG hapus lunak tanpa alasan', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '23514', 'ck_tax_rate_soft_delete');
SELECT pg_temp.uji_tolak('EN-24 NEG alasan hapus tanpa deleted_at', 'rs_api',
  'UPDATE app.tax_rate SET delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '23514', 'ck_tax_rate_soft_delete');
SELECT pg_temp.uji_tolak('EN-24 NEG alasan hapus 501 karakter', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), delete_reason = repeat(''x'', 501) WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '23514', 'ck_tax_rate_reason_length');
SELECT pg_temp.uji_tolak('EN-24 NEG aktor tidak dikenal (created_by)', 'rs_api',
  'INSERT INTO app.tax_rate (id, created_by, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''00000000-0000-7000-8000-00000000dead'', ''ppn'', 1, now() + interval ''3 days'')',
  '23503', 'fk_tax_rate_created_by');
SELECT pg_temp.uji_tolak('EN-24 NEG aktor tidak dikenal (updated_by)', 'rs_api',
  'INSERT INTO app.tax_rate (id, updated_by, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''00000000-0000-7000-8000-00000000dead'', ''ppn'', 1, now() + interval ''3 days'')',
  '23503', 'fk_tax_rate_updated_by');
SELECT pg_temp.uji_tolak('EN-24 NEG aktor tidak dikenal (deleted_by)', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), delete_reason = ''x'', deleted_by = ''00000000-0000-7000-8000-00000000dead'' WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '23503', 'fk_tax_rate_deleted_by');
SELECT pg_temp.uji_tolak('EN-24 NEG dua tarif dengan waktu berlaku sama', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) SELECT ''00000000-0000-7000-8000-0000000a6010'', ''ppn'', 1, effective_from FROM app.tax_rate WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '23505', 'uqp_tax_rate_effective_from');
SELECT pg_temp.uji_tolak('EN-24 NEG tarif berlaku tidak dapat diubah (AB-17)', 'rs_api',
  'UPDATE app.tax_rate SET rate_bp = 9000 WHERE id = ''00000000-0000-7000-8000-0000000a6001''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('EN-24 NEG tarif berlaku tidak dapat dihapus lunak', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a6001''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('EN-24 NEG tarif mendatang tidak dapat dimajukan menjadi berlaku sekarang lewat UPDATE', 'rs_api',
  'UPDATE app.tax_rate SET effective_from = now() WHERE id = ''00000000-0000-7000-8000-0000000a6002''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('EN-24 NEG tarif bertanggal mundur', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6010'', ''ppn'', 1, now() - interval ''1 day'')',
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('EN-24 NEG DELETE tarif untuk rs_api', 'rs_api',
  'DELETE FROM app.tax_rate WHERE id = ''00000000-0000-7000-8000-0000000a6002''', '42501', 'permission denied for table tax_rate');
SELECT pg_temp.uji_tolak('EN-24 NEG TRUNCATE tarif untuk rs_api', 'rs_api',
  'TRUNCATE app.tax_rate', '42501', 'permission denied for table tax_rate');
SELECT pg_temp.uji_tolak('EN-24 NEG pekerja privasi mengubah tarif', 'rs_privacy_worker_login',
  'UPDATE app.tax_rate SET rate_bp = 1 WHERE id = ''00000000-0000-7000-8000-0000000a6002''', '42501', 'permission denied for table tax_rate');
SELECT pg_temp.uji_tolak('EN-24 NEG relay audit membaca tarif', 'rs_audit_relay_login',
  'SELECT id FROM app.tax_rate', '42501', 'permission denied for table tax_rate');
SELECT pg_temp.uji_tolak('EN-24 NEG rotasi kunci membaca tarif', 'rs_key_rotation',
  'SELECT id FROM app.tax_rate', '42501', 'permission denied for table tax_rate');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.tax_rate) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a6: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a6: tidak ada data uji tersisa (ROLLBACK)';
END $$;
