-- db/test/tabel-app-a13.sql: test tabel A13 jurnal berpasangan (journal_account, journal_entry, journal_line;
-- US-803 irisan 1) di database ruang_sehat. Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan
-- kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas
-- ini memeriksa struktur khusus (komentar kelas, hak persis, trigger penolak, constraint trigger keseimbangan yang
-- ditunda) dan perilaku dengan role sungguhan (positif dan negatif, SQLSTATE dan pesan). Satu transaksi yang
-- di-ROLLBACK. Data sintetis. Pemeriksaan saat commit sungguhan ada di apps/rs-backend/tests/payment_journal_db.rs;
-- di sini constraint trigger dimajukan dengan SET CONSTRAINTS ... IMMEDIATE (perilaku SRC-1141).
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A13.1-A13.3; docs/05-physical-schema.md §4.5, §4.11, §12, §13 (a);
-- ADR-004, ADR-015 butir 4; KEPUTUSAN-700, KEPUTUSAN-701. Kolom rujukan kejadian (TD-131, migrasi 20261227300000):
-- struktur di sini, perilaku FK di db/test/tabel-app-a14-refund.sql.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A13 komentar kelas: journal_account M, journal_entry dan journal_line T, modul pembayaran',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.journal_account', 'class:M module:pembayaran'),
                       ('app.journal_entry', 'class:T module:pembayaran'),
                       ('app.journal_line', 'class:T module:pembayaran')) v(t, harap)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM harap));
