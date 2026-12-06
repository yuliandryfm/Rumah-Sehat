-- db/test/tabel-app-a5.sql: test tabel katalog C8 (CR-047, KEPUTUSAN-548) di database ruang_sehat: partner (A5.1),
-- margin_rule (A6.1), service_type (A7.8), partner_service_offer (A7.9), partner_service_price (A7.10), semuanya kelas M.
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus
-- (komentar kelas, hak tabel persis tanpa DELETE, kolom anonymize, trigger, CHECK) dan perilaku dengan role sungguhan
-- (positif dan negatif, SQLSTATE dan pesan). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, §0.8, A5.1, A6.1, A7.8-A7.10; docs/05-physical-schema.md §1, §4.1,
-- §4.11, §12 (T-06, T-07, T-08); ADR-003, ADR-015; review DBA dan keamanan C8 (KEPUTUSAN-570, KEPUTUSAN-571).

-- 1. Struktur.
SELECT pg_temp.uji_nol('C8 komentar kelas: lima tabel kelas M modul katalog',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('partner'), ('margin_rule'), ('service_type'), ('partner_service_offer'), ('partner_service_price')) v(t)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM 'class:M module:katalog'));
SELECT pg_temp.uji_nol('C8 kolom anonymize hanya partner.contact_phone dan partner.contact_email; tanpa kolom *_enc/*_bidx',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.partner'::regclass, 'app.margin_rule'::regclass, 'app.service_type'::regclass,
                            'app.partner_service_offer'::regclass, 'app.partner_service_price'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND ((col_description(attrelid, attnum) IS NOT NULL
                 AND NOT (attrelid = 'app.partner'::regclass AND attname IN ('contact_phone', 'contact_email')))
                OR (attrelid = 'app.partner'::regclass AND attname IN ('contact_phone', 'contact_email')
                    AND col_description(attrelid, attnum) IS DISTINCT FROM 'anonymize')
                OR attname ~ '(_enc|_bidx|_bidx_key_version)$')));
SELECT pg_temp.uji_nol('C8 hak tabel persis (M: rs_app S,I,U + pekerja privasi S); tanpa DELETE, relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('partner'), ('margin_rule'), ('service_type'), ('partner_service_offer'), ('partner_service_price')) v(t)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'));
SELECT pg_temp.uji_nol('C8 hak per kolom: hanya pekerja privasi UPDATE (contact_phone, contact_email, anonymized_at, updated_at, updated_by) di partner',
  ARRAY(SELECT format('%s.%s: %s', att.attrelid::regclass, att.attname, att.attacl::text) FROM pg_attribute att
         WHERE att.attrelid IN ('app.partner'::regclass, 'app.margin_rule'::regclass, 'app.service_type'::regclass,
                                'app.partner_service_offer'::regclass, 'app.partner_service_price'::regclass)
           AND att.attnum > 0 AND att.attacl IS NOT NULL
           AND NOT (att.attrelid = 'app.partner'::regclass
                    AND att.attname IN ('contact_phone', 'contact_email', 'anonymized_at', 'updated_at', 'updated_by')
                    AND (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY 1)
                           FROM aclexplode(att.attacl) x WHERE x.grantee <> (SELECT relowner FROM pg_class WHERE oid = att.attrelid))
                        = 'rs_privacy_worker:UPDATE')));
