-- db/test/tabel-app-a6.sql: test tabel tarif pajak EN-24 (CR-013) di database ruang_sehat: tax_rate (A6.8, kelas M
-- berlaku-mulai), bagian 3 margin default default_margin (A6.9, KEPUTUSAN-1310), dan bagian 4 parameter bisnis
-- business_parameter (A6.3, US-812), bagian 5 biaya rekanan partner_fee_rule (A6.2, US-810).
-- margin_rule (A6.1) diuji di db/test/tabel-app-a5.sql bersama tabel C8.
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
               IS DISTINCT FROM 'tg_tax_rate_effective_lock,tg_tax_rate_no_backdate,tg_tax_rate_update_cancel_only'));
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
  kelas text := $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,tax_rate,default_margin,consent_text_version}')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('T-06 DELETE tarif pajak untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.tax_rate TO rs_app', kelas, 'T-06 tax_rate .*lebih rs_app:DELETE'),
      ('T-06 UPDATE tarif pajak untuk pekerja privasi', 'GRANT UPDATE ON app.tax_rate TO rs_privacy_worker', kelas, 'T-06 tax_rate .*lebih rs_privacy_worker:UPDATE'),
      ('T-08 trigger kunci tarif berlaku dilepas', 'DROP TRIGGER tg_tax_rate_effective_lock ON app.tax_rate', kelas, 'T-08 tax_rate'),
      ('T-08 trigger larangan tanggal mundur dilepas', 'DROP TRIGGER tg_tax_rate_no_backdate ON app.tax_rate', kelas, 'T-08 tax_rate'),
      ('T-08 tax_rate tidak terdaftar sebagai pola berlaku-mulai', 'SELECT 1',
       $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,default_margin,consent_text_version}')$q$,
       'T-08 tax_rate: kolom effective_from tetapi tidak terdaftar')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

-- Aktor pembatal sintetis (US-812 AC4, TD-123 K-2: aktor wajib), dibuat pemilik skema seperti seed.
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
  VALUES ('00000000-0000-7000-8000-0000000a60a1', 'rs_admin', 'admin', 'sub-a6-keuangan', 'a6-keuangan@contoh.invalid', 'active', now(), 'Keuangan Sintetis');
RESET ROLE;

-- Positif oleh rs_api (role runtime): tarif berlaku segera, tarif mendatang, pembatalan tarif mendatang.
SELECT pg_temp.uji_boleh('EN-24 rs_api mengisi tarif berlaku segera dan tarif mendatang (nilai sintetis)', 'rs_api',
  'INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a6001'', ''ppn'', 1234, now()), '
  || '(''00000000-0000-7000-8000-0000000a6002'', ''ppn'', 0, now() + interval ''1 day''), '
  || '(''00000000-0000-7000-8000-0000000a6003'', ''ppn'', 10000, now() + interval ''2 days'')', 3);