SELECT pg_temp.uji_nol('A13 hak tabel persis: akun rs_app S,I,U + pekerja privasi S; kepala dan baris rs_app S,I; tanpa DELETE, TRUNCATE, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.journal_account', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'),
                       ('app.journal_entry', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.journal_line', 'rs_app:INSERT,rs_app:SELECT')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                               ',' ORDER BY 1) AS k
                               FROM pg_class c, aclexplode(c.relacl) x
                              WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A13 tanpa hak per kolom dan tanpa kolom *_enc/*_bidx/anonymize (jurnal tanpa data pribadi)',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.journal_account'::regclass, 'app.journal_entry'::regclass, 'app.journal_line'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND (attacl IS NOT NULL OR col_description(attrelid, attnum) IS NOT NULL OR attname ~ '(_enc|_bidx)$')));
SELECT pg_temp.uji_nol('A13 trigger persis per tabel (penolak T, kunci kolom identitas akun, constraint trigger keseimbangan)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<tanpa trigger>'))
          FROM (VALUES
            ('journal_account', 'tg_journal_account_immutable_identity'),
            ('journal_entry', 'tg_journal_entry_balanced,tg_journal_entry_reject_truncate,tg_journal_entry_reject_ud,tg_journal_entry_server_time'),
            ('journal_line', 'tg_journal_line_balanced,tg_journal_line_reject_truncate,tg_journal_line_reject_ud,tg_journal_line_server_time')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
-- tgtype: 1 ROW, 2 BEFORE, 4 INSERT, 16 UPDATE (SRC-461 katalog; nilai bit sama dengan pemeriksa kelas T-08).
SELECT pg_temp.uji_nol('A13 constraint trigger keseimbangan: AFTER INSERT FOR EACH ROW, DEFERRABLE INITIALLY DEFERRED, aktif, fungsi app.fn_journal_entry_balanced tanpa argumen',
  ARRAY(SELECT format('%s.%s', v.t, v.n)
          FROM (VALUES ('app.journal_entry', 'tg_journal_entry_balanced'), ('app.journal_line', 'tg_journal_line_balanced')) v(t, n)
          LEFT JOIN pg_trigger g ON g.tgrelid = v.t::regclass AND g.tgname = v.n
         WHERE g.oid IS NULL OR g.tgconstraint = 0 OR NOT g.tgdeferrable OR NOT g.tginitdeferred
            OR g.tgenabled <> 'O' OR g.tgtype <> 5 OR g.tgfoid <> 'app.fn_journal_entry_balanced'::regproc
            OR g.tgnargs <> 0));
SELECT pg_temp.uji_nol('A13 kunci kolom identitas akun: BEFORE UPDATE ROW dengan argumen code, account_class, normal_side, purpose_code, partner_id',
  ARRAY(SELECT 'tg_journal_account_immutable_identity'
          FROM (SELECT 1) d LEFT JOIN pg_trigger g
            ON g.tgrelid = 'app.journal_account'::regclass AND g.tgname = 'tg_journal_account_immutable_identity'
         WHERE g.oid IS NULL OR g.tgenabled <> 'O' OR g.tgtype <> 19 OR g.tgfoid <> 'app.fn_catalog_immutable_columns'::regproc
            OR string_to_array(regexp_replace(encode(g.tgargs, 'escape'), '\\000$', ''), '\000')
               IS DISTINCT FROM ARRAY['code', 'account_class', 'normal_side', 'purpose_code', 'partner_id']));
SELECT pg_temp.uji_nol('A13 fungsi keseimbangan: SECURITY INVOKER, search_path tetap, EXECUTE tidak untuk PUBLIC',
  ARRAY(SELECT p.oid::regprocedure::text FROM pg_proc p
         WHERE p.oid = 'app.fn_journal_entry_balanced'::regproc
           AND (p.prosecdef OR p.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp']
                OR has_function_privilege('public', p.oid, 'EXECUTE'))));
SELECT pg_temp.uji_nol('A13 fungsi keseimbangan: plpgsql, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'fungsi tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure('app.fn_journal_entry_balanced()')
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
-- tgtype 7 = ROW | BEFORE | INSERT.
SELECT pg_temp.uji_nol('A13 trigger jam server: BEFORE INSERT FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_journal_server_time',
  ARRAY(SELECT format('%s.%s', v.t, v.n)
          FROM (VALUES ('app.journal_entry', 'tg_journal_entry_server_time'), ('app.journal_line', 'tg_journal_line_server_time')) v(t, n)
          LEFT JOIN pg_trigger g ON g.tgrelid = v.t::regclass AND g.tgname = v.n
         WHERE g.oid IS NULL OR g.tgenabled <> 'O' OR g.tgtype <> 7 OR g.tgnargs <> 0
            OR g.tgfoid <> to_regprocedure('app.fn_journal_server_time()')));
SELECT pg_temp.uji_nol('A13 fungsi jam server: plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'fungsi tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure('app.fn_journal_server_time()')
       AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_nol('A13 CHECK keseimbangan kepala dan nominal baris',
  ARRAY(SELECT x FROM (VALUES
      ('app.journal_entry', 'ck_journal_entry_totals', 'CHECK (((total_debit_idr = total_credit_idr) AND (total_debit_idr > 0)))'),
      ('app.journal_entry', 'ck_journal_entry_reversal', 'CHECK (((entry_type = ''reversal''::text) = (reverses_journal_entry_id IS NOT NULL)))'),
      ('app.journal_line', 'ck_journal_line_amount_idr', 'CHECK ((amount_idr > 0))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('A13 index persis (DD A13.1-A13.3)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.journal_account'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_journal_account ON app.journal_account USING btree (id)',
          'CREATE UNIQUE INDEX uqp_journal_account_code ON app.journal_account USING btree (code) WHERE (deleted_at IS NULL)',
          'CREATE UNIQUE INDEX uqp_journal_account_purpose_code ON app.journal_account USING btree (purpose_code) WHERE ((partner_id IS NULL) AND (deleted_at IS NULL))',
          'CREATE UNIQUE INDEX uqp_journal_account_purpose_code_partner_id ON app.journal_account USING btree (purpose_code, partner_id) WHERE ((partner_id IS NOT NULL) AND (deleted_at IS NULL))'])
        UNION ALL
        SELECT * FROM pg_temp.uji_indeks('app.journal_entry'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_journal_entry ON app.journal_entry USING btree (id)',
          'CREATE UNIQUE INDEX uq_journal_entry_idempotency_key ON app.journal_entry USING btree (idempotency_key)',
          'CREATE UNIQUE INDEX uq_journal_entry_id_occurred_at ON app.journal_entry USING btree (id, occurred_at)',
          'CREATE UNIQUE INDEX uqp_journal_entry_reverses_journal_entry_id ON app.journal_entry USING btree (reverses_journal_entry_id) WHERE (reverses_journal_entry_id IS NOT NULL)',
          'CREATE INDEX ix_journal_entry_occurred_at ON app.journal_entry USING btree (occurred_at)',
          'CREATE INDEX ix_journal_entry_patient_order_id ON app.journal_entry USING btree (patient_order_id)',
          'CREATE INDEX ix_journal_entry_refund_id ON app.journal_entry USING btree (refund_id) WHERE (refund_id IS NOT NULL)',
          'CREATE INDEX ix_journal_entry_payment_capture_id ON app.journal_entry USING btree (payment_capture_id) WHERE (payment_capture_id IS NOT NULL)',
          'CREATE INDEX ix_journal_entry_partner_obligation_id ON app.journal_entry USING btree (partner_obligation_id) WHERE (partner_obligation_id IS NOT NULL)'])
        UNION ALL
        SELECT * FROM pg_temp.uji_indeks('app.journal_line'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_journal_line ON app.journal_line USING btree (id)',
          'CREATE UNIQUE INDEX uq_journal_line_journal_entry_id_line_no ON app.journal_line USING btree (journal_entry_id, line_no)',
          'CREATE INDEX ix_journal_line_journal_account_id_occurred_at ON app.journal_line USING btree (journal_account_id, occurred_at)'])));

-- Kolom rujukan kejadian (TD-131, migrasi 20261227300000): uuid NULL (expand §11.3, tabel T tanpa backfill), FK tunggal
-- DD A13.2, dan FK komposit konsistensi (USULAN, review DBA) beserta UQ sasarannya. Perilaku FK di
-- db/test/tabel-app-a14-refund.sql (butuh pesanan, tangkapan, refund, dan kewajiban sintetis).
SELECT pg_temp.uji_nol('A13 kolom rujukan kejadian: uuid NULL tanpa nilai bawaan',
  ARRAY(SELECT format('%s: %s', c, coalesce((SELECT format('%s null=%s default=%s', format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, a.atthasdef)
                                                FROM pg_attribute a WHERE a.attrelid = 'app.journal_entry'::regclass AND a.attname = c AND NOT a.attisdropped), '<tidak ada>'))
          FROM unnest(ARRAY['patient_order_id', 'payment_capture_id', 'refund_id', 'partner_obligation_id']) c
         WHERE (SELECT format('%s null=%s default=%s', format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, a.atthasdef)
                  FROM pg_attribute a WHERE a.attrelid = 'app.journal_entry'::regclass AND a.attname = c AND NOT a.attisdropped)
               IS DISTINCT FROM 'uuid null=t default=f'));
SELECT pg_temp.uji_nol('A13 FK kolom rujukan persis dan tervalidasi (DD A13.2 + komposit konsistensi)',
  ARRAY(SELECT x FROM (VALUES
      ('app.journal_entry', 'fk_journal_entry_patient_order_id', 'FOREIGN KEY (patient_order_id) REFERENCES app.patient_order(id)'),
      ('app.journal_entry', 'fk_journal_entry_payment_capture_id', 'FOREIGN KEY (payment_capture_id) REFERENCES app.payment_capture(id)'),
      ('app.journal_entry', 'fk_journal_entry_refund_id', 'FOREIGN KEY (refund_id) REFERENCES app.refund(id)'),
      ('app.journal_entry', 'fk_journal_entry_partner_obligation_id', 'FOREIGN KEY (partner_obligation_id) REFERENCES app.partner_obligation(id)'),
      ('app.journal_entry', 'fk_journal_entry_refund_order', 'FOREIGN KEY (refund_id, patient_order_id) REFERENCES app.refund(id, patient_order_id)'),
      ('app.journal_entry', 'fk_journal_entry_capture_order', 'FOREIGN KEY (payment_capture_id, patient_order_id) REFERENCES app.payment_capture(id, patient_order_id)'),
      ('app.journal_entry', 'fk_journal_entry_obligation_refund', 'FOREIGN KEY (partner_obligation_id, refund_id) REFERENCES app.partner_obligation(id, refund_id)'),
      ('app.refund', 'uq_refund_id_patient_order_id', 'UNIQUE (id, patient_order_id)'),
      ('app.payment_capture', 'uq_payment_capture_id_patient_order_id', 'UNIQUE (id, patient_order_id)'),
      ('app.partner_obligation', 'uq_partner_obligation_id_refund_id', 'UNIQUE (id, refund_id)')) v(t, n, def),
        LATERAL (SELECT format('%s: %s valid=%s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'), coalesce(k.convalidated, false)) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s valid=t', v.n, v.def)));

-- 2. Perilaku. Semua di-ROLLBACK.
BEGIN;
-- Dasar: rekanan dan akun sintetis (kode akun sintetis; kode sungguhan [TIDAK DIKETAHUI], TD-130).
SELECT pg_temp.uji_boleh('A13 rs_api mendaftarkan rekanan sintetis', 'rs_api',
  'INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1301'', ''PT Klinik Sintetis'', ''Klinik Sintetis'', ''clinic'', ''Jl. Uji 1'', ''DKI Jakarta'', ''Jakarta Selatan'', ''Asia/Jakarta'', ''own_system'', ''active'', ''active'', now())', 1);
SELECT pg_temp.uji_boleh('A13 rs_api membuat akun platform dan sub-akun rekanan', 'rs_api',
  'INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code, partner_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a1311'', ''UJI-PF'', ''Dana pasien (uji)'', ''liability'', ''credit'', ''patient_funds'', NULL), '
  || '(''00000000-0000-7000-8000-0000000a1312'', ''UJI-MR'', ''Pendapatan margin (uji)'', ''revenue'', ''credit'', ''margin_revenue'', NULL), '
  || '(''00000000-0000-7000-8000-0000000a1313'', ''UJI-PS-1'', ''Bagian rekanan (uji)'', ''liability'', ''credit'', ''partner_share'', ''00000000-0000-7000-8000-0000000a1301'')', 3);

-- Jurnal seimbang: debit 110000 = kredit 100000 + 10000; diperiksa saat SET CONSTRAINTS ... IMMEDIATE, lalu kembali DEFERRED.
SELECT pg_temp.uji_boleh('A13 jurnal seimbang diterima constraint trigger keseimbangan', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1321', 'payment_received', '2026-12-01 10:00+07', 'Pembayaran uji', 110000, 110000, 'uji:a13:1');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1331', '00000000-0000-7000-8000-0000000a1321', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 110000, '2026-12-01 10:00+07'),
       ('00000000-0000-7000-8000-0000000a1332', '00000000-0000-7000-8000-0000000a1321', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 100000, '2026-12-01 10:00+07'),
       ('00000000-0000-7000-8000-0000000a1333', '00000000-0000-7000-8000-0000000a1321', 3, '00000000-0000-7000-8000-0000000a1312', 'credit', 10000, '2026-12-01 10:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE;
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced DEFERRED$q$);
SELECT pg_temp.uji_boleh('A13 pembalik merujuk jurnal asal dengan baris cermin', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1322', 'reversal', '00000000-0000-7000-8000-0000000a1321', '2026-12-02 09:00+07', 'Pembalik uji', 110000, 110000, 'uji:a13:2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1334', '00000000-0000-7000-8000-0000000a1322', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 110000, '2026-12-02 09:00+07'),
       ('00000000-0000-7000-8000-0000000a1335', '00000000-0000-7000-8000-0000000a1322', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 100000, '2026-12-02 09:00+07'),
       ('00000000-0000-7000-8000-0000000a1336', '00000000-0000-7000-8000-0000000a1322', 3, '00000000-0000-7000-8000-0000000a1312', 'debit', 10000, '2026-12-02 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE;
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced DEFERRED$q$);

-- Negatif lapis 2 (constraint trigger keseimbangan).
SELECT pg_temp.uji_tolak('A13 NEG kepala tanpa baris ditolak saat pemeriksaan', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1323', 'payment_received', '2026-12-01 11:00+07', 'Tanpa baris', 5000, 5000, 'uji:a13:3');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_unbalanced: entry=00000000-0000-7000-8000-0000000a1323$');
SELECT pg_temp.uji_tolak('A13 NEG sisa pembulatan Rp1: kredit 33333 x 3 terhadap debit 100000', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1324', 'split_reported', '2026-12-01 11:00+07', 'Pembulatan', 100000, 100000, 'uji:a13:4');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1341', '00000000-0000-7000-8000-0000000a1324', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 100000, '2026-12-01 11:00+07'),
       ('00000000-0000-7000-8000-0000000a1342', '00000000-0000-7000-8000-0000000a1324', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 33333, '2026-12-01 11:00+07'),
       ('00000000-0000-7000-8000-0000000a1343', '00000000-0000-7000-8000-0000000a1324', 3, '00000000-0000-7000-8000-0000000a1312', 'credit', 33333, '2026-12-01 11:00+07'),
       ('00000000-0000-7000-8000-0000000a1344', '00000000-0000-7000-8000-0000000a1324', 4, '00000000-0000-7000-8000-0000000a1312', 'credit', 33333, '2026-12-01 11:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_unbalanced: entry=00000000-0000-7000-8000-0000000a1324$');
SELECT pg_temp.uji_tolak('A13 NEG baris tambahan (debit + kredit sama besar) pada jurnal yang sudah ada', 'rs_api',
  $q$INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1345', '00000000-0000-7000-8000-0000000a1321', 4, '00000000-0000-7000-8000-0000000a1311', 'debit', 1, '2026-12-01 10:00+07'),
       ('00000000-0000-7000-8000-0000000a1346', '00000000-0000-7000-8000-0000000a1321', 5, '00000000-0000-7000-8000-0000000a1312', 'credit', 1, '2026-12-01 10:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_unbalanced: entry=00000000-0000-7000-8000-0000000a1321$');
SELECT pg_temp.uji_tolak('A13 NEG semua baris di satu sisi (tanpa kredit)', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1325', 'payment_received', '2026-12-01 11:00+07', 'Satu sisi', 700, 700, 'uji:a13:5');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1347', '00000000-0000-7000-8000-0000000a1325', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 700, '2026-12-01 11:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_unbalanced: entry=00000000-0000-7000-8000-0000000a1325$');

-- Aturan pembalik di lapis 2 (review DBA N1, TD-132). Setiap kasus seimbang dan hanya menyimpang di satu hal, sehingga
-- hanya aturan cermin yang dapat menolaknya.
SELECT pg_temp.uji_boleh('A13 jurnal asal empat baris untuk uji pembalik', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1350', 'payment_received', NULL, '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n1');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1350001', '00000000-0000-7000-8000-0000000a1350', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1350002', '00000000-0000-7000-8000-0000000a1350', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1350003', '00000000-0000-7000-8000-0000000a1350', 3, '00000000-0000-7000-8000-0000000a1311', 'debit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1350004', '00000000-0000-7000-8000-0000000a1350', 4, '00000000-0000-7000-8000-0000000a1312', 'credit', 7, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE;
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced DEFERRED$q$);
SELECT pg_temp.uji_tolak('A13 NEG pembalik dengan akun berbeda', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351003', '00000000-0000-7000-8000-0000000a1351', 3, '00000000-0000-7000-8000-0000000a1311', 'credit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351004', '00000000-0000-7000-8000-0000000a1351', 4, '00000000-0000-7000-8000-0000000a1313', 'debit', 7, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_mismatch: entry=00000000-0000-7000-8000-0000000a1351$');
SELECT pg_temp.uji_tolak('A13 NEG pembalik dengan nominal berbeda', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 99, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 99, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351003', '00000000-0000-7000-8000-0000000a1351', 3, '00000000-0000-7000-8000-0000000a1311', 'credit', 8, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351004', '00000000-0000-7000-8000-0000000a1351', 4, '00000000-0000-7000-8000-0000000a1312', 'debit', 8, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_mismatch: entry=00000000-0000-7000-8000-0000000a1351$');
SELECT pg_temp.uji_tolak('A13 NEG pembalik dengan sisi sama dengan asal', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351003', '00000000-0000-7000-8000-0000000a1351', 3, '00000000-0000-7000-8000-0000000a1311', 'debit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351004', '00000000-0000-7000-8000-0000000a1351', 4, '00000000-0000-7000-8000-0000000a1312', 'credit', 7, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_mismatch: entry=00000000-0000-7000-8000-0000000a1351$');
SELECT pg_temp.uji_tolak('A13 NEG pembalik dengan baris kurang', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 100, 100, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 100, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_mismatch: entry=00000000-0000-7000-8000-0000000a1351$');
SELECT pg_temp.uji_tolak('A13 NEG pembalik dengan baris lebih', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 108, 108, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351003', '00000000-0000-7000-8000-0000000a1351', 3, '00000000-0000-7000-8000-0000000a1311', 'credit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351004', '00000000-0000-7000-8000-0000000a1351', 4, '00000000-0000-7000-8000-0000000a1312', 'debit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351005', '00000000-0000-7000-8000-0000000a1351', 5, '00000000-0000-7000-8000-0000000a1311', 'credit', 1, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351006', '00000000-0000-7000-8000-0000000a1351', 6, '00000000-0000-7000-8000-0000000a1312', 'debit', 1, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_mismatch: entry=00000000-0000-7000-8000-0000000a1351$');
SELECT pg_temp.uji_tolak('A13 NEG pembalik dengan nomor baris berbeda', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351003', '00000000-0000-7000-8000-0000000a1351', 3, '00000000-0000-7000-8000-0000000a1311', 'credit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351005', '00000000-0000-7000-8000-0000000a1351', 5, '00000000-0000-7000-8000-0000000a1312', 'debit', 7, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_mismatch: entry=00000000-0000-7000-8000-0000000a1351$');
SELECT pg_temp.uji_tolak('A13 NEG pembalik atas pembalik', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1352', 'reversal', '00000000-0000-7000-8000-0000000a1322', '2026-12-03 09:00+07', 'Uji', 110000, 110000, 'uji:a13:n3');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1352001', '00000000-0000-7000-8000-0000000a1352', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 110000, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1352002', '00000000-0000-7000-8000-0000000a1352', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 100000, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1352003', '00000000-0000-7000-8000-0000000a1352', 3, '00000000-0000-7000-8000-0000000a1312', 'credit', 10000, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_reversal_of_reversal: entry=00000000-0000-7000-8000-0000000a1352$');
SELECT pg_temp.uji_tolak('A13 NEG baris tambahan setelah IMMEDIATE lalu DEFERRED tetap diperiksa', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1353', 'payment_received', NULL, '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n4');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1353001', '00000000-0000-7000-8000-0000000a1353', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1353002', '00000000-0000-7000-8000-0000000a1353', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1353003', '00000000-0000-7000-8000-0000000a1353', 3, '00000000-0000-7000-8000-0000000a1311', 'debit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1353004', '00000000-0000-7000-8000-0000000a1353', 4, '00000000-0000-7000-8000-0000000a1312', 'credit', 7, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE;
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced DEFERRED;
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1353005', '00000000-0000-7000-8000-0000000a1353', 5, '00000000-0000-7000-8000-0000000a1311', 'debit', 1, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1353006', '00000000-0000-7000-8000-0000000a1353', 6, '00000000-0000-7000-8000-0000000a1312', 'credit', 1, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE$q$,
  '23514', '^journal_unbalanced: entry=00000000-0000-7000-8000-0000000a1353$');
SELECT pg_temp.uji_boleh('A13 cermin persis atas jurnal asal yang sama diterima', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1351', 'reversal', '00000000-0000-7000-8000-0000000a1350', '2026-12-03 09:00+07', 'Uji', 107, 107, 'uji:a13:n2');
     INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1351001', '00000000-0000-7000-8000-0000000a1351', 1, '00000000-0000-7000-8000-0000000a1311', 'credit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351002', '00000000-0000-7000-8000-0000000a1351', 2, '00000000-0000-7000-8000-0000000a1313', 'debit', 100, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351003', '00000000-0000-7000-8000-0000000a1351', 3, '00000000-0000-7000-8000-0000000a1311', 'credit', 7, '2026-12-03 09:00+07'),
       ('00000000-0000-7000-8000-0000a1351004', '00000000-0000-7000-8000-0000000a1351', 4, '00000000-0000-7000-8000-0000000a1312', 'debit', 7, '2026-12-03 09:00+07');
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced IMMEDIATE;
     SET CONSTRAINTS app.tg_journal_entry_balanced, app.tg_journal_line_balanced DEFERRED$q$);

-- Negatif lapis 1 dan constraint deklaratif.
SELECT pg_temp.uji_tolak('A13 NEG kepala debit <> kredit', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'payment_received', now(), 'x', 100, 99, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_totals');
SELECT pg_temp.uji_tolak('A13 NEG kepala bernilai nol', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'payment_received', now(), 'x', 0, 0, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_totals');
SELECT pg_temp.uji_tolak('A13 NEG nominal baris nol', 'rs_api',
  $q$INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1348', '00000000-0000-7000-8000-0000000a1321', 9, '00000000-0000-7000-8000-0000000a1311', 'debit', 0, '2026-12-01 10:00+07')$q$,
  '23514', 'ck_journal_line_amount_idr');
SELECT pg_temp.uji_tolak('A13 NEG nominal baris negatif (koreksi wajib lewat pembalik, bukan baris negatif)', 'rs_api',
  $q$INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1348', '00000000-0000-7000-8000-0000000a1321', 9, '00000000-0000-7000-8000-0000000a1311', 'credit', -5, '2026-12-01 10:00+07')$q$,
  '23514', 'ck_journal_line_amount_idr');
SELECT pg_temp.uji_tolak('A13 NEG occurred_at baris berbeda dari kepala (FK komposit)', 'rs_api',
  $q$INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1348', '00000000-0000-7000-8000-0000000a1321', 9, '00000000-0000-7000-8000-0000000a1311', 'debit', 1, '2026-12-01 10:00:01+07')$q$,
  '23503', 'fk_journal_line_journal_entry_id_occurred_at');
SELECT pg_temp.uji_tolak('A13 NEG nomor baris ganda dalam satu jurnal', 'rs_api',
  $q$INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1348', '00000000-0000-7000-8000-0000000a1321', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 1, '2026-12-01 10:00+07')$q$,
  '23505', 'uq_journal_line_journal_entry_id_line_no');
SELECT pg_temp.uji_tolak('A13 NEG sisi di luar daftar', 'rs_api',
  $q$INSERT INTO app.journal_line (id, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000000a1348', '00000000-0000-7000-8000-0000000a1321', 9, '00000000-0000-7000-8000-0000000a1311', 'kiri', 1, '2026-12-01 10:00+07')$q$,
  '23514', 'ck_journal_line_side');
SELECT pg_temp.uji_tolak('A13 NEG pembalik tanpa rujukan jurnal asal', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'reversal', now(), 'x', 1, 1, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_reversal');
SELECT pg_temp.uji_tolak('A13 NEG jurnal biasa dengan rujukan pembalik', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'refund_created', '00000000-0000-7000-8000-0000000a1321', now(), 'x', 1, 1, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_reversal');
SELECT pg_temp.uji_tolak('A13 NEG pembalik kedua atas jurnal yang sama (satu pembalik per jurnal)', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'reversal', '00000000-0000-7000-8000-0000000a1321', now(), 'x', 110000, 110000, 'uji:a13:6')$q$,
  '23505', 'uqp_journal_entry_reverses_journal_entry_id');
SELECT pg_temp.uji_tolak('A13 NEG pembalik atas dirinya sendiri', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'reversal', '00000000-0000-7000-8000-0000000a1326', now(), 'x', 1, 1, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_not_self_reversal');
SELECT pg_temp.uji_tolak('A13 NEG kunci idempotensi ganda (job ulang tidak membuat jurnal ganda)', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'payment_received', now(), 'x', 1, 1, 'uji:a13:1')$q$,
  '23505', 'uq_journal_entry_idempotency_key');
SELECT pg_temp.uji_tolak('A13 NEG jenis jurnal di luar daftar', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'adjustment', now(), 'x', 1, 1, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_entry_type');
SELECT pg_temp.uji_tolak('A13 NEG keterangan kosong', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1326', 'payment_received', now(), '  ', 1, 1, 'uji:a13:6')$q$,
  '23514', 'ck_journal_entry_description_length');

-- Negatif immutability (ADR-004): UPDATE, DELETE, TRUNCATE ditolak untuk role aplikasi dan pemilik skema.
-- rs_app tidak punya hak UPDATE/DELETE (ditolak pemeriksaan hak); pemilik skema punya hak tetapi ditolak trigger.
SELECT pg_temp.uji_tolak('A13 NEG UPDATE kepala jurnal untuk rs_api', 'rs_api',
  $q$UPDATE app.journal_entry SET description = 'ubah' WHERE id = '00000000-0000-7000-8000-0000000a1321'$q$,
  '42501', 'permission denied for table journal_entry');
SELECT pg_temp.uji_tolak('A13 NEG DELETE kepala jurnal untuk rs_api', 'rs_api',
  $q$DELETE FROM app.journal_entry WHERE id = '00000000-0000-7000-8000-0000000a1322'$q$,
  '42501', 'permission denied for table journal_entry');
SELECT pg_temp.uji_tolak('A13 NEG UPDATE nominal baris jurnal untuk rs_api', 'rs_api',
  $q$UPDATE app.journal_line SET amount_idr = 1 WHERE id = '00000000-0000-7000-8000-0000000a1331'$q$,
  '42501', 'permission denied for table journal_line');
SELECT pg_temp.uji_tolak('A13 NEG DELETE baris jurnal untuk rs_api', 'rs_api',
  $q$DELETE FROM app.journal_line WHERE id = '00000000-0000-7000-8000-0000000a1331'$q$,
  '42501', 'permission denied for table journal_line');
SELECT pg_temp.uji_tolak('A13 NEG pemilik skema UPDATE kepala jurnal ditolak trigger', 'rs_migration',
  $q$UPDATE app.journal_entry SET description = 'ubah' WHERE id = '00000000-0000-7000-8000-0000000a1321'$q$,
  '42501', 'immutable_violation: UPDATE on app.journal_entry rejected');
SELECT pg_temp.uji_tolak('A13 NEG pemilik skema DELETE kepala jurnal ditolak trigger', 'rs_migration',
  $q$DELETE FROM app.journal_entry WHERE id = '00000000-0000-7000-8000-0000000a1322'$q$,
  '42501', 'immutable_violation: DELETE on app.journal_entry rejected');
SELECT pg_temp.uji_tolak('A13 NEG pemilik skema UPDATE baris jurnal ditolak trigger', 'rs_migration',
  $q$UPDATE app.journal_line SET amount_idr = 1 WHERE id = '00000000-0000-7000-8000-0000000a1331'$q$,
  '42501', 'immutable_violation: UPDATE on app.journal_line rejected');
SELECT pg_temp.uji_tolak('A13 NEG pemilik skema DELETE baris jurnal ditolak trigger', 'rs_migration',
  $q$DELETE FROM app.journal_line WHERE id = '00000000-0000-7000-8000-0000000a1331'$q$,
  '42501', 'immutable_violation: DELETE on app.journal_line rejected');
SELECT pg_temp.uji_tolak('A13 NEG pemilik skema TRUNCATE baris jurnal ditolak trigger', 'rs_migration',
  $q$TRUNCATE app.journal_line$q$, '42501', 'immutable_violation: TRUNCATE on app.journal_line rejected');
SELECT pg_temp.uji_tolak('A13 NEG TRUNCATE kepala untuk rs_api', 'rs_api',
  $q$TRUNCATE app.journal_entry$q$, '42501', 'permission denied for table journal_entry');

-- Akun (M): kunci kolom identitas, keunikan, hapus lunak.
SELECT pg_temp.uji_tolak('A13 NEG ubah kode akun yang sudah dipakai jurnal', 'rs_api',
  $q$UPDATE app.journal_account SET code = 'UJI-X' WHERE id = '00000000-0000-7000-8000-0000000a1311'$q$,
  '42501', 'immutable_column: journal_account.code');
SELECT pg_temp.uji_tolak('A13 NEG ubah kelas akun', 'rs_api',
  $q$UPDATE app.journal_account SET account_class = 'asset' WHERE id = '00000000-0000-7000-8000-0000000a1311'$q$,
  '42501', 'immutable_column: journal_account.account_class');
SELECT pg_temp.uji_tolak('A13 NEG ubah sisi normal akun', 'rs_api',
  $q$UPDATE app.journal_account SET normal_side = 'debit' WHERE id = '00000000-0000-7000-8000-0000000a1311'$q$,
  '42501', 'immutable_column: journal_account.normal_side');
SELECT pg_temp.uji_tolak('A13 NEG ubah tujuan akun', 'rs_api',
  $q$UPDATE app.journal_account SET purpose_code = 'gateway_fee' WHERE id = '00000000-0000-7000-8000-0000000a1312'$q$,
  '42501', 'immutable_column: journal_account.purpose_code');
SELECT pg_temp.uji_tolak('A13 NEG pindahkan sub-akun ke rekanan lain', 'rs_api',
  $q$UPDATE app.journal_account SET partner_id = NULL WHERE id = '00000000-0000-7000-8000-0000000a1313'$q$,
  '42501', 'immutable_column: journal_account.partner_id');
SELECT pg_temp.uji_tolak('A13 NEG DELETE akun untuk rs_api (Master, ADR-003)', 'rs_api',
  $q$DELETE FROM app.journal_account WHERE id = '00000000-0000-7000-8000-0000000a1312'$q$,
  '42501', 'permission denied for table journal_account');
SELECT pg_temp.uji_tolak('A13 NEG akun platform kedua dengan tujuan sama', 'rs_api',
  $q$INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code) VALUES
       ('00000000-0000-7000-8000-0000000a1314', 'UJI-PF-2', 'x', 'liability', 'credit', 'patient_funds')$q$,
  '23505', 'uqp_journal_account_purpose_code');
SELECT pg_temp.uji_tolak('A13 NEG sub-akun kedua rekanan dengan tujuan sama', 'rs_api',
  $q$INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code, partner_id) VALUES
       ('00000000-0000-7000-8000-0000000a1314', 'UJI-PS-2', 'x', 'liability', 'credit', 'partner_share', '00000000-0000-7000-8000-0000000a1301')$q$,
  '23505', 'uqp_journal_account_purpose_code_partner_id');
SELECT pg_temp.uji_tolak('A13 NEG kode akun ganda', 'rs_api',
  $q$INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code) VALUES
       ('00000000-0000-7000-8000-0000000a1314', 'UJI-PF', 'x', 'expense', 'debit', 'gateway_fee')$q$,
  '23505', 'uqp_journal_account_code');
SELECT pg_temp.uji_tolak('A13 NEG tujuan akun di luar daftar (pajak/kurir [TIDAK DIKETAHUI])', 'rs_api',
  $q$INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code) VALUES
       ('00000000-0000-7000-8000-0000000a1314', 'UJI-TX', 'x', 'liability', 'credit', 'tax')$q$,
  '23514', 'ck_journal_account_purpose_code');
SELECT pg_temp.uji_tolak('A13 NEG hapus lunak akun tanpa alasan', 'rs_api',
  $q$UPDATE app.journal_account SET deleted_at = now() WHERE id = '00000000-0000-7000-8000-0000000a1312'$q$,
  '23514', 'ck_journal_account_soft_delete');
SELECT pg_temp.uji_boleh('A13 hapus lunak akun', 'rs_api',
  $q$UPDATE app.journal_account SET deleted_at = now(), delete_reason = 'ganti', name = 'Margin lama', updated_at = now()
      WHERE id = '00000000-0000-7000-8000-0000000a1312'$q$, 1);
SELECT pg_temp.uji_boleh('A13 akun pengganti dengan kode dan tujuan sama setelah hapus lunak', 'rs_api',
  $q$INSERT INTO app.journal_account (id, code, name, account_class, normal_side, purpose_code) VALUES
       ('00000000-0000-7000-8000-0000000a1315', 'UJI-MR', 'Pendapatan margin (uji 2)', 'revenue', 'credit', 'margin_revenue')$q$, 1);
SELECT pg_temp.uji_tolak('A13 NEG relay audit membaca jurnal', 'rs_audit_relay_login',
  $q$SELECT id FROM app.journal_entry$q$, '42501', 'permission denied for table journal_entry');
SELECT pg_temp.uji_tolak('A13 NEG pekerja privasi membaca baris jurnal', 'rs_privacy_worker_login',
  $q$SELECT amount_idr FROM app.journal_line$q$, '42501', 'permission denied for table journal_line');
-- created_at jam server (KEPUTUSAN-708, KEPUTUSAN-786): nilai yang dikirim pemanggil, mundur maupun maju, diganti
-- now() (awal transaksi uji) untuk role aplikasi dan pemilik skema; occurred_at tidak disentuh.
SELECT pg_temp.uji_boleh('A13 rs_api menulis jurnal dengan created_at buatan', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, created_at, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1360', '2020-01-01 00:00+00', 'payment_received', '2026-12-04 09:00+07', 'Jam server (rs_api)', 50, 50, 'uji:a13:jam-60');
     INSERT INTO app.journal_line (id, created_at, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1360001', '2020-01-01 00:00+00', '00000000-0000-7000-8000-0000000a1360', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 50, '2026-12-04 09:00+07'),
       ('00000000-0000-7000-8000-0000a1360002', '2099-01-01 00:00+00', '00000000-0000-7000-8000-0000000a1360', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 50, '2026-12-04 09:00+07')$q$);
SELECT pg_temp.uji_boleh('A13 pemilik skema menulis jurnal dengan created_at buatan', 'rs_migration',
  $q$INSERT INTO app.journal_entry (id, created_at, entry_type, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1361', '2020-01-01 00:00+00', 'payment_received', '2026-12-04 09:00+07', 'Jam server (pemilik)', 50, 50, 'uji:a13:jam-61');
     INSERT INTO app.journal_line (id, created_at, journal_entry_id, line_no, journal_account_id, side, amount_idr, occurred_at) VALUES
       ('00000000-0000-7000-8000-0000a1361001', '2020-01-01 00:00+00', '00000000-0000-7000-8000-0000000a1361', 1, '00000000-0000-7000-8000-0000000a1311', 'debit', 50, '2026-12-04 09:00+07'),
       ('00000000-0000-7000-8000-0000a1361002', '2099-01-01 00:00+00', '00000000-0000-7000-8000-0000000a1361', 2, '00000000-0000-7000-8000-0000000a1313', 'credit', 50, '2026-12-04 09:00+07')$q$);
SELECT pg_temp.uji_nol('A13 NEG created_at buatan diganti jam server di kepala dan baris (rs_api dan pemilik skema)',
  ARRAY(SELECT format('%s %s: %s', t, id, created_at) FROM (
          SELECT 'kepala' AS t, id, created_at, occurred_at FROM app.journal_entry
           WHERE id IN ('00000000-0000-7000-8000-0000000a1360', '00000000-0000-7000-8000-0000000a1361')
          UNION ALL
          SELECT 'baris', id, created_at, occurred_at FROM app.journal_line
           WHERE journal_entry_id IN ('00000000-0000-7000-8000-0000000a1360', '00000000-0000-7000-8000-0000000a1361')) x
         WHERE created_at IS DISTINCT FROM now() OR occurred_at IS DISTINCT FROM '2026-12-04 09:00+07'::timestamptz)
   || ARRAY(SELECT 'jumlah baris uji ' || count(*) FROM app.journal_line
             WHERE journal_entry_id IN ('00000000-0000-7000-8000-0000000a1360', '00000000-0000-7000-8000-0000000a1361')
            HAVING count(*) <> 4));
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.journal_entry) OR EXISTS (SELECT 1 FROM app.journal_line)
     OR EXISTS (SELECT 1 FROM app.journal_account) OR EXISTS (SELECT 1 FROM app.partner) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a13: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a13: tidak ada data uji tersisa (ROLLBACK)';
END $$;