SELECT pg_temp.uji_nol('C8 trigger persis per tabel (berlaku-mulai untuk margin dan harga; kolom identitas untuk pilihan layanan dan jenis layanan)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<tanpa trigger>'))
          FROM (VALUES
            ('partner', NULL),
            ('margin_rule', 'tg_margin_rule_effective_lock,tg_margin_rule_no_backdate'),
            ('service_type', 'tg_service_type_immutable_code'),
            ('partner_service_offer', 'tg_partner_service_offer_immutable_ids'),
            ('partner_service_price', 'tg_partner_service_price_effective_lock,tg_partner_service_price_no_backdate')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('C8 trigger aktif (tidak dinonaktifkan)',
  ARRAY(SELECT tgrelid::regclass || '.' || tgname FROM pg_trigger
         WHERE tgrelid IN ('app.margin_rule'::regclass, 'app.service_type'::regclass,
                           'app.partner_service_offer'::regclass, 'app.partner_service_price'::regclass)
           AND NOT tgisinternal AND tgenabled <> 'O'));
SELECT pg_temp.uji_nol('C8 batas harga dan margin di CHECK (0..999999999999)',
  ARRAY(SELECT x FROM (VALUES
      ('app.partner_service_price', 'ck_partner_service_price_price_idr', 'CHECK (((price_idr >= 0) AND (price_idr <= ''999999999999''::bigint)))'),
      ('app.margin_rule', 'ck_margin_rule_fixed_idr', 'CHECK (((fixed_idr IS NULL) OR ((fixed_idr >= 0) AND (fixed_idr <= ''999999999999''::bigint))))'),
      ('app.margin_rule', 'ck_margin_rule_percent_bp', 'CHECK (((percent_bp IS NULL) OR ((percent_bp >= 0) AND (percent_bp <= 10000))))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));

SELECT pg_temp.uji_nol('CR-047 P1 service_type.tax_treatment: text NULL tanpa nilai bawaan, CHECK persis (KEPUTUSAN-1140)',
  ARRAY(SELECT x FROM (VALUES
      ((SELECT format('%s null=%s default=%s', format_type(atttypid, atttypmod), NOT attnotnull, atthasdef)
          FROM pg_attribute WHERE attrelid = 'app.service_type'::regclass AND attname = 'tax_treatment' AND NOT attisdropped),
       'text null=t default=f'),
      ((SELECT pg_get_constraintdef(oid) FROM pg_constraint
         WHERE conrelid = 'app.service_type'::regclass AND conname = 'ck_service_type_tax_treatment'),
       'CHECK (((tax_treatment IS NULL) OR (tax_treatment = ANY (ARRAY[''taxable''::text, ''exempt''::text]))))')) v(dapat, harap),
        LATERAL (SELECT format('%s <> %s', coalesce(v.dapat, '<tidak ada>'), v.harap) AS x) z
         WHERE v.dapat IS DISTINCT FROM v.harap));

-- 2. Negatif atas pemeriksa kelas, lalu perilaku. Semua di-ROLLBACK.
BEGIN;
DO $$
DECLARE
  c record;
  kelas text := $q$SELECT pg_temp.uji_kelas_app('app', '{margin_rule,partner_service_price,default_margin,consent_text_version}')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('T-06 DELETE harga untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.partner_service_price TO rs_app', kelas, 'T-06 partner_service_price .*lebih rs_app:DELETE'),
      ('T-06 DELETE rekanan untuk rs_app', 'GRANT DELETE ON app.partner TO rs_app', kelas, 'T-06 partner .*lebih rs_app:DELETE'),
      ('T-06 UPDATE jenis layanan untuk pekerja privasi', 'GRANT UPDATE ON app.service_type TO rs_privacy_worker', kelas, 'T-06 service_type .*lebih rs_privacy_worker:UPDATE'),
      ('T-07 UPDATE kolom non-anonymize rekanan untuk pekerja privasi', 'GRANT UPDATE (legal_name) ON app.partner TO rs_privacy_worker', kelas, 'T-07 partner'),
      ('T-08 trigger kunci harga berlaku dilepas', 'DROP TRIGGER tg_partner_service_price_effective_lock ON app.partner_service_price', kelas, 'T-08 partner_service_price')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

-- Positif oleh rs_api (role runtime).
SELECT pg_temp.uji_boleh('C8 rs_api mendaftarkan rekanan menunggu verifikasi', 'rs_api',
  'INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at, contact_phone, contact_email) VALUES '
  || '(''00000000-0000-7000-8000-0000000a5001'', ''PT Lab Sintetis'', ''Lab Sintetis'', ''lab'', ''Jl. Uji 1'', ''DKI Jakarta'', ''Jakarta Selatan'', ''Asia/Jakarta'', ''own_system'', ''pending_verification'', ''not_started'', now(), ''0210000001'', ''lab@contoh.invalid''), '
  || '(''00000000-0000-7000-8000-0000000a5002'', ''PT Klinik Sintetis'', ''Klinik Sintetis'', ''clinic'', ''Jl. Uji 2'', ''DKI Jakarta'', ''Jakarta Pusat'', ''Asia/Jakarta'', ''rme_minimal'', ''active'', ''active'', now(), NULL, NULL)', 2);
SELECT pg_temp.uji_boleh('C8 rs_api mengaktifkan rekanan dan menghapus lunak dengan alasan (ADR-003)', 'rs_api',
  'UPDATE app.partner SET lifecycle_status = ''active'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a5001''', 1);
SELECT pg_temp.uji_boleh('C8 pekerja privasi menganonimkan kontak rekanan (kolom anonymize + anonymized_at)', 'rs_privacy_worker_login',
  'UPDATE app.partner SET contact_phone = NULL, contact_email = NULL, anonymized_at = now(), updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a5001''', 1);
SELECT pg_temp.uji_boleh('C8 rs_api mengisi margin persen dan margin nominal rekanan lain (berlaku segera)', 'rs_api',
  'INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a5011'', ''00000000-0000-7000-8000-0000000a5001'', ''percent'', 1000, NULL, now()), '
  || '(''00000000-0000-7000-8000-0000000a5012'', ''00000000-0000-7000-8000-0000000a5002'', ''fixed'', NULL, 999999999999, now())', 2);
SELECT pg_temp.uji_boleh('C8 rs_api membuat jenis layanan, pilihan layanan, dan harga (segera dan mendatang)', 'rs_api',
  'WITH st AS (INSERT INTO app.service_type (id, code, name, package_kind) VALUES (''00000000-0000-7000-8000-0000000a5021'', ''mcu_uji'', ''MCU uji'', ''mass_mcu'') RETURNING id), '
  || 'o AS (INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) SELECT ''00000000-0000-7000-8000-0000000a5031'', ''00000000-0000-7000-8000-0000000a5001'', id, true FROM st RETURNING id) '
  || 'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES '
  || '(''00000000-0000-7000-8000-0000000a5041'', ''00000000-0000-7000-8000-0000000a5031'', 100000, 10, 50, now()), '
  || '(''00000000-0000-7000-8000-0000000a5042'', ''00000000-0000-7000-8000-0000000a5031'', 120000, 10, 50, now() + interval ''1 day'')', 2);
SELECT pg_temp.uji_boleh('C8 harga mendatang boleh dibatalkan (hapus lunak) selama belum berlaku', 'rs_api',
  'UPDATE app.partner_service_price SET deleted_at = now(), delete_reason = ''batal'' WHERE id = ''00000000-0000-7000-8000-0000000a5042''', 1);
SELECT pg_temp.uji_boleh('C8 on-site, nama, dan hapus lunak pilihan layanan serta jenis layanan boleh diubah', 'rs_api',
  'UPDATE app.partner_service_offer SET onsite_available = false, updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a5031''', 1);
SELECT pg_temp.uji_boleh('C8 rs_api mengubah nama jenis layanan', 'rs_api',
  'UPDATE app.service_type SET name = ''MCU uji 2'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''', 1);

-- Negatif: CHECK, unik, trigger berlaku-mulai dan kolom identitas, hak.
SELECT pg_temp.uji_tolak('C8 NEG jenis rekanan di luar daftar', 'rs_api',
  'INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES (''00000000-0000-7000-8000-0000000a5003'', ''x'', ''x'', ''bengkel'', ''x'', ''x'', ''x'', ''x'', ''own_system'', ''active'', ''active'', now())',
  '23514', 'ck_partner_partner_type');
SELECT pg_temp.uji_tolak('C8 NEG koordinat rekanan sebagian', 'rs_api',
  'UPDATE app.partner SET latitude = -6.2 WHERE id = ''00000000-0000-7000-8000-0000000a5002''',
  '23514', 'ck_partner_coordinates');
SELECT pg_temp.uji_tolak('C8 NEG DELETE rekanan untuk rs_api', 'rs_api',
  'DELETE FROM app.partner WHERE id = ''00000000-0000-7000-8000-0000000a5002''', '42501', 'permission denied for table partner');
SELECT pg_temp.uji_tolak('C8 NEG pekerja privasi mengubah nama rekanan', 'rs_privacy_worker_login',
  'UPDATE app.partner SET legal_name = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a5002''', '42501', 'permission denied for table partner');
SELECT pg_temp.uji_tolak('C8 NEG margin persen dan nominal sekaligus', 'rs_api',
  'INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5013'', ''00000000-0000-7000-8000-0000000a5002'', ''percent'', 100, 100, now() + interval ''1 day'')',
  '23514', 'ck_margin_rule_type_value');
SELECT pg_temp.uji_tolak('C8 NEG margin persen di atas 100%', 'rs_api',
  'INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5013'', ''00000000-0000-7000-8000-0000000a5002'', ''percent'', 10001, now() + interval ''1 day'')',
  '23514', 'ck_margin_rule_percent_bp');
SELECT pg_temp.uji_tolak('C8 NEG margin nominal di atas batas Rupiah', 'rs_api',
  'INSERT INTO app.margin_rule (id, partner_id, margin_type, fixed_idr, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5013'', ''00000000-0000-7000-8000-0000000a5002'', ''fixed'', 1000000000000, now() + interval ''1 day'')',
  '23514', 'ck_margin_rule_fixed_idr');
SELECT pg_temp.uji_tolak('C8 NEG margin dengan waktu berlaku ganda untuk rekanan sama', 'rs_api',
  'INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5013'', ''00000000-0000-7000-8000-0000000a5001'', ''percent'', 500, now())',
  '23505', 'uqp_margin_rule_partner_id_effective_from');
SELECT pg_temp.uji_tolak('C8 NEG margin berlaku tidak dapat diubah', 'rs_api',
  'UPDATE app.margin_rule SET percent_bp = 9000 WHERE id = ''00000000-0000-7000-8000-0000000a5011''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('C8 NEG margin bertanggal mundur', 'rs_api',
  'INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5013'', ''00000000-0000-7000-8000-0000000a5002'', ''percent'', 100, now() - interval ''1 day'')',
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('C8 NEG kode jenis layanan salah format', 'rs_api',
  'INSERT INTO app.service_type (id, code, name) VALUES (''00000000-0000-7000-8000-0000000a5022'', ''Salah-Kode'', ''x'')', '23514', 'ck_service_type_code_format');
SELECT pg_temp.uji_tolak('C8 NEG kode jenis layanan ganda yang belum dihapus', 'rs_api',
  'INSERT INTO app.service_type (id, code, name) VALUES (''00000000-0000-7000-8000-0000000a5022'', ''mcu_uji'', ''x'')', '23505', 'uqp_service_type_code');
SELECT pg_temp.uji_tolak('C8 NEG package_kind di luar daftar', 'rs_api',
  'UPDATE app.service_type SET package_kind = ''lain'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''', '23514', 'ck_service_type_package_kind');
SELECT pg_temp.uji_tolak('CR-047 P1 NEG tax_treatment di luar daftar (KEPUTUSAN-1140)', 'rs_api',
  'UPDATE app.service_type SET tax_treatment = ''zero'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''', '23514', 'ck_service_type_tax_treatment');
SELECT pg_temp.uji_tolak('CR-047 P1 NEG tax_treatment huruf besar', 'rs_api',
  'UPDATE app.service_type SET tax_treatment = ''Taxable'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''', '23514', 'ck_service_type_tax_treatment');
SELECT pg_temp.uji_boleh('CR-047 P1 rs_api menandai jenis layanan kena lalu bebas PPN (KEPUTUSAN-674)', 'rs_api',
  'UPDATE app.service_type SET tax_treatment = ''taxable'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''; '
  || 'UPDATE app.service_type SET tax_treatment = ''exempt'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''', 1);
SELECT pg_temp.uji_tolak('C8 NEG kode jenis layanan tidak dapat diubah (KEPUTUSAN-571)', 'rs_api',
  'UPDATE app.service_type SET code = ''kode_baru'' WHERE id = ''00000000-0000-7000-8000-0000000a5021''', '42501', 'immutable_column');
SELECT pg_temp.uji_tolak('C8 NEG pilihan layanan ganda untuk rekanan dan jenis yang sama', 'rs_api',
  'INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES (''00000000-0000-7000-8000-0000000a5032'', ''00000000-0000-7000-8000-0000000a5001'', ''00000000-0000-7000-8000-0000000a5021'')',
  '23505', 'uqp_partner_service_offer_partner_id_service_type_id');
SELECT pg_temp.uji_tolak('C8 NEG pilihan layanan tidak dapat dipindah ke rekanan lain (KEPUTUSAN-571)', 'rs_api',
  'UPDATE app.partner_service_offer SET partner_id = ''00000000-0000-7000-8000-0000000a5002'' WHERE id = ''00000000-0000-7000-8000-0000000a5031''', '42501', 'immutable_column');
SELECT pg_temp.uji_tolak('C8 NEG pilihan layanan tidak dapat dipindah ke jenis layanan lain (KEPUTUSAN-571)', 'rs_api',
  'INSERT INTO app.service_type (id, code, name) VALUES (''00000000-0000-7000-8000-0000000a5023'', ''lain_uji'', ''x''); '
  || 'UPDATE app.partner_service_offer SET service_type_id = ''00000000-0000-7000-8000-0000000a5023'' WHERE id = ''00000000-0000-7000-8000-0000000a5031''', '42501', 'immutable_column');
SELECT pg_temp.uji_tolak('C8 NEG harga negatif', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', -1, 10, 50, now() + interval ''2 days'')',
  '23514', 'ck_partner_service_price_price_idr');
SELECT pg_temp.uji_tolak('C8 NEG harga di atas batas Rupiah', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1000000000000, 10, 50, now() + interval ''2 days'')',
  '23514', 'ck_partner_service_price_price_idr');
SELECT pg_temp.uji_tolak('C8 NEG peserta minimum 0 (KEPUTUSAN-576)', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1, 0, 10, now() + interval ''2 days'')',
  '23514', 'ck_partner_service_price_min_participants');
SELECT pg_temp.uji_tolak('C8 NEG peserta maksimum lebih kecil dari minimum (KEPUTUSAN-576)', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1, 10, 9, now() + interval ''2 days'')',
  '23514', 'ck_partner_service_price_max_participants');
SELECT pg_temp.uji_tolak('C8 NEG peserta maksimum di atas batas 100000 (KEPUTUSAN-576)', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1, 1, 100001, now() + interval ''2 days'')',
  '23514', 'ck_partner_service_price_max_participants');
SELECT pg_temp.uji_tolak('C8 NEG peserta minimum kosong (NOT NULL)', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1, 10, now() + interval ''2 days'')',
  '23502', 'min_participants');
SELECT pg_temp.uji_tolak('C8 NEG harga dengan waktu berlaku ganda untuk pilihan layanan sama', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1, 10, 50, now())',
  '23505', 'uqp_partner_service_price_offer_id_effective_from');