SELECT pg_temp.uji_boleh('US-812 AC4 tarif mendatang boleh dibatalkan (hapus lunak) dengan aktor dan alasan selama belum berlaku', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a60a1'', delete_reason = ''batal'', '
  || 'updated_at = now(), updated_by = ''00000000-0000-7000-8000-0000000a60a1'' WHERE id = ''00000000-0000-7000-8000-0000000a6003''', 1);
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
SELECT pg_temp.uji_tolak('EN-24 NEG hapus lunak tanpa alasan (trigger pembatalan, US-812 AC4)', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a60a1'' WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
SELECT pg_temp.uji_tolak('EN-24 NEG alasan hapus tanpa deleted_at (trigger pembatalan, US-812 AC4)', 'rs_api',
  'UPDATE app.tax_rate SET delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
SELECT pg_temp.uji_tolak('US-812 AC4 NEG trigger pembatalan berlaku juga untuk pemilik skema', 'rs_migration',
  'UPDATE app.tax_rate SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
-- K-2 (TD-123 butir (2), US-812 AC4): baris mendatang hanya dapat dibatalkan satu arah dengan aktor.
SELECT pg_temp.uji_tolak('US-812 AC4 NEG tarif mendatang tidak dapat diubah nilainya', 'rs_api',
  'UPDATE app.tax_rate SET rate_bp = 500, updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
SELECT pg_temp.uji_tolak('US-812 AC4 NEG tarif mendatang tidak dapat dibatalkan tanpa aktor', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), delete_reason = ''batal'' WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
SELECT pg_temp.uji_tolak('US-812 AC4 NEG pembatalan tidak boleh sekaligus mengubah tarif', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a60a1'', delete_reason = ''batal'', rate_bp = 1 WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
SELECT pg_temp.uji_tolak('US-812 AC4 NEG pembatalan tidak boleh mengubah waktu berlaku', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a60a1'', delete_reason = ''batal'', effective_from = effective_from + interval ''1 day'' WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
  '42501', 'tax_rate_cancel_only');
SELECT pg_temp.uji_tolak('US-812 AC4 NEG tarif yang dibatalkan tidak dapat diaktifkan kembali', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = ''00000000-0000-7000-8000-0000000a6003''',
  '42501', 'tax_rate_cancelled');
SELECT pg_temp.uji_tolak('US-812 AC4 NEG tarif yang dibatalkan tidak dapat diubah alasannya', 'rs_api',
  'UPDATE app.tax_rate SET delete_reason = ''lain'' WHERE id = ''00000000-0000-7000-8000-0000000a6003''',
  '42501', 'tax_rate_cancelled');
SELECT pg_temp.uji_tolak('EN-24 NEG alasan hapus 501 karakter', 'rs_api',
  'UPDATE app.tax_rate SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a60a1'', delete_reason = repeat(''x'', 501) WHERE id = ''00000000-0000-7000-8000-0000000a6002''',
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

-- 3. A6.9 default_margin (M berlaku-mulai; migrasi 20261206800000; KEPUTUSAN-1310, KEPUTUSAN-1311): margin default
-- semua kanal untuk rekanan tanpa margin_rule berlaku. Struktur, nilai awal tepat satu baris 500 bp, perilaku.
SELECT pg_temp.uji_nol('A6.9 komentar kelas default_margin: kelas M modul katalog',
  ARRAY(SELECT coalesce(obj_description('app.default_margin'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.default_margin'::regclass, 'pg_class') IS DISTINCT FROM 'class:M module:katalog'));
SELECT pg_temp.uji_nol('A6.9 hak tabel persis (M: rs_app S,I,U + pekerja privasi S); tanpa DELETE, relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT coalesce(a.k, '<kosong>')
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY (CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type) COLLATE "C") AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.default_margin'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s', attname) FROM pg_attribute
         WHERE attrelid = 'app.default_margin'::regclass AND attnum > 0 AND attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A6.9 trigger persis default_margin (pola berlaku-mulai DD §0.8) dan aktif',
  ARRAY(SELECT coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '<tanpa trigger>')
          FROM pg_trigger WHERE tgrelid = 'app.default_margin'::regclass AND NOT tgisinternal
        HAVING coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '')
               IS DISTINCT FROM 'tg_default_margin_effective_lock,tg_default_margin_no_backdate'));
SELECT pg_temp.uji_nol('A6.9 kolom persis (selalu persen, tanpa kanal: satu default untuk semua kanal)',
  ARRAY(SELECT k FROM (SELECT string_agg(attname::text, ',' ORDER BY attname::text COLLATE "C") AS k FROM pg_attribute
                        WHERE attrelid = 'app.default_margin'::regclass AND attnum > 0 AND NOT attisdropped) z
         WHERE k IS DISTINCT FROM 'created_at,created_by,delete_reason,deleted_at,deleted_by,effective_from,id,percent_bp,updated_at,updated_by'));
SELECT pg_temp.uji_nol('A6.9 percent_bp dan effective_from wajib dan tanpa nilai bawaan kolom',
  ARRAY(SELECT attname::text FROM pg_attribute
         WHERE attrelid = 'app.default_margin'::regclass AND attname IN ('percent_bp','effective_from') AND (atthasdef OR NOT attnotnull)));
SELECT pg_temp.uji_nol('A6.9 CHECK dan UQ sasaran FK komposit persis',
  ARRAY(SELECT x FROM (VALUES
      ('ck_default_margin_percent_bp', 'CHECK (((percent_bp >= 0) AND (percent_bp <= 10000)))'),
      ('uq_default_margin_id_percent_bp', 'UNIQUE (id, percent_bp)')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.default_margin'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('A6.9 index unik parsial satu default per waktu berlaku (§0.8 butir 3)',
  ARRAY(SELECT coalesce(pg_get_indexdef(to_regclass('app.uqp_default_margin_effective_from')), '<tidak ada>')
         WHERE pg_get_indexdef(to_regclass('app.uqp_default_margin_effective_from'))
               IS DISTINCT FROM 'CREATE UNIQUE INDEX uqp_default_margin_effective_from ON app.default_margin USING btree (effective_from) WHERE (deleted_at IS NULL)'));
-- Nilai awal keputusan user (`[USER]` 2026-12-06 "gunakan margin default sebesar 5%", "1B 2A"): tepat satu baris 500 bp
-- yang sudah berlaku, tanpa aktor dan tanpa hapus lunak.
SELECT pg_temp.uji_nol('A6.9 nilai awal tepat satu baris 500 bp yang berlaku (KEPUTUSAN-1311)',
  ARRAY(SELECT z.k FROM (SELECT format('%s:%s:%s:%s', count(*), string_agg(percent_bp::text, ','),
                                       bool_and(effective_from <= now()),
                                       bool_and(deleted_at IS NULL AND created_by IS NULL)) AS k
                           FROM app.default_margin) z
         WHERE z.k IS DISTINCT FROM '1:500:t:t'));

BEGIN;
DO $$
DECLARE
  c record;
  kelas text := $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,tax_rate,default_margin,consent_text_version}')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('T-06 DELETE margin default untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.default_margin TO rs_app', kelas, 'T-06 default_margin .*lebih rs_app:DELETE'),
      ('T-08 trigger kunci margin default berlaku dilepas', 'DROP TRIGGER tg_default_margin_effective_lock ON app.default_margin', kelas, 'T-08 default_margin'),
      ('T-08 trigger larangan tanggal mundur margin default dilepas', 'DROP TRIGGER tg_default_margin_no_backdate ON app.default_margin', kelas, 'T-08 default_margin'),
      ('T-08 default_margin tidak terdaftar sebagai pola berlaku-mulai', 'SELECT 1',
       $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,tax_rate,consent_text_version}')$q$,
       'T-08 default_margin: kolom effective_from tetapi tidak terdaftar')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

SELECT pg_temp.uji_boleh('A6.9 rs_api menjadwalkan margin default mendatang (nilai sintetis)', 'rs_api',
  'INSERT INTO app.default_margin (id, percent_bp, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a6901'', 0, now() + interval ''1 day''), '
  || '(''00000000-0000-7000-8000-0000000a6902'', 10000, now() + interval ''2 days'')', 2);
SELECT pg_temp.uji_boleh('A6.9 margin default mendatang boleh diubah selama belum berlaku', 'rs_api',
  'UPDATE app.default_margin SET percent_bp = 700, updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6901''', 1);
SELECT pg_temp.uji_boleh('A6.9 margin default mendatang boleh dibatalkan (hapus lunak)', 'rs_api',
  'UPDATE app.default_margin SET deleted_at = now(), delete_reason = ''batal'' WHERE id = ''00000000-0000-7000-8000-0000000a6902''', 1);
SELECT pg_temp.uji_boleh('A6.9 pekerja privasi dapat membaca margin default (kelas M)', 'rs_privacy_worker_login',
  'SELECT id FROM app.default_margin', 3);

SELECT pg_temp.uji_tolak('A6.9 NEG margin default negatif', 'rs_api',
  'INSERT INTO app.default_margin (id, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6910'', -1, now() + interval ''3 days'')',
  '23514', 'ck_default_margin_percent_bp');
SELECT pg_temp.uji_tolak('A6.9 NEG margin default di atas 100%', 'rs_api',
  'INSERT INTO app.default_margin (id, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6910'', 10001, now() + interval ''3 days'')',
  '23514', 'ck_default_margin_percent_bp');
SELECT pg_temp.uji_tolak('A6.9 NEG margin default NULL (NOT NULL, tanpa bawaan)', 'rs_api',
  'INSERT INTO app.default_margin (id, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6910'', now() + interval ''3 days'')',
  '23502', 'percent_bp');
SELECT pg_temp.uji_tolak('A6.9 NEG hapus lunak tanpa alasan', 'rs_api',
  'UPDATE app.default_margin SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6901''',
  '23514', 'ck_default_margin_soft_delete');
SELECT pg_temp.uji_tolak('A6.9 NEG aktor tidak dikenal (created_by)', 'rs_api',
  'INSERT INTO app.default_margin (id, created_by, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6910'', ''00000000-0000-7000-8000-00000000dead'', 1, now() + interval ''3 days'')',
  '23503', 'fk_default_margin_created_by');
SELECT pg_temp.uji_tolak('A6.9 NEG dua margin default dengan waktu berlaku sama', 'rs_api',
  'INSERT INTO app.default_margin (id, percent_bp, effective_from) SELECT ''00000000-0000-7000-8000-0000000a6910'', 1, effective_from FROM app.default_margin WHERE id = ''00000000-0000-7000-8000-0000000a6901''',
  '23505', 'uqp_default_margin_effective_from');
SELECT pg_temp.uji_tolak('A6.9 NEG margin default berlaku (nilai awal) tidak dapat diubah (AB-17)', 'rs_api',
  'UPDATE app.default_margin SET percent_bp = 900 WHERE id = ''01a24ad3-e3d0-7a62-abeb-71b5790968a8''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A6.9 NEG margin default berlaku tidak dapat dihapus lunak', 'rs_api',
  'UPDATE app.default_margin SET deleted_at = now(), delete_reason = ''x'' WHERE id = ''01a24ad3-e3d0-7a62-abeb-71b5790968a8''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A6.9 NEG margin default bertanggal mundur', 'rs_api',
  'INSERT INTO app.default_margin (id, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6910'', 1, now() - interval ''1 day'')',
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('A6.9 NEG DELETE margin default untuk rs_api', 'rs_api',
  'DELETE FROM app.default_margin WHERE id = ''00000000-0000-7000-8000-0000000a6901''', '42501', 'permission denied for table default_margin');
SELECT pg_temp.uji_tolak('A6.9 NEG pekerja privasi mengubah margin default', 'rs_privacy_worker_login',
  'UPDATE app.default_margin SET percent_bp = 1 WHERE id = ''00000000-0000-7000-8000-0000000a6901''', '42501', 'permission denied for table default_margin');
SELECT pg_temp.uji_tolak('A6.9 NEG relay audit membaca margin default', 'rs_audit_relay_login',
  'SELECT id FROM app.default_margin', '42501', 'permission denied for table default_margin');
ROLLBACK;

DO $$
BEGIN
  IF (SELECT count(*) FROM app.default_margin) <> 1 THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a6 bagian 3: data uji margin default tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a6 bagian 3: hanya nilai awal margin default (ROLLBACK)';
END $$;

-- 4. A6.3 business_parameter (M berlaku-mulai; migrasi 20261210810000; US-812 AC1-AC3): parameter bisnis PB-01-PB-10
-- dan PB-15-PB-20. Struktur, nilai awal PRD §3.7 (20 baris), definisi per parameter (lingkup dan satuan), perilaku.
SELECT pg_temp.uji_nol('A6.3 business_parameter: komentar kelas, index persis, hak persis, trigger berlaku-mulai',
  ARRAY(SELECT x FROM (
    SELECT format('komentar: %s', coalesce(obj_description('app.business_parameter'::regclass, 'pg_class'), '<tidak ada>')) AS x
     WHERE obj_description('app.business_parameter'::regclass, 'pg_class') IS DISTINCT FROM 'class:M module:platform'
    UNION ALL
    SELECT pg_temp.uji_indeks('app.business_parameter', ARRAY[
      'CREATE UNIQUE INDEX pk_business_parameter ON app.business_parameter USING btree (id)',
      'CREATE UNIQUE INDEX uqp_business_parameter_param_code_scope_key_effective_from ON app.business_parameter USING btree (param_code, scope_key, effective_from) WHERE (deleted_at IS NULL)',
      -- Sasaran FK komposit order_parameter_snapshot (TD-1312, migrasi 20261224820000).
      'CREATE UNIQUE INDEX uq_business_parameter_id_definition_value ON app.business_parameter USING btree (id, param_code, scope_key, value_number, unit)'])
    UNION ALL
    SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
      FROM (SELECT string_agg(CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type,
                              ',' ORDER BY (CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type) COLLATE "C") AS k
              FROM pg_class c, aclexplode(c.relacl) g
             WHERE c.oid = 'app.business_parameter'::regclass AND g.grantee <> c.relowner) a
     WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
    UNION ALL
    SELECT format('hak per kolom %s', attname) FROM pg_attribute
     WHERE attrelid = 'app.business_parameter'::regclass AND attnum > 0 AND attacl IS NOT NULL
    UNION ALL
    SELECT format('trigger: %s', coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '<tanpa trigger>'))
      FROM pg_trigger WHERE tgrelid = 'app.business_parameter'::regclass AND NOT tgisinternal
    HAVING coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '')
           IS DISTINCT FROM 'tg_business_parameter_effective_lock,tg_business_parameter_no_backdate'
    UNION ALL
    SELECT format('kolom wajib/tanpa bawaan: %s', attname) FROM pg_attribute
     WHERE attrelid = 'app.business_parameter'::regclass
       AND attname IN ('param_code','scope_key','value_number','unit','effective_from') AND (atthasdef OR NOT attnotnull)
  ) t));
-- Nilai awal PRD §3.7 (DD A6.3): tepat 20 baris berlaku, tanpa aktor dan tanpa hapus lunak, satu per parameter dan
-- lingkup. Angka diperiksa di sini sebagai salinan teks PRD, bukan ditetapkan di kode.
SELECT pg_temp.uji_nol('A6.3 nilai awal persis PRD §3.7 (20 baris berlaku, tanpa aktor)',
  ARRAY(SELECT coalesce(z.k, '<kosong>') FROM (
          SELECT string_agg(format('%s/%s=%s %s', param_code, scope_key, value_number, unit), ';'
                            ORDER BY param_code, scope_key) AS k,
                 bool_and(effective_from <= now() AND deleted_at IS NULL AND created_by IS NULL) AS ok
            FROM app.business_parameter) z
         WHERE z.k IS DISTINCT FROM
           'pb_01/clinic_registration=24 hour;pb_01/consultation=24 hour;pb_01/home_visit=24 hour;pb_01/lab_registration=24 hour;'
           || 'pb_02/=15 minute;pb_03/=15 minute;pb_04/=48 hour;pb_05/=3 workday;pb_06/=24 hour;pb_07/=30 minute;'
           || 'pb_08/reminder_1=24 hour;pb_08/reminder_2=1 hour;pb_09/=30 day;pb_10/=3 count;pb_15/=48 hour;pb_16/=1 workday;'
           || 'pb_17/=48 hour;pb_18/=7 day;pb_19/=48 hour;pb_20/=3 workday'
            OR z.ok IS NOT TRUE));

BEGIN;
SELECT pg_temp.uji_boleh('A6.3 rs_api menjadwalkan nilai mendatang (nilai sintetis)', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a6301'', ''pb_02'', '''', 20, ''minute'', now() + interval ''1 day''), '
  || '(''00000000-0000-7000-8000-0000000a6302'', ''pb_01'', ''home_visit'', 12, ''hour'', now() + interval ''2 days'')', 2);
SELECT pg_temp.uji_boleh('A6.3 nilai mendatang boleh dibatalkan (hapus lunak dengan alasan)', 'rs_api',
  'UPDATE app.business_parameter SET deleted_at = now(), delete_reason = ''batal'' WHERE id = ''00000000-0000-7000-8000-0000000a6302''', 1);
SELECT pg_temp.uji_boleh('A6.3 pekerja privasi dapat membaca parameter (kelas M)', 'rs_privacy_worker_login',
  'SELECT id FROM app.business_parameter', 22);

SELECT pg_temp.uji_tolak('A6.3 NEG nilai nol (US-812 AC3)', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', 0, ''minute'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_value_number');
SELECT pg_temp.uji_tolak('A6.3 NEG nilai negatif (US-812 AC3)', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', -1, ''minute'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_value_number');
SELECT pg_temp.uji_tolak('A6.3 NEG nilai kosong (NOT NULL, tanpa bawaan)', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', ''minute'', now() + interval ''3 days'')',
  '23502', 'value_number');
SELECT pg_temp.uji_tolak('A6.3 NEG kode di luar PB-01-PB-10/PB-15-PB-20 (PB-14 di document_requirement)', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_14'', '''', 1, ''count'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_(param_code|definition)');
SELECT pg_temp.uji_tolak('A6.3 NEG satuan tidak sesuai definisi (PB-02 menit, bukan jam)', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', 1, ''hour'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_definition');
SELECT pg_temp.uji_tolak('A6.3 NEG PB-01 tanpa lingkup jenis layanan', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_01'', '''', 1, ''hour'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_definition');
SELECT pg_temp.uji_tolak('A6.3 NEG lingkup pada parameter tanpa lingkup', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_09'', ''reminder_1'', 1, ''day'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_definition');
SELECT pg_temp.uji_tolak('A6.3 NEG satuan di luar daftar', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', 1, ''second'', now() + interval ''3 days'')',
  '23514', 'ck_business_parameter_(unit|definition)');
SELECT pg_temp.uji_tolak('A6.3 NEG hapus lunak tanpa alasan', 'rs_api',
  'UPDATE app.business_parameter SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6301''',
  '23514', 'ck_business_parameter_soft_delete');
SELECT pg_temp.uji_tolak('A6.3 NEG dua nilai dengan waktu berlaku sama untuk parameter dan lingkup yang sama', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) SELECT ''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', 25, ''minute'', effective_from FROM app.business_parameter WHERE id = ''00000000-0000-7000-8000-0000000a6301''',
  '23505', 'uqp_business_parameter_param_code_scope_key_effective_from');
SELECT pg_temp.uji_tolak('A6.3 NEG nilai berlaku (nilai awal) tidak dapat diubah (AB-17)', 'rs_api',
  'UPDATE app.business_parameter SET value_number = 99 WHERE id = ''01a26051-d054-73b0-ae95-ef25053e9b9e''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A6.3 NEG nilai berlaku tidak dapat dihapus lunak', 'rs_api',
  'UPDATE app.business_parameter SET deleted_at = now(), delete_reason = ''x'' WHERE id = ''01a26051-d054-73b0-ae95-ef25053e9b9e''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A6.3 NEG nilai bertanggal mundur', 'rs_api',
  'INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6310'', ''pb_02'', '''', 1, ''minute'', now() - interval ''1 day'')',
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('A6.3 NEG DELETE parameter untuk rs_api', 'rs_api',
  'DELETE FROM app.business_parameter WHERE id = ''00000000-0000-7000-8000-0000000a6301''', '42501', 'permission denied for table business_parameter');
SELECT pg_temp.uji_tolak('A6.3 NEG pekerja privasi mengubah parameter', 'rs_privacy_worker_login',
  'UPDATE app.business_parameter SET value_number = 1 WHERE id = ''00000000-0000-7000-8000-0000000a6301''', '42501', 'permission denied for table business_parameter');
SELECT pg_temp.uji_tolak('A6.3 NEG relay audit membaca parameter', 'rs_audit_relay_login',
  'SELECT id FROM app.business_parameter', '42501', 'permission denied for table business_parameter');
ROLLBACK;

DO $$
BEGIN
  IF (SELECT count(*) FROM app.business_parameter) <> 20 THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a6 bagian 4: data uji parameter bisnis tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a6 bagian 4: hanya nilai awal parameter bisnis (ROLLBACK)';
END $$;

-- 5. A6.2 partner_fee_rule (M berlaku-mulai; migrasi 20261211300000; US-810 AC1): biaya rekanan klinik dan lab (PB-12).
-- Struktur, tanpa nilai awal (nilai dan cara penagihan [TIDAK DIKETAHUI], PT-17, AB-24), perilaku.
SELECT pg_temp.uji_nol('A6.2 partner_fee_rule: komentar kelas, index persis, hak persis, trigger berlaku-mulai, kolom',
  ARRAY(SELECT x FROM (
    SELECT format('komentar: %s', coalesce(obj_description('app.partner_fee_rule'::regclass, 'pg_class'), '<tidak ada>')) AS x
     WHERE obj_description('app.partner_fee_rule'::regclass, 'pg_class') IS DISTINCT FROM 'class:M module:katalog'
    UNION ALL
    SELECT pg_temp.uji_indeks('app.partner_fee_rule', ARRAY[
      'CREATE UNIQUE INDEX pk_partner_fee_rule ON app.partner_fee_rule USING btree (id)',
      'CREATE UNIQUE INDEX uqp_partner_fee_rule_partner_id_effective_from ON app.partner_fee_rule USING btree (partner_id, effective_from) WHERE (deleted_at IS NULL)'])
    UNION ALL
    SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
      FROM (SELECT string_agg(CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type,
                              ',' ORDER BY (CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type) COLLATE "C") AS k
              FROM pg_class c, aclexplode(c.relacl) g
             WHERE c.oid = 'app.partner_fee_rule'::regclass AND g.grantee <> c.relowner) a
     WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
    UNION ALL
    SELECT format('hak per kolom %s', attname) FROM pg_attribute
     WHERE attrelid = 'app.partner_fee_rule'::regclass AND attnum > 0 AND attacl IS NOT NULL
    UNION ALL
    SELECT format('trigger: %s', coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '<tanpa trigger>'))
      FROM pg_trigger WHERE tgrelid = 'app.partner_fee_rule'::regclass AND NOT tgisinternal
    HAVING coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '')
           IS DISTINCT FROM 'tg_partner_fee_rule_effective_lock,tg_partner_fee_rule_no_backdate'
    UNION ALL
    SELECT format('kolom: %s', k) FROM (SELECT string_agg(attname::text, ',' ORDER BY attname::text COLLATE "C") AS k FROM pg_attribute
                        WHERE attrelid = 'app.partner_fee_rule'::regclass AND attnum > 0 AND NOT attisdropped) z
     WHERE k IS DISTINCT FROM 'amount_idr,created_at,created_by,delete_reason,deleted_at,deleted_by,effective_from,fee_type,id,partner_id,updated_at,updated_by'
    UNION ALL
    SELECT format('kolom wajib/tanpa bawaan: %s', attname) FROM pg_attribute
     WHERE attrelid = 'app.partner_fee_rule'::regclass
       AND attname IN ('partner_id','fee_type','effective_from') AND (atthasdef OR NOT attnotnull)
    UNION ALL
    SELECT format('amount_idr bawaan: %s', attname) FROM pg_attribute
     WHERE attrelid = 'app.partner_fee_rule'::regclass AND attname = 'amount_idr' AND atthasdef
    UNION ALL
    SELECT x FROM (VALUES
        ('ck_partner_fee_rule_fee_type', 'CHECK ((fee_type = ANY (ARRAY[''none''::text, ''monthly_subscription''::text, ''per_registration''::text])))'),
        ('ck_partner_fee_rule_amount_idr', 'CHECK (((amount_idr IS NULL) OR ((amount_idr >= 0) AND (amount_idr <= ''999999999999''::bigint))))'),
        ('ck_partner_fee_rule_type_amount', 'CHECK (((fee_type = ''none''::text) = (amount_idr IS NULL)))'),
        ('fk_partner_fee_rule_partner_id', 'FOREIGN KEY (partner_id) REFERENCES app.partner(id)')) v(n, def),
      LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                 FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.partner_fee_rule'::regclass) z
     WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
  ) t));
-- Biaya rekanan diisi Keuangan: migrasi tidak boleh mengisi nilai awal (nilai [TIDAK DIKETAHUI], PT-17).
SELECT pg_temp.uji_nol('A6.2 tanpa nilai awal biaya rekanan (tidak ada angka karangan)',
  ARRAY(SELECT id::text FROM app.partner_fee_rule));

BEGIN;
DO $$
DECLARE
  c record;
  kelas text := $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,tax_rate,default_margin,partner_fee_rule,consultation_rate,business_parameter,payment_method_fee,retention_policy,consent_text_version,partner_corporate_agreement,partner_tax_profile,platform_tax_profile,corporate_fee_tax_treatment}')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('T-06 DELETE biaya rekanan untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.partner_fee_rule TO rs_app', kelas, 'T-06 partner_fee_rule .*lebih rs_app:DELETE'),
      ('T-08 trigger kunci biaya rekanan berlaku dilepas', 'DROP TRIGGER tg_partner_fee_rule_effective_lock ON app.partner_fee_rule', kelas, 'T-08 partner_fee_rule'),
      ('T-08 trigger larangan tanggal mundur biaya rekanan dilepas', 'DROP TRIGGER tg_partner_fee_rule_no_backdate ON app.partner_fee_rule', kelas, 'T-08 partner_fee_rule')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

SELECT pg_temp.uji_boleh('A6.2 rs_api mendaftarkan klinik sintetis untuk uji biaya rekanan', 'rs_api',
  'INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a6201'', ''PT Klinik Biaya Sintetis'', ''Klinik Biaya Sintetis'', ''clinic'', ''Jl. Uji 3'', ''DKI Jakarta'', ''Jakarta Barat'', ''Asia/Jakarta'', ''own_system'', ''active'', ''active'', now())', 1);
SELECT pg_temp.uji_boleh('A6.2 rs_api mengisi biaya berlaku segera dan mendatang untuk ketiga jenis (nilai sintetis)', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, amount_idr, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a6211'', ''00000000-0000-7000-8000-0000000a6201'', ''monthly_subscription'', 0, now()), '
  || '(''00000000-0000-7000-8000-0000000a6212'', ''00000000-0000-7000-8000-0000000a6201'', ''per_registration'', 999999999999, now() + interval ''1 day''), '
  || '(''00000000-0000-7000-8000-0000000a6213'', ''00000000-0000-7000-8000-0000000a6201'', ''none'', NULL, now() + interval ''2 days'')', 3);
SELECT pg_temp.uji_boleh('A6.2 biaya mendatang boleh dibatalkan (hapus lunak dengan alasan)', 'rs_api',
  'UPDATE app.partner_fee_rule SET deleted_at = now(), delete_reason = ''batal'' WHERE id = ''00000000-0000-7000-8000-0000000a6213''', 1);
SELECT pg_temp.uji_boleh('A6.2 pekerja privasi dapat membaca biaya rekanan (kelas M)', 'rs_privacy_worker_login',
  'SELECT id FROM app.partner_fee_rule', 3);

SELECT pg_temp.uji_tolak('A6.2 NEG jenis di luar daftar', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, amount_idr, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-0000000a6201'', ''percent'', 1, now() + interval ''3 days'')',
  '23514', 'ck_partner_fee_rule_fee_type');
SELECT pg_temp.uji_tolak('A6.2 NEG jenis none dengan nominal', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, amount_idr, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-0000000a6201'', ''none'', 0, now() + interval ''3 days'')',
  '23514', 'ck_partner_fee_rule_type_amount');
SELECT pg_temp.uji_tolak('A6.2 NEG jenis berbayar tanpa nominal (bukan nol diam-diam)', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-0000000a6201'', ''monthly_subscription'', now() + interval ''3 days'')',
  '23514', 'ck_partner_fee_rule_type_amount');
SELECT pg_temp.uji_tolak('A6.2 NEG nominal negatif', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, amount_idr, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-0000000a6201'', ''per_registration'', -1, now() + interval ''3 days'')',
  '23514', 'ck_partner_fee_rule_amount_idr');
SELECT pg_temp.uji_tolak('A6.2 NEG nominal di atas batas Rupiah audit', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, amount_idr, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-0000000a6201'', ''per_registration'', 1000000000000, now() + interval ''3 days'')',
  '23514', 'ck_partner_fee_rule_amount_idr');
SELECT pg_temp.uji_tolak('A6.2 NEG rekanan tidak dikenal', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-00000000dead'', ''none'', now() + interval ''3 days'')',
  '23503', 'fk_partner_fee_rule_partner_id');
SELECT pg_temp.uji_tolak('A6.2 NEG hapus lunak tanpa alasan', 'rs_api',
  'UPDATE app.partner_fee_rule SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a6212''',
  '23514', 'ck_partner_fee_rule_soft_delete');
SELECT pg_temp.uji_tolak('A6.2 NEG dua biaya dengan waktu berlaku sama untuk rekanan yang sama', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, effective_from) SELECT ''00000000-0000-7000-8000-0000000a6220'', partner_id, ''none'', effective_from FROM app.partner_fee_rule WHERE id = ''00000000-0000-7000-8000-0000000a6212''',
  '23505', 'uqp_partner_fee_rule_partner_id_effective_from');
SELECT pg_temp.uji_tolak('A6.2 NEG biaya berlaku tidak dapat diubah (AB-17)', 'rs_api',
  'UPDATE app.partner_fee_rule SET amount_idr = 5 WHERE id = ''00000000-0000-7000-8000-0000000a6211''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A6.2 NEG biaya berlaku tidak dapat dihapus lunak', 'rs_api',
  'UPDATE app.partner_fee_rule SET deleted_at = now(), delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a6211''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A6.2 NEG biaya bertanggal mundur', 'rs_api',
  'INSERT INTO app.partner_fee_rule (id, partner_id, fee_type, effective_from) VALUES (''00000000-0000-7000-8000-0000000a6220'', ''00000000-0000-7000-8000-0000000a6201'', ''none'', now() - interval ''1 day'')',
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('A6.2 NEG DELETE biaya rekanan untuk rs_api', 'rs_api',
  'DELETE FROM app.partner_fee_rule WHERE id = ''00000000-0000-7000-8000-0000000a6212''', '42501', 'permission denied for table partner_fee_rule');
SELECT pg_temp.uji_tolak('A6.2 NEG pekerja privasi mengubah biaya rekanan', 'rs_privacy_worker_login',
  'UPDATE app.partner_fee_rule SET amount_idr = 1 WHERE id = ''00000000-0000-7000-8000-0000000a6212''', '42501', 'permission denied for table partner_fee_rule');
SELECT pg_temp.uji_tolak('A6.2 NEG relay audit membaca biaya rekanan', 'rs_audit_relay_login',
  'SELECT id FROM app.partner_fee_rule', '42501', 'permission denied for table partner_fee_rule');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner_fee_rule) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a6 bagian 5: data uji biaya rekanan tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a6 bagian 5: tidak ada data uji biaya rekanan tersisa (ROLLBACK)';
END $$;