SELECT pg_temp.uji_tolak('C8 NEG harga berlaku tidak dapat diubah', 'rs_api',
  'UPDATE app.partner_service_price SET price_idr = 1 WHERE id = ''00000000-0000-7000-8000-0000000a5041''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('C8 NEG harga berlaku tidak dapat dihapus lunak', 'rs_api',
  'UPDATE app.partner_service_price SET deleted_at = now(), delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a5041''', '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('C8 NEG harga bertanggal mundur', 'rs_api',
  'INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES (''00000000-0000-7000-8000-0000000a5043'', ''00000000-0000-7000-8000-0000000a5031'', 1, 10, 50, now() - interval ''1 day'')',
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('C8 NEG DELETE harga untuk rs_api', 'rs_api',
  'DELETE FROM app.partner_service_price WHERE id = ''00000000-0000-7000-8000-0000000a5041''', '42501', 'permission denied for table partner_service_price');
SELECT pg_temp.uji_tolak('C8 NEG TRUNCATE harga untuk rs_api', 'rs_api',
  'TRUNCATE app.partner_service_price', '42501', 'permission denied for table partner_service_price');
SELECT pg_temp.uji_tolak('C8 NEG pekerja privasi mengubah harga', 'rs_privacy_worker_login',
  'UPDATE app.partner_service_price SET price_idr = 1 WHERE id = ''00000000-0000-7000-8000-0000000a5041''', '42501', 'permission denied for table partner_service_price');
SELECT pg_temp.uji_tolak('C8 NEG relay audit membaca harga rekanan', 'rs_audit_relay_login',
  'SELECT id FROM app.partner_service_price', '42501', 'permission denied for table partner_service_price');
SELECT pg_temp.uji_tolak('C8 NEG rotasi kunci membaca rekanan', 'rs_key_rotation',
  'SELECT id FROM app.partner', '42501', 'permission denied for table partner');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner) OR EXISTS (SELECT 1 FROM app.margin_rule) OR EXISTS (SELECT 1 FROM app.service_type)
     OR EXISTS (SELECT 1 FROM app.partner_service_offer) OR EXISTS (SELECT 1 FROM app.partner_service_price) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a5: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a5: tidak ada data uji tersisa (ROLLBACK)';
END $$;
