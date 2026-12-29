-- db/test/tabel-app-a20.sql: test tabel A20 layanan korporat K1 (F1-T98, F1-T99) di database ruang_sehat:
-- corporate_client (M), corporate_client_document (M), corporate_verification_decision (T), corporate_member (M),
-- dan perluasan A1.1 account (corporate_admin, realm korporat). Bagian 4 (CR-047 Paket 2): corporate_order (T),
-- corporate_order_status_event (R), corporate_order_state (P). Bagian 5 (CR-047 Paket 3): corporate_order_price_lock (T).
-- Bagian 6 (CR-047 Paket 5a): b2b_invoice (T), b2b_invoice_line (T), b2b_invoice_status_event (R), b2b_invoice_state (P).
-- Bagian 7 (CR-051 P1): corporate_participant (M). Bagian 8 (CR-051 P3): corporate_participant_group (M),
-- corporate_participant_group_member (M). Bagian 9 (CR-051 P4): corporate_order_participant (MS), corporate_order_group_snapshot (T).
-- Bagian 10 (CR-051 P5): participant_import_batch (L). Bagian 15 (US-1926 AC4-AC5, CR-057 Paket 4A): struktur
-- b2b_invoice_tax_invoice_ref (T); perilakunya diuji di blok bagian 6 atas invoice yang Lunas lalu kembali Terbit.
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus
-- (komentar kelas, kolom, hak tabel persis, index, FK, CHECK, trigger) dan perilaku dengan role sungguhan
-- (positif dan negatif). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md v1.2 §0.4, §0.6 A, A20; docs/05-physical-schema.md §1, §4.1, §4.3, §4.5,
-- §4.11, §11.3, §12 (T-06, T-07, T-08, T-09); ADR-003, ADR-004, ADR-008, ADR-027 butir 3, ADR-028 butir 1; PRD v1.3
-- US-1901 AC1/AC7, US-1902 AC3-AC4, US-1904 AC2.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A20 komentar kelas: corporate_client M, corporate_client_document M (alias), corporate_verification_decision T (alias), modul korporat',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('corporate_client', 'class:M module:korporat'),
                       ('corporate_client_document', 'class:M module:korporat alias:corp_client_doc'),
                       ('corporate_verification_decision', 'class:T module:korporat alias:corp_verif_decision')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A20 tanpa kolom anonymize (DD A20 tanpa kolom "Anonimkan") dan tanpa kolom *_enc/*_bidx',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.corporate_client'::regclass, 'app.corporate_client_document'::regclass,
                            'app.corporate_verification_decision'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND (col_description(attrelid, attnum) IS NOT NULL OR attname ~ '(_enc|_bidx|_bidx_key_version)$')));
SELECT pg_temp.uji_nol('A20 kolom persis per tabel (STD-M/STD-T + kolom A20)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('corporate_client',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
             || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
             || 'legal_name:text:nn,nib:text:nn,npwp:text:nn,office_address:text:nn,office_phone:text:nn,status:text:nn,'
             || 'origin:text:nn,submission_round:integer:nn,submitted_at:timestamp with time zone:nn'),
            ('corporate_client_document',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
             || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
             || 'corporate_client_id:uuid:nn,document_kind:text:nn,stored_file_id:uuid:nn'),
            ('corporate_verification_decision',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,corporate_client_id:uuid:nn,'
             || 'submission_round:integer:nn,decision:text:nn,reason_code:text:n,decided_by:uuid:nn')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                              ',' ORDER BY attnum) AS x
              FROM pg_attribute WHERE attrelid = to_regclass('app.' || v.t) AND attnum > 0 AND NOT attisdropped) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A20 hak tabel persis (M: rs_app S,I,U + pekerja privasi S; T: rs_app S,I); tanpa DELETE, relay, rotasi kunci, PUBLIC; tanpa hak per kolom',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES
            ('corporate_client', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'),
            ('corporate_client_document', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'),
            ('corporate_verification_decision', 'rs_app:INSERT,rs_app:SELECT')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap
        UNION ALL
        SELECT format('hak per kolom %s.%s', att.attrelid::regclass, att.attname) FROM pg_attribute att
         WHERE att.attrelid IN ('app.corporate_client'::regclass, 'app.corporate_client_document'::regclass,
                                'app.corporate_verification_decision'::regclass)
           AND att.attnum > 0 AND att.attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A20 corporate_client: index persis pk, uqp nib hanya perusahaan Aktif (CR-035), ix nib, ix antrean pending',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_client', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_client ON app.corporate_client USING btree (id)',
    'CREATE UNIQUE INDEX uqp_corporate_client_nib_active ON app.corporate_client USING btree (nib) WHERE ((deleted_at IS NULL) AND (status = ''active''::text))',
    'CREATE INDEX ix_corporate_client_nib ON app.corporate_client USING btree (nib) WHERE (deleted_at IS NULL)',
    'CREATE INDEX ix_corporate_client_submitted_at_pending ON app.corporate_client USING btree (submitted_at) WHERE ((deleted_at IS NULL) AND (status = ''pending_verification''::text))'])));
SELECT pg_temp.uji_nol('A20 corporate_client_document: index persis pk, uq stored_file_id, uqp satu dokumen aktif per jenis, uq (id, perusahaan) sasaran FK pemulihan A32-T13',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_client_document', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_client_document ON app.corporate_client_document USING btree (id)',
    'CREATE UNIQUE INDEX uq_corporate_client_document_id_corporate_client_id ON app.corporate_client_document USING btree (id, corporate_client_id)',
    'CREATE UNIQUE INDEX uq_corporate_client_document_stored_file_id ON app.corporate_client_document USING btree (stored_file_id)',
    'CREATE UNIQUE INDEX uqp_corp_client_doc_corporate_client_id_document_kind ON app.corporate_client_document USING btree (corporate_client_id, document_kind) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A20 corporate_verification_decision: index persis pk, uq (perusahaan, pengajuan)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_verification_decision', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_verification_decision ON app.corporate_verification_decision USING btree (id)',
    'CREATE UNIQUE INDEX uq_corp_verif_decision_corporate_client_id_submission_round ON app.corporate_verification_decision USING btree (corporate_client_id, submission_round)'])));
SELECT pg_temp.uji_nol('A20 FK persis, tanpa CASCADE',
  ARRAY(SELECT x FROM (VALUES
      ('corporate_client', 'fk_corporate_client_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('corporate_client', 'fk_corporate_client_updated_by', 'FOREIGN KEY (updated_by) REFERENCES app.account(id)'),
      ('corporate_client', 'fk_corporate_client_deleted_by', 'FOREIGN KEY (deleted_by) REFERENCES app.account(id)'),
      ('corporate_client_document', 'fk_corporate_client_document_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('corporate_client_document', 'fk_corporate_client_document_updated_by', 'FOREIGN KEY (updated_by) REFERENCES app.account(id)'),
      ('corporate_client_document', 'fk_corporate_client_document_deleted_by', 'FOREIGN KEY (deleted_by) REFERENCES app.account(id)'),
      ('corporate_client_document', 'fk_corporate_client_document_corporate_client_id', 'FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client(id)'),
      ('corporate_client_document', 'fk_corporate_client_document_stored_file_id', 'FOREIGN KEY (stored_file_id) REFERENCES app.stored_file(id)'),
      ('corporate_verification_decision', 'fk_corporate_verification_decision_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('corporate_verification_decision', 'fk_corporate_verification_decision_corporate_client_id', 'FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client(id)'),
      ('corporate_verification_decision', 'fk_corporate_verification_decision_decided_by', 'FOREIGN KEY (decided_by) REFERENCES app.account(id)')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s: %s', c.relname, count(k.oid)) FROM pg_class c LEFT JOIN pg_constraint k ON k.conrelid = c.oid AND k.contype = 'f'
         WHERE c.oid IN ('app.corporate_client'::regclass, 'app.corporate_client_document'::regclass, 'app.corporate_verification_decision'::regclass)
         GROUP BY c.relname
        HAVING count(k.oid) <> CASE c.relname WHEN 'corporate_client' THEN 3 WHEN 'corporate_client_document' THEN 5 ELSE 3 END));
SELECT pg_temp.uji_nol('A20 CHECK enum persis (status, asal, jenis dokumen, keputusan, kode alasan)',
  ARRAY(SELECT x FROM (VALUES
      ('corporate_client', 'ck_corporate_client_status', 'CHECK ((status = ANY (ARRAY[''pending_verification''::text, ''active''::text, ''rejected''::text, ''inactive''::text])))'),
      ('corporate_client', 'ck_corporate_client_origin', 'CHECK ((origin = ANY (ARRAY[''self_registered''::text, ''created_by_admin''::text])))'),
      ('corporate_client', 'ck_corporate_client_submission_round', 'CHECK ((submission_round >= 1))'),
      ('corporate_client', 'ck_corporate_client_nib_trimmed', 'CHECK ((nib = btrim(nib)))'),
      ('corporate_client_document', 'ck_corporate_client_document_document_kind', 'CHECK ((document_kind = ANY (ARRAY[''nib''::text, ''npwp''::text, ''authority_proof''::text])))'),
      ('corporate_verification_decision', 'ck_corporate_verification_decision_decision', 'CHECK ((decision = ANY (ARRAY[''approved''::text, ''rejected''::text])))'),
      ('corporate_verification_decision', 'ck_corporate_verification_decision_reason_code', 'CHECK (((decision = ''rejected''::text) = (reason_code IS NOT NULL)))'),
      ('corporate_verification_decision', 'ck_corporate_verification_decision_submission_round', 'CHECK ((submission_round >= 1))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('A20 trigger: Master tanpa trigger; Transaksi persis dua trigger penolak tingkat statement (§4.5, §4.11)',
  ARRAY(SELECT format('%s: %s', tgrelid::regclass, tgname) FROM pg_trigger
         WHERE tgrelid IN ('app.corporate_client'::regclass, 'app.corporate_client_document'::regclass) AND NOT tgisinternal
        UNION ALL
        SELECT format('corporate_verification_decision: %s', coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '<kosong>'))
          FROM pg_trigger WHERE tgrelid = 'app.corporate_verification_decision'::regclass AND NOT tgisinternal
        HAVING coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '') <>
               'tg_corporate_verification_decision_reject_truncate,tg_corporate_verification_decision_reject_ud'));

-- 1b. Struktur F1-T99: corporate_member (M) dan perluasan account.
SELECT pg_temp.uji_nol('A20 corporate_member: komentar kelas M modul korporat; kolom anonymize persis job_title',
  ARRAY(SELECT coalesce(obj_description('app.corporate_member'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.corporate_member'::regclass, 'pg_class') IS DISTINCT FROM 'class:M module:korporat'
        UNION ALL
        SELECT x FROM (
          SELECT 'kolom anonymize ' || coalesce(string_agg(attname::text, ',' ORDER BY attname), '<kosong>') AS x
            FROM pg_attribute WHERE attrelid = 'app.corporate_member'::regclass AND attnum > 0 AND NOT attisdropped
             AND col_description(attrelid, attnum) = 'anonymize') s
         WHERE x <> 'kolom anonymize job_title'));
SELECT pg_temp.uji_nol('A20 corporate_member: kolom persis (STD-M + account_id, corporate_client_id, job_title, anonymized_at, recorded_at jam server KEPUTUSAN-966, member_role CR-054 P2)',
  ARRAY(SELECT format('kolom %s', x) FROM (
          SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                            ',' ORDER BY attnum) AS x
            FROM pg_attribute WHERE attrelid = 'app.corporate_member'::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
           || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
           || 'account_id:uuid:nn,corporate_client_id:uuid:nn,job_title:text:n,anonymized_at:timestamp with time zone:n,recorded_at:timestamp with time zone:nn,'
           || 'member_role:text:nn'));
SELECT pg_temp.uji_nol('A20 corporate_member: hak tabel persis (rs_app S,I,U + pekerja privasi S) dan U per kolom pekerja privasi persis',
  ARRAY(SELECT format('corporate_member: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_member'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s', k) FROM (
          SELECT string_agg(att.attname || ':' || pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY att.attname, pg_get_userbyid(x.grantee)) AS k
            FROM pg_attribute att, aclexplode(att.attacl) x
           WHERE att.attrelid = 'app.corporate_member'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL) s
         WHERE k IS DISTINCT FROM
           'anonymized_at:rs_privacy_worker:UPDATE,job_title:rs_privacy_worker:UPDATE,updated_at:rs_privacy_worker:UPDATE,updated_by:rs_privacy_worker:UPDATE'));
SELECT pg_temp.uji_nol('A20 corporate_member: index persis pk, uqp satu keanggotaan aktif per akun (M-51), ix anggota aktif per perusahaan, ix riwayat keanggotaan per akun (KEPUTUSAN-386), uq (id, akun, perusahaan) sasaran FK pemulihan A32-T13 (KEPUTUSAN-902)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_member', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_member ON app.corporate_member USING btree (id)',
    'CREATE UNIQUE INDEX uq_corporate_member_id_account_id_corporate_client_id ON app.corporate_member USING btree (id, account_id, corporate_client_id)',
    'CREATE UNIQUE INDEX uqp_corporate_member_account_id ON app.corporate_member USING btree (account_id) WHERE (deleted_at IS NULL)',
    'CREATE INDEX ix_corporate_member_corporate_client_id ON app.corporate_member USING btree (corporate_client_id) WHERE (deleted_at IS NULL)',
    'CREATE INDEX ix_corporate_member_account_id_deleted_at ON app.corporate_member USING btree (account_id, deleted_at DESC, id DESC)'])));
SELECT pg_temp.uji_nol('A20 corporate_member: FK persis, tanpa CASCADE; satu trigger penjaga kolom identitas BEFORE UPDATE FOR EACH ROW (KEPUTUSAN-962)',
  ARRAY(SELECT x FROM (VALUES
      ('fk_corporate_member_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('fk_corporate_member_updated_by', 'FOREIGN KEY (updated_by) REFERENCES app.account(id)'),
      ('fk_corporate_member_deleted_by', 'FOREIGN KEY (deleted_by) REFERENCES app.account(id)'),
      ('fk_corporate_member_account_id', 'FOREIGN KEY (account_id) REFERENCES app.account(id)'),
      ('fk_corporate_member_corporate_client_id', 'FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client(id)')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.corporate_member'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s', count(*)) FROM pg_constraint
         WHERE conrelid = 'app.corporate_member'::regclass AND contype = 'f' HAVING count(*) <> 5
        UNION ALL
        SELECT format('trigger %s', coalesce(string_agg(pg_get_triggerdef(oid), ' | ' ORDER BY tgname), '<kosong>')) FROM pg_trigger
         WHERE tgrelid = 'app.corporate_member'::regclass AND NOT tgisinternal
        HAVING coalesce(string_agg(pg_get_triggerdef(oid), ' | ' ORDER BY tgname), '') <>
               'CREATE TRIGGER tg_corporate_member_identity_immutable BEFORE UPDATE ON app.corporate_member FOR EACH ROW EXECUTE FUNCTION app.fn_corporate_member_identity_immutable() | CREATE TRIGGER tg_corporate_member_server_time BEFORE INSERT ON app.corporate_member FOR EACH ROW EXECUTE FUNCTION app.fn_recorded_at_server_time()'
        UNION ALL
        SELECT format('fungsi penjaga %s', p.proname) FROM pg_proc p
         WHERE p.oid = 'app.fn_corporate_member_identity_immutable()'::regprocedure
           AND (p.prosecdef OR p.proconfig IS DISTINCT FROM ARRAY['search_path=pg_catalog, pg_temp']
                OR has_function_privilege('public', p.oid, 'EXECUTE')
                OR p.proowner <> 'rs_migration'::regrole
                OR p.prolang <> (SELECT oid FROM pg_language WHERE lanname = 'plpgsql'))));
SELECT pg_temp.uji_nol('A1.1 account (expand F1-T99): CHECK jenis, realm, dan pasangan persis termasuk corporate_admin -> korporat; full_name tidak berubah',
  ARRAY(SELECT x FROM (VALUES
      ('ck_account_account_type', 'CHECK ((account_type = ANY (ARRAY[''patient''::text, ''health_worker''::text, ''rs_admin''::text, ''partner_admin''::text, ''corporate_admin''::text])))'),
      ('ck_account_idp_realm', 'CHECK ((idp_realm = ANY (ARRAY[''pasien''::text, ''nakes''::text, ''admin''::text, ''korporat''::text])))'),
      ('ck_account_account_type_idp_realm', 'CHECK ((((account_type = ''patient''::text) AND (idp_realm = ''pasien''::text)) OR ((account_type = ''health_worker''::text) AND (idp_realm = ''nakes''::text)) OR ((account_type = ANY (ARRAY[''rs_admin''::text, ''partner_admin''::text])) AND (idp_realm = ''admin''::text)) OR ((account_type = ''corporate_admin''::text) AND (idp_realm = ''korporat''::text))))'),
      ('ck_account_full_name', 'CHECK (((account_type <> ALL (ARRAY[''rs_admin''::text, ''partner_admin''::text])) OR (full_name IS NOT NULL)))')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.account'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('CHECK account belum tervalidasi: %s', conname) FROM pg_constraint
         WHERE conrelid = 'app.account'::regclass AND contype = 'c' AND NOT convalidated));
SELECT pg_temp.uji_nol('F1-T34 idp_event_cursor/idp_event_receipt (expand F1-T99): CHECK realm persis termasuk korporat',
  ARRAY(SELECT x FROM (VALUES
      ('idp_event_cursor', 'ck_idp_event_cursor_idp_realm', 'CHECK ((idp_realm = ANY (ARRAY[''pasien''::text, ''nakes''::text, ''admin''::text, ''korporat''::text])))'),
      ('idp_event_receipt', 'ck_idp_event_receipt_idp_realm', 'CHECK ((idp_realm = ANY (ARRAY[''pasien''::text, ''nakes''::text, ''admin''::text, ''korporat''::text])))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));

-- 2. Negatif atas pemeriksa, lalu perilaku. Semua di-ROLLBACK.
BEGIN;
DO $$
DECLARE
  c record;
  kelas text := $q$SELECT pg_temp.uji_kelas_app('app', '{consent_text_version}')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('T-06 DELETE perusahaan untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.corporate_client TO rs_app', kelas, 'T-06 corporate_client .*lebih rs_app:DELETE'),
      ('T-06 UPDATE dokumen untuk pekerja privasi', 'GRANT UPDATE ON app.corporate_client_document TO rs_privacy_worker', kelas, 'T-06 corporate_client_document .*lebih rs_privacy_worker:UPDATE'),
      ('T-06 UPDATE keputusan untuk rs_app (Transaksi, ADR-004)', 'GRANT UPDATE ON app.corporate_verification_decision TO rs_app', kelas, 'T-06 corporate_verification_decision .*lebih rs_app:UPDATE'),
      ('T-06 SELECT kolom pemutus untuk pekerja privasi (melebihi ID/FK subjek)', 'GRANT SELECT (decided_by) ON app.corporate_verification_decision TO rs_privacy_worker', kelas, 'T-06 corporate_verification_decision: SELECT per kolom rs_privacy_worker'),
      ('T-08 trigger penolak keputusan dilepas', 'DROP TRIGGER tg_corporate_verification_decision_reject_ud ON app.corporate_verification_decision', kelas, 'T-08 corporate_verification_decision'),
      ('T-08 trigger penolak keputusan dinonaktifkan', 'ALTER TABLE app.corporate_verification_decision DISABLE TRIGGER tg_corporate_verification_decision_reject_truncate', kelas, 'T-08 corporate_verification_decision'),
      ('T-07 UPDATE kolom non-anonymize keanggotaan untuk pekerja privasi', 'GRANT UPDATE (corporate_client_id) ON app.corporate_member TO rs_privacy_worker', kelas, 'T-07 corporate_member'),
      ('T-06 DELETE keanggotaan untuk rs_app (Master, ADR-003)', 'GRANT DELETE ON app.corporate_member TO rs_app', kelas, 'T-06 corporate_member .*lebih rs_app:DELETE'),
      ('index uqp nib aktif tanpa syarat status terdeteksi (CR-035)', 'DROP INDEX app.uqp_corporate_client_nib_active; CREATE UNIQUE INDEX uqp_corporate_client_nib_active ON app.corporate_client (nib) WHERE deleted_at IS NULL',
       $q$SELECT pg_temp.uji_indeks('app.corporate_client', ARRAY['CREATE UNIQUE INDEX pk_corporate_client ON app.corporate_client USING btree (id)', 'CREATE UNIQUE INDEX uqp_corporate_client_nib_active ON app.corporate_client USING btree (nib) WHERE ((deleted_at IS NULL) AND (status = ''active''::text))', 'CREATE INDEX ix_corporate_client_nib ON app.corporate_client USING btree (nib) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_corporate_client_submitted_at_pending ON app.corporate_client USING btree (submitted_at) WHERE ((deleted_at IS NULL) AND (status = ''pending_verification''::text))'])$q$,
       'index app.corporate_client kurang: .*status = ''active'''),
      ('index uqp nib lama (status apa pun) kembali terdeteksi (CR-035)', 'CREATE UNIQUE INDEX uqp_corporate_client_nib ON app.corporate_client (nib) WHERE deleted_at IS NULL',
       $q$SELECT pg_temp.uji_indeks('app.corporate_client', ARRAY['CREATE UNIQUE INDEX pk_corporate_client ON app.corporate_client USING btree (id)', 'CREATE UNIQUE INDEX uqp_corporate_client_nib_active ON app.corporate_client USING btree (nib) WHERE ((deleted_at IS NULL) AND (status = ''active''::text))', 'CREATE INDEX ix_corporate_client_nib ON app.corporate_client USING btree (nib) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_corporate_client_submitted_at_pending ON app.corporate_client USING btree (submitted_at) WHERE ((deleted_at IS NULL) AND (status = ''pending_verification''::text))'])$q$,
       'index app.corporate_client lebih: .*uqp_corporate_client_nib ')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

-- Data awal oleh pemilik skema (data sintetis): akun Verifikator dan empat berkas dokumen tervalidasi.
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
  VALUES ('00000000-0000-7000-8000-0000000a2001', 'rs_admin', 'admin', 'sub-a20-1', 'a20-1@contoh.invalid', 'active', now(), 'Verifikator Sintetis');
INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at)
  VALUES ('00000000-0000-7000-8000-0000000a2011', 'identity_document', 'a20-objek-1', 'corporate_document', 'application/pdf', 10, decode(repeat('a1', 32), 'hex'), now()),
         ('00000000-0000-7000-8000-0000000a2012', 'identity_document', 'a20-objek-2', 'corporate_document', 'application/pdf', 10, decode(repeat('a2', 32), 'hex'), now()),
         ('00000000-0000-7000-8000-0000000a2013', 'identity_document', 'a20-objek-3', 'corporate_document', 'application/pdf', 10, decode(repeat('a3', 32), 'hex'), now()),
         ('00000000-0000-7000-8000-0000000a2014', 'identity_document', 'a20-objek-4', 'corporate_document', 'application/pdf', 10, decode(repeat('a4', 32), 'hex'), now());
RESET ROLE;

-- corporate_client (M).
SELECT pg_temp.uji_boleh('A20 rs_api mendaftarkan perusahaan menunggu verifikasi (US-1901 AC1)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2021'', ''PT Sintetis Satu'', ''NIB-UJI-1'', ''NPWP-UJI-1'', ''Jl. Uji 1'', ''0210000001'', ''pending_verification'', ''self_registered'')', 1);
SELECT pg_temp.uji_boleh('A20 rs_api membuat perusahaan aktif oleh admin (US-1903 AC1)', 'rs_api',
  'INSERT INTO app.corporate_client (id, created_by, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2022'', ''00000000-0000-7000-8000-0000000a2001'', ''PT Sintetis Dua'', ''NIB-UJI-2'', ''NPWP-UJI-2'', ''Jl. Uji 2'', ''0210000002'', ''active'', ''created_by_admin'')', 1);
-- CR-035 (Q10 = B2): NIB unik hanya di antara perusahaan Aktif yang belum dihapus lunak.
SELECT pg_temp.uji_boleh('A20 pengajuan menunggu verifikasi boleh memakai NIB perusahaan Aktif (CR-035)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2027'', ''PT Lain Menunggu'', ''NIB-UJI-2'', ''NPWP-UJI-7'', ''Jl. Uji 7'', ''0210000007'', ''pending_verification'', ''self_registered'')', 1);
SELECT pg_temp.uji_boleh('A20 pengajuan ditolak boleh memakai NIB yang sama (CR-035)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2028'', ''PT Lain Ditolak'', ''NIB-UJI-2'', ''NPWP-UJI-8'', ''Jl. Uji 8'', ''0210000008'', ''rejected'', ''self_registered'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG perusahaan Aktif kedua dengan NIB sama ditolak (CR-035, US-1903 AC4)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2023'', ''PT Lain'', ''NIB-UJI-2'', ''NPWP-UJI-3'', ''Jl. Uji 3'', ''0210000003'', ''active'', ''created_by_admin'')',
  '23505', 'uqp_corporate_client_nib_active');
SELECT pg_temp.uji_tolak('A20 NEG persetujuan pengajuan ber-NIB perusahaan Aktif ditolak database (CR-035, 4090116)', 'rs_api',
  'UPDATE app.corporate_client SET status = ''active'' WHERE id = ''00000000-0000-7000-8000-0000000a2027''',
  '23505', 'uqp_corporate_client_nib_active');
-- Review T1 CR-035 (DBA 5): pemilik pertama yang Nonaktif atau sudah dihapus lunak tidak menghalangi perusahaan
-- Aktif kedua dengan NIB yang sama (predikat index: deleted_at IS NULL AND status = 'active').
SELECT pg_temp.uji_boleh('A20 perusahaan Aktif pertama dinonaktifkan (CR-035)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2024'', ''PT Nonaktif'', ''NIB-UJI-9'', ''NPWP-UJI-4'', ''Jl. Uji 4'', ''0210000004'', ''inactive'', ''created_by_admin'')', 1);
SELECT pg_temp.uji_boleh('A20 perusahaan Aktif kedua boleh memakai NIB pemilik pertama yang Nonaktif (CR-035)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2025'', ''PT Aktif Pengganti'', ''NIB-UJI-9'', ''NPWP-UJI-5'', ''Jl. Uji 5'', ''0210000005'', ''active'', ''created_by_admin'')', 1);
SELECT pg_temp.uji_boleh('A20 perusahaan Aktif pertama ber-NIB-UJI-10 (CR-035)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2026'', ''PT Aktif Dihapus'', ''NIB-UJI-10'', ''NPWP-UJI-6'', ''Jl. Uji 6'', ''0210000006'', ''active'', ''created_by_admin'')', 1);
SELECT pg_temp.uji_boleh('A20 perusahaan Aktif pertama dihapus lunak (ADR-003)', 'rs_api',
  'UPDATE app.corporate_client SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a2001'', delete_reason = ''uji CR-035'' WHERE id = ''00000000-0000-7000-8000-0000000a2026''', 1);
SELECT pg_temp.uji_boleh('A20 perusahaan Aktif kedua boleh memakai NIB pemilik Aktif yang sudah dihapus lunak (CR-035)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2029'', ''PT Aktif Baru'', ''NIB-UJI-10'', ''NPWP-UJI-9'', ''Jl. Uji 9'', ''0210000009'', ''active'', ''created_by_admin'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG status di luar daftar', 'rs_api',
  'UPDATE app.corporate_client SET status = ''verified'' WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23514', 'ck_corporate_client_status');
SELECT pg_temp.uji_tolak('A20 NEG asal di luar daftar', 'rs_api',
  'UPDATE app.corporate_client SET origin = ''imported'' WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23514', 'ck_corporate_client_origin');
SELECT pg_temp.uji_tolak('A20 NEG NIB kosong', 'rs_api',
  'UPDATE app.corporate_client SET nib = ''  '' WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23514', 'ck_corporate_client_nib_(length|trimmed)');
SELECT pg_temp.uji_tolak('A20 NEG NIB dengan spasi tepi tidak lolos sebagai NIB lain (review DBA)', 'rs_api',
  'INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES (''00000000-0000-7000-8000-0000000a2023'', ''PT Lain'', '' 123'', ''NPWP-UJI-3'', ''Jl. Uji 3'', ''0210000003'', ''pending_verification'', ''self_registered'')',
  '23514', 'ck_corporate_client_nib_trimmed');
SELECT pg_temp.uji_tolak('A20 NEG NIB dengan spasi akhir', 'rs_api',
  'UPDATE app.corporate_client SET nib = ''NIB-UJI-1 '' WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23514', 'ck_corporate_client_nib_trimmed');
SELECT pg_temp.uji_tolak('A20 NEG nama badan usaha melebihi batas', 'rs_api',
  'UPDATE app.corporate_client SET legal_name = repeat(''x'', 201) WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23514', 'ck_corporate_client_legal_name_length');
SELECT pg_temp.uji_tolak('A20 NEG pengajuan ke-0', 'rs_api',
  'UPDATE app.corporate_client SET submission_round = 0 WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23514', 'ck_corporate_client_submission_round');
SELECT pg_temp.uji_tolak('A20 NEG soft delete tanpa alasan', 'rs_api',
  'UPDATE app.corporate_client SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2022''', '23514', 'ck_corporate_client_soft_delete');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE perusahaan (Master, ADR-003)', 'rs_api',
  'DELETE FROM app.corporate_client', '42501', 'permission denied for table corporate_client');
SELECT pg_temp.uji_tolak('A20 NEG rs_worker TRUNCATE perusahaan', 'rs_worker',
  'TRUNCATE app.corporate_client CASCADE', '42501', 'permission denied for table');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi UPDATE perusahaan (tanpa kolom anonymize)', 'rs_privacy_worker_login',
  'UPDATE app.corporate_client SET updated_at = now()', '42501', 'permission denied for table corporate_client');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca perusahaan', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_client', '42501', 'permission denied for table corporate_client');
SELECT pg_temp.uji_tolak('A20 NEG rotasi kunci membaca perusahaan', 'rs_key_rotation',
  'SELECT id FROM app.corporate_client', '42501', 'permission denied for table corporate_client');

-- corporate_client_document (M).
SELECT pg_temp.uji_boleh('A20 rs_api menyimpan dokumen NIB, NPWP, bukti kewenangan (US-1901 AC1, C21-P4 4b)', 'rs_api',
  'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a2031'', ''00000000-0000-7000-8000-0000000a2021'', ''nib'', ''00000000-0000-7000-8000-0000000a2011''), '
  || '(''00000000-0000-7000-8000-0000000a2032'', ''00000000-0000-7000-8000-0000000a2021'', ''npwp'', ''00000000-0000-7000-8000-0000000a2012''), '
  || '(''00000000-0000-7000-8000-0000000a2033'', ''00000000-0000-7000-8000-0000000a2021'', ''authority_proof'', ''00000000-0000-7000-8000-0000000a2013'')', 3);
SELECT pg_temp.uji_tolak('A20 NEG dokumen aktif kedua untuk jenis yang sama', 'rs_api',
  'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2034'', ''00000000-0000-7000-8000-0000000a2021'', ''authority_proof'', ''00000000-0000-7000-8000-0000000a2014'')',
  '23505', 'uqp_corp_client_doc_corporate_client_id_document_kind');
SELECT pg_temp.uji_tolak('A20 NEG satu berkas dipakai dua dokumen (perusahaan lain)', 'rs_api',
  'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2034'', ''00000000-0000-7000-8000-0000000a2022'', ''nib'', ''00000000-0000-7000-8000-0000000a2011'')',
  '23505', 'uq_corporate_client_document_stored_file_id');
SELECT pg_temp.uji_tolak('A20 NEG jenis dokumen di luar daftar', 'rs_api',
  'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2034'', ''00000000-0000-7000-8000-0000000a2022'', ''ktp'', ''00000000-0000-7000-8000-0000000a2014'')',
  '23514', 'ck_corporate_client_document_document_kind');
SELECT pg_temp.uji_tolak('A20 NEG dokumen untuk perusahaan yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2034'', ''00000000-0000-7000-8000-0000000affff'', ''nib'', ''00000000-0000-7000-8000-0000000a2014'')',
  '23503', 'fk_corporate_client_document_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG dokumen dengan berkas yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2034'', ''00000000-0000-7000-8000-0000000a2022'', ''nib'', ''00000000-0000-7000-8000-0000000affff'')',
  '23503', 'fk_corporate_client_document_stored_file_id');
SELECT pg_temp.uji_boleh('A20 penggantian bukti kewenangan: baris lama dihapus lunak lalu baris baru disisipkan (US-1902 AC3)', 'rs_api',
  'WITH lama AS (UPDATE app.corporate_client_document SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a2001'', delete_reason = ''diganti'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2033'' RETURNING corporate_client_id) '
  || 'INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a2034'', corporate_client_id, ''authority_proof'', ''00000000-0000-7000-8000-0000000a2014'' FROM lama', 1);
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE dokumen (Master, ADR-003)', 'rs_api',
  'DELETE FROM app.corporate_client_document', '42501', 'permission denied for table corporate_client_document');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi UPDATE dokumen', 'rs_privacy_worker_login',
  'UPDATE app.corporate_client_document SET updated_at = now()', '42501', 'permission denied for table corporate_client_document');
SELECT pg_temp.uji_boleh('A20 pekerja privasi membaca dokumen (Master: S)', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_client_document', 4);

-- corporate_verification_decision (T).
SELECT pg_temp.uji_tolak('A20 NEG penolakan tanpa kode alasan (US-1902 AC3)', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2041'', ''00000000-0000-7000-8000-0000000a2021'', 1, ''rejected'', ''00000000-0000-7000-8000-0000000a2001'')',
  '23514', 'ck_corporate_verification_decision_reason_code');
SELECT pg_temp.uji_tolak('A20 NEG persetujuan dengan kode alasan', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, reason_code, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2041'', ''00000000-0000-7000-8000-0000000a2021'', 1, ''approved'', ''x'', ''00000000-0000-7000-8000-0000000a2001'')',
  '23514', 'ck_corporate_verification_decision_reason_code');
SELECT pg_temp.uji_tolak('A20 NEG keputusan tanpa pemutus', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision) VALUES (''00000000-0000-7000-8000-0000000a2041'', ''00000000-0000-7000-8000-0000000a2021'', 1, ''approved'')',
  '23502', 'decided_by');
SELECT pg_temp.uji_tolak('A20 NEG keputusan di luar daftar', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2041'', ''00000000-0000-7000-8000-0000000a2021'', 1, ''pending'', ''00000000-0000-7000-8000-0000000a2001'')',
  '23514', 'ck_corporate_verification_decision_decision');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat penolakan pengajuan ke-1 dengan kode alasan', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, created_by, corporate_client_id, submission_round, decision, reason_code, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2041'', ''00000000-0000-7000-8000-0000000a2001'', ''00000000-0000-7000-8000-0000000a2021'', 1, ''rejected'', ''authority_proof_insufficient'', ''00000000-0000-7000-8000-0000000a2001'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG keputusan kedua atas pengajuan yang sama ditolak (keputusan pertama menang, US-1902 AC4)', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2042'', ''00000000-0000-7000-8000-0000000a2021'', 1, ''approved'', ''00000000-0000-7000-8000-0000000a2001'')',
  '23505', 'uq_corp_verif_decision_corporate_client_id_submission_round');
SELECT pg_temp.uji_boleh('A20 pengajuan ulang setelah ditolak (US-1902 AC3): putaran naik', 'rs_api',
  'UPDATE app.corporate_client SET submission_round = submission_round + 1, submitted_at = now(), status = ''pending_verification'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2021''', 1);
SELECT pg_temp.uji_boleh('A20 keputusan atas pengajuan ke-2 diterima', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2042'', ''00000000-0000-7000-8000-0000000a2021'', 2, ''approved'', ''00000000-0000-7000-8000-0000000a2001'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG keputusan untuk perusahaan yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2043'', ''00000000-0000-7000-8000-0000000affff'', 1, ''approved'', ''00000000-0000-7000-8000-0000000a2001'')',
  '23503', 'fk_corporate_verification_decision_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG pemutus yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_verification_decision (id, corporate_client_id, submission_round, decision, decided_by) VALUES (''00000000-0000-7000-8000-0000000a2043'', ''00000000-0000-7000-8000-0000000a2022'', 1, ''approved'', ''00000000-0000-7000-8000-0000000affff'')',
  '23503', 'fk_corporate_verification_decision_decided_by');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE keputusan (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_verification_decision SET decision = ''approved''', '42501', 'permission denied for table corporate_verification_decision');
SELECT pg_temp.uji_tolak('A20 NEG rs_worker DELETE keputusan', 'rs_worker',
  'DELETE FROM app.corporate_verification_decision', '42501', 'permission denied for table corporate_verification_decision');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE keputusan ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_verification_decision SET decision = ''approved''', '42501', '^immutable_violation: UPDATE on app\.corporate_verification_decision rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik DELETE keputusan ditolak trigger', 'rs_migration',
  'DELETE FROM app.corporate_verification_decision', '42501', '^immutable_violation: DELETE on app\.corporate_verification_decision rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE keputusan ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_verification_decision', '42501', '^immutable_violation: TRUNCATE on app\.corporate_verification_decision rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca keputusan (tanpa FK subjek data pribadi)', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_verification_decision', '42501', 'permission denied for table corporate_verification_decision');
-- account (expand F1-T99) dan corporate_member (M).
SELECT pg_temp.uji_boleh('A1.1 rs_api membuat akun HR corporate_admin di realm korporat (ADR-027 butir 3)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES '
  || '(''00000000-0000-7000-8000-0000000a2051'', ''corporate_admin'', ''korporat'', ''sub-hr-1'', ''hr1@contoh.invalid'', ''pending_activation'', now(), ''HR Sintetis Satu''), '
  || '(''00000000-0000-7000-8000-0000000a2052'', ''corporate_admin'', ''korporat'', ''sub-hr-2'', ''hr2@contoh.invalid'', ''pending_activation'', now(), NULL)', 2);
SELECT pg_temp.uji_tolak('A1.1 NEG corporate_admin di realm admin', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-0000000a2053'', ''corporate_admin'', ''admin'', ''sub-hr-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_account_type_idp_realm');
SELECT pg_temp.uji_tolak('A1.1 NEG corporate_admin di realm pasien', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-0000000a2053'', ''corporate_admin'', ''pasien'', ''sub-hr-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_account_type_idp_realm');
SELECT pg_temp.uji_tolak('A1.1 NEG pasien di realm korporat', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-0000000a2053'', ''patient'', ''korporat'', ''sub-hr-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_account_type_idp_realm');
SELECT pg_temp.uji_tolak('A1.1 NEG admin Ruang Sehat di realm korporat', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES (''00000000-0000-7000-8000-0000000a2053'', ''rs_admin'', ''korporat'', ''sub-hr-x'', ''x@contoh.invalid'', ''active'', now(), ''X'')',
  '23514', 'ck_account_account_type_idp_realm');
SELECT pg_temp.uji_tolak('A1.1 NEG jenis akun di luar daftar', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-0000000a2053'', ''corporate_owner'', ''korporat'', ''sub-hr-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_(account_type_idp_realm|account_type)');
SELECT pg_temp.uji_boleh('F1-T34 rs_worker mencatat posisi baca dan tanda terima realm korporat', 'rs_worker',
  'WITH c AS (INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms) VALUES (''00000000-0000-7000-8000-0000000a2071'', ''korporat'', 0) RETURNING id) '
  || 'INSERT INTO app.idp_event_receipt (id, idp_realm, idp_event_id, event_time) SELECT ''00000000-0000-7000-8000-0000000a2072'', ''korporat'', ''0193a1b2-0000-7000-8000-000000000001'', now() FROM c', 1);
SELECT pg_temp.uji_tolak('F1-T34 NEG realm rme tetap ditolak pengambil event Ruang Sehat', 'rs_worker',
  'INSERT INTO app.idp_event_receipt (id, idp_realm, idp_event_id, event_time) VALUES (''00000000-0000-7000-8000-0000000a2073'', ''rme'', ''0193a1b2-0000-7000-8000-000000000002'', now())',
  '23514', 'ck_idp_event_receipt_idp_realm');
SELECT pg_temp.uji_tolak('A1.1 NEG subjek IdP ganda di realm korporat (akun aktif)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-0000000a2053'', ''corporate_admin'', ''korporat'', ''sub-hr-1'', ''lain@contoh.invalid'', ''active'', now())',
  '23505', 'uqp_account_idp_realm_idp_subject');

SELECT pg_temp.uji_boleh('A20 rs_api mencatat keanggotaan HR pertama dengan jabatan (US-1901 AC1)', 'rs_api',
  'INSERT INTO app.corporate_member (id, account_id, corporate_client_id, job_title) VALUES (''00000000-0000-7000-8000-0000000a2061'', ''00000000-0000-7000-8000-0000000a2051'', ''00000000-0000-7000-8000-0000000a2021'', ''Manajer SDM'')', 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat keanggotaan HR undangan tanpa jabatan (US-1904 AC2)', 'rs_api',
  'INSERT INTO app.corporate_member (id, created_by, account_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2062'', ''00000000-0000-7000-8000-0000000a2051'', ''00000000-0000-7000-8000-0000000a2052'', ''00000000-0000-7000-8000-0000000a2021'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan aktif kedua untuk akun yang sama di perusahaan lain (ADR-028 butir 1, M-51)', 'rs_api',
  'INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2063'', ''00000000-0000-7000-8000-0000000a2051'', ''00000000-0000-7000-8000-0000000a2022'')',
  '23505', 'uqp_corporate_member_account_id');
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan aktif kedua untuk akun yang sama di perusahaan yang sama', 'rs_api',
  'INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2063'', ''00000000-0000-7000-8000-0000000a2051'', ''00000000-0000-7000-8000-0000000a2021'')',
  '23505', 'uqp_corporate_member_account_id');
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan ke perusahaan yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2063'', ''00000000-0000-7000-8000-0000000a2001'', ''00000000-0000-7000-8000-0000000affff'')',
  '23503', 'fk_corporate_member_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan untuk akun yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2063'', ''00000000-0000-7000-8000-0000000affff'', ''00000000-0000-7000-8000-0000000a2021'')',
  '23503', 'fk_corporate_member_account_id');
SELECT pg_temp.uji_tolak('A20 NEG jabatan kosong', 'rs_api',
  'UPDATE app.corporate_member SET job_title = '' '' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '23514', 'ck_corporate_member_job_title_length');
SELECT pg_temp.uji_tolak('A20 NEG pencabutan keanggotaan tanpa alasan', 'rs_api',
  'UPDATE app.corporate_member SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2062''', '23514', 'ck_corporate_member_soft_delete');
SELECT pg_temp.uji_boleh('A20 perpindahan keanggotaan: baris lama dihapus lunak lalu keanggotaan baru di perusahaan lain (M-51)', 'rs_api',
  'WITH lama AS (UPDATE app.corporate_member SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a2051'', delete_reason = ''pindah'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2062'' RETURNING account_id) '
  || 'INSERT INTO app.corporate_member (id, account_id, corporate_client_id) SELECT ''00000000-0000-7000-8000-0000000a2063'', account_id, ''00000000-0000-7000-8000-0000000a2022'' FROM lama', 1);
SELECT pg_temp.uji_tolak('A20 NEG rs_api memundurkan created_at keanggotaan (trigger, KEPUTUSAN-962, review DBA 73186d5 butir 1)', 'rs_api',
  'UPDATE app.corporate_member SET created_at = now() - interval ''30 days'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api memindahkan keanggotaan lewat UPDATE perusahaan (trigger, KEPUTUSAN-962)', 'rs_api',
  'UPDATE app.corporate_member SET corporate_client_id = ''00000000-0000-7000-8000-0000000a2022'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengganti akun keanggotaan (trigger, KEPUTUSAN-962)', 'rs_api',
  'UPDATE app.corporate_member SET account_id = ''00000000-0000-7000-8000-0000000a2052'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengganti id keanggotaan (trigger, KEPUTUSAN-962; review DBA 44b9a51)', 'rs_api',
  'UPDATE app.corporate_member SET id = ''00000000-0000-7000-8000-0000000a2069'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengganti created_by keanggotaan (trigger, KEPUTUSAN-962; review DBA 44b9a51)', 'rs_api',
  'UPDATE app.corporate_member SET created_by = ''00000000-0000-7000-8000-0000000a2052'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api memundurkan recorded_at keanggotaan (trigger, KEPUTUSAN-966)', 'rs_api',
  'UPDATE app.corporate_member SET recorded_at = now() - interval ''30 days'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api memulihkan keanggotaan yang dihapus lunak (trigger, KEPUTUSAN-966)', 'rs_api',
  'UPDATE app.corporate_member SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2062''', '42501', 'soft delete cannot be reversed');
SELECT pg_temp.uji_tolak('A20 NEG pemilik skema pun tidak dapat memulihkan keanggotaan yang dihapus lunak (KEPUTUSAN-966)', 'rs_migration',
  'UPDATE app.corporate_member SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2062''', '42501', 'soft delete cannot be reversed');
SELECT pg_temp.uji_boleh('A20 recorded_at keanggotaan sisipan = jam server transaksi (KEPUTUSAN-966)', 'rs_api',
  'SELECT 1 FROM app.corporate_member WHERE id = ''00000000-0000-7000-8000-0000000a2063'' AND recorded_at = now()', 1);
SELECT pg_temp.uji_tolak('A20 NEG pemilik skema pun tidak dapat memundurkan created_at keanggotaan (trigger berlaku semua role, KEPUTUSAN-962)', 'rs_migration',
  'UPDATE app.corporate_member SET created_at = now() - interval ''30 days'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', '^immutable_violation: corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE keanggotaan (Master, ADR-003)', 'rs_api',
  'DELETE FROM app.corporate_member', '42501', 'permission denied for table corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rs_api TRUNCATE keanggotaan', 'rs_api',
  'TRUNCATE app.corporate_member', '42501', 'permission denied for table corporate_member');
SELECT pg_temp.uji_boleh('A20 pekerja privasi menganonimkan jabatan', 'rs_privacy_worker_login',
  'UPDATE app.corporate_member SET job_title = NULL, anonymized_at = now(), updated_at = now(), updated_by = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2061''', 1);
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi memindahkan keanggotaan (corporate_client_id)', 'rs_privacy_worker_login',
  'UPDATE app.corporate_member SET corporate_client_id = ''00000000-0000-7000-8000-0000000a2022'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', 'permission denied for table corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi mencabut keanggotaan (deleted_at)', 'rs_privacy_worker_login',
  'UPDATE app.corporate_member SET deleted_at = now(), delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-0000000a2061''', '42501', 'permission denied for table corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca keanggotaan', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_member', '42501', 'permission denied for table corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG rotasi kunci membaca keanggotaan', 'rs_key_rotation',
  'SELECT id FROM app.corporate_member', '42501', 'permission denied for table corporate_member');
SELECT pg_temp.uji_tolak('A20 NEG perusahaan yang punya keputusan tidak dapat dihapus keras walau oleh pemilik (FK NO ACTION)', 'rs_migration',
  'DELETE FROM app.corporate_client WHERE id = ''00000000-0000-7000-8000-0000000a2021''', '23503', 'fk_');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_client) OR EXISTS (SELECT 1 FROM app.corporate_client_document)
     OR EXISTS (SELECT 1 FROM app.corporate_verification_decision) OR EXISTS (SELECT 1 FROM app.corporate_member)
     OR EXISTS (SELECT 1 FROM app.stored_file) OR EXISTS (SELECT 1 FROM app.idp_event_cursor) OR EXISTS (SELECT 1 FROM app.idp_event_receipt)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 3. CR-040 (keputusan user Q34 = A, KEPUTUSAN-442/443): corporate_client_correction (T), nilai sebelumnya field
-- yang dikoreksi HR pada satu pengajuan ulang. Aturan kelas T generik (hak, trigger) juga diperiksa kelas-app.sql.
SELECT pg_temp.uji_nol('A20 corporate_client_correction: komentar kelas T (alias), kolom persis, tanpa kolom berkomentar (anonymize)',
  ARRAY(SELECT coalesce(obj_description('app.corporate_client_correction'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.corporate_client_correction'::regclass, 'pg_class')
               IS DISTINCT FROM 'class:T module:korporat alias:corp_client_corr'
        UNION ALL
        SELECT format('kolom %s', x) FROM (
          SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                            ',' ORDER BY attnum) AS x
            FROM pg_attribute WHERE attrelid = 'app.corporate_client_correction'::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,corporate_client_id:uuid:nn,'
           || 'submission_round:integer:nn,previous_legal_name:text:n,previous_nib_last4:text:n,previous_npwp_last4:text:n,'
           || 'previous_office_address:text:n,previous_office_phone:text:n'
        UNION ALL
        SELECT format('kolom berkomentar %s', attname) FROM pg_attribute
         WHERE attrelid = 'app.corporate_client_correction'::regclass AND attnum > 0 AND NOT attisdropped
           AND col_description(attrelid, attnum) IS NOT NULL));
SELECT pg_temp.uji_nol('A20 corporate_client_correction: hak persis rs_app S,I (Transaksi); tanpa pekerja privasi, relay, PUBLIC, hak per kolom',
  ARRAY(SELECT format('corporate_client_correction: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_client_correction'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s', attname) FROM pg_attribute
         WHERE attrelid = 'app.corporate_client_correction'::regclass AND attnum > 0 AND attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A20 corporate_client_correction: index persis pk, uq (perusahaan, putaran)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_client_correction', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_client_correction ON app.corporate_client_correction USING btree (id)',
    'CREATE UNIQUE INDEX uq_corp_client_corr_corporate_client_id_submission_round ON app.corporate_client_correction USING btree (corporate_client_id, submission_round)'])));
SELECT pg_temp.uji_nol('A20 corporate_client_correction: FK persis tanpa CASCADE, CHECK putaran dan 4 karakter NIB/NPWP, dua trigger penolak',
  ARRAY(SELECT x FROM (VALUES
      ('fk_corporate_client_correction_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('fk_corporate_client_correction_corporate_client_id', 'FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client(id)'),
      ('ck_corp_client_corr_submission_round', 'CHECK ((submission_round >= 2))'),
      ('ck_corp_client_corr_prev_nib_last4_length', 'CHECK (((previous_nib_last4 IS NULL) OR ((char_length(previous_nib_last4) >= 1) AND (char_length(previous_nib_last4) <= 4))))'),
      ('ck_corp_client_corr_prev_npwp_last4_length', 'CHECK (((previous_npwp_last4 IS NULL) OR ((char_length(previous_npwp_last4) >= 1) AND (char_length(previous_npwp_last4) <= 4))))')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.corporate_client_correction'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s', count(*)) FROM pg_constraint
         WHERE conrelid = 'app.corporate_client_correction'::regclass AND contype = 'f' HAVING count(*) <> 2
        UNION ALL
        SELECT format('trigger %s', coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '<kosong>'))
          FROM pg_trigger WHERE tgrelid = 'app.corporate_client_correction'::regclass AND NOT tgisinternal
        HAVING coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '') <>
               'tg_corporate_client_correction_reject_truncate,tg_corporate_client_correction_reject_ud'));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2101', 'corporate_admin', 'korporat', 'sub-a20-corr', 'a20-corr@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin, submission_round)
  VALUES ('00000000-0000-7000-8000-0000000a2102', 'PT Koreksi Sintetis', '9900000000101', '9900000000000101', 'Jl. Uji Koreksi', '0210000101',
          'pending_verification', 'self_registered', 2);
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api mencatat koreksi putaran 2 (NIB/NPWP hanya 4 karakter terakhir, CR-040)', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, created_by, corporate_client_id, submission_round, previous_legal_name, previous_nib_last4, previous_npwp_last4) VALUES (''00000000-0000-7000-8000-0000000a2111'', ''00000000-0000-7000-8000-0000000a2101'', ''00000000-0000-7000-8000-0000000a2102'', 2, ''PT Lama Sintetis'', ''0001'', ''0002'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG koreksi kedua untuk putaran yang sama (CR-040)', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2112'', ''00000000-0000-7000-8000-0000000a2102'', 2, ''0210000000'')',
  '23505', 'uq_corp_client_corr_corporate_client_id_submission_round');
SELECT pg_temp.uji_tolak('A20 NEG koreksi pada putaran 1 (pengajuan pertama, tanpa putaran sebelumnya)', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2112'', ''00000000-0000-7000-8000-0000000a2102'', 1, ''0210000000'')',
  '23514', 'ck_corp_client_corr_submission_round');
SELECT pg_temp.uji_tolak('A20 NEG koreksi tanpa field yang berubah', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round) VALUES (''00000000-0000-7000-8000-0000000a2112'', ''00000000-0000-7000-8000-0000000a2102'', 3)',
  '23514', 'ck_corp_client_corr_any_field');
SELECT pg_temp.uji_tolak('A20 NEG NIB sebelumnya lengkap tidak boleh disimpan (minimasi data, KEPUTUSAN-443)', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round, previous_nib_last4) VALUES (''00000000-0000-7000-8000-0000000a2112'', ''00000000-0000-7000-8000-0000000a2102'', 3, ''9900000000101'')',
  '23514', 'ck_corp_client_corr_prev_nib_last4_length');
SELECT pg_temp.uji_tolak('A20 NEG NPWP sebelumnya lengkap tidak boleh disimpan (NPWP Terbatas, DD A20)', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round, previous_npwp_last4) VALUES (''00000000-0000-7000-8000-0000000a2112'', ''00000000-0000-7000-8000-0000000a2102'', 3, ''9900000000000101'')',
  '23514', 'ck_corp_client_corr_prev_npwp_last4_length');
SELECT pg_temp.uji_tolak('A20 NEG koreksi untuk perusahaan yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2112'', ''00000000-0000-7000-8000-0000000affff'', 2, ''0210000000'')',
  '23503', 'fk_corporate_client_correction_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE koreksi (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_client_correction SET previous_legal_name = ''x''', '42501', 'permission denied for table corporate_client_correction');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE koreksi (Transaksi, ADR-004)', 'rs_api',
  'DELETE FROM app.corporate_client_correction', '42501', 'permission denied for table corporate_client_correction');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE koreksi ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_client_correction SET previous_legal_name = ''x''', '42501', '^immutable_violation: UPDATE on app\.corporate_client_correction rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik DELETE koreksi ditolak trigger', 'rs_migration',
  'DELETE FROM app.corporate_client_correction', '42501', '^immutable_violation: DELETE on app\.corporate_client_correction rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE koreksi ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_client_correction', '42501', '^immutable_violation: TRUNCATE on app\.corporate_client_correction rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca koreksi (tanpa FK subjek data pribadi)', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_client_correction', '42501', 'permission denied for table corporate_client_correction');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca koreksi', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_client_correction', '42501', 'permission denied for table corporate_client_correction');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_client_correction) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-040: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-040: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 3b. CR-054 paket 2 (migrasi 20261208500000, adendum ADR-028 2026-12-08): corporate_member.member_role,
-- corporate_member_role_event (T), corporate_client_contact_change (T). Aturan kelas T generik juga diperiksa
-- kelas-app.sql. Backfill Super Admin (Q1 butir 3) berjalan pada database kosong di sini (nol baris); logikanya
-- ditinjau DBA (usulan TD: fixture data sebelum migrasi).
SELECT pg_temp.uji_nol('A20 corporate_member.member_role: CHECK hr|super_admin, bawaan hr',
  ARRAY(SELECT format('ck: %s', coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'))
          FROM (SELECT 1) d LEFT JOIN pg_constraint k
            ON k.conname = 'ck_corporate_member_member_role' AND k.conrelid = 'app.corporate_member'::regclass
         WHERE pg_get_constraintdef(k.oid) IS DISTINCT FROM
               'CHECK ((member_role = ANY (ARRAY[''hr''::text, ''super_admin''::text])))'
        UNION ALL
        SELECT format('bawaan %s', coalesce(pg_get_expr(d.adbin, d.adrelid), '<tidak ada>'))
          FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
         WHERE a.attrelid = 'app.corporate_member'::regclass AND a.attname = 'member_role'
           AND pg_get_expr(d.adbin, d.adrelid) IS DISTINCT FROM '''hr''::text'));
SELECT pg_temp.uji_nol('A20 CR-054: komentar kelas T (alias), kolom persis, tanpa kolom berkomentar',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('corporate_member_role_event', 'class:T module:korporat alias:corp_member_role_event'),
                       ('corporate_client_contact_change', 'class:T module:korporat alias:corp_client_contact_chg')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k
        UNION ALL
        SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('corporate_member_role_event',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,corporate_member_id:uuid:nn,'
             || 'account_id:uuid:nn,corporate_client_id:uuid:nn,previous_role:text:n,new_role:text:nn,reason:text:nn'),
            ('corporate_client_contact_change',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:nn,corporate_client_id:uuid:nn,'
             || 'previous_office_address:text:n,previous_office_phone:text:n')) v(t, k)
          LEFT JOIN LATERAL (
            SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                              ',' ORDER BY attnum) AS x
              FROM pg_attribute WHERE attrelid = to_regclass('app.' || v.t) AND attnum > 0 AND NOT attisdropped) s ON true
         WHERE s.x IS DISTINCT FROM v.k
        UNION ALL
        SELECT format('kolom berkomentar %s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.corporate_member_role_event'::regclass, 'app.corporate_client_contact_change'::regclass)
           AND attnum > 0 AND NOT attisdropped AND col_description(attrelid, attnum) IS NOT NULL));
SELECT pg_temp.uji_nol('A20 CR-054: hak persis rs_app S,I (Transaksi); tanpa pekerja privasi, relay, PUBLIC, hak per kolom',
  ARRAY(SELECT format('%s: %s', t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('corporate_member_role_event'), ('corporate_client_contact_change')) v(t)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.corporate_member_role_event'::regclass, 'app.corporate_client_contact_change'::regclass)
           AND attnum > 0 AND attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A20 CR-054: index persis (pk, pelayan FK komposit, riwayat per perusahaan; pk, J3 per perusahaan)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_member_role_event', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_member_role_event ON app.corporate_member_role_event USING btree (id)',
    'CREATE INDEX ix_corporate_member_role_event_corporate_member_id ON app.corporate_member_role_event USING btree (corporate_member_id)',
    'CREATE INDEX ix_corporate_member_role_event_corporate_client_id ON app.corporate_member_role_event USING btree (corporate_client_id, created_at)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.corporate_client_contact_change', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_client_contact_change ON app.corporate_client_contact_change USING btree (id)',
    'CREATE INDEX ix_corp_client_contact_chg_corporate_client_id ON app.corporate_client_contact_change USING btree (corporate_client_id, created_at)'])));
SELECT pg_temp.uji_nol('A20 CR-054: FK persis tanpa CASCADE (FK komposit tenant keanggotaan), CHECK ada, dua trigger penolak per tabel',
  ARRAY(SELECT x FROM (VALUES
      ('corporate_member_role_event', 'fk_corporate_member_role_event_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('corporate_member_role_event', 'fk_corp_member_role_event_member_account_client',
       'FOREIGN KEY (corporate_member_id, account_id, corporate_client_id) REFERENCES app.corporate_member(id, account_id, corporate_client_id)'),
      ('corporate_client_contact_change', 'fk_corporate_client_contact_change_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('corporate_client_contact_change', 'fk_corp_client_contact_chg_corporate_client_id', 'FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client(id)'),
      ('corporate_client_contact_change', 'ck_corp_client_contact_chg_any_field', 'CHECK ((num_nonnulls(previous_office_address, previous_office_phone) >= 1))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('CHECK hilang %s', n) FROM unnest(ARRAY[
            'ck_corp_member_role_event_previous_role', 'ck_corp_member_role_event_new_role',
            'ck_corp_member_role_event_changed', 'ck_corp_member_role_event_reason']) n
         WHERE NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = n AND conrelid = 'app.corporate_member_role_event'::regclass)
        UNION ALL
        SELECT format('CHECK hilang %s', n) FROM unnest(ARRAY[
            'ck_corp_client_contact_chg_prev_office_address_length', 'ck_corp_client_contact_chg_prev_office_phone_length']) n
         WHERE NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = n AND conrelid = 'app.corporate_client_contact_change'::regclass)
        UNION ALL
        SELECT format('jumlah FK %s %s', conrelid::regclass, count(*)) FROM pg_constraint
         WHERE conrelid IN ('app.corporate_member_role_event'::regclass, 'app.corporate_client_contact_change'::regclass)
           AND contype = 'f' GROUP BY conrelid HAVING count(*) <> 2
        UNION ALL
        SELECT format('trigger %s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES ('corporate_member_role_event'), ('corporate_client_contact_change')) v(t)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
         WHERE s.x IS DISTINCT FROM format('tg_%s_reject_truncate,tg_%s_reject_ud', v.t, v.t)));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2e01', 'corporate_admin', 'korporat', 'sub-a20-sa', 'a20-sa@contoh.invalid', 'active', now()),
         ('00000000-0000-7000-8000-0000000a2e02', 'corporate_admin', 'korporat', 'sub-a20-sa2', 'a20-sa2@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a2e11', 'PT Super Admin Sintetis', '9900000000201', '9900000000000201', 'Jl. Uji SA', '0210000201',
          'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a2e12', 'PT Lain Sintetis', '9900000000202', '9900000000000202', 'Jl. Uji Lain', '0210000202',
          'active', 'self_registered');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api menyisipkan keanggotaan tanpa peran (bawaan hr, kompatibel kode lama)', 'rs_api',
  'INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'')', 1);
SELECT pg_temp.uji_nol('A20 keanggotaan baru berperan hr',
  ARRAY(SELECT member_role FROM app.corporate_member WHERE id = '00000000-0000-7000-8000-0000000a2e21' AND member_role <> 'hr'));
SELECT pg_temp.uji_tolak('A20 NEG peran keanggotaan di luar hr|super_admin', 'rs_api',
  'UPDATE app.corporate_member SET member_role = ''owner'' WHERE id = ''00000000-0000-7000-8000-0000000a2e21''',
  '23514', 'ck_corporate_member_member_role');
SELECT pg_temp.uji_boleh('A20 rs_api menaikkan peran (UPDATE kolom member_role diizinkan, M)', 'rs_api',
  'UPDATE app.corporate_member SET member_role = ''super_admin'' WHERE id = ''00000000-0000-7000-8000-0000000a2e21''', 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat riwayat naik peran', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e31'', ''00000000-0000-7000-8000-0000000a2e02'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''hr'', ''super_admin'', ''promoted'')', 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat pemberian awal pendaftar (previous_role NULL)', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e32'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', NULL, ''super_admin'', ''registrant'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG riwayat peran menunjuk perusahaan lain dari keanggotaannya (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e33'', ''00000000-0000-7000-8000-0000000a2e02'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e12'', ''hr'', ''super_admin'', ''promoted'')',
  '23503', 'fk_corp_member_role_event_member_account_client');
SELECT pg_temp.uji_tolak('A20 NEG riwayat peran tanpa perubahan', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e33'', ''00000000-0000-7000-8000-0000000a2e02'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''hr'', ''hr'', ''demoted'')',
  '23514', 'ck_corp_member_role_event_(changed|reason)');
SELECT pg_temp.uji_tolak('A20 NEG naik peran tanpa pelaku (hanya migrasi boleh created_by NULL)', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e33'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''hr'', ''super_admin'', ''promoted'')',
  '23514', 'ck_corp_member_role_event_reason');
SELECT pg_temp.uji_tolak('A20 NEG alasan turun peran dengan arah naik', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e33'', ''00000000-0000-7000-8000-0000000a2e02'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''hr'', ''super_admin'', ''demoted'')',
  '23514', 'ck_corp_member_role_event_reason');
SELECT pg_temp.uji_tolak('A20 NEG pemberian awal hr (HR biasa tanpa baris riwayat)', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e33'', ''00000000-0000-7000-8000-0000000a2e02'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', NULL, ''hr'', ''registrant'')',
  '23514', 'ck_corp_member_role_event_reason');
SELECT pg_temp.uji_tolak('A20 NEG peran riwayat di luar hr|super_admin', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2e33'', ''00000000-0000-7000-8000-0000000a2e02'', ''00000000-0000-7000-8000-0000000a2e21'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''hr'', ''owner'', ''promoted'')',
  '23514', 'ck_corp_member_role_event_(new_role|reason)');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE riwayat peran (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_member_role_event SET reason = ''promoted''', '42501', 'permission denied for table corporate_member_role_event');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE riwayat peran', 'rs_api',
  'DELETE FROM app.corporate_member_role_event', '42501', 'permission denied for table corporate_member_role_event');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE riwayat peran ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_member_role_event SET reason = ''promoted''', '42501', '^immutable_violation: UPDATE on app\.corporate_member_role_event rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik DELETE riwayat peran ditolak trigger', 'rs_migration',
  'DELETE FROM app.corporate_member_role_event', '42501', '^immutable_violation: DELETE on app\.corporate_member_role_event rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE riwayat peran ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_member_role_event', '42501', '^immutable_violation: TRUNCATE on app\.corporate_member_role_event rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca riwayat peran', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_member_role_event', '42501', 'permission denied for table corporate_member_role_event');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca riwayat peran', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_member_role_event', '42501', 'permission denied for table corporate_member_role_event');

SELECT pg_temp.uji_boleh('A20 rs_api mencatat nilai sebelumnya telepon kantor (Super Admin)', 'rs_api',
  'INSERT INTO app.corporate_client_contact_change (id, created_by, corporate_client_id, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2e41'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''0210000201'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG ubah kontak tanpa field yang berubah', 'rs_api',
  'INSERT INTO app.corporate_client_contact_change (id, created_by, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2e42'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'')',
  '23514', 'ck_corp_client_contact_chg_any_field');
SELECT pg_temp.uji_tolak('A20 NEG ubah kontak tanpa pelaku', 'rs_api',
  'INSERT INTO app.corporate_client_contact_change (id, corporate_client_id, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2e42'', ''00000000-0000-7000-8000-0000000a2e11'', ''0210000201'')',
  '23502', 'created_by');
SELECT pg_temp.uji_tolak('A20 NEG telepon sebelumnya kosong', 'rs_api',
  'INSERT INTO app.corporate_client_contact_change (id, created_by, corporate_client_id, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2e42'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', ''  '')',
  '23514', 'ck_corp_client_contact_chg_prev_office_phone_length');
SELECT pg_temp.uji_tolak('A20 NEG alamat sebelumnya melebihi 500 karakter', 'rs_api',
  'INSERT INTO app.corporate_client_contact_change (id, created_by, corporate_client_id, previous_office_address) VALUES (''00000000-0000-7000-8000-0000000a2e42'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000a2e11'', repeat(''x'', 501))',
  '23514', 'ck_corp_client_contact_chg_prev_office_address_length');
SELECT pg_temp.uji_tolak('A20 NEG ubah kontak untuk perusahaan yang tidak ada', 'rs_api',
  'INSERT INTO app.corporate_client_contact_change (id, created_by, corporate_client_id, previous_office_phone) VALUES (''00000000-0000-7000-8000-0000000a2e42'', ''00000000-0000-7000-8000-0000000a2e01'', ''00000000-0000-7000-8000-0000000affff'', ''0210000201'')',
  '23503', 'fk_corp_client_contact_chg_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE riwayat kontak (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_client_contact_change SET previous_office_phone = ''x''', '42501', 'permission denied for table corporate_client_contact_change');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE riwayat kontak (penjaga J3)', 'rs_api',
  'DELETE FROM app.corporate_client_contact_change', '42501', 'permission denied for table corporate_client_contact_change');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE riwayat kontak ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_client_contact_change SET previous_office_phone = ''x''', '42501', '^immutable_violation: UPDATE on app\.corporate_client_contact_change rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik DELETE riwayat kontak ditolak trigger', 'rs_migration',
  'DELETE FROM app.corporate_client_contact_change', '42501', '^immutable_violation: DELETE on app\.corporate_client_contact_change rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE riwayat kontak ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_client_contact_change', '42501', '^immutable_violation: TRUNCATE on app\.corporate_client_contact_change rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca riwayat kontak', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_client_contact_change', '42501', 'permission denied for table corporate_client_contact_change');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca riwayat kontak', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_client_contact_change', '42501', 'permission denied for table corporate_client_contact_change');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_member_role_event) OR EXISTS (SELECT 1 FROM app.corporate_client_contact_change)
     OR EXISTS (SELECT 1 FROM app.corporate_member) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-054 P2: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-054 P2: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 4. CR-047 Paket 2 (migrasi 20261206200000, KEPUTUSAN-1160–1163): corporate_order (T), corporate_order_status_event (R),
-- corporate_order_state (P). D3: pesanan merujuk partner_service_offer + partner_id (FK komposit), bukan corporate_package.
-- Tanpa RLS (ADR-012 butir 5, ADR-028 butir 1): isolasi tenant di aplikasi; di sini FK komposit tenant proyeksi.
SELECT pg_temp.uji_nol('A20 pesanan: komentar kelas T/R/P modul korporat dengan alias riwayat dan proyeksi',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('corporate_order', 'class:T module:korporat'),
                       ('corporate_order_status_event', 'class:R module:korporat alias:co_status_event'),
                       ('corporate_order_state', 'class:P module:korporat alias:co_state')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A20 pesanan: kolom persis (STD-T/STD-R/STD-P + kolom A20 revisi D3)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('corporate_order',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,corporate_client_id:uuid:nn,'
             || 'partner_service_offer_id:uuid:nn,partner_id:uuid:nn,location_kind:text:nn,onsite_address:text:n,'
             || 'participant_count:integer:nn'),
            ('corporate_order_status_event',
             'id:uuid:nn,corporate_order_id:uuid:nn,version:integer:nn,from_status:text:n,to_status:text:nn,'
             || 'reason_code:text:n,note_enc:bytea:n,note_data_key_id:uuid:n,actor_type:text:nn,actor_account_id:uuid:n,'
             || 'actor_partner_id:uuid:n,correlation_id:uuid:nn,created_at:timestamp with time zone:nn'),
            ('corporate_order_state',
             'corporate_order_id:uuid:nn,status:text:nn,version:integer:nn,corporate_client_id:uuid:nn,'
             || 'updated_at:timestamp with time zone:nn')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                              ',' ORDER BY attnum) AS x
              FROM pg_attribute WHERE attrelid = to_regclass('app.' || v.t) AND attnum > 0 AND NOT attisdropped) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A20 pesanan: hak persis (T, R: rs_app S,I; P: rs_app S,I,U; riwayat: pekerja privasi SELECT (id, note_data_key_id)); tanpa DELETE, relay, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES
            ('corporate_order', 'rs_app:INSERT,rs_app:SELECT'),
            ('corporate_order_status_event', 'rs_app:INSERT,rs_app:SELECT'),
            ('corporate_order_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap
        UNION ALL
        SELECT format('hak per kolom %s', k) FROM (
          SELECT string_agg(att.attrelid::regclass || '.' || att.attname || ':' || pg_get_userbyid(x.grantee) || ':' || x.privilege_type,
                            ',' ORDER BY att.attrelid::regclass::text, att.attname) AS k
            FROM pg_attribute att, aclexplode(att.attacl) x
           WHERE att.attrelid IN ('app.corporate_order'::regclass, 'app.corporate_order_status_event'::regclass,
                                  'app.corporate_order_state'::regclass)
             AND att.attnum > 0 AND att.attacl IS NOT NULL) s
         WHERE k IS DISTINCT FROM
           'app.corporate_order_status_event.id:rs_privacy_worker:SELECT,app.corporate_order_status_event.note_data_key_id:rs_privacy_worker:SELECT'));
SELECT pg_temp.uji_nol('A20 pesanan: index persis (pk, daftar per perusahaan terbaru dulu, UQ sasaran FK proyeksi dan harga terkunci Paket 3)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_order', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_order ON app.corporate_order USING btree (id)',
    'CREATE INDEX ix_corporate_order_corporate_client_id_created_at_id ON app.corporate_order USING btree (corporate_client_id, created_at DESC, id DESC)',
    'CREATE UNIQUE INDEX uq_corporate_order_id_corporate_client_id ON app.corporate_order USING btree (id, corporate_client_id)',
    'CREATE UNIQUE INDEX uq_corporate_order_id_partner_service_offer_id ON app.corporate_order USING btree (id, partner_service_offer_id)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.corporate_order_status_event', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_order_status_event ON app.corporate_order_status_event USING btree (id)',
    'CREATE UNIQUE INDEX uq_co_status_event_corporate_order_id_version ON app.corporate_order_status_event USING btree (corporate_order_id, version)',
    'CREATE UNIQUE INDEX uq_co_status_event_corporate_order_id_version_to_status ON app.corporate_order_status_event USING btree (corporate_order_id, version, to_status)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.corporate_order_state', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_order_state ON app.corporate_order_state USING btree (corporate_order_id)'])
        UNION ALL
        SELECT format('partner_service_offer tanpa UQ (id, partner_id): %s', coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'))
          FROM (SELECT 1) d LEFT JOIN pg_constraint k
            ON k.conname = 'uq_partner_service_offer_id_partner_id' AND k.conrelid = 'app.partner_service_offer'::regclass
         WHERE pg_get_constraintdef(k.oid) IS DISTINCT FROM 'UNIQUE (id, partner_id)'));
SELECT pg_temp.uji_nol('A20 pesanan: FK persis tanpa CASCADE (D3: offer + rekanan komposit; proyeksi terikat pesanan dan tenant)',
  ARRAY(SELECT x FROM (VALUES
      ('corporate_order', 'fk_corporate_order_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('corporate_order', 'fk_corporate_order_corporate_client_id', 'FOREIGN KEY (corporate_client_id) REFERENCES app.corporate_client(id)'),
      ('corporate_order', 'fk_corporate_order_partner_service_offer_id_partner_id',
       'FOREIGN KEY (partner_service_offer_id, partner_id) REFERENCES app.partner_service_offer(id, partner_id)'),
      ('corporate_order_status_event', 'fk_co_status_event_corporate_order_id', 'FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order(id)'),
      ('corporate_order_status_event', 'fk_co_status_event_note_data_key_id', 'FOREIGN KEY (note_data_key_id) REFERENCES app.data_key(id)'),
      ('corporate_order_status_event', 'fk_co_status_event_actor_account_id', 'FOREIGN KEY (actor_account_id) REFERENCES app.account(id)'),
      ('corporate_order_status_event', 'fk_co_status_event_actor_partner_id', 'FOREIGN KEY (actor_partner_id) REFERENCES app.partner(id)'),
      ('corporate_order_state', 'fk_co_state_corporate_order_id_corporate_client_id',
       'FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order(id, corporate_client_id)'),
      ('corporate_order_state', 'fk_co_state_corporate_order_id_version_status',
       'FOREIGN KEY (corporate_order_id, version, status) REFERENCES app.corporate_order_status_event(corporate_order_id, version, to_status)')
      ) v(t, n, def),
        LATERAL (SELECT format('%s.%s: %s', v.t, v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s.%s: %s', v.t, v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s: %s', conrelid::regclass, count(*)) FROM pg_constraint
         WHERE conrelid IN ('app.corporate_order'::regclass, 'app.corporate_order_status_event'::regclass,
                            'app.corporate_order_state'::regclass) AND contype = 'f'
         GROUP BY conrelid
        HAVING count(*) <> CASE conrelid WHEN 'app.corporate_order'::regclass THEN 3
                                         WHEN 'app.corporate_order_status_event'::regclass THEN 4 ELSE 2 END));
SELECT pg_temp.uji_nol('A20 pesanan: trigger persis (penolak T/R, rantai versi riwayat, proyeksi maju saja)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('corporate_order', 'tg_corporate_order_reject_truncate,tg_corporate_order_reject_ud'),
            ('corporate_order_status_event', 'tg_co_status_event_closed_manually,tg_co_status_event_reject_truncate,tg_co_status_event_reject_ud,tg_co_status_event_version_chain'),
            ('corporate_order_state', 'tg_co_state_forward_only')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
             WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A20 pesanan: trigger proyeksi maju saja menjaga INSERT dan UPDATE (review DBA C2)',
  ARRAY(SELECT format('tg_co_state_forward_only: %s', coalesce(pg_get_triggerdef(t.oid), '<tidak ada>'))
          FROM (SELECT 1) d LEFT JOIN pg_trigger t
            ON t.tgname = 'tg_co_state_forward_only' AND t.tgrelid = 'app.corporate_order_state'::regclass
         WHERE pg_get_triggerdef(t.oid) IS DISTINCT FROM
           'CREATE TRIGGER tg_co_state_forward_only BEFORE INSERT OR UPDATE ON app.corporate_order_state FOR EACH ROW EXECUTE FUNCTION app.fn_co_state_forward_only()'));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a2201', 'corporate_admin', 'korporat', 'sub-a20-order', 'a20-order@contoh.invalid', 'active', now(), NULL),
  ('00000000-0000-7000-8000-0000000a2202', 'rs_admin', 'admin', 'sub-a20-order-fin', 'a20-order-fin@contoh.invalid', 'active', now(), 'Keuangan Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a2211', 'PT Pesanan Sintetis A', '9900000000201', '9900000000000201', 'Jl. Uji Pesanan 1', '0210000201', 'active', 'self_registered'),
  ('00000000-0000-7000-8000-0000000a2212', 'PT Pesanan Sintetis B', '9900000000202', '9900000000000202', 'Jl. Uji Pesanan 2', '0210000202', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a2221', 'PT Klinik Pesanan Sintetis', 'Klinik Pesanan', 'clinic', 'Jl. Uji 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now()),
  ('00000000-0000-7000-8000-0000000a2222', 'PT Lab Pesanan Sintetis', 'Lab Pesanan', 'lab', 'Jl. Uji 3', 'DKI Jakarta', 'Jakarta Pusat', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a2231', 'mcu_pesanan_uji', 'MCU pesanan uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) VALUES
  ('00000000-0000-7000-8000-0000000a2241', '00000000-0000-7000-8000-0000000a2221', '00000000-0000-7000-8000-0000000a2231', true);
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a2251', 'status_note', '00000000-0000-7000-8000-0000000a2252', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
RESET ROLE;

SELECT pg_temp.uji_boleh('A20 rs_api mencatat pesanan on-site, riwayat versi 1 Menunggu pembayaran, dan proyeksinya', 'rs_api',
  $q$WITH o AS (INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, onsite_address, participant_count)
                VALUES ('00000000-0000-7000-8000-0000000a2261', '00000000-0000-7000-8000-0000000a2201', '00000000-0000-7000-8000-0000000a2211',
                        '00000000-0000-7000-8000-0000000a2241', '00000000-0000-7000-8000-0000000a2221', 'onsite', 'Jl. Uji Pesanan 1', 25) RETURNING id),
          e AS (INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id)
                SELECT '00000000-0000-7000-8000-0000000a2271', id, 1, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a2201',
                       '00000000-0000-7000-8000-0000000a22c1' FROM o RETURNING corporate_order_id)
     INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id)
     SELECT corporate_order_id, 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a2211' FROM e$q$, 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat pesanan di rekanan tanpa alamat', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a2262', '00000000-0000-7000-8000-0000000a2212', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2221', 'partner_site', 1)$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG pesanan dengan rekanan yang bukan pemilik pilihan layanan (D3, FK komposit)', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a22ff', '00000000-0000-7000-8000-0000000a2211', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2222', 'partner_site', 10)$q$,
  '23503', 'fk_corporate_order_partner_service_offer_id_partner_id');
SELECT pg_temp.uji_tolak('A20 NEG pesanan on-site tanpa alamat', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a22ff', '00000000-0000-7000-8000-0000000a2211', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2221', 'onsite', 10)$q$,
  '23514', 'ck_corporate_order_onsite_address');
SELECT pg_temp.uji_tolak('A20 NEG pesanan di rekanan dengan alamat on-site', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, onsite_address, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a22ff', '00000000-0000-7000-8000-0000000a2211', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2221', 'partner_site', 'Jl. X', 10)$q$,
  '23514', 'ck_corporate_order_onsite_address');
SELECT pg_temp.uji_tolak('A20 NEG alamat on-site hanya spasi', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, onsite_address, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a22ff', '00000000-0000-7000-8000-0000000a2211', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2221', 'onsite', '   ', 10)$q$,
  '23514', 'ck_corporate_order_onsite_address_length');
SELECT pg_temp.uji_tolak('A20 NEG jenis lokasi di luar daftar', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a22ff', '00000000-0000-7000-8000-0000000a2211', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2221', 'online', 10)$q$,
  '23514', 'ck_corporate_order_location_kind');
SELECT pg_temp.uji_tolak('A20 NEG jumlah peserta 0', 'rs_api',
  $q$INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
     VALUES ('00000000-0000-7000-8000-0000000a22ff', '00000000-0000-7000-8000-0000000a2211', '00000000-0000-7000-8000-0000000a2241',
             '00000000-0000-7000-8000-0000000a2221', 'partner_site', 0)$q$,
  '23514', 'ck_corporate_order_participant_count');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE pesanan (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order SET participant_count = 30', '42501', 'permission denied for table corporate_order');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE pesanan (Transaksi, ADR-004)', 'rs_api',
  'DELETE FROM app.corporate_order', '42501', 'permission denied for table corporate_order');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE pesanan ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_order SET participant_count = 30', '42501', '^immutable_violation: UPDATE on app\.corporate_order rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE pesanan ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_order CASCADE', '42501', 'immutable_violation: TRUNCATE on app\.corporate_order');
SELECT pg_temp.uji_tolak('A20 NEG riwayat versi 1 bukan Menunggu pembayaran (US-1906 AC2)', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2262', 1, 'paid_awaiting_schedule', 'system', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_version_initial');
SELECT pg_temp.uji_tolak('A20 NEG riwayat melompati versi (rantai versi)', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2261', 3, 'awaiting_payment', 'paid_awaiting_schedule', 'system', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_version_chain');
SELECT pg_temp.uji_tolak('A20 NEG riwayat dengan from_status yang bukan status terakhir (rantai versi)', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2261', 2, 'scheduled', 'completed', 'system', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_version_chain');
SELECT pg_temp.uji_tolak('A20 NEG riwayat versi ganda (keputusan pertama menang, AB-36)', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2261', 1, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a2201', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23505', 'uq_co_status_event_corporate_order_id_version');
SELECT pg_temp.uji_tolak('A20 NEG riwayat oleh HR tanpa akun pelaku', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2262', 1, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_actor_account');
SELECT pg_temp.uji_tolak('A20 NEG riwayat oleh sistem rekanan tanpa rekanan pelaku', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2261', 2, 'awaiting_payment', 'paid_awaiting_schedule', 'partner_system', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_actor_partner');
SELECT pg_temp.uji_tolak('A20 NEG status di luar UP-80', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2261', 2, 'awaiting_payment', 'overdue', 'system', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_to_status');
SELECT pg_temp.uji_tolak('A20 NEG catatan teks terbuka (bukan amplop v1)', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, note_enc, note_data_key_id, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22fe', '00000000-0000-7000-8000-0000000a2261', 2, 'awaiting_payment', 'cancelled', convert_to('teks terbuka yang cukup panjang sekali', 'UTF8'),
             '00000000-0000-7000-8000-0000000a2251', 'system', '00000000-0000-7000-8000-0000000a22c2')$q$,
  '23514', 'ck_co_status_event_note_enc_format');
SELECT pg_temp.uji_tolak('A20 NEG proyeksi menunjuk perusahaan lain (FK komposit tenant)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id)
                VALUES ('00000000-0000-7000-8000-0000000a22fd', '00000000-0000-7000-8000-0000000a2262', 1, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a2201', '00000000-0000-7000-8000-0000000a22c3') RETURNING corporate_order_id)
     INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id)
     SELECT corporate_order_id, 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a2211' FROM e$q$,
  '23503', 'fk_co_state_corporate_order_id_corporate_client_id');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat transisi versi 2 Lunas, menunggu jadwal oleh admin Ruang Sehat', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a2272', '00000000-0000-7000-8000-0000000a2261', 2, 'awaiting_payment', 'paid_awaiting_schedule', 'rs_admin', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c4')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG proyeksi lahir di versi selain 1 (maju saja, review DBA C2)', 'rs_api',
  $q$INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id)
     VALUES ('00000000-0000-7000-8000-0000000a2262', 'paid_awaiting_schedule', 2, '00000000-0000-7000-8000-0000000a2212')$q$,
  '23514', 'ck_co_state_forward_only');
SELECT pg_temp.uji_tolak('A20 NEG proyeksi melompat versi (maju saja)', 'rs_api',
  $q$UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 3, updated_at = now()
      WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a2261'$q$,
  '23514', 'ck_co_state_forward_only');
SELECT pg_temp.uji_tolak('A20 NEG proyeksi dipindah ke perusahaan lain (maju saja)', 'rs_api',
  $q$UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2, corporate_client_id = '00000000-0000-7000-8000-0000000a2212'
      WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a2261'$q$,
  '23514', 'ck_co_state_forward_only');
SELECT pg_temp.uji_tolak('A20 NEG proyeksi ke status yang tidak sesuai riwayat versi itu', 'rs_api',
  $q$UPDATE app.corporate_order_state SET status = 'scheduled', version = 2 WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a2261'$q$,
  '23503', 'fk_co_state_corporate_order_id_version_status');
SELECT pg_temp.uji_boleh('A20 rs_api memajukan proyeksi satu versi sesuai riwayat', 'rs_api',
  $q$UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2, updated_at = now()
      WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a2261' AND version = 1$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG pemilik memundurkan proyeksi ke versi lama yang ada (maju saja)', 'rs_migration',
  $q$UPDATE app.corporate_order_state SET status = 'awaiting_payment', version = 1 WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a2261'$q$,
  '23514', 'ck_co_state_forward_only');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE proyeksi (tanpa DELETE, ADR-008)', 'rs_api',
  'DELETE FROM app.corporate_order_state', '42501', 'permission denied for table corporate_order_state');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE riwayat (Riwayat, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_status_event SET reason_code = ''x''', '42501', 'permission denied for table corporate_order_status_event');
SELECT pg_temp.uji_tolak('A20 NEG pemilik DELETE riwayat ditolak trigger', 'rs_migration',
  'DELETE FROM app.corporate_order_status_event', '42501', '^immutable_violation: DELETE on app\.corporate_order_status_event rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca pesanan (tanpa data pribadi)', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_order', '42501', 'permission denied for table corporate_order');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca kolom riwayat selain id dan note_data_key_id', 'rs_privacy_worker_login',
  'SELECT to_status FROM app.corporate_order_status_event', '42501', 'permission denied for table corporate_order_status_event');
SELECT pg_temp.uji_boleh('A20 pekerja privasi membaca id dan note_data_key_id riwayat (crypto-shredding status_note)', 'rs_privacy_worker_login',
  'SELECT id, note_data_key_id FROM app.corporate_order_status_event');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca proyeksi pesanan', 'rs_audit_relay_login',
  'SELECT corporate_order_id FROM app.corporate_order_state', '42501', 'permission denied for table corporate_order_state');
-- 5. CR-047 Paket 3 (migrasi 20261206700000): perilaku corporate_order_price_lock (T). Baris dasar pg_temp.a20_lock
-- konsisten (harga rekanan 100.000, margin 10% = 10.000, 25 peserta dari minimal 10, PPN 11% sintetis); setiap NEG
-- mengubah satu kolom sehingga CHECK/FK yang disebut yang menolak.
SET LOCAL ROLE rs_migration;
INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a2281', '00000000-0000-7000-8000-0000000a2241', 100000, 10, 50, now());
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) VALUES
  ('00000000-0000-7000-8000-0000000a2242', '00000000-0000-7000-8000-0000000a2222', '00000000-0000-7000-8000-0000000a2231', false);
INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a2282', '00000000-0000-7000-8000-0000000a2242', 100000, 10, 50, now());
INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a2283', '00000000-0000-7000-8000-0000000a2221', 'percent', 1000, now()),
  ('00000000-0000-7000-8000-0000000a2284', '00000000-0000-7000-8000-0000000a2222', 'percent', 1000, now());
INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a2285', 'ppn', 1100, now());
RESET ROLE;

CREATE FUNCTION pg_temp.a20_lock(p_ubah jsonb) RETURNS app.corporate_order_price_lock
LANGUAGE sql AS $f$
  SELECT jsonb_populate_record(NULL::app.corporate_order_price_lock, jsonb_build_object(
    'id', '00000000-0000-7000-8000-0000000a2291', 'created_at', now(), 'created_by', '00000000-0000-7000-8000-0000000a2201',
    'corporate_order_id', '00000000-0000-7000-8000-0000000a2261', 'quote_id', '00000000-0000-7000-8000-0000000a2292',
    'priced_at', now(), 'partner_service_offer_id', '00000000-0000-7000-8000-0000000a2241',
    'partner_id', '00000000-0000-7000-8000-0000000a2221', 'service_name', 'MCU pesanan uji', 'partner_name', 'Klinik Pesanan',
    'partner_service_price_id', '00000000-0000-7000-8000-0000000a2281', 'partner_unit_price_idr', 100000,
    'margin_rule_id', '00000000-0000-7000-8000-0000000a2283', 'margin_type', 'percent', 'margin_percent_bp', 1000,
    'margin_fixed_idr', NULL, 'unit_margin_idr', 10000, 'unit_price_idr', 110000, 'min_participants', 10,
    'max_participants', 50, 'billed_participants', 25, 'subtotal_idr', 2750000, 'tax_treatment', 'taxable',
    'tax_rate_id', '00000000-0000-7000-8000-0000000a2285', 'tax_rate_bp', 1100, 'tax_base_idr', 2750000,
    'tax_idr', 302500, 'partner_tax_idr', 275000, 'platform_tax_idr', 27500, 'total_idr', 3052500) || p_ubah)
$f$;

SELECT pg_temp.uji_tolak(format('A20 NEG harga terkunci: %s', v.label), 'rs_api',
         format('INSERT INTO app.corporate_order_price_lock SELECT (pg_temp.a20_lock(%L::jsonb)).*', v.ubah), v.state, v.pola)
  FROM (VALUES
    ('pesanan dengan pilihan layanan lain (FK komposit pesanan)', '{"partner_service_offer_id": "00000000-0000-7000-8000-0000000a2242", "partner_id": "00000000-0000-7000-8000-0000000a2222", "partner_service_price_id": "00000000-0000-7000-8000-0000000a2282", "margin_rule_id": "00000000-0000-7000-8000-0000000a2284"}',
     '23503', 'fk_co_price_lock_corporate_order_id_partner_service_offer_id'),
    ('rekanan yang bukan pemilik pilihan layanan', '{"partner_id": "00000000-0000-7000-8000-0000000a2222", "margin_rule_id": "00000000-0000-7000-8000-0000000a2284"}',
     '23503', 'fk_co_price_lock_partner_service_offer_id_partner_id'),
    ('baris harga milik pilihan layanan lain', '{"partner_service_price_id": "00000000-0000-7000-8000-0000000a2282"}',
     '23503', 'fk_co_price_lock_partner_service_price_offer'),
    ('margin milik rekanan lain', '{"margin_rule_id": "00000000-0000-7000-8000-0000000a2284"}',
     '23503', 'fk_co_price_lock_margin_rule_id_partner_id'),
    ('tarif yang tidak ada', '{"tax_rate_id": "00000000-0000-7000-8000-0000000a22ff"}', '23503', 'fk_co_price_lock_tax_rate_id'),
    ('nama paket kosong', '{"service_name": "  "}', '23514', 'ck_co_price_lock_service_name'),
    ('nama rekanan lebih dari 200 karakter', format('{"partner_name": "%s"}', repeat('x', 201)), '23514', 'ck_co_price_lock_partner_name'),
    ('margin persen dengan nominal', '{"margin_fixed_idr": 5}', '23514', 'ck_co_price_lock_margin_type_value'),
    ('jenis margin di luar daftar', '{"margin_type": "tiered"}', '23514', 'ck_co_price_lock_margin_type_value'),
    ('margin per peserta tidak sesuai aturan', '{"unit_margin_idr": 10001, "unit_price_idr": 110001, "subtotal_idr": 2750025, "tax_base_idr": 2750025, "tax_idr": 302503, "platform_tax_idr": 27503, "total_idr": 3052528}',
     '23514', 'ck_co_price_lock_unit_margin'),
    ('harga per peserta bukan harga rekanan + margin', '{"unit_price_idr": 110001, "subtotal_idr": 2750025, "tax_base_idr": 2750025, "tax_idr": 302503, "platform_tax_idr": 27503, "total_idr": 3052528}', '23514', 'ck_co_price_lock_unit_price'),
    ('harga rekanan negatif', '{"partner_unit_price_idr": -1, "margin_percent_bp": 0, "unit_margin_idr": 0, "unit_price_idr": -1, "subtotal_idr": -25, "tax_base_idr": -25, "tax_rate_bp": 0, "tax_idr": 0, "partner_tax_idr": 0, "platform_tax_idr": 0, "total_idr": -25}', '23514', 'ck_co_price_lock_partner_unit_price'),
    ('jumlah ditagih di bawah minimal', '{"billed_participants": 9}', '23514', 'ck_co_price_lock_participants'),
    ('jumlah ditagih di atas maksimal', '{"billed_participants": 51}', '23514', 'ck_co_price_lock_participants'),
    ('subtotal bukan harga × jumlah ditagih', '{"subtotal_idr": 2750001}', '23514', 'ck_co_price_lock_subtotal'),
    ('perlakuan pajak di luar daftar', '{"tax_treatment": "zero", "tax_base_idr": 0, "tax_idr": 0, "partner_tax_idr": 0, "platform_tax_idr": 0, "total_idr": 2750000}', '23514', 'ck_co_price_lock_tax_treatment'),
    ('tarif di atas 100%', '{"tax_rate_bp": 10001, "tax_idr": 2750275, "partner_tax_idr": 2500250, "platform_tax_idr": 250025, "total_idr": 5500275}', '23514', 'ck_co_price_lock_tax_rate_bp'),
    -- CR-057 (migrasi 20261209510000): dasar PPN = dasar klinik + dasar Ruang Sehat, tidak lebih dari subtotal; angka
    -- per pihak diturunkan di corporate_order_tax_lock (bagian 5b).
    ('dasar pajak melebihi subtotal', '{"tax_base_idr": 2750001}', '23514', 'ck_co_price_lock_tax_base'),
    ('dasar pajak negatif', '{"tax_base_idr": -1}', '23514', 'ck_co_price_lock_tax_base'),
    ('pembagian PPN tidak menjumlah', '{"platform_tax_idr": 27499}', '23514', 'ck_co_price_lock_tax_split'),
    ('total bukan subtotal + PPN', '{"total_idr": 3052499}', '23514', 'ck_co_price_lock_total'),
    -- Sumber margin (migrasi 20261206800000, KEPUTUSAN-1312): tepat satu dari margin_rule_id dan default_margin_id.
    ('sumber margin ganda (aturan dan default)', '{"default_margin_id": "01a24ad3-e3d0-7a62-abeb-71b5790968a8", "margin_percent_bp": 500, "unit_margin_idr": 5000, "unit_price_idr": 105000, "subtotal_idr": 2625000, "tax_base_idr": 2625000, "tax_idr": 288750, "platform_tax_idr": 13750, "total_idr": 2913750}',
     '23514', 'ck_co_price_lock_margin_source'),
    ('tanpa sumber margin', '{"margin_rule_id": null}', '23514', 'ck_co_price_lock_margin_source'),
    ('default dengan margin nominal', '{"margin_rule_id": null, "default_margin_id": "01a24ad3-e3d0-7a62-abeb-71b5790968a8", "margin_type": "fixed", "margin_percent_bp": null, "margin_fixed_idr": 10000}',
     '23514', 'ck_co_price_lock_margin_source'),
    ('nilai default yang disalin berbeda dari baris sumber (FK komposit)', '{"margin_rule_id": null, "default_margin_id": "01a24ad3-e3d0-7a62-abeb-71b5790968a8"}',
     '23503', 'fk_co_price_lock_default_margin_id_percent_bp'),
    ('default yang tidak ada', '{"margin_rule_id": null, "default_margin_id": "00000000-0000-7000-8000-0000000a22fe", "margin_percent_bp": 500, "unit_margin_idr": 5000, "unit_price_idr": 105000, "subtotal_idr": 2625000, "tax_base_idr": 2625000, "tax_idr": 288750, "platform_tax_idr": 13750, "total_idr": 2913750}',
     '23503', 'fk_co_price_lock_default_margin_id_percent_bp')
  ) v(label, ubah, state, pola);
-- Harga terkunci bersumber margin default (nilai awal migrasi 500 bp): harga rekanan 100.000 + 5.000, 25 peserta,
-- PPN 11% sintetis (KEPUTUSAN-1310, KEPUTUSAN-1312). Dibatalkan di akhir lewat SAVEPOINT supaya pesanan uji tetap
-- tersedia untuk test berikutnya.
SAVEPOINT a20_default;
SELECT pg_temp.uji_boleh('A20 rs_api mengunci harga bersumber margin default (tanpa margin_rule)', 'rs_api',
  $q$INSERT INTO app.corporate_order_price_lock SELECT (pg_temp.a20_lock('{"margin_rule_id": null, "default_margin_id": "01a24ad3-e3d0-7a62-abeb-71b5790968a8", "margin_percent_bp": 500, "unit_margin_idr": 5000, "unit_price_idr": 105000, "subtotal_idr": 2625000, "tax_base_idr": 2625000, "tax_idr": 288750, "platform_tax_idr": 13750, "total_idr": 2913750}'::jsonb)).*$q$, 1);
ROLLBACK TO SAVEPOINT a20_default;
SELECT pg_temp.uji_boleh('A20 rs_api mengunci harga pesanan (baris konsisten)', 'rs_api',
  'INSERT INTO app.corporate_order_price_lock SELECT (pg_temp.a20_lock(''{}''::jsonb)).*', 1);
SELECT pg_temp.uji_tolak('A20 NEG harga terkunci kedua untuk pesanan yang sama', 'rs_api',
  $q$INSERT INTO app.corporate_order_price_lock SELECT (pg_temp.a20_lock('{"id": "00000000-0000-7000-8000-0000000a2295", "quote_id": "00000000-0000-7000-8000-0000000a2296"}'::jsonb)).*$q$,
  '23505', 'uq_co_price_lock_corporate_order_id');
SELECT pg_temp.uji_tolak('A20 NEG quote_id dipakai pesanan lain (KU-05)', 'rs_api',
  $q$INSERT INTO app.corporate_order_price_lock SELECT (pg_temp.a20_lock('{"id": "00000000-0000-7000-8000-0000000a2295", "corporate_order_id": "00000000-0000-7000-8000-0000000a2262", "billed_participants": 10, "subtotal_idr": 1100000, "tax_base_idr": 1100000, "tax_idr": 121000, "partner_tax_idr": 110000, "platform_tax_idr": 11000, "total_idr": 1221000}'::jsonb)).*$q$,
  '23505', 'uq_co_price_lock_quote_id');
SELECT pg_temp.uji_boleh('A20 rs_api mengunci harga bebas PPN (dasar dan PPN nol, tarif tetap dicatat)', 'rs_api',
  $q$INSERT INTO app.corporate_order_price_lock SELECT (pg_temp.a20_lock('{"id": "00000000-0000-7000-8000-0000000a2293", "quote_id": "00000000-0000-7000-8000-0000000a2294", "corporate_order_id": "00000000-0000-7000-8000-0000000a2262", "billed_participants": 10, "subtotal_idr": 1100000, "tax_treatment": "exempt", "tax_base_idr": 0, "tax_idr": 0, "partner_tax_idr": 0, "platform_tax_idr": 0, "total_idr": 1100000}'::jsonb)).*$q$, 1);
-- 5b. CR-057 Paket 1B (migrasi 20261209510000): kunci pajak per pihak corporate_order_tax_lock (T). Harga terkunci a2291
-- (pesanan a2261) = klinik PKP + layanan kena PPN (dasar 25 x 100.000), Ruang Sehat PKP + biaya platform kena PPN (dasar
-- 25 x 10.000 margin), tarif 11% sintetis. Nilai PKP/NPWP/perlakuan di sini sintetis, bukan data pajak sungguhan.
SET LOCAL ROLE rs_migration;
UPDATE app.service_type SET tax_treatment = 'taxable' WHERE id = '00000000-0000-7000-8000-0000000a2231';
INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a22a1', '00000000-0000-7000-8000-0000000a2221', true, '0000000000000001', now()),
  ('00000000-0000-7000-8000-0000000a22a2', '00000000-0000-7000-8000-0000000a2222', false, NULL, now());
INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a22a3', true, '0000000000000002', now());
INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a22a4', 'platform_fee', 'taxable', now()),
  ('00000000-0000-7000-8000-0000000a22a5', 'payment_fee', 'taxable', now());
RESET ROLE;

CREATE FUNCTION pg_temp.a20_tax(p_ubah jsonb) RETURNS app.corporate_order_tax_lock
LANGUAGE sql AS $f$
  SELECT jsonb_populate_record(NULL::app.corporate_order_tax_lock, jsonb_build_object(
    'id', '00000000-0000-7000-8000-0000000a22b1', 'created_at', now(), 'created_by', '00000000-0000-7000-8000-0000000a2201',
    'corporate_order_id', '00000000-0000-7000-8000-0000000a2261', 'partner_id', '00000000-0000-7000-8000-0000000a2221',
    'partner_tax_profile_id', '00000000-0000-7000-8000-0000000a22a1',
    'platform_tax_profile_id', '00000000-0000-7000-8000-0000000a22a3',
    'platform_fee_tax_treatment_id', '00000000-0000-7000-8000-0000000a22a4',
    'partner_is_pkp', true, 'platform_is_pkp', true, 'partner_tax_treatment', 'taxable',
    'platform_tax_treatment', 'taxable', 'tax_rate_id', '00000000-0000-7000-8000-0000000a2285', 'tax_rate_bp', 1100,
    'partner_tax_base_idr', 2500000, 'platform_tax_base_idr', 250000, 'partner_tax_idr', 275000,
    'platform_tax_idr', 27500) || p_ubah)
$f$;

-- BEFORE trigger berjalan sebelum CHECK dan FK, jadi penyimpangan dari harga terkunci ditolak trigger lebih dulu.
SELECT pg_temp.uji_tolak(format('A20 NEG kunci pajak: %s', v.label), 'rs_api',
         format('INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax(%L::jsonb)).*', v.ubah), v.state, v.pola)
  FROM (VALUES
    ('dasar klinik bukan harga klinik x ditagih', '{"partner_tax_base_idr": 2500001}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('dasar Ruang Sehat bukan margin x ditagih', '{"platform_tax_base_idr": 250001}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('PPN klinik berbeda dari harga terkunci', '{"partner_tax_idr": 275001}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('PPN Ruang Sehat berbeda dari harga terkunci', '{"platform_tax_idr": 27499}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('tarif berbeda dari harga terkunci', '{"tax_rate_bp": 1200, "partner_tax_idr": 300000, "platform_tax_idr": 30000}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('perlakuan klinik berbeda dari jenis layanan', '{"partner_tax_treatment": "exempt", "partner_tax_base_idr": 0, "partner_tax_idr": 0}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('klinik bukan PKP padahal harga terkunci memungut PPN klinik', '{"partner_is_pkp": false, "partner_tax_base_idr": 0, "partner_tax_idr": 0}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('rekanan berbeda dari harga terkunci', '{"partner_id": "00000000-0000-7000-8000-0000000a2222", "partner_tax_profile_id": "00000000-0000-7000-8000-0000000a22a2"}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('pesanan tanpa harga terkunci', '{"corporate_order_id": "00000000-0000-7000-8000-0000000a22ff"}', '23514', 'ck_co_tax_lock_matches_price_lock'),
    ('profil pajak rekanan lain (salinan PKP berbeda)', '{"partner_tax_profile_id": "00000000-0000-7000-8000-0000000a22a2"}', '23514', 'ck_co_tax_lock_effective_settings'),
    ('perlakuan biaya layanan pembayaran dipakai sebagai biaya platform', '{"platform_fee_tax_treatment_id": "00000000-0000-7000-8000-0000000a22a5"}', '23514', 'ck_co_tax_lock_effective_settings')
  ) v(label, ubah, state, pola);
-- CHECK dan FK sebagai lapis kedua: trigger pencocok dimatikan di sub-transaksi pemilik (dibatalkan uji_tolak).
SELECT pg_temp.uji_tolak(format('A20 NEG kunci pajak (tanpa trigger): %s', v.label), 'rs_migration',
         format('ALTER TABLE app.corporate_order_tax_lock DISABLE TRIGGER tg_co_tax_lock_matches_price_lock; '
                || 'INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax(%L::jsonb)).*', v.ubah), v.state, v.pola)
  FROM (VALUES
    ('PPN klinik tidak dibulatkan dari dasar x tarif', '{"partner_tax_idr": 275001}', '23514', 'ck_co_tax_lock_partner_tax'),
    ('PPN Ruang Sehat tidak dibulatkan dari dasar x tarif', '{"platform_tax_idr": 27499}', '23514', 'ck_co_tax_lock_platform_tax'),
    ('klinik bukan PKP dengan dasar PPN', '{"partner_is_pkp": false}', '23514', 'ck_co_tax_lock_partner_base'),
    ('biaya platform bebas PPN dengan dasar PPN', '{"platform_tax_treatment": "exempt"}', '23514', 'ck_co_tax_lock_platform_base'),
    ('perlakuan di luar daftar', '{"partner_tax_treatment": "zero", "partner_tax_base_idr": 0, "partner_tax_idr": 0}', '23514', 'ck_co_tax_lock_partner_tax_treatment'),
    ('tarif di atas 100%', '{"tax_rate_bp": 10001, "partner_tax_base_idr": 0, "platform_tax_base_idr": 0, "partner_tax_idr": 0, "platform_tax_idr": 0}', '23514', 'ck_co_tax_lock_tax_rate_bp'),
    ('profil pajak milik rekanan lain (FK komposit)', '{"partner_tax_profile_id": "00000000-0000-7000-8000-0000000a22a2"}', '23503', 'fk_co_tax_lock_partner_tax_profile_id_partner_id'),
    ('pesanan tanpa harga terkunci', '{"corporate_order_id": "00000000-0000-7000-8000-0000000a22ff"}', '23503', 'fk_co_tax_lock_corporate_order_id')
  ) v(label, ubah, state, pola);
SELECT pg_temp.uji_tolak('A20 NEG kunci pajak: salinan PKP Ruang Sehat berbeda dari profil yang dirujuk', 'rs_api',
  $q$INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from) VALUES ('00000000-0000-7000-8000-0000000a22a6', true, '0000000000000003', now() + interval '1 day');
     INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax('{"platform_tax_profile_id": "00000000-0000-7000-8000-0000000a22a6"}'::jsonb)).*$q$,
  '23514', 'ck_co_tax_lock_effective_settings');
SELECT pg_temp.uji_tolak('A20 NEG kunci pajak klinik bukan PKP atas harga terkunci yang memungut PPN (pesanan a2262 bebas)', 'rs_api',
  $q$INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax('{"id": "00000000-0000-7000-8000-0000000a22b2", "corporate_order_id": "00000000-0000-7000-8000-0000000a2262", "partner_tax_base_idr": 0, "platform_tax_base_idr": 0, "partner_tax_idr": 0, "platform_tax_idr": 0}'::jsonb)).*$q$,
  '23514', 'ck_co_tax_lock_matches_price_lock');
SELECT pg_temp.uji_boleh('A20 rs_api mengunci pajak per pihak sama dengan harga terkunci (CR-057, US-1926 AC2)', 'rs_api',
  'INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax(''{}''::jsonb)).*', 1);
SELECT pg_temp.uji_tolak('A20 NEG kunci pajak kedua untuk pesanan yang sama', 'rs_api',
  $q$INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax('{"id": "00000000-0000-7000-8000-0000000a22b3"}'::jsonb)).*$q$,
  '23505', 'uq_co_tax_lock_corporate_order_id');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE kunci pajak (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_tax_lock SET partner_tax_idr = 0', '42501', 'permission denied for table corporate_order_tax_lock');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE kunci pajak ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_order_tax_lock SET created_by = NULL', '42501', '^immutable_violation: UPDATE on app\.corporate_order_tax_lock rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca kunci pajak', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_order_tax_lock', '42501', 'permission denied for table corporate_order_tax_lock');
SELECT pg_temp.uji_tolak('A20 NEG harga terkunci tanpa kunci pajak ditolak saat diperiksa (constraint trigger tertunda)', 'rs_api',
  'SET CONSTRAINTS app.tg_co_price_lock_requires_tax_lock IMMEDIATE', '23514', 'ck_co_price_lock_tax_lock_required');
SET CONSTRAINTS app.tg_co_price_lock_requires_tax_lock DEFERRED;
-- Harga terkunci bebas PPN a2293 (pesanan a2262) diberi kunci pajak fixture (trigger pencocok dimatikan sesaat oleh
-- pemilik) supaya event tertunda tuntas dan test TRUNCATE di bawah tidak terhalang "pending trigger events".
SET LOCAL ROLE rs_migration;
ALTER TABLE app.corporate_order_tax_lock DISABLE TRIGGER tg_co_tax_lock_matches_price_lock;
INSERT INTO app.corporate_order_tax_lock SELECT (pg_temp.a20_tax('{"id": "00000000-0000-7000-8000-0000000a22b2", "corporate_order_id": "00000000-0000-7000-8000-0000000a2262", "partner_is_pkp": false, "platform_is_pkp": false, "partner_tax_base_idr": 0, "platform_tax_base_idr": 0, "partner_tax_idr": 0, "platform_tax_idr": 0}'::jsonb)).*;
ALTER TABLE app.corporate_order_tax_lock ENABLE TRIGGER tg_co_tax_lock_matches_price_lock;
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 setiap harga terkunci punya kunci pajak (constraint trigger diperiksa sekarang)', 'rs_api',
  'SET CONSTRAINTS app.tg_co_price_lock_requires_tax_lock IMMEDIATE');
SET CONSTRAINTS app.tg_co_price_lock_requires_tax_lock DEFERRED;
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE harga terkunci (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_price_lock SET total_idr = 1', '42501', 'permission denied for table corporate_order_price_lock');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE harga terkunci (Transaksi, ADR-004)', 'rs_api',
  'DELETE FROM app.corporate_order_price_lock', '42501', 'permission denied for table corporate_order_price_lock');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE harga terkunci ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_order_price_lock SET created_by = NULL', '42501', '^immutable_violation: UPDATE on app\.corporate_order_price_lock rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE harga terkunci ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_order_price_lock CASCADE', '42501', '^immutable_violation: TRUNCATE on app\.(corporate_order_price_lock|b2b_invoice(_line|_status_event|_state)?) rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca harga terkunci', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_order_price_lock', '42501', 'permission denied for table corporate_order_price_lock');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca harga terkunci', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_order_price_lock', '42501', 'permission denied for table corporate_order_price_lock');

-- 6. CR-047 Paket 5a (migrasi 20261206810000): perilaku b2b_invoice (T), b2b_invoice_line (T), b2b_invoice_status_event
-- (R), b2b_invoice_state (P). Baris dasar pg_temp.a20_inv = invoice pesanan a2261 dengan nominal harga terkunci a2291
-- (subtotal 2.750.000, PPN 11% sintetis 302.500, total 3.052.500). BEFORE trigger berjalan sebelum CHECK, jadi NEG
-- CHECK hanya mengubah kolom selain nominal.
CREATE FUNCTION pg_temp.a20_inv(p_ubah jsonb) RETURNS app.b2b_invoice
LANGUAGE sql AS $f$
  SELECT jsonb_populate_record(NULL::app.b2b_invoice, jsonb_build_object(
    'id', '00000000-0000-7000-8000-0000000a22a1', 'created_at', now(), 'created_by', '00000000-0000-7000-8000-0000000a2201',
    'invoice_number', 'IV-261206-7K3QXP', 'corporate_client_id', '00000000-0000-7000-8000-0000000a2211',
    'corporate_order_id', '00000000-0000-7000-8000-0000000a2261', 'replaces_invoice_id', NULL, 'issued_at', now(),
    'issue_date', '2026-12-06', 'payment_term_days', 14, 'due_date', '2026-12-20',
    'company_legal_name', 'PT Pesanan Sintetis A', 'company_npwp', '9900000000000201', 'company_office_address', 'Jl. Uji Pesanan 1',
    'bank_name', 'Bank Uji', 'bank_account_holder', 'PT Uji', 'bank_account_number', '0000012345',
    'subtotal_idr', 2750000, 'tax_treatment', 'taxable', 'tax_rate_bp', 1100, 'tax_idr', 302500, 'total_idr', 3052500) || p_ubah)
$f$;

SELECT pg_temp.uji_tolak(format('A20 NEG invoice: %s', v.label), 'rs_api',
         format('INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv(%L::jsonb)).*', v.ubah), v.state, v.pola)
  FROM (VALUES
    ('total berbeda dari harga terkunci', '{"tax_idr": 302501, "total_idr": 3052501}', '23514', 'ck_b2b_invoice_amounts_match_price_lock'),
    ('perlakuan PPN berbeda dari harga terkunci', '{"tax_treatment": "exempt"}', '23514', 'ck_b2b_invoice_amounts_match_price_lock'),
    ('tarif berbeda dari harga terkunci', '{"tax_rate_bp": 1200}', '23514', 'ck_b2b_invoice_amounts_match_price_lock'),
    ('pesanan milik perusahaan lain (FK komposit tenant)', '{"corporate_client_id": "00000000-0000-7000-8000-0000000a2212"}',
     '23503', 'fk_b2b_invoice_corporate_order_id_corporate_client_id'),
    ('nomor dengan huruf I (alfabet KEPUTUSAN-107)', '{"invoice_number": "IV-261206-7K3QXI"}', '23514', 'ck_b2b_invoice_invoice_number'),
    ('nomor tanpa awalan IV', '{"invoice_number": "RS-261206-7K3QXP"}', '23514', 'ck_b2b_invoice_invoice_number'),
    ('tanggal nomor bukan tanggal terbit', '{"invoice_number": "IV-261207-7K3QXP"}', '23514', 'ck_b2b_invoice_invoice_number_date'),
    ('jatuh tempo bukan terbit + jangka', '{"due_date": "2026-12-21"}', '23514', 'ck_b2b_invoice_due_date'),
    ('jangka 0 hari', '{"payment_term_days": 0, "due_date": "2026-12-06"}', '23514', 'ck_b2b_invoice_payment_term_days'),
    ('jangka lebih dari 365 hari', '{"payment_term_days": 366, "due_date": "2027-12-07"}', '23514', 'ck_b2b_invoice_payment_term_days'),
    ('NPWP salinan kosong', '{"company_npwp": " "}', '23514', 'ck_b2b_invoice_company_npwp'),
    ('nama perusahaan lebih dari 200 karakter', format('{"company_legal_name": "%s"}', repeat('x', 201)), '23514', 'ck_b2b_invoice_company_legal_name'),
    ('nomor rekening bukan digit', '{"bank_account_number": "0000-012345"}', '23514', 'ck_b2b_invoice_bank_account_number'),
    ('nama bank kosong', '{"bank_name": ""}', '23514', 'ck_b2b_invoice_bank_name'),
    ('pengganti atas dirinya sendiri', '{"replaces_invoice_id": "00000000-0000-7000-8000-0000000a22a1"}', '23514', 'ck_b2b_invoice_replaces_cancelled')
  ) v(label, ubah, state, pola);
SELECT pg_temp.uji_boleh('A20 rs_api menerbitkan invoice asli dari harga terkunci', 'rs_api',
  'INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv(''{}''::jsonb)).*', 1);
SELECT pg_temp.uji_tolak('A20 NEG invoice asli kedua untuk pesanan yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv('{"id": "00000000-0000-7000-8000-0000000a22a2", "invoice_number": "IV-261206-7K3QXR"}'::jsonb)).*$q$,
  '23505', 'uqp_b2b_invoice_corporate_order_id_original');
SELECT pg_temp.uji_tolak('A20 NEG nomor invoice dipakai invoice lain', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv('{"id": "00000000-0000-7000-8000-0000000a22a2", "corporate_client_id": "00000000-0000-7000-8000-0000000a2212", "corporate_order_id": "00000000-0000-7000-8000-0000000a2262", "subtotal_idr": 1100000, "tax_treatment": "exempt", "tax_idr": 0, "total_idr": 1100000}'::jsonb)).*$q$,
  '23505', 'uq_b2b_invoice_invoice_number');

-- Baris invoice (AB-87: tanpa peserta).
SELECT pg_temp.uji_tolak('A20 NEG baris invoice: jumlah bukan harga × kuantitas', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_line (id, b2b_invoice_id, line_no, description, quantity, unit_price_idr, amount_idr)
     VALUES ('00000000-0000-7000-8000-0000000a22b1', '00000000-0000-7000-8000-0000000a22a1', 1, 'MCU pesanan uji', 25, 110000, 2750001)$q$,
  '23514', 'ck_b2b_inv_line_amount');
SELECT pg_temp.uji_tolak('A20 NEG baris invoice: uraian kosong', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_line (id, b2b_invoice_id, line_no, description, quantity, unit_price_idr, amount_idr)
     VALUES ('00000000-0000-7000-8000-0000000a22b1', '00000000-0000-7000-8000-0000000a22a1', 1, ' ', 25, 110000, 2750000)$q$,
  '23514', 'ck_b2b_inv_line_description');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat baris invoice', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_line (id, b2b_invoice_id, line_no, description, quantity, unit_price_idr, amount_idr)
     VALUES ('00000000-0000-7000-8000-0000000a22b1', '00000000-0000-7000-8000-0000000a22a1', 1, 'MCU pesanan uji', 25, 110000, 2750000)$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG baris invoice dengan nomor baris sama', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_line (id, b2b_invoice_id, line_no, description, quantity, unit_price_idr, amount_idr)
     VALUES ('00000000-0000-7000-8000-0000000a22b2', '00000000-0000-7000-8000-0000000a22a1', 1, 'MCU pesanan uji', 25, 110000, 2750000)$q$,
  '23505', 'uq_b2b_inv_line_b2b_invoice_id_line_no');

-- Status: Terbit v1, pengganti sebelum dibatalkan ditolak, Dibatalkan v2 wajib alasan, lalu final.
SELECT pg_temp.uji_tolak('A20 NEG status invoice versi 1 selain Terbit', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22c2', '00000000-0000-7000-8000-0000000a22a1', 1, 'paid', 'corporate_admin',
             '00000000-0000-7000-8000-0000000a2201', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_inv_status_event_version_initial');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat invoice Terbit v1 dan proyeksinya', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id)
                VALUES ('00000000-0000-7000-8000-0000000a22c2', '00000000-0000-7000-8000-0000000a22a1', 1, 'issued', 'corporate_admin',
                        '00000000-0000-7000-8000-0000000a2201', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id)
     INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id)
     SELECT b2b_invoice_id, 'issued', 1, '00000000-0000-7000-8000-0000000a2211' FROM e$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG pengganti atas invoice yang belum Dibatalkan', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv('{"id": "00000000-0000-7000-8000-0000000a22a3", "invoice_number": "IV-261206-7K3QXS", "replaces_invoice_id": "00000000-0000-7000-8000-0000000a22a1"}'::jsonb)).*$q$,
  '23514', 'ck_b2b_invoice_replaces_cancelled');
SELECT pg_temp.uji_tolak('A20 NEG pembatalan tanpa kode alasan', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22c3', '00000000-0000-7000-8000-0000000a22a1', 2, 'issued', 'cancelled', 'rs_admin',
             '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_inv_status_event_reason_code');
SELECT pg_temp.uji_tolak('A20 NEG pelaku manusia tanpa akun', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22c3', '00000000-0000-7000-8000-0000000a22a1', 2, 'issued', 'cancelled', 'other', 'rs_admin',
             '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_inv_status_event_actor_account');
SELECT pg_temp.uji_tolak('A20 NEG proyeksi invoice lahir di versi 2', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id)
     VALUES ('00000000-0000-7000-8000-0000000a22a1', 'issued', 2, '00000000-0000-7000-8000-0000000a2211')$q$,
  '23514', 'ck_b2b_inv_state_forward_only');
SELECT pg_temp.uji_boleh('A20 rs_api membatalkan invoice (v2, kode alasan) dan memajukan proyeksi', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, correlation_id)
                VALUES ('00000000-0000-7000-8000-0000000a22c3', '00000000-0000-7000-8000-0000000a22a1', 2, 'issued', 'cancelled', 'company_data_correction',
                        'rs_admin', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id)
     UPDATE app.b2b_invoice_state s SET status = 'cancelled', version = 2 FROM e WHERE s.b2b_invoice_id = e.b2b_invoice_id AND s.version = 1$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG status sesudah Dibatalkan (final)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, actor_type, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a22c4', '00000000-0000-7000-8000-0000000a22a1', 3, 'cancelled', 'paid', 'system',
             '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_inv_status_event_version_chain');
SELECT pg_temp.uji_tolak('A20 NEG proyeksi invoice mundur ke versi 1', 'rs_api',
  $q$UPDATE app.b2b_invoice_state SET status = 'issued', version = 1 WHERE b2b_invoice_id = '00000000-0000-7000-8000-0000000a22a1'$q$,
  '23514', 'ck_b2b_inv_state_forward_only');
SELECT pg_temp.uji_tolak('A20 NEG pengganti untuk pesanan lain (FK komposit invoice lama)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv('{"id": "00000000-0000-7000-8000-0000000a22a3", "invoice_number": "IV-261206-7K3QXS", "replaces_invoice_id": "00000000-0000-7000-8000-0000000a22a1", "corporate_client_id": "00000000-0000-7000-8000-0000000a2212", "corporate_order_id": "00000000-0000-7000-8000-0000000a2262", "subtotal_idr": 1100000, "tax_treatment": "exempt", "tax_idr": 0, "total_idr": 1100000}'::jsonb)).*$q$,
  '23503', 'fk_b2b_invoice_replaces_invoice_id');
SELECT pg_temp.uji_boleh('A20 rs_api menerbitkan invoice pengganti atas invoice Dibatalkan (US-1909 AC2)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv('{"id": "00000000-0000-7000-8000-0000000a22a3", "invoice_number": "IV-261206-7K3QXS", "replaces_invoice_id": "00000000-0000-7000-8000-0000000a22a1", "created_by": "00000000-0000-7000-8000-0000000a2202"}'::jsonb)).*$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG pengganti kedua atas invoice yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv('{"id": "00000000-0000-7000-8000-0000000a22a4", "invoice_number": "IV-261206-7K3QXT", "replaces_invoice_id": "00000000-0000-7000-8000-0000000a22a1"}'::jsonb)).*$q$,
  '23505', 'uq_b2b_invoice_replaces_invoice_id');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE invoice (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.b2b_invoice SET total_idr = 1', '42501', 'permission denied for table b2b_invoice');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE baris invoice (Transaksi, ADR-004)', 'rs_api',
  'DELETE FROM app.b2b_invoice_line', '42501', 'permission denied for table b2b_invoice_line');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE riwayat status invoice', 'rs_api',
  'DELETE FROM app.b2b_invoice_status_event', '42501', 'permission denied for table b2b_invoice_status_event');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE proyeksi invoice (ADR-008)', 'rs_api',
  'DELETE FROM app.b2b_invoice_state', '42501', 'permission denied for table b2b_invoice_state');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE invoice ditolak trigger', 'rs_migration',
  'UPDATE app.b2b_invoice SET created_by = NULL', '42501', '^immutable_violation: UPDATE on app\.b2b_invoice rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE baris invoice ditolak trigger', 'rs_migration',
  'TRUNCATE app.b2b_invoice_line', '42501', 'immutable_violation: TRUNCATE on app\.b2b_invoice_line');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca invoice', 'rs_privacy_worker_login',
  'SELECT id FROM app.b2b_invoice', '42501', 'permission denied for table b2b_invoice');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca invoice', 'rs_audit_relay_login',
  'SELECT id FROM app.b2b_invoice', '42501', 'permission denied for table b2b_invoice');

-- CR-057 Paket 4A (migrasi 20261221100000; US-1909 AC1, AC7, ADR-036 butir 3): invoice atas nama klinik tanpa rekening
-- tujuan wajib punya salinan penerbit di transaksi yang sama (constraint trigger tertunda), penerbit hanya untuk invoice
-- tanpa rekening, klinik = klinik harga terkunci, NPWP = profil pajak terkunci, tenant ikut invoice. Invoice a22a5 =
-- pesanan a2262 (perusahaan a2212, harga terkunci bebas PPN a2293, kunci pajak a22b2 dengan profil a22a1).
CREATE FUNCTION pg_temp.a20_inv_gw(p_ubah jsonb) RETURNS app.b2b_invoice
LANGUAGE sql AS $f$
  SELECT (pg_temp.a20_inv(jsonb_build_object(
    'id', '00000000-0000-7000-8000-0000000a22a5', 'invoice_number', 'IV-261206-7K3QXV',
    'corporate_client_id', '00000000-0000-7000-8000-0000000a2212', 'corporate_order_id', '00000000-0000-7000-8000-0000000a2262',
    'bank_name', NULL, 'bank_account_holder', NULL, 'bank_account_number', NULL,
    'subtotal_idr', 1100000, 'tax_treatment', 'exempt', 'tax_idr', 0, 'total_idr', 1100000) || p_ubah)).*
$f$;
CREATE FUNCTION pg_temp.a20_issuer(p_ubah jsonb) RETURNS app.b2b_invoice_issuer
LANGUAGE sql AS $f$
  SELECT jsonb_populate_record(NULL::app.b2b_invoice_issuer, jsonb_build_object(
    'id', '00000000-0000-7000-8000-0000000a22e1', 'created_at', now(), 'created_by', '00000000-0000-7000-8000-0000000a2201',
    'b2b_invoice_id', '00000000-0000-7000-8000-0000000a22a5', 'corporate_client_id', '00000000-0000-7000-8000-0000000a2212',
    'partner_id', '00000000-0000-7000-8000-0000000a2221', 'issuer_legal_name', 'PT Klinik Pesanan Sintetis',
    'issuer_address', 'Jl. Uji 2, Jakarta Selatan, DKI Jakarta', 'issuer_npwp', '0000000000000001') || p_ubah)
$f$;
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: rekening terisi sebagian', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv_gw('{"bank_name": "Bank Uji"}'::jsonb)).*$q$,
  '23514', 'ck_b2b_invoice_bank_all_or_none');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: invoice tanpa rekening dan tanpa penerbit ditolak saat diperiksa (tertunda)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv_gw('{}'::jsonb)).*;
     SET CONSTRAINTS app.tg_b2b_invoice_requires_issuer IMMEDIATE$q$,
  '23514', 'ck_b2b_invoice_issuer_required');
SET CONSTRAINTS app.tg_b2b_invoice_requires_issuer DEFERRED;
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: penerbit untuk invoice lama yang memuat rekening', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"b2b_invoice_id": "00000000-0000-7000-8000-0000000a22a3", "corporate_client_id": "00000000-0000-7000-8000-0000000a2211"}'::jsonb)).*$q$,
  '23514', 'ck_b2b_inv_issuer_invoice_without_bank');
SELECT pg_temp.uji_boleh('A20 rs_api menerbitkan invoice tanpa rekening (kanal payment gateway)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv_gw('{}'::jsonb)).*$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: penerbit dengan perusahaan lain (FK komposit tenant)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"corporate_client_id": "00000000-0000-7000-8000-0000000a2211"}'::jsonb)).*$q$,
  '23503', 'fk_b2b_inv_issuer_b2b_invoice_id_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: penerbit bukan klinik harga terkunci', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"partner_id": "00000000-0000-7000-8000-0000000a2222"}'::jsonb)).*$q$,
  '23514', 'ck_b2b_inv_issuer_partner_matches_price_lock');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: NPWP penerbit berbeda dari profil pajak terkunci', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"issuer_npwp": "0000000000000002"}'::jsonb)).*$q$,
  '23514', 'ck_b2b_inv_issuer_npwp_matches_tax_lock');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: NPWP penerbit kosong padahal profil terkunci ber-NPWP', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"issuer_npwp": null}'::jsonb)).*$q$,
  '23514', 'ck_b2b_inv_issuer_npwp_matches_tax_lock');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: nama penerbit kosong', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"issuer_legal_name": " "}'::jsonb)).*$q$,
  '23514', 'ck_b2b_inv_issuer_legal_name');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: alamat penerbit lebih dari 800 karakter', 'rs_api',
  format($q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"issuer_address": "%s"}'::jsonb)).*$q$, repeat('x', 801)),
  '23514', 'ck_b2b_inv_issuer_address');
SELECT pg_temp.uji_boleh('A20 rs_api menyalin penerbit klinik untuk invoice tanpa rekening', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{}'::jsonb)).*$q$, 1);
SELECT pg_temp.uji_boleh('A20 Paket 4A: invoice tanpa rekening punya penerbit (constraint trigger diperiksa sekarang)', 'rs_api',
  'SET CONSTRAINTS app.tg_b2b_invoice_requires_issuer IMMEDIATE');
SET CONSTRAINTS app.tg_b2b_invoice_requires_issuer DEFERRED;
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: penerbit kedua untuk invoice yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"id": "00000000-0000-7000-8000-0000000a22e2"}'::jsonb)).*$q$,
  '23505', 'uq_b2b_inv_issuer_b2b_invoice_id');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: rs_api UPDATE penerbit (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.b2b_invoice_issuer SET issuer_legal_name = ''x''', '42501', 'permission denied for table b2b_invoice_issuer');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: rs_api DELETE penerbit (Transaksi, ADR-004)', 'rs_api',
  'DELETE FROM app.b2b_invoice_issuer', '42501', 'permission denied for table b2b_invoice_issuer');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: pemilik UPDATE penerbit ditolak trigger', 'rs_migration',
  'UPDATE app.b2b_invoice_issuer SET created_by = NULL', '42501', '^immutable_violation: UPDATE on app\.b2b_invoice_issuer rejected$');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: pemilik TRUNCATE penerbit ditolak trigger', 'rs_migration',
  'TRUNCATE app.b2b_invoice_issuer', '42501', '^immutable_violation: TRUNCATE on app\.b2b_invoice_issuer rejected$');
SELECT pg_temp.uji_tolak('A20 NEG Paket 4A: pekerja privasi membaca penerbit', 'rs_privacy_worker_login',
  'SELECT id FROM app.b2b_invoice_issuer', '42501', 'permission denied for table b2b_invoice_issuer');
-- TD-872 (migrasi 20261221910000): invoice yang ada tetapi pesanannya tanpa harga terkunci tidak mendapat penerbit. Keadaan ini
-- tidak dapat dibuat role aplikasi (tg_b2b_invoice_from_price_lock menolak invoice tanpa harga terkunci), jadi invoice
-- a22a8 untuk pesanan rekaan a22f8 disisipkan superuser dengan session_replication_role = replica di sub-transaksi yang
-- dibatalkan sesudah pemeriksaan; baris penerbit disisipkan rs_api dengan trigger aktif.
DO $$
BEGIN
  BEGIN
    SET LOCAL session_replication_role = replica;
    INSERT INTO app.b2b_invoice SELECT (pg_temp.a20_inv_gw(
      '{"id": "00000000-0000-7000-8000-0000000a22a8", "invoice_number": "IV-261206-7K3QXW", "corporate_order_id": "00000000-0000-7000-8000-0000000a22f8"}'::jsonb)).*;
    SET LOCAL session_replication_role = origin;
    PERFORM pg_temp.uji_tolak('A20 NEG TD-872: penerbit untuk invoice yang pesanannya tanpa harga terkunci', 'rs_api',
      $q$INSERT INTO app.b2b_invoice_issuer SELECT (pg_temp.a20_issuer('{"id": "00000000-0000-7000-8000-0000000a22e8", "b2b_invoice_id": "00000000-0000-7000-8000-0000000a22a8"}'::jsonb)).*$q$,
      '23514', 'ck_b2b_inv_issuer_requires_price_lock');
    RAISE EXCEPTION USING ERRCODE = 'P0098', MESSAGE = 'batalkan invoice tanpa harga terkunci';
  EXCEPTION WHEN SQLSTATE 'P0098' THEN
    NULL;
  END;
END $$;

-- US-1910 (migrasi 20261207950000; KEPUTUSAN-1540..1550): perilaku mutasi bank (T/R/P) dan alokasi pembayaran (T/R/P)
-- di atas invoice pengganti a22a3: kunci unik hidup, empat mata, pemeriksaan rekening koran, batas sisa mutasi dan
-- invoice (Q2 = b), Lunas hanya bila alokasi Berlaku = total, pembalik alokasi invoice Lunas ditolak database, pembalik
-- mutasi dengan alokasi hidup ditolak, dan immutabilitas. Masih di transaksi blok 6 (di-ROLLBACK).
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a2301', 'rs_admin', 'admin', 'sub-a20-pay-approver', 'a20-pay-approver@contoh.invalid', 'active', now(), 'Keuangan Penyetuju Sintetis');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api mencatat berkas bukti transfer 11', 'rs_api',
  $q$INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, mime_type, size_bytes, sha256, validated_at) VALUES ('00000000-0000-7000-8000-0000000a2311', 'claim_evidence', 'bukti-11', 'bank_transfer_proof', '00000000-0000-7000-8000-0000000a2202', 'application/pdf', 1024, '\x00', now())$q$, 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat berkas bukti transfer 12', 'rs_api',
  $q$INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, mime_type, size_bytes, sha256, validated_at) VALUES ('00000000-0000-7000-8000-0000000a2312', 'claim_evidence', 'bukti-12', 'bank_transfer_proof', '00000000-0000-7000-8000-0000000a2202', 'application/pdf', 1024, '\x00', now())$q$, 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat berkas bukti transfer 13', 'rs_api',
  $q$INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, mime_type, size_bytes, sha256, validated_at) VALUES ('00000000-0000-7000-8000-0000000a2313', 'claim_evidence', 'bukti-13', 'bank_transfer_proof', '00000000-0000-7000-8000-0000000a2202', 'application/pdf', 1024, '\x00', now())$q$, 1);
SELECT pg_temp.uji_boleh('A20 invoice pengganti Terbit v1 dan proyeksinya (dasar alokasi)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2351', '00000000-0000-7000-8000-0000000a22a3', 1, 'issued', 'rs_admin', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id) INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) SELECT b2b_invoice_id, 'issued', 1, '00000000-0000-7000-8000-0000000a2211' FROM e$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG mutasi: rekening pembayar lebih dari 4 digit', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2322', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0612', 100, 'PT PESANAN SINTETIS A', '1234567890', NULL, '00000000-0000-7000-8000-0000000a2312')$q$,
  '23514', 'ck_bank_stmt_entry_payer_account_last4');
SELECT pg_temp.uji_tolak('A20 NEG mutasi: referensi berhuruf kecil (wajib dinormalkan)', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2322', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'mln-1', 100, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2312')$q$,
  '23514', 'ck_bank_stmt_entry_bank_reference');
SELECT pg_temp.uji_tolak('A20 NEG mutasi: nominal nol', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2322', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0612', 0, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2312')$q$,
  '23514', 'ck_bank_stmt_entry_amount_idr');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat mutasi bank (T)', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0612', 4000000, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2311')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG satu bukti untuk dua mutasi', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2322', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0613', 100, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2311')$q$,
  '23505', 'uq_bank_stmt_entry_proof_stored_file_id');
SELECT pg_temp.uji_tolak('A20 NEG event pertama mutasi bukan oleh pencatat (empat mata)', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2361', '00000000-0000-7000-8000-0000000a2321', 1, NULL, 'pending_approval', NULL, false, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_bank_stmt_status_event_four_eyes');
SELECT pg_temp.uji_boleh('A20 mutasi menunggu persetujuan v1 dan proyeksi berkunci', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2361', '00000000-0000-7000-8000-0000000a2321', 1, NULL, 'pending_approval', NULL, false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) INSERT INTO app.bank_statement_entry_state (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) SELECT bank_statement_entry_id, 'pending_approval', 1, '0000012345', '2026-12-06', 'MLN-0612' FROM e$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG proyeksi mutasi dengan kunci berbeda dari baris T (FK komposit)', 'rs_api',
  $q$UPDATE app.bank_statement_entry_state SET bank_reference = 'MLN-9999' WHERE bank_statement_entry_id = '00000000-0000-7000-8000-0000000a2321'$q$,
  '23514', 'ck_bank_stmt_state_forward_only');
SELECT pg_temp.uji_boleh('A20 alokasi (T) atas mutasi yang belum Berlaku dicatat', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) VALUES ('00000000-0000-7000-8000-0000000a2332', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a2342', '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', 100, false)$q$, 1);
SELECT pg_temp.uji_boleh('A20 event alokasi v1 atas mutasi yang belum Berlaku', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2371', '00000000-0000-7000-8000-0000000a2332', 1, NULL, 'pending_approval', NULL, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG proyeksi alokasi atas mutasi yang belum Berlaku', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_state (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) VALUES ('00000000-0000-7000-8000-0000000a2332', 'pending_approval', 1, '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', 100)$q$,
  '23514', 'ck_b2b_pay_alloc_entry_effective');
SELECT pg_temp.uji_tolak('A20 NEG pencatat menyetujui mutasinya sendiri (AC7)', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2362', '00000000-0000-7000-8000-0000000a2321', 2, 'pending_approval', 'effective', NULL, true, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_bank_stmt_status_event_four_eyes');
SELECT pg_temp.uji_tolak('A20 NEG persetujuan tanpa pemeriksaan rekening koran (KEPUTUSAN-1541)', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2362', '00000000-0000-7000-8000-0000000a2321', 2, 'pending_approval', 'effective', NULL, false, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_bank_stmt_status_event_statement_checked');
SELECT pg_temp.uji_tolak('A20 NEG penolakan tanpa alasan', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2362', '00000000-0000-7000-8000-0000000a2321', 2, 'pending_approval', 'rejected', NULL, false, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_bank_stmt_status_event_reason_code');
SELECT pg_temp.uji_boleh('A20 orang kedua menyetujui mutasi (diperiksa terhadap rekening koran)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2362', '00000000-0000-7000-8000-0000000a2321', 2, 'pending_approval', 'effective', NULL, true, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) UPDATE app.bank_statement_entry_state s SET status = 'effective', version = 2 FROM e WHERE s.bank_statement_entry_id = e.bank_statement_entry_id AND s.version = 1$q$, 1);
SELECT pg_temp.uji_boleh('A20 mutasi kedua (T) berkunci sama dengan nominal berbeda dicatat', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2322', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0612', 4100000, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2312')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG mutasi ganda: kunci (rekening, tanggal valuta, referensi) hidup sama (AC4, KEPUTUSAN-1542)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2363', '00000000-0000-7000-8000-0000000a2322', 1, NULL, 'pending_approval', NULL, false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) INSERT INTO app.bank_statement_entry_state (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) SELECT bank_statement_entry_id, 'pending_approval', 1, '0000012345', '2026-12-06', 'MLN-0612' FROM e$q$,
  '23505', 'uqp_bank_stmt_state_key_live');
SELECT pg_temp.uji_tolak('A20 NEG alokasi untuk invoice perusahaan lain (FK komposit tenant)', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) VALUES ('00000000-0000-7000-8000-0000000a2331', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a2341', '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2212', 3052500, false)$q$,
  '23503', 'fk_b2b_pay_alloc_b2b_invoice_id_corporate_client_id');
SELECT pg_temp.uji_boleh('A20 alokasi (T) senilai total invoice', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) VALUES ('00000000-0000-7000-8000-0000000a2331', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a2341', '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', 3052500, false)$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG idempotensi: kunci permintaan dan invoice sama', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) VALUES ('00000000-0000-7000-8000-0000000a2333', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a2341', '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', 1, false)$q$,
  '23505', 'uq_b2b_pay_alloc_client_request_id_b2b_invoice_id');
SELECT pg_temp.uji_boleh('A20 alokasi menunggu persetujuan v1 dan proyeksinya', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2372', '00000000-0000-7000-8000-0000000a2331', 1, NULL, 'pending_approval', NULL, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_payment_allocation_id) INSERT INTO app.b2b_payment_allocation_state (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) SELECT b2b_payment_allocation_id, 'pending_approval', 1, '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', 3052500 FROM e$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG alokasi melebihi sisa invoice (Q2 = b, kelebihan tetap di mutasi)', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_state (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) VALUES ('00000000-0000-7000-8000-0000000a2332', 'pending_approval', 1, '00000000-0000-7000-8000-0000000a2321', '00000000-0000-7000-8000-0000000a22a3', 100)$q$,
  '23514', 'ck_b2b_pay_alloc_invoice_amount');
-- US-1926 AC5 (migrasi 20261217200000): nomor faktur pajak atas invoice yang belum Lunas ditolak penjaga.
SELECT pg_temp.uji_tolak('A20 NEG US-1926 AC5: nomor faktur pajak atas invoice Terbit (belum Lunas)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '010.000-26.00000001', '2026-12-10', NULL)$q$,
  '23514', 'ck_b2b_tax_inv_ref_invoice_paid');
SELECT pg_temp.uji_tolak('A20 NEG invoice Lunas sebelum alokasi Berlaku = total', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2352', '00000000-0000-7000-8000-0000000a22a3', 2, 'issued', 'paid', 'rs_admin', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id) UPDATE app.b2b_invoice_state s SET status = 'paid', version = 2 FROM e WHERE s.b2b_invoice_id = e.b2b_invoice_id AND s.version = 1$q$,
  '23514', 'ck_b2b_inv_state_paid_allocations');
SELECT pg_temp.uji_tolak('A20 NEG pembalik mutasi yang masih punya alokasi hidup', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2364', '00000000-0000-7000-8000-0000000a2321', 3, 'effective', 'reversal_pending', 'wrong_entry_data', false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) UPDATE app.bank_statement_entry_state s SET status = 'reversal_pending', version = 3 FROM e WHERE s.bank_statement_entry_id = e.bank_statement_entry_id AND s.version = 2$q$,
  '23514', 'ck_bank_stmt_state_no_live_allocations');
SELECT pg_temp.uji_tolak('A20 NEG pengalokasi menyetujui alokasinya sendiri', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2373', '00000000-0000-7000-8000-0000000a2331', 2, 'pending_approval', 'effective', NULL, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_pay_alloc_status_event_four_eyes');
SELECT pg_temp.uji_boleh('A20 orang kedua menyetujui alokasi', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2373', '00000000-0000-7000-8000-0000000a2331', 2, 'pending_approval', 'effective', NULL, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_payment_allocation_id) UPDATE app.b2b_payment_allocation_state s SET status = 'effective', version = 2 FROM e WHERE s.b2b_payment_allocation_id = e.b2b_payment_allocation_id AND s.version = 1$q$, 1);
SELECT pg_temp.uji_boleh('A20 invoice Lunas setelah alokasi Berlaku = total (AC2)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2352', '00000000-0000-7000-8000-0000000a22a3', 2, 'issued', 'paid', 'rs_admin', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id) UPDATE app.b2b_invoice_state s SET status = 'paid', version = 2 FROM e WHERE s.b2b_invoice_id = e.b2b_invoice_id AND s.version = 1$q$, 1);
-- US-1926 AC4-AC5 (migrasi 20261217200000): nomor faktur pajak klinik atas invoice Lunas a22a3; nilai sintetis.
SELECT pg_temp.uji_tolak(format('A20 NEG US-1926 nomor faktur: %s', v.label), 'rs_api', v.stmt, v.state, v.pola)
  FROM (VALUES
    ('baris asal tanpa tanggal', $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '010.000-26.00000001', NULL, NULL)$q$, '23514', 'ck_b2b_tax_inv_ref_shape'),
    ('nomor lebih dari 64 karakter', $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', repeat('1', 65), '2026-12-10', NULL)$q$, '23514', 'ck_b2b_tax_inv_ref_number'),
    ('nomor kosong', $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '', '2026-12-10', NULL)$q$, '23514', 'ck_b2b_tax_inv_ref_number'),
    ('nomor berspasi tepi', $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', ' 010.000-26.00000001', '2026-12-10', NULL)$q$, '23514', 'ck_b2b_tax_inv_ref_number'),
    ('invoice perusahaan lain (FK komposit tenant)', $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2212', '010.000-26.00000001', '2026-12-10', NULL)$q$, '23503',
     'fk_b2b_tax_inv_ref_b2b_invoice_id_corporate_client_id'),
    ('pembalik atas baris yang tidak ada', $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e3')$q$, '23503',
     'fk_b2b_tax_inv_ref_reverses_id_b2b_invoice_id')
  ) v(label, stmt, state, pola);
SELECT pg_temp.uji_boleh('A20 US-1926 AC4: rs_api mencatat nomor faktur pajak (64 karakter) atas invoice Lunas', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e1', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', repeat('7', 64), '2026-12-10', NULL)$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1926: nomor berlaku kedua untuk invoice yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e2', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '010.000-26.00000001', '2026-12-10', NULL)$q$,
  '23514', 'ck_b2b_tax_inv_ref_one_active');
SELECT pg_temp.uji_tolak('A20 NEG US-1926: pembalik membawa nomor', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e2', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '010.000-26.00000001', '2026-12-10', '00000000-0000-7000-8000-0000000a23e1')$q$,
  '23514', 'ck_b2b_tax_inv_ref_shape');
SELECT pg_temp.uji_tolak('A20 NEG US-1926: pembalik di invoice lain dari baris asalnya (FK komposit)', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e2', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a1', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e1')$q$,
  '23503', 'fk_b2b_tax_inv_ref_reverses_id_b2b_invoice_id');
SELECT pg_temp.uji_tolak('A20 NEG US-1926: baris membalik dirinya sendiri', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e2', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e2')$q$,
  '23514', 'ck_b2b_tax_inv_ref_not_self');
SELECT pg_temp.uji_boleh('A20 US-1926 AC4: koreksi lewat baris pembalik', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e2', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e1')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1926: pembalik kedua atas baris asal yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e4', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e1')$q$,
  '23505', 'uq_b2b_tax_inv_ref_reverses_id');
SELECT pg_temp.uji_tolak('A20 NEG US-1926: pembalik atas baris pembalik', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e4', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e2')$q$,
  '23514', 'ck_b2b_tax_inv_ref_reverses_original');
SELECT pg_temp.uji_boleh('A20 US-1926 AC4: nomor baru setelah nomor lama dibalik', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e3', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '010.000-26.00000002', '2026-12-10', NULL)$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1926: rs_api UPDATE nomor faktur (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.b2b_invoice_tax_invoice_ref SET tax_invoice_date = ''2026-12-11''', '42501',
  'permission denied for table b2b_invoice_tax_invoice_ref');
SELECT pg_temp.uji_tolak('A20 NEG US-1926: rs_api DELETE nomor faktur', 'rs_api',
  'DELETE FROM app.b2b_invoice_tax_invoice_ref', '42501', 'permission denied for table b2b_invoice_tax_invoice_ref');
SELECT pg_temp.uji_tolak('A20 NEG US-1926: pemilik TRUNCATE nomor faktur ditolak trigger', 'rs_migration',
  'TRUNCATE app.b2b_invoice_tax_invoice_ref', '42501', '^immutable_violation: TRUNCATE on app\.b2b_invoice_tax_invoice_ref rejected$');
SELECT pg_temp.uji_boleh('A20 pembalik alokasi diminta (menunggu orang kedua)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2374', '00000000-0000-7000-8000-0000000a2331', 3, 'effective', 'reversal_pending', 'wrong_invoice', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_payment_allocation_id) UPDATE app.b2b_payment_allocation_state s SET status = 'reversal_pending', version = 3 FROM e WHERE s.b2b_payment_allocation_id = e.b2b_payment_allocation_id AND s.version = 2$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG alokasi Berlaku invoice Lunas dibalik tanpa memundurkan invoice (Q3 = A)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2375', '00000000-0000-7000-8000-0000000a2331', 4, 'reversal_pending', 'reversed', NULL, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_payment_allocation_id) UPDATE app.b2b_payment_allocation_state s SET status = 'reversed', version = 4 FROM e WHERE s.b2b_payment_allocation_id = e.b2b_payment_allocation_id AND s.version = 3$q$,
  '23514', 'ck_b2b_pay_alloc_invoice_paid');
SELECT pg_temp.uji_boleh('A20 invoice Lunas kembali Terbit (pembalik disetujui, Q3 = A)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2353', '00000000-0000-7000-8000-0000000a22a3', 3, 'paid', 'issued', 'rs_admin', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id) UPDATE app.b2b_invoice_state s SET status = 'issued', version = 3 FROM e WHERE s.b2b_invoice_id = e.b2b_invoice_id AND s.version = 2$q$, 1);
-- US-1926: invoice yang kembali Terbit tidak menerima nomor baru, tetapi nomor berlakunya tetap dapat dikoreksi.
SELECT pg_temp.uji_tolak('A20 NEG US-1926 AC5: nomor faktur atas invoice yang kembali Terbit', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e4', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', '010.000-26.00000003', '2026-12-10', NULL)$q$,
  '23514', 'ck_b2b_tax_inv_ref_invoice_paid');
SELECT pg_temp.uji_boleh('A20 US-1926: pembalik nomor berlaku atas invoice yang kembali Terbit', 'rs_api',
  $q$INSERT INTO app.b2b_invoice_tax_invoice_ref (id, created_by, b2b_invoice_id, corporate_client_id, tax_invoice_number, tax_invoice_date, reverses_id) VALUES ('00000000-0000-7000-8000-0000000a23e4', '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', NULL, NULL, '00000000-0000-7000-8000-0000000a23e3')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG peminta pembalik menyetujuinya sendiri', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2375', '00000000-0000-7000-8000-0000000a2331', 4, 'reversal_pending', 'reversed', NULL, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_pay_alloc_status_event_four_eyes');
SELECT pg_temp.uji_boleh('A20 orang kedua menyetujui pembalik alokasi (Dibalik, final)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2375', '00000000-0000-7000-8000-0000000a2331', 4, 'reversal_pending', 'reversed', NULL, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_payment_allocation_id) UPDATE app.b2b_payment_allocation_state s SET status = 'reversed', version = 4 FROM e WHERE s.b2b_payment_allocation_id = e.b2b_payment_allocation_id AND s.version = 3$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG status sesudah Dibalik (final)', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2376', '00000000-0000-7000-8000-0000000a2331', 5, 'reversed', 'effective', 'other', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1')$q$,
  '23514', 'ck_b2b_pay_alloc_status_event_version_chain');
SELECT pg_temp.uji_boleh('A20 mutasi kecil (T) untuk uji sisa mutasi', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2323', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0614', 1000, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2313')$q$, 1);
SELECT pg_temp.uji_boleh('A20 mutasi kecil menunggu v1', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2365', '00000000-0000-7000-8000-0000000a2323', 1, NULL, 'pending_approval', NULL, false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) INSERT INTO app.bank_statement_entry_state (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) SELECT bank_statement_entry_id, 'pending_approval', 1, '0000012345', '2026-12-06', 'MLN-0614' FROM e$q$, 1);
SELECT pg_temp.uji_boleh('A20 mutasi kecil disetujui orang kedua', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2366', '00000000-0000-7000-8000-0000000a2323', 2, 'pending_approval', 'effective', NULL, true, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) UPDATE app.bank_statement_entry_state s SET status = 'effective', version = 2 FROM e WHERE s.bank_statement_entry_id = e.bank_statement_entry_id AND s.version = 1$q$, 1);
SELECT pg_temp.uji_boleh('A20 alokasi (T) dan event v1 melebihi mutasi kecil', 'rs_api',
  $q$WITH a AS (INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) VALUES ('00000000-0000-7000-8000-0000000a2334', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a2343', '00000000-0000-7000-8000-0000000a2323', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', 1500, false) RETURNING id) INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, to_status, actor_account_id, correlation_id) SELECT '00000000-0000-7000-8000-0000000a2377', id, 1, 'pending_approval', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1' FROM a$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG alokasi melebihi sisa mutasi (AC1a)', 'rs_api',
  $q$INSERT INTO app.b2b_payment_allocation_state (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) VALUES ('00000000-0000-7000-8000-0000000a2334', 'pending_approval', 1, '00000000-0000-7000-8000-0000000a2323', '00000000-0000-7000-8000-0000000a22a3', 1500)$q$,
  '23514', 'ck_b2b_pay_alloc_entry_amount');
-- R2-01 butir 2 (review DBA US-1910, KEPUTUSAN-1542): kunci (rekening, tanggal valuta, referensi) hanya unik di antara
-- status hidup; transfer yang sama dapat dicatat ulang setelah catatan lamanya Dibalik atau Ditolak.
SELECT pg_temp.uji_boleh('A20 pembalik mutasi tanpa alokasi hidup diminta', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2367', '00000000-0000-7000-8000-0000000a2321', 3, 'effective', 'reversal_pending', 'wrong_entry_data', false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) UPDATE app.bank_statement_entry_state s SET status = 'reversal_pending', version = 3 FROM e WHERE s.bank_statement_entry_id = e.bank_statement_entry_id AND s.version = 2$q$, 1);
SELECT pg_temp.uji_boleh('A20 orang kedua menyetujui pembalik mutasi (Dibalik)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2368', '00000000-0000-7000-8000-0000000a2321', 4, 'reversal_pending', 'reversed', NULL, false, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) UPDATE app.bank_statement_entry_state s SET status = 'reversed', version = 4 FROM e WHERE s.bank_statement_entry_id = e.bank_statement_entry_id AND s.version = 3$q$, 1);
SELECT pg_temp.uji_boleh('A20 kunci sama dicatat ulang setelah mutasi lama Dibalik (R2-01)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2369', '00000000-0000-7000-8000-0000000a2322', 1, NULL, 'pending_approval', NULL, false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) INSERT INTO app.bank_statement_entry_state (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) SELECT bank_statement_entry_id, 'pending_approval', 1, '0000012345', '2026-12-06', 'MLN-0612' FROM e$q$, 1);
SELECT pg_temp.uji_boleh('A20 orang kedua menolak mutasi ulang (Ditolak)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a236a', '00000000-0000-7000-8000-0000000a2322', 2, 'pending_approval', 'rejected', 'not_on_statement', false, '00000000-0000-7000-8000-0000000a2301', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) UPDATE app.bank_statement_entry_state s SET status = 'rejected', version = 2 FROM e WHERE s.bank_statement_entry_id = e.bank_statement_entry_id AND s.version = 1$q$, 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat berkas bukti transfer 14', 'rs_api',
  $q$INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, mime_type, size_bytes, sha256, validated_at) VALUES ('00000000-0000-7000-8000-0000000a2314', 'claim_evidence', 'bukti-14', 'bank_transfer_proof', '00000000-0000-7000-8000-0000000a2202', 'application/pdf', 1024, '\x00', now())$q$, 1);
SELECT pg_temp.uji_boleh('A20 mutasi ketiga (T) berkunci sama setelah Ditolak', 'rs_api',
  $q$INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, payer_name, payer_account_last4, transfer_note, proof_stored_file_id) VALUES ('00000000-0000-7000-8000-0000000a2324', '00000000-0000-7000-8000-0000000a2202', 'Bank Uji', '0000012345', '2026-12-06', 'MLN-0612', 100, 'PT PESANAN SINTETIS A', '0918', NULL, '00000000-0000-7000-8000-0000000a2314')$q$, 1);
SELECT pg_temp.uji_boleh('A20 kunci sama dicatat ulang setelah mutasi lama Ditolak (R2-01)', 'rs_api',
  $q$WITH e AS (INSERT INTO app.bank_statement_entry_status_event (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a236b', '00000000-0000-7000-8000-0000000a2324', 1, NULL, 'pending_approval', NULL, false, '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING bank_statement_entry_id) INSERT INTO app.bank_statement_entry_state (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) SELECT bank_statement_entry_id, 'pending_approval', 1, '0000012345', '2026-12-06', 'MLN-0612' FROM e$q$, 1);
-- ck_b2b_inv_state_cancel_allocations (KEPUTUSAN-1327): invoice beralokasi hidup tidak dapat dibatalkan.
SELECT pg_temp.uji_boleh('A20 alokasi hidup (T, event v1, proyeksi) ke invoice Terbit', 'rs_api',
  $q$WITH a AS (INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) VALUES ('00000000-0000-7000-8000-0000000a2335', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a2344', '00000000-0000-7000-8000-0000000a2323', '00000000-0000-7000-8000-0000000a22a3', '00000000-0000-7000-8000-0000000a2211', 500, false) RETURNING id), e AS (INSERT INTO app.b2b_payment_allocation_status_event (id, b2b_payment_allocation_id, version, to_status, actor_account_id, correlation_id) SELECT '00000000-0000-7000-8000-0000000a2378', id, 1, 'pending_approval', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1' FROM a RETURNING b2b_payment_allocation_id) INSERT INTO app.b2b_payment_allocation_state (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) SELECT b2b_payment_allocation_id, 'pending_approval', 1, '00000000-0000-7000-8000-0000000a2323', '00000000-0000-7000-8000-0000000a22a3', 500 FROM e$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG invoice beralokasi hidup dibatalkan', 'rs_api',
  $q$WITH e AS (INSERT INTO app.b2b_invoice_status_event (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a2354', '00000000-0000-7000-8000-0000000a22a3', 4, 'issued', 'cancelled', 'company_data_correction', 'rs_admin', '00000000-0000-7000-8000-0000000a2202', '00000000-0000-7000-8000-0000000a22c1') RETURNING b2b_invoice_id) UPDATE app.b2b_invoice_state s SET status = 'cancelled', version = 4 FROM e WHERE s.b2b_invoice_id = e.b2b_invoice_id AND s.version = 3$q$,
  '23514', 'ck_b2b_inv_state_cancel_allocations');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE mutasi (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.bank_statement_entry SET amount_idr = 1', '42501', 'permission denied for table bank_statement_entry');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE alokasi (Transaksi, ADR-004)', 'rs_api',
  'DELETE FROM app.b2b_payment_allocation', '42501', 'permission denied for table b2b_payment_allocation');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE riwayat status mutasi', 'rs_api',
  'DELETE FROM app.bank_statement_entry_status_event', '42501', 'permission denied for table bank_statement_entry_status_event');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE mutasi ditolak trigger', 'rs_migration',
  'UPDATE app.bank_statement_entry SET created_by = NULL', '42501', '^immutable_violation: UPDATE on app\.bank_statement_entry rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE alokasi ditolak trigger', 'rs_migration',
  'TRUNCATE app.b2b_payment_allocation_status_event CASCADE', '42501', '^immutable_violation: TRUNCATE on app\.b2b_payment_allocation(_status_event|_state)? rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca mutasi', 'rs_privacy_worker_login',
  'SELECT id FROM app.bank_statement_entry', '42501', 'permission denied for table bank_statement_entry');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.bank_statement_entry) OR EXISTS (SELECT 1 FROM app.b2b_payment_allocation)
     OR EXISTS (SELECT 1 FROM app.bank_statement_entry_state) OR EXISTS (SELECT 1 FROM app.b2b_payment_allocation_state)
     OR EXISTS (SELECT 1 FROM app.b2b_invoice) OR EXISTS (SELECT 1 FROM app.b2b_invoice_line)
     OR EXISTS (SELECT 1 FROM app.b2b_invoice_status_event) OR EXISTS (SELECT 1 FROM app.b2b_invoice_state)
     OR EXISTS (SELECT 1 FROM app.corporate_order) OR EXISTS (SELECT 1 FROM app.corporate_order_status_event)
     OR EXISTS (SELECT 1 FROM app.corporate_order_state) OR EXISTS (SELECT 1 FROM app.corporate_order_price_lock)
     OR EXISTS (SELECT 1 FROM app.tax_rate) OR EXISTS (SELECT 1 FROM app.margin_rule)
     OR EXISTS (SELECT 1 FROM app.corporate_order_tax_lock) OR EXISTS (SELECT 1 FROM app.partner_tax_profile)
     OR EXISTS (SELECT 1 FROM app.platform_tax_profile) OR EXISTS (SELECT 1 FROM app.corporate_fee_tax_treatment)
     OR EXISTS (SELECT 1 FROM app.partner_service_price) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.partner) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-047 Paket 2-5a: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-047 Paket 2-5a: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 5. CR-047 Paket 3 (migrasi 20261206700000): struktur corporate_order_price_lock (T), harga terkunci pesanan
-- korporat (AB-81, KEPUTUSAN-1145; DD A20). Perilaku diuji di blok transaksi di atas.
SELECT pg_temp.uji_nol('A20 harga terkunci: komentar kelas T modul korporat dengan alias',
  ARRAY(SELECT format('corporate_order_price_lock: %s', coalesce(obj_description('app.corporate_order_price_lock'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_order_price_lock'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:co_price_lock'));
SELECT pg_temp.uji_nol('A20 harga terkunci: kolom persis (STD-T + salinan harga, margin, kapasitas, pajak)',
  ARRAY(SELECT format('corporate_order_price_lock: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                  ',' ORDER BY attnum) AS x
                  FROM pg_attribute WHERE attrelid = 'app.corporate_order_price_lock'::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE s.x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,corporate_order_id:uuid:nn,quote_id:uuid:nn,'
           || 'priced_at:timestamp with time zone:nn,partner_service_offer_id:uuid:nn,partner_id:uuid:nn,service_name:text:nn,'
           || 'partner_name:text:nn,partner_service_price_id:uuid:nn,partner_unit_price_idr:bigint:nn,margin_rule_id:uuid:n,'
           || 'margin_type:text:nn,margin_percent_bp:integer:n,margin_fixed_idr:bigint:n,unit_margin_idr:bigint:nn,'
           || 'unit_price_idr:bigint:nn,min_participants:integer:nn,max_participants:integer:nn,billed_participants:integer:nn,'
           || 'subtotal_idr:bigint:nn,tax_treatment:text:nn,tax_rate_id:uuid:nn,tax_rate_bp:integer:nn,tax_base_idr:bigint:nn,'
           || 'tax_idr:bigint:nn,partner_tax_idr:bigint:nn,platform_tax_idr:bigint:nn,total_idr:bigint:nn,default_margin_id:uuid:n'));
SELECT pg_temp.uji_nol('A20 harga terkunci: hak persis rs_app SELECT, INSERT; tanpa hak kolom, pekerja privasi, relay, PUBLIC',
  ARRAY(SELECT format('tabel: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_order_price_lock'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid = 'app.corporate_order_price_lock'::regclass AND attnum > 0 AND attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A20 harga terkunci: index persis (pk, satu per pesanan, quote_id unik) dan UQ sasaran FK komposit di master',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_order_price_lock', ARRAY[
    'CREATE UNIQUE INDEX pk_corporate_order_price_lock ON app.corporate_order_price_lock USING btree (id)',
    'CREATE UNIQUE INDEX uq_co_price_lock_corporate_order_id ON app.corporate_order_price_lock USING btree (corporate_order_id)',
    'CREATE UNIQUE INDEX uq_co_price_lock_quote_id ON app.corporate_order_price_lock USING btree (quote_id)'])
        UNION ALL
        SELECT format('%s.%s: %s', v.t, v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'))
          FROM (VALUES ('partner_service_price', 'uq_partner_service_price_id_partner_service_offer_id', 'UNIQUE (id, partner_service_offer_id)'),
                       ('margin_rule', 'uq_margin_rule_id_partner_id', 'UNIQUE (id, partner_id)')) v(t, n, def)
          LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)
         WHERE pg_get_constraintdef(k.oid) IS DISTINCT FROM v.def));
SELECT pg_temp.uji_nol('A20 harga terkunci: FK persis tanpa CASCADE (pesanan + pilihan layanan, rekanan, harga, margin, tarif komposit)',
  ARRAY(SELECT x FROM (VALUES
      ('fk_co_price_lock_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('fk_co_price_lock_corporate_order_id_partner_service_offer_id',
       'FOREIGN KEY (corporate_order_id, partner_service_offer_id) REFERENCES app.corporate_order(id, partner_service_offer_id)'),
      ('fk_co_price_lock_partner_service_offer_id_partner_id',
       'FOREIGN KEY (partner_service_offer_id, partner_id) REFERENCES app.partner_service_offer(id, partner_id)'),
      ('fk_co_price_lock_partner_service_price_offer',
       'FOREIGN KEY (partner_service_price_id, partner_service_offer_id) REFERENCES app.partner_service_price(id, partner_service_offer_id)'),
      ('fk_co_price_lock_margin_rule_id_partner_id', 'FOREIGN KEY (margin_rule_id, partner_id) REFERENCES app.margin_rule(id, partner_id)'),
      ('fk_co_price_lock_tax_rate_id', 'FOREIGN KEY (tax_rate_id) REFERENCES app.tax_rate(id)'),
      ('fk_co_price_lock_default_margin_id_percent_bp',
       'FOREIGN KEY (default_margin_id, margin_percent_bp) REFERENCES app.default_margin(id, percent_bp)')
      ) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.corporate_order_price_lock'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK: %s', count(*)) FROM pg_constraint
         WHERE conrelid = 'app.corporate_order_price_lock'::regclass AND contype = 'f'
        HAVING count(*) <> 7));
SELECT pg_temp.uji_nol('A20 harga terkunci: CHECK lengkap (nama, margin, harga, kapasitas, subtotal, pajak, total)',
  ARRAY(SELECT format('CHECK %s: %s', v.n, CASE WHEN k.oid IS NULL THEN '<tidak ada>' ELSE 'ada' END)
          FROM (VALUES ('ck_co_price_lock_service_name'), ('ck_co_price_lock_partner_name'), ('ck_co_price_lock_margin_type_value'),
                       ('ck_co_price_lock_partner_unit_price'), ('ck_co_price_lock_unit_margin'), ('ck_co_price_lock_unit_price'),
                       ('ck_co_price_lock_participants'), ('ck_co_price_lock_subtotal'), ('ck_co_price_lock_tax_treatment'),
                       ('ck_co_price_lock_tax_rate_bp'), ('ck_co_price_lock_tax_base'),
                       ('ck_co_price_lock_tax_split'), ('ck_co_price_lock_total'),
                       ('ck_co_price_lock_margin_source')) v(n)
          LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.corporate_order_price_lock'::regclass AND k.contype = 'c'
         WHERE k.oid IS NULL
        UNION ALL
        SELECT format('jumlah CHECK: %s', count(*)) FROM pg_constraint
         WHERE conrelid = 'app.corporate_order_price_lock'::regclass AND contype = 'c'
        HAVING count(*) <> 14
        UNION ALL
        -- CR-057: dasar PPN dibatasi subtotal; ck_co_price_lock_tax dan ck_co_price_lock_partner_tax (model lama) diganti
        -- kunci pajak per pihak (corporate_order_tax_lock).
        SELECT format('ck_co_price_lock_tax_base: %s', coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'))
          FROM (SELECT 1) d LEFT JOIN pg_constraint k
            ON k.conname = 'ck_co_price_lock_tax_base' AND k.conrelid = 'app.corporate_order_price_lock'::regclass
         WHERE pg_get_constraintdef(k.oid) IS DISTINCT FROM 'CHECK (((tax_base_idr >= 0) AND (tax_base_idr <= subtotal_idr)))'
            OR NOT k.convalidated));
SELECT pg_temp.uji_nol('A20 harga terkunci: trigger penolak UPDATE/DELETE dan TRUNCATE (Transaksi)',
  ARRAY(SELECT format('trigger: %s', coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '<kosong>'))
          FROM pg_trigger WHERE tgrelid = 'app.corporate_order_price_lock'::regclass AND NOT tgisinternal
        HAVING string_agg(tgname::text, ',' ORDER BY tgname) IS DISTINCT FROM 'tg_co_price_lock_reject_truncate,tg_co_price_lock_reject_ud,tg_co_price_lock_requires_tax_lock'));
SELECT pg_temp.uji_nol('A20 harga terkunci: kunci pajak wajib = constraint trigger AFTER INSERT DEFERRABLE INITIALLY DEFERRED (CR-057)',
  ARRAY(SELECT format('%s: deferrable=%s deferred=%s fn=%s', g.tgname, g.tgdeferrable, g.tginitdeferred, g.tgfoid::regproc)
          FROM pg_trigger g
         WHERE g.tgrelid = 'app.corporate_order_price_lock'::regclass AND g.tgname = 'tg_co_price_lock_requires_tax_lock'
           AND NOT (g.tgdeferrable AND g.tginitdeferred AND g.tgconstraint <> 0 AND g.tgtype = 5
                    AND g.tgfoid = 'app.fn_co_price_lock_requires_tax_lock'::regproc)
        UNION ALL
        SELECT 'tg_co_price_lock_requires_tax_lock: <tidak ada>'
         WHERE NOT EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid = 'app.corporate_order_price_lock'::regclass
                             AND tgname = 'tg_co_price_lock_requires_tax_lock')));

-- 6. CR-047 Paket 5a (migrasi 20261206810000): struktur invoice B2B (DD A20, ADR-029 butir 1). Perilaku diuji di blok
-- transaksi bagian 4-5 di atas.
SELECT pg_temp.uji_nol('A20 invoice: komentar kelas T/T/R/P modul korporat dengan alias',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('b2b_invoice', 'class:T module:korporat'),
                       ('b2b_invoice_line', 'class:T module:korporat alias:b2b_inv_line'),
                       ('b2b_invoice_status_event', 'class:R module:korporat alias:b2b_inv_status_event'),
                       ('b2b_invoice_state', 'class:P module:korporat alias:b2b_inv_state')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A20 invoice: kolom persis (STD-T, STD-R tanpa catatan, STD-P + kolom invoice)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('b2b_invoice',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,invoice_number:text:nn,corporate_client_id:uuid:nn,'
             || 'corporate_order_id:uuid:nn,replaces_invoice_id:uuid:n,issued_at:timestamp with time zone:nn,issue_date:date:nn,'
             || 'payment_term_days:integer:nn,due_date:date:nn,company_legal_name:text:nn,company_npwp:text:nn,'
             || 'company_office_address:text:nn,bank_name:text:n,bank_account_holder:text:n,bank_account_number:text:n,'
             || 'subtotal_idr:bigint:nn,tax_treatment:text:nn,tax_rate_bp:integer:nn,tax_idr:bigint:nn,total_idr:bigint:nn'),
            ('b2b_invoice_line',
             'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,b2b_invoice_id:uuid:nn,line_no:integer:nn,'
             || 'description:text:nn,quantity:integer:nn,unit_price_idr:bigint:nn,amount_idr:bigint:nn'),
            ('b2b_invoice_status_event',
             'id:uuid:nn,b2b_invoice_id:uuid:nn,version:integer:nn,from_status:text:n,to_status:text:nn,reason_code:text:n,'
             || 'actor_type:text:nn,actor_account_id:uuid:n,correlation_id:uuid:nn,created_at:timestamp with time zone:nn'),
            ('b2b_invoice_state',
             'b2b_invoice_id:uuid:nn,status:text:nn,version:integer:nn,corporate_client_id:uuid:nn,updated_at:timestamp with time zone:nn')
            ) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                              ',' ORDER BY attnum) AS x
              FROM pg_attribute WHERE attrelid = to_regclass('app.' || v.t) AND attnum > 0 AND NOT attisdropped) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A20 invoice: hak persis (T/R rs_app S, I; P rs_app S, I, U); tanpa hak kolom, pekerja privasi, relay, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES
            ('b2b_invoice', 'rs_app:INSERT,rs_app:SELECT'),
            ('b2b_invoice_line', 'rs_app:INSERT,rs_app:SELECT'),
            ('b2b_invoice_status_event', 'rs_app:INSERT,rs_app:SELECT'),
            ('b2b_invoice_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap
        UNION ALL
        SELECT format('hak per kolom %s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.b2b_invoice'::regclass, 'app.b2b_invoice_line'::regclass,
                            'app.b2b_invoice_status_event'::regclass, 'app.b2b_invoice_state'::regclass)
           AND attnum > 0 AND attacl IS NOT NULL));
SELECT pg_temp.uji_nol('A20 invoice: index persis (nomor unik, satu asli per pesanan, satu pengganti per invoice, sasaran FK komposit)',
  ARRAY(SELECT pg_temp.uji_indeks('app.b2b_invoice', ARRAY[
    'CREATE INDEX ix_b2b_invoice_corporate_client_id_issued_at_id ON app.b2b_invoice USING btree (corporate_client_id, issued_at DESC, id DESC)',
    'CREATE INDEX ix_b2b_invoice_corporate_order_id_corporate_client_id ON app.b2b_invoice USING btree (corporate_order_id, corporate_client_id)',
    'CREATE UNIQUE INDEX pk_b2b_invoice ON app.b2b_invoice USING btree (id)',
    'CREATE UNIQUE INDEX uq_b2b_invoice_id_corporate_client_id ON app.b2b_invoice USING btree (id, corporate_client_id)',
    'CREATE UNIQUE INDEX uq_b2b_invoice_id_corporate_order_id_corporate_client_id ON app.b2b_invoice USING btree (id, corporate_order_id, corporate_client_id)',
    'CREATE UNIQUE INDEX uq_b2b_invoice_invoice_number ON app.b2b_invoice USING btree (invoice_number)',
    'CREATE UNIQUE INDEX uq_b2b_invoice_replaces_invoice_id ON app.b2b_invoice USING btree (replaces_invoice_id)',
    'CREATE UNIQUE INDEX uqp_b2b_invoice_corporate_order_id_original ON app.b2b_invoice USING btree (corporate_order_id) WHERE (replaces_invoice_id IS NULL)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.b2b_invoice_line', ARRAY[
    'CREATE UNIQUE INDEX pk_b2b_invoice_line ON app.b2b_invoice_line USING btree (id)',
    'CREATE UNIQUE INDEX uq_b2b_inv_line_b2b_invoice_id_line_no ON app.b2b_invoice_line USING btree (b2b_invoice_id, line_no)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.b2b_invoice_status_event', ARRAY[
    'CREATE UNIQUE INDEX pk_b2b_invoice_status_event ON app.b2b_invoice_status_event USING btree (id)',
    'CREATE UNIQUE INDEX uq_b2b_inv_status_event_b2b_invoice_id_version ON app.b2b_invoice_status_event USING btree (b2b_invoice_id, version)',
    'CREATE UNIQUE INDEX uq_b2b_inv_status_event_b2b_invoice_id_version_to_status ON app.b2b_invoice_status_event USING btree (b2b_invoice_id, version, to_status)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.b2b_invoice_state', ARRAY[
    'CREATE UNIQUE INDEX pk_b2b_invoice_state ON app.b2b_invoice_state USING btree (b2b_invoice_id)'])));
SELECT pg_temp.uji_nol('A20 invoice: FK persis tanpa CASCADE (pesanan + tenant, harga terkunci, pengganti komposit, proyeksi)',
  ARRAY(SELECT x FROM (VALUES
      ('b2b_invoice', 'fk_b2b_invoice_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('b2b_invoice', 'fk_b2b_invoice_corporate_order_id_corporate_client_id',
       'FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order(id, corporate_client_id)'),
      ('b2b_invoice', 'fk_b2b_invoice_corporate_order_id_price_lock',
       'FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order_price_lock(corporate_order_id)'),
      ('b2b_invoice', 'fk_b2b_invoice_replaces_invoice_id',
       'FOREIGN KEY (replaces_invoice_id, corporate_order_id, corporate_client_id) REFERENCES app.b2b_invoice(id, corporate_order_id, corporate_client_id)'),
      ('b2b_invoice_line', 'fk_b2b_inv_line_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)'),
      ('b2b_invoice_line', 'fk_b2b_inv_line_b2b_invoice_id', 'FOREIGN KEY (b2b_invoice_id) REFERENCES app.b2b_invoice(id)'),
      ('b2b_invoice_status_event', 'fk_b2b_inv_status_event_b2b_invoice_id', 'FOREIGN KEY (b2b_invoice_id) REFERENCES app.b2b_invoice(id)'),
      ('b2b_invoice_status_event', 'fk_b2b_inv_status_event_actor_account_id', 'FOREIGN KEY (actor_account_id) REFERENCES app.account(id)'),
      ('b2b_invoice_state', 'fk_b2b_inv_state_b2b_invoice_id_corporate_client_id',
       'FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice(id, corporate_client_id)'),
      ('b2b_invoice_state', 'fk_b2b_inv_state_b2b_invoice_id_version_status',
       'FOREIGN KEY (b2b_invoice_id, version, status) REFERENCES app.b2b_invoice_status_event(b2b_invoice_id, version, to_status)')
      ) v(t, n, def),
        LATERAL (SELECT format('%s.%s: %s', v.t, v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s.%s: %s', v.t, v.n, v.def)
        UNION ALL
        SELECT format('jumlah FK %s: %s', conrelid::regclass, count(*)) FROM pg_constraint
         WHERE conrelid IN ('app.b2b_invoice'::regclass, 'app.b2b_invoice_line'::regclass,
                            'app.b2b_invoice_status_event'::regclass, 'app.b2b_invoice_state'::regclass) AND contype = 'f'
         GROUP BY conrelid
        HAVING count(*) <> CASE WHEN conrelid = 'app.b2b_invoice'::regclass THEN 4 ELSE 2 END));
SELECT pg_temp.uji_nol('A20 invoice: trigger persis (penolak T/R, sumber nominal, rantai versi, proyeksi maju saja)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('b2b_invoice', 'tg_b2b_invoice_from_price_lock,tg_b2b_invoice_reject_truncate,tg_b2b_invoice_reject_ud,tg_b2b_invoice_requires_issuer'),
            ('b2b_invoice_line', 'tg_b2b_inv_line_reject_truncate,tg_b2b_inv_line_reject_ud'),
            ('b2b_invoice_status_event', 'tg_b2b_inv_status_event_reject_truncate,tg_b2b_inv_status_event_reject_ud,tg_b2b_inv_status_event_version_chain'),
            ('b2b_invoice_state', 'tg_b2b_inv_state_forward_only,tg_b2b_inv_state_payment_guard')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
             WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));

-- 7. CR-051 P1 (migrasi 20261207100000, US-1918; KEPUTUSAN-1419, -1420, -1426, -1428, -1429, -1450): corporate_participant
-- (M), daftar peserta per perusahaan. Struktur, lalu perilaku dengan role sungguhan di satu transaksi yang di-ROLLBACK.
SELECT pg_temp.uji_nol('A20 peserta: komentar kelas M modul korporat dengan alias, kolom Anonimkan persis',
  ARRAY(SELECT x FROM (
          SELECT format('komentar: %s', coalesce(obj_description('app.corporate_participant'::regclass, 'pg_class'), '<tidak ada>')) AS x
           WHERE obj_description('app.corporate_participant'::regclass, 'pg_class')
                 IS DISTINCT FROM 'class:M module:korporat alias:corp_participant'
          UNION ALL
          SELECT format('anonymize: %s', coalesce(string_agg(attname, ',' ORDER BY attnum), '<kosong>'))
            FROM pg_attribute
           WHERE attrelid = 'app.corporate_participant'::regclass AND attnum > 0 AND NOT attisdropped
                 AND col_description(attrelid, attnum) = 'anonymize'
          HAVING coalesce(string_agg(attname, ',' ORDER BY attnum), '')
                 <> 'full_name,email,phone,birth_date,employee_number,nik_bidx,nik_last4') q));
SELECT pg_temp.uji_nol('A20 peserta: kolom persis (STD-M + kolom A20 + employee_number + version)',
  ARRAY(SELECT coalesce(s.x, '<kosong>') FROM (
          SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                            ',' ORDER BY attnum) AS x
            FROM pg_attribute WHERE attrelid = 'app.corporate_participant'::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE s.x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,updated_at:timestamp with time zone:nn,'
           || 'updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,delete_reason:text:n,'
           || 'corporate_client_id:uuid:nn,full_name:text:nn,email:text:n,phone:text:n,birth_date:date:nn,'
           || 'employee_number:text:n,nik_enc:bytea:n,nik_data_key_id:uuid:n,nik_bidx:bytea:n,nik_bidx_key_version:smallint:n,'
           || 'nik_last4:character(4):n,version:integer:nn,anonymized_at:timestamp with time zone:n'));
SELECT pg_temp.uji_nol('A20 peserta: hak tabel persis (rs_app S,I,U; pekerja privasi S) dan hak kolom pekerja privasi hanya kolom Anonimkan + jejak',
  ARRAY(SELECT x FROM (
          SELECT format('tabel: %s', coalesce(string_agg(CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END
                                                         || ':' || a.privilege_type, ',' ORDER BY 1), '<kosong>')) AS x
            FROM pg_class c, aclexplode(c.relacl) a
           WHERE c.oid = 'app.corporate_participant'::regclass AND a.grantee <> c.relowner
          HAVING coalesce(string_agg(CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END
                                     || ':' || a.privilege_type, ',' ORDER BY 1), '')
                 <> 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
          UNION ALL
          SELECT format('kolom: %s', coalesce(string_agg(att.attname || ':' || pg_get_userbyid(a.grantee) || ':' || a.privilege_type,
                                                         ',' ORDER BY att.attnum), '<kosong>'))
            FROM pg_attribute att, aclexplode(att.attacl) a
           WHERE att.attrelid = 'app.corporate_participant'::regclass AND att.attnum > 0
          HAVING coalesce(string_agg(att.attname || ':' || pg_get_userbyid(a.grantee) || ':' || a.privilege_type,
                                     ',' ORDER BY att.attnum), '')
                 <> 'updated_at:rs_privacy_worker:UPDATE,updated_by:rs_privacy_worker:UPDATE,full_name:rs_privacy_worker:UPDATE,'
                    || 'email:rs_privacy_worker:UPDATE,phone:rs_privacy_worker:UPDATE,birth_date:rs_privacy_worker:UPDATE,'
                    || 'employee_number:rs_privacy_worker:UPDATE,nik_bidx:rs_privacy_worker:UPDATE,'
                    || 'nik_last4:rs_privacy_worker:UPDATE,anonymized_at:rs_privacy_worker:UPDATE') q));
SELECT pg_temp.uji_nol('A20 peserta: index persis (pk, uq sasaran FK komposit, daftar urut nama, FK, unik parsial per perusahaan)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_participant', ARRAY[
    'CREATE INDEX ix_corporate_participant_corporate_client_id ON app.corporate_participant USING btree (corporate_client_id)',
    'CREATE INDEX ix_corporate_participant_corporate_client_id_full_name ON app.corporate_participant USING btree (corporate_client_id, lower(full_name), id) WHERE (deleted_at IS NULL)',
    'CREATE UNIQUE INDEX pk_corporate_participant ON app.corporate_participant USING btree (id)',
    'CREATE UNIQUE INDEX uq_corporate_participant_id_corporate_client_id ON app.corporate_participant USING btree (id, corporate_client_id)',
    'CREATE UNIQUE INDEX uqp_corp_participant_corporate_client_id_employee_number ON app.corporate_participant USING btree (corporate_client_id, lower(employee_number)) WHERE ((deleted_at IS NULL) AND (employee_number IS NOT NULL))',
    'CREATE UNIQUE INDEX uqp_corporate_participant_corporate_client_id_email ON app.corporate_participant USING btree (corporate_client_id, email) WHERE ((deleted_at IS NULL) AND (email IS NOT NULL))',
    'CREATE UNIQUE INDEX uqp_corporate_participant_corporate_client_id_nik_bidx ON app.corporate_participant USING btree (corporate_client_id, nik_bidx) WHERE ((deleted_at IS NULL) AND (nik_bidx IS NOT NULL))',
    'CREATE UNIQUE INDEX uqp_corporate_participant_corporate_client_id_phone ON app.corporate_participant USING btree (corporate_client_id, phone) WHERE ((deleted_at IS NULL) AND (phone IS NOT NULL))'])));
SELECT pg_temp.uji_nol('A20 peserta: 5 FK tanpa CASCADE, trigger identitas persis',
  ARRAY(SELECT x FROM (
          SELECT format('FK: %s', count(*)) AS x FROM pg_constraint
           WHERE conrelid = 'app.corporate_participant'::regclass AND contype = 'f'
          HAVING count(*) <> 5 OR bool_or(confdeltype <> 'a' OR confupdtype <> 'a')
          UNION ALL
          SELECT format('trigger: %s', coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '<kosong>'))
            FROM pg_trigger WHERE tgrelid = 'app.corporate_participant'::regclass AND NOT tgisinternal
          HAVING coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '') <> 'tg_corporate_participant_identity_immutable') q));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2701', 'corporate_admin', 'korporat', 'sub-a20-part', 'a20-part@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a2702', 'PT Peserta Sintetis A', '9900000000701', '9900000000000701', 'Jl. Uji A', '0210000701', 'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a2703', 'PT Peserta Sintetis B', '9900000000702', '9900000000000702', 'Jl. Uji B', '0210000702', 'active', 'self_registered');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api menambah peserta (versi 1 bawaan)', 'rs_api',
  'INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, phone, birth_date, employee_number) VALUES (''00000000-0000-7000-8000-0000000a2711'', ''00000000-0000-7000-8000-0000000a2701'', ''00000000-0000-7000-8000-0000000a2701'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Satu'', ''satu@contoh.invalid'', ''+6281200000701'', DATE ''1990-01-01'', ''KRY-1'')', 1);
SELECT pg_temp.uji_nol('A20 peserta: versi bawaan 1',
  ARRAY(SELECT format('versi %s', version) FROM app.corporate_participant WHERE id = '00000000-0000-7000-8000-0000000a2711' AND version <> 1));
SELECT pg_temp.uji_boleh('A20 perusahaan lain boleh memakai email, nomor HP, dan nomor induk yang sama (KEPUTUSAN-1420)', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, phone, birth_date, employee_number) VALUES (''00000000-0000-7000-8000-0000000a2712'', ''00000000-0000-7000-8000-0000000a2703'', ''Peserta Satu'', ''satu@contoh.invalid'', ''+6281200000701'', DATE ''1990-01-01'', ''KRY-1'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG email sama di perusahaan yang sama', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Dua'', ''satu@contoh.invalid'', DATE ''1990-01-01'')',
  '23505', 'uqp_corporate_participant_corporate_client_id_email');
SELECT pg_temp.uji_tolak('A20 NEG nomor HP sama di perusahaan yang sama', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, phone, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Dua'', ''+6281200000701'', DATE ''1990-01-01'')',
  '23505', 'uqp_corporate_participant_corporate_client_id_phone');
SELECT pg_temp.uji_tolak('A20 NEG nomor induk sama tanpa beda huruf di perusahaan yang sama', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date, employee_number) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Dua'', ''dua@contoh.invalid'', DATE ''1990-01-01'', ''kry-1'')',
  '23505', 'uqp_corp_participant_corporate_client_id_employee_number');
SELECT pg_temp.uji_tolak('A20 NEG tanpa email dan nomor HP', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Dua'', DATE ''1990-01-01'')',
  '23514', 'ck_corporate_participant_contact');
SELECT pg_temp.uji_tolak('A20 NEG email bukan huruf kecil', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Dua'', ''Dua@contoh.invalid'', DATE ''1990-01-01'')',
  '23514', 'ck_corporate_participant_email');
SELECT pg_temp.uji_tolak('A20 NEG nomor HP bukan bentuk +62', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, phone, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Dua'', ''081200000799'', DATE ''1990-01-01'')',
  '23514', 'ck_corporate_participant_phone');
SELECT pg_temp.uji_tolak('A20 NEG nama berspasi tepi', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', '' Dua'', ''dua@contoh.invalid'', DATE ''1990-01-01'')',
  '23514', 'ck_corporate_participant_full_name');
SELECT pg_temp.uji_tolak('A20 NEG nomor induk berspasi (KEPUTUSAN-1429)', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date, employee_number) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Dua'', ''dua@contoh.invalid'', DATE ''1990-01-01'', ''KRY 2'')',
  '23514', 'ck_corporate_participant_employee_number');
SELECT pg_temp.uji_tolak('A20 NEG NIK nonaktif sampai PT-66 (KEPUTUSAN-1428)', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date, nik_last4) VALUES (''00000000-0000-7000-8000-0000000a2713'', ''00000000-0000-7000-8000-0000000a2702'', ''Dua'', ''dua@contoh.invalid'', DATE ''1990-01-01'', ''0001'')',
  '23514', 'ck_corporate_participant_nik_disabled');
SELECT pg_temp.uji_tolak('A20 NEG versi 0', 'rs_api',
  'UPDATE app.corporate_participant SET version = 0 WHERE id = ''00000000-0000-7000-8000-0000000a2711''',
  '23514', 'ck_corporate_participant_version');
SELECT pg_temp.uji_tolak('A20 NEG peserta dipindah ke perusahaan lain (trigger identitas)', 'rs_api',
  'UPDATE app.corporate_participant SET corporate_client_id = ''00000000-0000-7000-8000-0000000a2703'' WHERE id = ''00000000-0000-7000-8000-0000000a2711''',
  '42501', '^immutable_violation: corporate_participant id=.* identity column not updatable$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik mengubah created_by (trigger untuk semua role)', 'rs_migration',
  'UPDATE app.corporate_participant SET created_by = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2711''',
  '42501', '^immutable_violation: corporate_participant');
SELECT pg_temp.uji_tolak('A20 NEG hapus lunak tanpa alasan', 'rs_api',
  'UPDATE app.corporate_participant SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2711''',
  '23514', 'ck_corporate_participant_soft_delete');
SELECT pg_temp.uji_boleh('A20 rs_api menghapus lunak peserta dengan alasan', 'rs_api',
  'UPDATE app.corporate_participant SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a2701'', delete_reason = ''Resign'', version = version + 1 WHERE id = ''00000000-0000-7000-8000-0000000a2711''', 1);
SELECT pg_temp.uji_boleh('A20 data peserta terhapus dapat dipakai peserta baru (unik parsial)', 'rs_api',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, phone, birth_date, employee_number) VALUES (''00000000-0000-7000-8000-0000000a2714'', ''00000000-0000-7000-8000-0000000a2702'', ''Peserta Satu'', ''satu@contoh.invalid'', ''+6281200000701'', DATE ''1990-01-01'', ''KRY-1'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG hapus lunak dibalik (tanpa pemulihan, KEPUTUSAN-1426)', 'rs_api',
  'UPDATE app.corporate_participant SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2711''',
  '42501', '^immutable_violation: corporate_participant id=.* soft delete cannot be reversed$');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE peserta (ADR-003)', 'rs_api',
  'DELETE FROM app.corporate_participant', '42501', 'permission denied for table corporate_participant');
SELECT pg_temp.uji_boleh('A20 pekerja privasi menganonimkan kolom Anonimkan', 'rs_privacy_worker_login',
  'UPDATE app.corporate_participant SET full_name = ''Anonim'', email = NULL, phone = NULL, employee_number = NULL, anonymized_at = now(), updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2711''', 1);
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi mengubah kolom di luar Anonimkan', 'rs_privacy_worker_login',
  'UPDATE app.corporate_participant SET corporate_client_id = corporate_client_id', '42501', 'permission denied for table corporate_participant');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi INSERT', 'rs_privacy_worker_login',
  'INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2715'', ''00000000-0000-7000-8000-0000000a2702'', ''X'', ''x@contoh.invalid'', DATE ''1990-01-01'')',
  '42501', 'permission denied for table corporate_participant');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca peserta', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_participant', '42501', 'permission denied for table corporate_participant');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_participant) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-051: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-051: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 8. CR-051 P3 (migrasi 20261207300000, US-1919; KEPUTUSAN-1412, -1419, -1424, -1426, -1500): corporate_participant_group
-- (M) dan corporate_participant_group_member (M), keanggotaan dengan FK komposit tenant (CR-051 §6.1). Struktur, lalu
-- perilaku dengan role sungguhan di satu transaksi yang di-ROLLBACK.
SELECT pg_temp.uji_nol('A20 grup: komentar kelas M modul korporat, tanpa kolom Anonimkan',
  ARRAY(SELECT x FROM (
          SELECT format('komentar %s: %s', v.t, coalesce(obj_description(to_regclass('app.' || v.t), 'pg_class'), '<tidak ada>')) AS x
            FROM (VALUES ('corporate_participant_group', 'class:M module:korporat'),
                         ('corporate_participant_group_member', 'class:M module:korporat alias:corp_pgroup_member')) v(t, harap)
           WHERE obj_description(to_regclass('app.' || v.t), 'pg_class') IS DISTINCT FROM v.harap
          UNION ALL
          SELECT format('anonymize: %s.%s', attrelid::regclass, attname) FROM pg_attribute
           WHERE attrelid IN ('app.corporate_participant_group'::regclass, 'app.corporate_participant_group_member'::regclass) AND attnum > 0 AND NOT attisdropped
                 AND col_description(attrelid, attnum) = 'anonymize') q));
SELECT pg_temp.uji_nol('A20 grup: kolom persis (STD-M + tenant + nama + versi; keanggotaan STD-M + tenant + grup + peserta)',
  ARRAY(SELECT v.t || ': ' || coalesce(s.x, '<kosong>') FROM (VALUES
          ('corporate_participant_group', 'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,'
           || 'updated_at:timestamp with time zone:nn,updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,'
           || 'delete_reason:text:n,corporate_client_id:uuid:nn,name:text:nn,version:integer:nn'),
          ('corporate_participant_group_member', 'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,'
           || 'updated_at:timestamp with time zone:nn,updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,'
           || 'delete_reason:text:n,corporate_client_id:uuid:nn,corporate_participant_group_id:uuid:nn,'
           || 'corporate_participant_id:uuid:nn')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                              ',' ORDER BY attnum) AS x
              FROM pg_attribute WHERE attrelid = to_regclass('app.' || v.t) AND attnum > 0 AND NOT attisdropped) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A20 grup: hak tabel persis (rs_app S,I,U; pekerja privasi S), tanpa hak kolom',
  ARRAY(SELECT x FROM (
          SELECT format('tabel %s: %s', v.t, coalesce(s.x, '<kosong>')) AS x
            FROM (VALUES ('corporate_participant_group'), ('corporate_participant_group_member')) v(t)
            LEFT JOIN LATERAL (
              SELECT string_agg(CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END
                                || ':' || a.privilege_type, ',' ORDER BY 1) AS x
                FROM pg_class c, aclexplode(c.relacl) a
               WHERE c.oid = to_regclass('app.' || v.t) AND a.grantee <> c.relowner) s ON true
           WHERE s.x IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
          UNION ALL
          SELECT format('kolom: %s.%s', att.attrelid::regclass, att.attname)
            FROM pg_attribute att
           WHERE att.attrelid IN ('app.corporate_participant_group'::regclass, 'app.corporate_participant_group_member'::regclass) AND att.attnum > 0 AND att.attacl IS NOT NULL) q));
SELECT pg_temp.uji_nol('A20 grup: index persis (pk, uq sasaran FK komposit, nama unik parsial tanpa beda huruf, FK tenant)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_participant_group', ARRAY[
    'CREATE INDEX ix_corporate_participant_group_corporate_client_id ON app.corporate_participant_group USING btree (corporate_client_id)',
    'CREATE UNIQUE INDEX pk_corporate_participant_group ON app.corporate_participant_group USING btree (id)',
    'CREATE UNIQUE INDEX uq_corporate_participant_group_id_corporate_client_id ON app.corporate_participant_group USING btree (id, corporate_client_id)',
    'CREATE UNIQUE INDEX uqp_corporate_participant_group_corporate_client_id_name ON app.corporate_participant_group USING btree (corporate_client_id, lower(name)) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A20 keanggotaan grup: index persis (pk, satu keanggotaan aktif per pasangan, grup per peserta)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_participant_group_member', ARRAY[
    'CREATE INDEX ix_corp_pgroup_member_corporate_participant_id ON app.corporate_participant_group_member USING btree (corporate_participant_id) WHERE (deleted_at IS NULL)',
    'CREATE UNIQUE INDEX pk_corporate_participant_group_member ON app.corporate_participant_group_member USING btree (id)',
    'CREATE UNIQUE INDEX uqp_corp_pgroup_member_group_id_participant_id ON app.corporate_participant_group_member USING btree (corporate_participant_group_id, corporate_participant_id) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A20 grup: FK persis tanpa CASCADE (keanggotaan: komposit grup/peserta + perusahaan), trigger identitas persis',
  ARRAY(SELECT x FROM (
          SELECT format('FK %s: %s', v.t, coalesce(s.x, '<kosong>')) AS x FROM (VALUES
                   ('corporate_participant_group',
                    'fk_corporate_participant_group_corporate_client_id:corporate_client(corporate_client_id),'
                    || 'fk_corporate_participant_group_created_by:account(created_by),'
                    || 'fk_corporate_participant_group_deleted_by:account(deleted_by),'
                    || 'fk_corporate_participant_group_updated_by:account(updated_by)'),
                   ('corporate_participant_group_member',
                    'fk_corp_pgroup_member_group_id_client_id:corporate_participant_group(corporate_participant_group_id,corporate_client_id),'
                    || 'fk_corp_pgroup_member_participant_id_client_id:corporate_participant(corporate_participant_id,corporate_client_id),'
                    || 'fk_corporate_participant_group_member_created_by:account(created_by),'
                    || 'fk_corporate_participant_group_member_deleted_by:account(deleted_by),'
                    || 'fk_corporate_participant_group_member_updated_by:account(updated_by)')) v(t, harap)
            LEFT JOIN LATERAL (
              SELECT string_agg(c.conname || ':' || (SELECT relname FROM pg_class WHERE oid = c.confrelid) || '('
                                || (SELECT string_agg(attname, ',' ORDER BY k.n) FROM unnest(c.conkey) WITH ORDINALITY k(a, n)
                                      JOIN pg_attribute ON attrelid = c.conrelid AND attnum = k.a) || ')'
                                || CASE WHEN c.confdeltype <> 'a' OR c.confupdtype <> 'a' THEN ':CASCADE?' ELSE '' END,
                                ',' ORDER BY c.conname) AS x
                FROM pg_constraint c WHERE c.conrelid = to_regclass('app.' || v.t) AND c.contype = 'f') s ON true
           WHERE s.x IS DISTINCT FROM v.harap
          UNION ALL
          SELECT format('trigger %s: %s', v.t, coalesce(s.x, '<kosong>')) FROM (VALUES
                   ('corporate_participant_group', 'tg_corporate_participant_group_identity_immutable'),
                   ('corporate_participant_group_member', 'tg_corporate_participant_group_member_identity_immutable')) v(t, harap)
            LEFT JOIN LATERAL (
              SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
               WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
           WHERE s.x IS DISTINCT FROM v.harap) q));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2b01', 'corporate_admin', 'korporat', 'sub-a20-group', 'a20-group@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a2b02', 'PT Grup Sintetis A', '9900000000801', '9900000000000801', 'Jl. Uji A', '0210000801', 'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a2b03', 'PT Grup Sintetis B', '9900000000802', '9900000000000802', 'Jl. Uji B', '0210000802', 'active', 'self_registered');
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
  VALUES ('00000000-0000-7000-8000-0000000a2b11', '00000000-0000-7000-8000-0000000a2b02', 'Peserta A', 'a@contoh.invalid', DATE '1990-01-01'),
         ('00000000-0000-7000-8000-0000000a2b12', '00000000-0000-7000-8000-0000000a2b03', 'Peserta B', 'b@contoh.invalid', DATE '1990-01-01');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api membuat grup (versi 1 bawaan)', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b21'', ''00000000-0000-7000-8000-0000000a2b01'', ''00000000-0000-7000-8000-0000000a2b01'', ''00000000-0000-7000-8000-0000000a2b02'', ''Divisi IT'')', 1);
SELECT pg_temp.uji_nol('A20 grup: versi bawaan 1',
  ARRAY(SELECT format('versi %s', version) FROM app.corporate_participant_group WHERE id = '00000000-0000-7000-8000-0000000a2b21' AND version <> 1));
SELECT pg_temp.uji_boleh('A20 perusahaan lain boleh memakai nama grup yang sama (KEPUTUSAN-1424)', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b22'', ''00000000-0000-7000-8000-0000000a2b03'', ''Divisi IT'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG nama grup sama tanpa beda huruf di perusahaan yang sama', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b23'', ''00000000-0000-7000-8000-0000000a2b02'', ''divisi it'')',
  '23505', 'uqp_corporate_participant_group_corporate_client_id_name');
SELECT pg_temp.uji_tolak('A20 NEG nama grup kosong', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b23'', ''00000000-0000-7000-8000-0000000a2b02'', '''')',
  '23514', 'ck_corporate_participant_group_name');
SELECT pg_temp.uji_tolak('A20 NEG nama grup 101 karakter', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b23'', ''00000000-0000-7000-8000-0000000a2b02'', repeat(''a'', 101))',
  '23514', 'ck_corporate_participant_group_name');
SELECT pg_temp.uji_tolak('A20 NEG nama grup berspasi tepi', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b23'', ''00000000-0000-7000-8000-0000000a2b02'', '' Divisi HR'')',
  '23514', 'ck_corporate_participant_group_name');
SELECT pg_temp.uji_tolak('A20 NEG nama grup berkarakter kontrol', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b23'', ''00000000-0000-7000-8000-0000000a2b02'', ''Divisi'' || chr(10) || ''HR'')',
  '23514', 'ck_corporate_participant_group_name');
SELECT pg_temp.uji_tolak('A20 NEG versi grup 0', 'rs_api',
  'UPDATE app.corporate_participant_group SET version = 0 WHERE id = ''00000000-0000-7000-8000-0000000a2b21''',
  '23514', 'ck_corporate_participant_group_version');
SELECT pg_temp.uji_tolak('A20 NEG grup dipindah ke perusahaan lain (trigger identitas)', 'rs_api',
  'UPDATE app.corporate_participant_group SET corporate_client_id = ''00000000-0000-7000-8000-0000000a2b03'' WHERE id = ''00000000-0000-7000-8000-0000000a2b21''',
  '42501', '^immutable_violation: corporate_participant_group id=.* identity column not updatable$');
SELECT pg_temp.uji_boleh('A20 rs_api memasukkan peserta perusahaan sendiri ke grup', 'rs_api',
  'INSERT INTO app.corporate_participant_group_member (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id) VALUES (''00000000-0000-7000-8000-0000000a2b31'', ''00000000-0000-7000-8000-0000000a2b01'', ''00000000-0000-7000-8000-0000000a2b01'', ''00000000-0000-7000-8000-0000000a2b02'', ''00000000-0000-7000-8000-0000000a2b21'', ''00000000-0000-7000-8000-0000000a2b11'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan ganda aktif untuk pasangan yang sama', 'rs_api',
  'INSERT INTO app.corporate_participant_group_member (id, corporate_client_id, corporate_participant_group_id, corporate_participant_id) VALUES (''00000000-0000-7000-8000-0000000a2b32'', ''00000000-0000-7000-8000-0000000a2b02'', ''00000000-0000-7000-8000-0000000a2b21'', ''00000000-0000-7000-8000-0000000a2b11'')',
  '23505', 'uqp_corp_pgroup_member_group_id_participant_id');
SELECT pg_temp.uji_tolak('A20 NEG peserta perusahaan lain ke grup perusahaan sendiri (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_participant_group_member (id, corporate_client_id, corporate_participant_group_id, corporate_participant_id) VALUES (''00000000-0000-7000-8000-0000000a2b32'', ''00000000-0000-7000-8000-0000000a2b02'', ''00000000-0000-7000-8000-0000000a2b21'', ''00000000-0000-7000-8000-0000000a2b12'')',
  '23503', 'fk_corp_pgroup_member_participant_id_client_id');
SELECT pg_temp.uji_tolak('A20 NEG peserta sendiri ke grup perusahaan lain (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_participant_group_member (id, corporate_client_id, corporate_participant_group_id, corporate_participant_id) VALUES (''00000000-0000-7000-8000-0000000a2b32'', ''00000000-0000-7000-8000-0000000a2b02'', ''00000000-0000-7000-8000-0000000a2b22'', ''00000000-0000-7000-8000-0000000a2b11'')',
  '23503', 'fk_corp_pgroup_member_group_id_client_id');
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan dipindah ke peserta lain (trigger identitas)', 'rs_api',
  'UPDATE app.corporate_participant_group_member SET corporate_participant_id = ''00000000-0000-7000-8000-0000000a2b12'', corporate_client_id = ''00000000-0000-7000-8000-0000000a2b03'', corporate_participant_group_id = ''00000000-0000-7000-8000-0000000a2b22'' WHERE id = ''00000000-0000-7000-8000-0000000a2b31''',
  '42501', '^immutable_violation: corporate_participant_group_member id=.* identity column not updatable$');
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan berakhir dengan alasan di luar kode tertutup (KEPUTUSAN-1500)', 'rs_api',
  'UPDATE app.corporate_participant_group_member SET deleted_at = now(), delete_reason = ''Bosan'' WHERE id = ''00000000-0000-7000-8000-0000000a2b31''',
  '23514', 'ck_corporate_participant_group_member_delete_reason');
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan berakhir tanpa alasan', 'rs_api',
  'UPDATE app.corporate_participant_group_member SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2b31''',
  '23514', 'ck_corporate_participant_group_member_soft_delete');
SELECT pg_temp.uji_boleh('A20 rs_api mengeluarkan anggota dengan kode alasan', 'rs_api',
  'UPDATE app.corporate_participant_group_member SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a2b01'', delete_reason = ''removed_from_group'' WHERE id = ''00000000-0000-7000-8000-0000000a2b31''', 1);
SELECT pg_temp.uji_tolak('A20 NEG keanggotaan berakhir dibalik', 'rs_api',
  'UPDATE app.corporate_participant_group_member SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2b31''',
  '42501', '^immutable_violation: corporate_participant_group_member id=.* soft delete cannot be reversed$');
SELECT pg_temp.uji_boleh('A20 memasukkan lagi orang yang pernah dikeluarkan = baris baru (unik parsial)', 'rs_api',
  'INSERT INTO app.corporate_participant_group_member (id, corporate_client_id, corporate_participant_group_id, corporate_participant_id) VALUES (''00000000-0000-7000-8000-0000000a2b33'', ''00000000-0000-7000-8000-0000000a2b02'', ''00000000-0000-7000-8000-0000000a2b21'', ''00000000-0000-7000-8000-0000000a2b11'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG hapus lunak grup tanpa alasan', 'rs_api',
  'UPDATE app.corporate_participant_group SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2b21''',
  '23514', 'ck_corporate_participant_group_soft_delete');
SELECT pg_temp.uji_tolak('A20 NEG hapus lunak grup dengan alasan spasi', 'rs_api',
  'UPDATE app.corporate_participant_group SET deleted_at = now(), delete_reason = ''  '' WHERE id = ''00000000-0000-7000-8000-0000000a2b21''',
  '23514', 'ck_corporate_participant_group_delete_reason_length');
SELECT pg_temp.uji_boleh('A20 rs_api menghapus lunak grup dengan alasan', 'rs_api',
  'UPDATE app.corporate_participant_group SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-0000000a2b01'', delete_reason = ''Divisi digabung'', version = version + 1 WHERE id = ''00000000-0000-7000-8000-0000000a2b21''', 1);
SELECT pg_temp.uji_boleh('A20 nama grup terhapus dapat dipakai grup baru (unik parsial)', 'rs_api',
  'INSERT INTO app.corporate_participant_group (id, corporate_client_id, name) VALUES (''00000000-0000-7000-8000-0000000a2b24'', ''00000000-0000-7000-8000-0000000a2b02'', ''Divisi IT'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG hapus lunak grup dibalik', 'rs_api',
  'UPDATE app.corporate_participant_group SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2b21''',
  '42501', '^immutable_violation: corporate_participant_group id=.* soft delete cannot be reversed$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik mengubah created_by grup (trigger untuk semua role)', 'rs_migration',
  'UPDATE app.corporate_participant_group SET created_by = NULL WHERE id = ''00000000-0000-7000-8000-0000000a2b21''',
  '42501', '^immutable_violation: corporate_participant_group');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE grup (ADR-003)', 'rs_api',
  'DELETE FROM app.corporate_participant_group', '42501', 'permission denied for table corporate_participant_group');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE keanggotaan (ADR-003)', 'rs_api',
  'DELETE FROM app.corporate_participant_group_member', '42501', 'permission denied for table corporate_participant_group_member');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi mengubah grup', 'rs_privacy_worker_login',
  'UPDATE app.corporate_participant_group SET name = name', '42501', 'permission denied for table corporate_participant_group');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca keanggotaan grup', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_participant_group_member', '42501', 'permission denied for table corporate_participant_group_member');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_participant_group_member) OR EXISTS (SELECT 1 FROM app.corporate_participant_group)
     OR EXISTS (SELECT 1 FROM app.corporate_participant) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-051 P3: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-051 P3: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 9. CR-051 P4 (migrasi 20261208100000, US-1906 AC2; KEPUTUSAN-1419, -1427, -1428; K-3): corporate_order_participant
-- (MS, peserta beku pesanan) dan corporate_order_group_snapshot (T, grup yang dipilih). Struktur, lalu perilaku dengan
-- role sungguhan di satu transaksi yang di-ROLLBACK.
SELECT pg_temp.uji_nol('A20 snapshot pesanan: komentar kelas (MS/T) dengan alias, kolom Anonimkan persis',
  ARRAY(SELECT x FROM (
          SELECT format('komentar %s: %s', v.t, coalesce(obj_description(to_regclass('app.' || v.t), 'pg_class'), '<tidak ada>')) AS x
            FROM (VALUES ('corporate_order_participant', 'class:MS module:korporat alias:co_participant'),
                         ('corporate_order_group_snapshot', 'class:T module:korporat alias:co_group_snap')) v(t, harap)
           WHERE obj_description(to_regclass('app.' || v.t), 'pg_class') IS DISTINCT FROM v.harap
          UNION ALL
          SELECT format('anonymize: %s', coalesce(string_agg(attname, ',' ORDER BY attnum), '<kosong>'))
            FROM pg_attribute
           WHERE attrelid = 'app.corporate_order_participant'::regclass AND attnum > 0 AND NOT attisdropped
                 AND col_description(attrelid, attnum) = 'anonymize'
          HAVING coalesce(string_agg(attname, ',' ORDER BY attnum), '')
                 <> 'full_name,email,phone,birth_date,employee_number,nik_last4'
          UNION ALL
          SELECT format('anonymize grup: %s', attname) FROM pg_attribute
           WHERE attrelid = 'app.corporate_order_group_snapshot'::regclass AND attnum > 0 AND NOT attisdropped
                 AND col_description(attrelid, attnum) = 'anonymize') q));
SELECT pg_temp.uji_nol('A20 snapshot pesanan: kolom persis (STD-M + salinan peserta; STD-T + grup)',
  ARRAY(SELECT v.t || ': ' || coalesce(s.x, '<kosong>') FROM (VALUES
          ('corporate_order_participant', 'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,'
           || 'updated_at:timestamp with time zone:nn,updated_by:uuid:n,deleted_at:timestamp with time zone:n,deleted_by:uuid:n,'
           || 'delete_reason:text:n,corporate_order_id:uuid:nn,corporate_client_id:uuid:nn,corporate_participant_id:uuid:nn,'
           || 'full_name:text:nn,email:text:n,phone:text:n,birth_date:date:nn,employee_number:text:n,nik_enc:bytea:n,'
           || 'nik_data_key_id:uuid:n,nik_last4:character(4):n,anonymized_at:timestamp with time zone:n'),
          ('corporate_order_group_snapshot', 'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,'
           || 'corporate_order_id:uuid:nn,corporate_client_id:uuid:nn,corporate_participant_group_id:uuid:nn,group_name:text:nn')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                              ',' ORDER BY attnum) AS x
              FROM pg_attribute WHERE attrelid = to_regclass('app.' || v.t) AND attnum > 0 AND NOT attisdropped) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A20 snapshot pesanan: hak tabel persis (MS: rs_app S,I, pekerja privasi S + U kolom Anonimkan; T: rs_app S,I)',
  ARRAY(SELECT x FROM (
          SELECT format('tabel %s: %s', v.t, coalesce(s.x, '<kosong>')) AS x
            FROM (VALUES ('corporate_order_participant', 'rs_app:INSERT,rs_app:SELECT,rs_privacy_worker:SELECT'),
                         ('corporate_order_group_snapshot', 'rs_app:INSERT,rs_app:SELECT')) v(t, harap)
            LEFT JOIN LATERAL (
              SELECT string_agg(CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END
                                || ':' || a.privilege_type, ',' ORDER BY 1) AS x
                FROM pg_class c, aclexplode(c.relacl) a
               WHERE c.oid = to_regclass('app.' || v.t) AND a.grantee <> c.relowner) s ON true
           WHERE s.x IS DISTINCT FROM v.harap
          UNION ALL
          SELECT format('kolom: %s', coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type || ':' || att.attname,
                                                        ',' ORDER BY att.attname), '<kosong>'))
            FROM pg_attribute att, aclexplode(att.attacl) a
           WHERE att.attrelid = 'app.corporate_order_participant'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL
          HAVING coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type || ':' || att.attname,
                                     ',' ORDER BY att.attname), '')
                 <> 'rs_privacy_worker:UPDATE:anonymized_at,rs_privacy_worker:UPDATE:birth_date,rs_privacy_worker:UPDATE:email,'
                    || 'rs_privacy_worker:UPDATE:employee_number,rs_privacy_worker:UPDATE:full_name,rs_privacy_worker:UPDATE:nik_last4,'
                    || 'rs_privacy_worker:UPDATE:phone,rs_privacy_worker:UPDATE:updated_at,rs_privacy_worker:UPDATE:updated_by'
          UNION ALL
          SELECT format('kolom grup: %s', att.attname) FROM pg_attribute att
           WHERE att.attrelid = 'app.corporate_order_group_snapshot'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL) q));
SELECT pg_temp.uji_nol('A20 snapshot peserta pesanan: index persis (pk, satu orang sekali per pesanan, daftar urut nama, FK peserta)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_order_participant', ARRAY[
    'CREATE INDEX ix_co_participant_corporate_order_id_full_name ON app.corporate_order_participant USING btree (corporate_order_id, lower(full_name), corporate_participant_id)',
    'CREATE INDEX ix_co_participant_corporate_participant_id ON app.corporate_order_participant USING btree (corporate_participant_id)',
    'CREATE UNIQUE INDEX pk_corporate_order_participant ON app.corporate_order_participant USING btree (id)',
    'CREATE UNIQUE INDEX uq_co_participant_order_id_participant_id ON app.corporate_order_participant USING btree (corporate_order_id, corporate_participant_id)',
    -- US-1908 (migrasi 20261209400000): sasaran FK komposit undangan -> peserta beku dengan tenant yang sama.
    'CREATE UNIQUE INDEX uq_co_participant_order_participant_client ON app.corporate_order_participant USING btree (corporate_order_id, corporate_participant_id, corporate_client_id)'])));
SELECT pg_temp.uji_nol('A20 snapshot grup pesanan: index persis (pk, satu grup sekali per pesanan, FK grup)',
  ARRAY(SELECT pg_temp.uji_indeks('app.corporate_order_group_snapshot', ARRAY[
    'CREATE INDEX ix_co_group_snap_corporate_participant_group_id ON app.corporate_order_group_snapshot USING btree (corporate_participant_group_id)',
    'CREATE UNIQUE INDEX pk_corporate_order_group_snapshot ON app.corporate_order_group_snapshot USING btree (id)',
    'CREATE UNIQUE INDEX uq_co_group_snap_order_id_group_id ON app.corporate_order_group_snapshot USING btree (corporate_order_id, corporate_participant_group_id)'])));
SELECT pg_temp.uji_nol('A20 snapshot pesanan: FK persis tanpa CASCADE (komposit pesanan/peserta/grup + perusahaan), trigger persis',
  ARRAY(SELECT x FROM (
          SELECT format('FK %s: %s', v.t, coalesce(s.x, '<kosong>')) AS x FROM (VALUES
                   ('corporate_order_participant',
                    'fk_co_participant_order_id_client_id:corporate_order(corporate_order_id,corporate_client_id),'
                    || 'fk_co_participant_participant_id_client_id:corporate_participant(corporate_participant_id,corporate_client_id),'
                    || 'fk_corporate_order_participant_created_by:account(created_by),'
                    || 'fk_corporate_order_participant_deleted_by:account(deleted_by),'
                    || 'fk_corporate_order_participant_nik_data_key_id:data_key(nik_data_key_id),'
                    || 'fk_corporate_order_participant_updated_by:account(updated_by)'),
                   ('corporate_order_group_snapshot',
                    'fk_co_group_snap_group_id_client_id:corporate_participant_group(corporate_participant_group_id,corporate_client_id),'
                    || 'fk_co_group_snap_order_id_client_id:corporate_order(corporate_order_id,corporate_client_id),'
                    || 'fk_corporate_order_group_snapshot_created_by:account(created_by)')) v(t, harap)
            LEFT JOIN LATERAL (
              SELECT string_agg(c.conname || ':' || (SELECT relname FROM pg_class WHERE oid = c.confrelid) || '('
                                || (SELECT string_agg(attname, ',' ORDER BY k.n) FROM unnest(c.conkey) WITH ORDINALITY k(a, n)
                                      JOIN pg_attribute ON attrelid = c.conrelid AND attnum = k.a) || ')'
                                || CASE WHEN c.confdeltype <> 'a' OR c.confupdtype <> 'a' THEN ':CASCADE?' ELSE '' END,
                                ',' ORDER BY c.conname) AS x
                FROM pg_constraint c WHERE c.conrelid = to_regclass('app.' || v.t) AND c.contype = 'f') s ON true
           WHERE s.x IS DISTINCT FROM v.harap
          UNION ALL
          SELECT format('trigger %s: %s', v.t, coalesce(s.x, '<kosong>')) FROM (VALUES
                   ('corporate_order_participant', NULL),
                   ('corporate_order_group_snapshot', 'tg_co_group_snap_reject_truncate,tg_co_group_snap_reject_ud')) v(t, harap)
            LEFT JOIN LATERAL (
              SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
               WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
           WHERE s.x IS DISTINCT FROM v.harap) q));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2c01', 'corporate_admin', 'korporat', 'sub-a20-snap', 'a20-snap@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a2c02', 'PT Snapshot Sintetis A', '9900000000901', '9900000000000901', 'Jl. Uji A', '0210000901', 'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a2c03', 'PT Snapshot Sintetis B', '9900000000902', '9900000000000902', 'Jl. Uji B', '0210000902', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2c04', 'PT Klinik Snapshot Sintetis', 'Klinik Snapshot', 'clinic', 'Jl. Uji 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind)
  VALUES ('00000000-0000-7000-8000-0000000a2c05', 'mcu_snapshot_uji', 'MCU snapshot uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available)
  VALUES ('00000000-0000-7000-8000-0000000a2c06', '00000000-0000-7000-8000-0000000a2c04', '00000000-0000-7000-8000-0000000a2c05', false);
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
  VALUES ('00000000-0000-7000-8000-0000000a2c07', '00000000-0000-7000-8000-0000000a2c01', '00000000-0000-7000-8000-0000000a2c02',
          '00000000-0000-7000-8000-0000000a2c06', '00000000-0000-7000-8000-0000000a2c04', 'partner_site', 1);
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
  VALUES ('00000000-0000-7000-8000-0000000a2c11', '00000000-0000-7000-8000-0000000a2c02', 'Peserta A', 'a@contoh.invalid', DATE '1990-01-01'),
         ('00000000-0000-7000-8000-0000000a2c12', '00000000-0000-7000-8000-0000000a2c03', 'Peserta B', 'b@contoh.invalid', DATE '1990-01-01');
INSERT INTO app.corporate_participant_group (id, corporate_client_id, name)
  VALUES ('00000000-0000-7000-8000-0000000a2c21', '00000000-0000-7000-8000-0000000a2c02', 'Divisi A'),
         ('00000000-0000-7000-8000-0000000a2c22', '00000000-0000-7000-8000-0000000a2c03', 'Divisi B');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api menulis snapshot peserta pesanan perusahaan sendiri', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, created_by, updated_by, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2c31'', ''00000000-0000-7000-8000-0000000a2c01'', ''00000000-0000-7000-8000-0000000a2c01'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c11'', ''Peserta A'', ''a@contoh.invalid'', DATE ''1990-01-01'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG orang yang sama dua kali di satu pesanan', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2c32'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c11'', ''Peserta A'', ''a@contoh.invalid'', DATE ''1990-01-01'')',
  '23505', 'uq_co_participant_order_id_participant_id');
SELECT pg_temp.uji_tolak('A20 NEG peserta perusahaan lain di snapshot pesanan (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2c32'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c12'', ''Peserta B'', ''b@contoh.invalid'', DATE ''1990-01-01'')',
  '23503', 'fk_co_participant_participant_id_client_id');
SELECT pg_temp.uji_tolak('A20 NEG snapshot memakai perusahaan lain dari pesanan (FK komposit pesanan)', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2c32'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c03'', ''00000000-0000-7000-8000-0000000a2c12'', ''Peserta B'', ''b@contoh.invalid'', DATE ''1990-01-01'')',
  '23503', 'fk_co_participant_order_id_client_id');
SELECT pg_temp.uji_tolak('A20 NEG snapshot tanpa kontak', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2c32'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c11'', ''Peserta A'', DATE ''1990-01-01'')',
  '23514', 'ck_corporate_order_participant_contact');
SELECT pg_temp.uji_tolak('A20 NEG snapshot dengan NIK selama NIK nonaktif (KEPUTUSAN-1428)', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date, nik_last4) VALUES (''00000000-0000-7000-8000-0000000a2c32'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c11'', ''Peserta A'', ''x@contoh.invalid'', DATE ''1990-01-01'', ''1234'')',
  '23514', 'ck_corporate_order_participant_nik_disabled');
SELECT pg_temp.uji_tolak('A20 NEG email snapshot huruf besar', 'rs_api',
  'INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES (''00000000-0000-7000-8000-0000000a2c32'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c11'', ''Peserta A'', ''A@contoh.invalid'', DATE ''1990-01-01'')',
  '23514', 'ck_corporate_order_participant_email');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengubah snapshot peserta (MS: tanpa UPDATE)', 'rs_api',
  'UPDATE app.corporate_order_participant SET email = ''z@contoh.invalid''', '42501', 'permission denied for table corporate_order_participant');
SELECT pg_temp.uji_tolak('A20 NEG rs_api menghapus snapshot peserta', 'rs_api',
  'DELETE FROM app.corporate_order_participant', '42501', 'permission denied for table corporate_order_participant');
SELECT pg_temp.uji_boleh('A20 pekerja privasi menganonimkan snapshot peserta (kolom Anonimkan)', 'rs_privacy_worker_login',
  'UPDATE app.corporate_order_participant SET full_name = ''Anonim'', email = NULL, phone = NULL, anonymized_at = now(), updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a2c31''', 1);
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi memindah snapshot ke pesanan lain', 'rs_privacy_worker_login',
  'UPDATE app.corporate_order_participant SET corporate_order_id = corporate_order_id', '42501', 'permission denied for table corporate_order_participant');
SELECT pg_temp.uji_boleh('A20 rs_api menulis snapshot grup pesanan perusahaan sendiri', 'rs_api',
  'INSERT INTO app.corporate_order_group_snapshot (id, created_by, corporate_order_id, corporate_client_id, corporate_participant_group_id, group_name) VALUES (''00000000-0000-7000-8000-0000000a2c41'', ''00000000-0000-7000-8000-0000000a2c01'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c21'', ''Divisi A'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG grup yang sama dua kali di satu pesanan', 'rs_api',
  'INSERT INTO app.corporate_order_group_snapshot (id, corporate_order_id, corporate_client_id, corporate_participant_group_id, group_name) VALUES (''00000000-0000-7000-8000-0000000a2c42'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c21'', ''Divisi A'')',
  '23505', 'uq_co_group_snap_order_id_group_id');
SELECT pg_temp.uji_tolak('A20 NEG grup perusahaan lain di snapshot pesanan (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_order_group_snapshot (id, corporate_order_id, corporate_client_id, corporate_participant_group_id, group_name) VALUES (''00000000-0000-7000-8000-0000000a2c42'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c22'', ''Divisi B'')',
  '23503', 'fk_co_group_snap_group_id_client_id');
SELECT pg_temp.uji_tolak('A20 NEG nama grup snapshot berspasi tepi', 'rs_api',
  'INSERT INTO app.corporate_order_group_snapshot (id, corporate_order_id, corporate_client_id, corporate_participant_group_id, group_name) VALUES (''00000000-0000-7000-8000-0000000a2c42'', ''00000000-0000-7000-8000-0000000a2c07'', ''00000000-0000-7000-8000-0000000a2c02'', ''00000000-0000-7000-8000-0000000a2c21'', '' Divisi'')',
  '23514', 'ck_corporate_order_group_snapshot_group_name');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengubah snapshot grup (T: tanpa UPDATE)', 'rs_api',
  'UPDATE app.corporate_order_group_snapshot SET group_name = ''Lain''', '42501', 'permission denied for table corporate_order_group_snapshot');
SELECT pg_temp.uji_tolak('A20 NEG rs_api menghapus snapshot grup', 'rs_api',
  'DELETE FROM app.corporate_order_group_snapshot', '42501', 'permission denied for table corporate_order_group_snapshot');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca snapshot peserta pesanan', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_order_participant', '42501', 'permission denied for table corporate_order_participant');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_order_participant) OR EXISTS (SELECT 1 FROM app.corporate_order_group_snapshot)
     OR EXISTS (SELECT 1 FROM app.corporate_order) OR EXISTS (SELECT 1 FROM app.corporate_participant)
     OR EXISTS (SELECT 1 FROM app.corporate_client) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-051 P4: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-051 P4: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 10. CR-051 P5 (migrasi 20261208200000, US-1907 AC2, AC7, AC14; KEPUTUSAN-1431, -1433; KU-05): participant_import_batch
-- (L, catatan impor peserta yang dikonfirmasi; tanpa isi baris). Struktur, lalu perilaku dengan role sungguhan di satu
-- transaksi yang di-ROLLBACK. Aturan kelas L generik (T-06/T-07/T-08) di db/test/kelas-app.sql.
SELECT pg_temp.uji_nol('A20 batch impor: komentar kelas L, tanpa kolom Anonimkan/terenkripsi/isi baris, kolom persis',
  ARRAY(SELECT x FROM (
          SELECT format('komentar: %s', coalesce(obj_description('app.participant_import_batch'::regclass, 'pg_class'), '<tidak ada>')) AS x
           WHERE obj_description('app.participant_import_batch'::regclass, 'pg_class')
                 IS DISTINCT FROM 'class:L module:korporat log_category:pending_pt_24'
          UNION ALL
          SELECT format('kolom terlarang: %s', attname) FROM pg_attribute
           WHERE attrelid = 'app.participant_import_batch'::regclass AND attnum > 0 AND NOT attisdropped
             AND (col_description(attrelid, attnum) IS NOT NULL OR attname ~ '(_enc|_bidx|name|email|phone|file)')
          UNION ALL
          SELECT format('kolom: %s', coalesce(string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':'
                                                       || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END, ',' ORDER BY attnum), '<kosong>'))
            FROM pg_attribute WHERE attrelid = 'app.participant_import_batch'::regclass AND attnum > 0 AND NOT attisdropped
          HAVING string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                            ',' ORDER BY attnum)
                 <> 'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:nn,corporate_client_id:uuid:nn,'
                    || 'corporate_participant_group_id:uuid:n,request_sha256:bytea:nn,row_count:integer:nn,created_count:integer:nn,'
                    || 'matched_count:integer:nn,added_to_group_count:integer:nn,invalid_count:integer:nn,duplicate_count:integer:nn') q));
SELECT pg_temp.uji_nol('A20 batch impor: hak persis (L: rs_app S,I; pekerja privasi DELETE + SELECT id, created_at)',
  ARRAY(SELECT x FROM (
          SELECT format('tabel: %s', coalesce(string_agg(CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END
                                                        || ':' || a.privilege_type, ',' ORDER BY 1), '<kosong>')) AS x
            FROM pg_class c, aclexplode(c.relacl) a
           WHERE c.oid = 'app.participant_import_batch'::regclass AND a.grantee <> c.relowner
          HAVING coalesce(string_agg(CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END
                                     || ':' || a.privilege_type, ',' ORDER BY 1), '')
                 <> 'rs_app:INSERT,rs_app:SELECT,rs_privacy_worker:DELETE'
          UNION ALL
          SELECT format('kolom: %s', coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type || ':' || att.attname,
                                                        ',' ORDER BY att.attname), '<kosong>'))
            FROM pg_attribute att, aclexplode(att.attacl) a
           WHERE att.attrelid = 'app.participant_import_batch'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL
          HAVING coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type || ':' || att.attname,
                                     ',' ORDER BY att.attname), '')
                 <> 'rs_privacy_worker:SELECT:created_at,rs_privacy_worker:SELECT:id') q));
SELECT pg_temp.uji_nol('A20 batch impor: index persis (pk, pelayan FK perusahaan/pengunggah/grup)',
  ARRAY(SELECT pg_temp.uji_indeks('app.participant_import_batch', ARRAY[
    'CREATE INDEX ix_participant_import_batch_corporate_client_id ON app.participant_import_batch USING btree (corporate_client_id)',
    'CREATE INDEX ix_participant_import_batch_corporate_participant_group_id ON app.participant_import_batch USING btree (corporate_participant_group_id) WHERE (corporate_participant_group_id IS NOT NULL)',
    'CREATE INDEX ix_participant_import_batch_created_by ON app.participant_import_batch USING btree (created_by)',
    'CREATE UNIQUE INDEX pk_participant_import_batch ON app.participant_import_batch USING btree (id)'])));
SELECT pg_temp.uji_nol('A20 batch impor: FK persis tanpa CASCADE (grup komposit + perusahaan), trigger persis',
  ARRAY(SELECT x FROM (
          SELECT format('FK: %s', coalesce(string_agg(c.conname || ':' || (SELECT relname FROM pg_class WHERE oid = c.confrelid) || '('
                                || (SELECT string_agg(attname, ',' ORDER BY k.n) FROM unnest(c.conkey) WITH ORDINALITY k(a, n)
                                      JOIN pg_attribute ON attrelid = c.conrelid AND attnum = k.a) || ')'
                                || CASE WHEN c.confdeltype <> 'a' OR c.confupdtype <> 'a' THEN ':CASCADE?' ELSE '' END,
                                ',' ORDER BY c.conname), '<kosong>')) AS x
            FROM pg_constraint c WHERE c.conrelid = 'app.participant_import_batch'::regclass AND c.contype = 'f'
          HAVING coalesce(string_agg(c.conname || ':' || (SELECT relname FROM pg_class WHERE oid = c.confrelid) || '('
                                || (SELECT string_agg(attname, ',' ORDER BY k.n) FROM unnest(c.conkey) WITH ORDINALITY k(a, n)
                                      JOIN pg_attribute ON attrelid = c.conrelid AND attnum = k.a) || ')'
                                || CASE WHEN c.confdeltype <> 'a' OR c.confupdtype <> 'a' THEN ':CASCADE?' ELSE '' END,
                                ',' ORDER BY c.conname), '')
                 <> 'fk_participant_import_batch_corporate_client_id:corporate_client(corporate_client_id),'
                    || 'fk_participant_import_batch_created_by:account(created_by),'
                    || 'fk_participant_import_batch_group_id_client_id:corporate_participant_group(corporate_participant_group_id,corporate_client_id)'
          UNION ALL
          SELECT format('trigger: %s', coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '<kosong>')) FROM pg_trigger
           WHERE tgrelid = 'app.participant_import_batch'::regclass AND NOT tgisinternal
          HAVING coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '')
                 <> 'tg_participant_import_batch_guard_delete,tg_participant_import_batch_reject_truncate,'
                    || 'tg_participant_import_batch_reject_update,tg_participant_import_batch_server_time') q));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2d01', 'corporate_admin', 'korporat', 'sub-a20-impor', 'a20-impor@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a2d02', 'PT Impor Sintetis A', '9900000001001', '9900000000001001', 'Jl. Uji A', '0210001001', 'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a2d03', 'PT Impor Sintetis B', '9900000001002', '9900000000001002', 'Jl. Uji B', '0210001002', 'active', 'self_registered');
INSERT INTO app.corporate_participant_group (id, corporate_client_id, name)
  VALUES ('00000000-0000-7000-8000-0000000a2d21', '00000000-0000-7000-8000-0000000a2d02', 'Divisi A'),
         ('00000000-0000-7000-8000-0000000a2d22', '00000000-0000-7000-8000-0000000a2d03', 'Divisi B');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api mencatat batch impor dengan grup tujuan perusahaan sendiri (waktu dari klien diabaikan)', 'rs_api',
  'INSERT INTO app.participant_import_batch (created_at, id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (TIMESTAMPTZ ''2000-01-01 00:00:00+00'', ''00000000-0000-7000-8000-0000000a2d31'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 4, 1, 1, 2, 1, 1)', 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat batch impor tanpa grup tujuan', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d33'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', NULL, decode(repeat(''ab'', 32), ''hex''), 1, 1, 0, 0, 0, 0)', 1);
SELECT pg_temp.uji_nol('A20 batch impor: created_at selalu jam server',
  ARRAY(SELECT id::text FROM app.participant_import_batch WHERE created_at < now() - interval '1 hour'));
SELECT pg_temp.uji_tolak('A20 NEG batch impor: grup perusahaan lain (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d22'', decode(repeat(''ab'', 32), ''hex''), 2, 1, 1, 1, 0, 0)',
  '23503', 'fk_participant_import_batch_group_id_client_id');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: sidik bukan 32 byte', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(''ab'', ''hex''), 1, 1, 0, 1, 0, 0)',
  '23514', 'ck_participant_import_batch_request_sha256');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: jumlah tidak menjumlah ke row_count', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 5, 1, 1, 1, 1, 1)',
  '23514', 'ck_participant_import_batch_counts_sum');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: jumlah negatif', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 1, 2, 0, 1, -1, 0)',
  '23514', 'ck_participant_import_batch_counts_nonnegative');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: tanpa baris', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 0, 0, 0, 0, 0, 0)',
  '23514', 'ck_participant_import_batch_counts_nonnegative');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: tambah grup tanpa grup tujuan', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', NULL, decode(repeat(''ab'', 32), ''hex''), 1, 0, 1, 1, 0, 0)',
  '23514', 'ck_participant_import_batch_added_to_group');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: tambah grup melebihi peserta sah', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 2, 1, 0, 2, 1, 0)',
  '23514', 'ck_participant_import_batch_added_to_group');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: impor tanpa perubahan', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d32'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 2, 0, 1, 0, 1, 0)',
  '23514', 'ck_participant_import_batch_has_effect');
SELECT pg_temp.uji_tolak('A20 NEG batch impor: ID impor dipakai ulang', 'rs_api',
  'INSERT INTO app.participant_import_batch (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count) VALUES (''00000000-0000-7000-8000-0000000a2d31'', ''00000000-0000-7000-8000-0000000a2d01'', ''00000000-0000-7000-8000-0000000a2d02'', ''00000000-0000-7000-8000-0000000a2d21'', decode(repeat(''ab'', 32), ''hex''), 1, 1, 0, 0, 0, 0)',
  '23505', 'pk_participant_import_batch');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengubah batch impor (L: tanpa UPDATE)', 'rs_api',
  'UPDATE app.participant_import_batch SET created_count = created_count', '42501', 'permission denied for table participant_import_batch');
SELECT pg_temp.uji_tolak('A20 NEG rs_api menghapus batch impor', 'rs_api',
  'DELETE FROM app.participant_import_batch', '42501', 'permission denied for table participant_import_batch');
-- DELETE pekerja privasi lewat penjaga retensi: perilaku generik kelas L (db/test/kelas-app.sql); tertutup sampai
-- app.retention_policy (A6.6) dan kategori PT-24 ada.
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca jumlah batch impor', 'rs_privacy_worker_login',
  'SELECT row_count FROM app.participant_import_batch', '42501', 'permission denied for table participant_import_batch');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca batch impor', 'rs_audit_relay_login',
  'SELECT id FROM app.participant_import_batch', '42501', 'permission denied for table participant_import_batch');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.participant_import_batch) OR EXISTS (SELECT 1 FROM app.corporate_participant_group)
     OR EXISTS (SELECT 1 FROM app.corporate_client) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-051 P5: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-051 P5: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 11. CR-054 paket 2 Bagian B (migrasi 20261209100000, adendum ADR-028 2026-12-09; Q3 KEPUTUSAN-1599, Q4 KEPUTUSAN-1600):
-- corporate_legal_change_request, corporate_legal_change_document, corporate_legal_change_decision,
-- corporate_super_admin_assignment (semuanya T) dan alasan riwayat peran 'verifier_assigned'. Aturan kelas T generik juga
-- diperiksa kelas-app.sql.
SELECT pg_temp.uji_nol('A20 CR-054 P2B: komentar kelas T (alias), tanpa kolom berkomentar',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('corporate_legal_change_request', 'class:T module:korporat alias:corp_legal_chg_req'),
                       ('corporate_legal_change_document', 'class:T module:korporat alias:corp_legal_chg_doc'),
                       ('corporate_legal_change_decision', 'class:T module:korporat alias:corp_legal_chg_dec'),
                       ('corporate_super_admin_assignment', 'class:T module:korporat alias:corp_sa_assign')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k
        UNION ALL
        SELECT format('kolom berkomentar %s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.corporate_legal_change_request'::regclass, 'app.corporate_legal_change_document'::regclass,
                            'app.corporate_legal_change_decision'::regclass, 'app.corporate_super_admin_assignment'::regclass)
           AND attnum > 0 AND NOT attisdropped AND col_description(attrelid, attnum) IS NOT NULL));
SELECT pg_temp.uji_nol('A20 CR-054 P2B: hak persis rs_app S,I (Transaksi); tanpa pekerja privasi, relay, PUBLIC, hak per kolom; dua trigger penolak',
  ARRAY(SELECT format('%s: %s', t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('corporate_legal_change_request'), ('corporate_legal_change_document'),
                       ('corporate_legal_change_decision'), ('corporate_super_admin_assignment')) v(t)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.corporate_legal_change_request'::regclass, 'app.corporate_legal_change_document'::regclass,
                            'app.corporate_legal_change_decision'::regclass, 'app.corporate_super_admin_assignment'::regclass)
           AND attnum > 0 AND attacl IS NOT NULL
        UNION ALL
        SELECT format('trigger %s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES ('corporate_legal_change_request'), ('corporate_legal_change_document'),
                       ('corporate_legal_change_decision'), ('corporate_super_admin_assignment')) v(t)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
         WHERE s.x IS DISTINCT FROM format('tg_%s_reject_truncate,tg_%s_reject_ud', v.t, v.t)));
SELECT pg_temp.uji_nol('A20 CR-054 P2B: FK tenant komposit persis tanpa CASCADE',
  ARRAY(SELECT x FROM (VALUES
      ('corporate_legal_change_request', 'fk_corp_legal_chg_req_member_account_client',
       'FOREIGN KEY (corporate_member_id, created_by, corporate_client_id) REFERENCES app.corporate_member(id, account_id, corporate_client_id)'),
      ('corporate_legal_change_document', 'fk_corp_legal_chg_doc_request_client',
       'FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_legal_change_request(id, corporate_client_id)'),
      ('corporate_legal_change_decision', 'fk_corp_legal_chg_dec_request_client',
       'FOREIGN KEY (request_id, corporate_client_id) REFERENCES app.corporate_legal_change_request(id, corporate_client_id)'),
      ('corporate_super_admin_assignment', 'fk_corp_sa_assign_member_account_client',
       'FOREIGN KEY (corporate_member_id, account_id, corporate_client_id) REFERENCES app.corporate_member(id, account_id, corporate_client_id)')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a2f01', 'corporate_admin', 'korporat', 'sub-a20-lc-sa', 'a20-lc-sa@contoh.invalid', 'active', now()),
         ('00000000-0000-7000-8000-0000000a2f02', 'corporate_admin', 'korporat', 'sub-a20-lc-hr', 'a20-lc-hr@contoh.invalid', 'active', now());
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
  VALUES ('00000000-0000-7000-8000-0000000a2f03', 'rs_admin', 'admin', 'sub-a20-lc-ver', 'a20-lc-ver@contoh.invalid', 'active', now(),
          'Verifikator Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a2f11', 'PT Data Legal Sintetis', '9900000000301', '9900000000000301', 'Jl. Uji Legal', '0210000301',
          'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a2f12', 'PT Legal Lain Sintetis', '9900000000302', '9900000000000302', 'Jl. Uji Lain', '0210000302',
          'active', 'self_registered');
INSERT INTO app.corporate_member (id, account_id, corporate_client_id, member_role)
  VALUES ('00000000-0000-7000-8000-0000000a2f21', '00000000-0000-7000-8000-0000000a2f01', '00000000-0000-7000-8000-0000000a2f11', 'super_admin'),
         ('00000000-0000-7000-8000-0000000a2f22', '00000000-0000-7000-8000-0000000a2f02', '00000000-0000-7000-8000-0000000a2f11', 'hr');
INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at)
  VALUES ('00000000-0000-7000-8000-0000000a2f31', 'license_document', 'uji/a20-lc-1', 'corporate_document', 'image/jpeg', 1024, '\x00', now()),
         ('00000000-0000-7000-8000-0000000a2f32', 'license_document', 'uji/a20-lc-2', 'corporate_document', 'image/jpeg', 1024, '\x00', now());
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api mencatat pengajuan perubahan nama dan NPWP', 'rs_api',
  'INSERT INTO app.corporate_legal_change_request (id, created_by, corporate_member_id, corporate_client_id, new_legal_name, new_npwp) VALUES (''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f21'', ''00000000-0000-7000-8000-0000000a2f11'', ''PT Nama Baru'', ''9900000000000399'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG pengajuan tanpa field yang berubah', 'rs_api',
  'INSERT INTO app.corporate_legal_change_request (id, created_by, corporate_member_id, corporate_client_id) VALUES (''00000000-0000-7000-8000-0000000a2f42'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f21'', ''00000000-0000-7000-8000-0000000a2f11'')',
  '23514', 'ck_corp_legal_chg_req_any_field');
SELECT pg_temp.uji_tolak('A20 NEG NIB baru bukan 13 angka', 'rs_api',
  'INSERT INTO app.corporate_legal_change_request (id, created_by, corporate_member_id, corporate_client_id, new_nib) VALUES (''00000000-0000-7000-8000-0000000a2f42'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f21'', ''00000000-0000-7000-8000-0000000a2f11'', ''12345'')',
  '23514', 'ck_corp_legal_chg_req_new_nib_format');
SELECT pg_temp.uji_tolak('A20 NEG NPWP baru bukan 16 angka', 'rs_api',
  'INSERT INTO app.corporate_legal_change_request (id, created_by, corporate_member_id, corporate_client_id, new_npwp) VALUES (''00000000-0000-7000-8000-0000000a2f42'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f21'', ''00000000-0000-7000-8000-0000000a2f11'', ''99.000'')',
  '23514', 'ck_corp_legal_chg_req_new_npwp_format');
SELECT pg_temp.uji_tolak('A20 NEG pengajuan untuk perusahaan lain dari keanggotaan pengaju (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_legal_change_request (id, created_by, corporate_member_id, corporate_client_id, new_legal_name) VALUES (''00000000-0000-7000-8000-0000000a2f42'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f21'', ''00000000-0000-7000-8000-0000000a2f12'', ''PT Bukan Milik'')',
  '23503', 'fk_corp_legal_chg_req_member_account_client');
SELECT pg_temp.uji_boleh('A20 rs_api melampirkan dokumen NPWP', 'rs_api',
  'INSERT INTO app.corporate_legal_change_document (id, created_by, request_id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f51'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''npwp'', ''00000000-0000-7000-8000-0000000a2f31'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG dua dokumen sejenis di satu pengajuan', 'rs_api',
  'INSERT INTO app.corporate_legal_change_document (id, created_by, request_id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f52'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''npwp'', ''00000000-0000-7000-8000-0000000a2f32'')',
  '23505', 'uq_corp_legal_chg_doc_request_id_document_kind');
SELECT pg_temp.uji_tolak('A20 NEG dokumen menunjuk perusahaan lain dari pengajuannya', 'rs_api',
  'INSERT INTO app.corporate_legal_change_document (id, created_by, request_id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f52'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f12'', ''nib'', ''00000000-0000-7000-8000-0000000a2f32'')',
  '23503', 'fk_corp_legal_chg_doc_request_client');
SELECT pg_temp.uji_tolak('A20 NEG jenis dokumen di luar daftar', 'rs_api',
  'INSERT INTO app.corporate_legal_change_document (id, created_by, request_id, corporate_client_id, document_kind, stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f52'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''akta'', ''00000000-0000-7000-8000-0000000a2f32'')',
  '23514', 'ck_corp_legal_chg_doc_document_kind');
SELECT pg_temp.uji_tolak('A20 NEG penolakan tanpa kode alasan', 'rs_api',
  'INSERT INTO app.corporate_legal_change_decision (id, created_by, request_id, corporate_client_id, decision) VALUES (''00000000-0000-7000-8000-0000000a2f61'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''rejected'')',
  '23514', 'ck_corp_legal_chg_dec_reason');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat persetujuan dengan nilai lama (NPWP hanya 4 digit)', 'rs_api',
  'INSERT INTO app.corporate_legal_change_decision (id, created_by, request_id, corporate_client_id, decision, previous_legal_name, previous_npwp_last4) VALUES (''00000000-0000-7000-8000-0000000a2f61'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''approved'', ''PT Data Legal Sintetis'', ''0301'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG keputusan kedua untuk pengajuan yang sama (keputusan pertama menang)', 'rs_api',
  'INSERT INTO app.corporate_legal_change_decision (id, created_by, request_id, corporate_client_id, decision, reason_code) VALUES (''00000000-0000-7000-8000-0000000a2f62'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''rejected'', ''company_data_mismatch'')',
  '23505', 'uq_corp_legal_chg_dec_request_id');
SELECT pg_temp.uji_tolak('A20 NEG NPWP lama lebih dari 4 karakter di keputusan', 'rs_api',
  'INSERT INTO app.corporate_legal_change_decision (id, created_by, request_id, corporate_client_id, decision, previous_npwp_last4) VALUES (''00000000-0000-7000-8000-0000000a2f62'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f41'', ''00000000-0000-7000-8000-0000000a2f11'', ''approved'', ''9900000000000301'')',
  '23514', 'ck_corp_legal_chg_dec_prev_npwp_last4');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat penetapan Super Admin oleh Verifikator', 'rs_api',
  'INSERT INTO app.corporate_super_admin_assignment (id, created_by, corporate_member_id, account_id, corporate_client_id, reason_code, evidence_stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f71'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f11'', ''super_admin_unreachable'', ''00000000-0000-7000-8000-0000000a2f32'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG penetapan oleh akun yang ditetapkan sendiri', 'rs_api',
  'INSERT INTO app.corporate_super_admin_assignment (id, created_by, corporate_member_id, account_id, corporate_client_id, reason_code, evidence_stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f72'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f11'', ''super_admin_unreachable'', ''00000000-0000-7000-8000-0000000a2f31'')',
  '23514', 'ck_corp_sa_assign_not_self');
SELECT pg_temp.uji_tolak('A20 NEG alasan penetapan di luar daftar', 'rs_api',
  'INSERT INTO app.corporate_super_admin_assignment (id, created_by, corporate_member_id, account_id, corporate_client_id, reason_code, evidence_stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f72'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f11'', ''other'', ''00000000-0000-7000-8000-0000000a2f31'')',
  '23514', 'ck_corp_sa_assign_reason_code');
SELECT pg_temp.uji_tolak('A20 NEG berkas bukti dipakai dua penetapan', 'rs_api',
  'INSERT INTO app.corporate_super_admin_assignment (id, created_by, corporate_member_id, account_id, corporate_client_id, reason_code, evidence_stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f72'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f11'', ''no_active_super_admin'', ''00000000-0000-7000-8000-0000000a2f32'')',
  '23505', 'uq_corp_sa_assign_evidence_stored_file_id');
SELECT pg_temp.uji_tolak('A20 NEG penetapan menunjuk perusahaan lain dari keanggotaan (FK komposit tenant)', 'rs_api',
  'INSERT INTO app.corporate_super_admin_assignment (id, created_by, corporate_member_id, account_id, corporate_client_id, reason_code, evidence_stored_file_id) VALUES (''00000000-0000-7000-8000-0000000a2f72'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f12'', ''super_admin_unreachable'', ''00000000-0000-7000-8000-0000000a2f31'')',
  '23503', 'fk_corp_sa_assign_member_account_client');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat riwayat peran verifier_assigned (hr -> super_admin, berpelaku)', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2f81'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f11'', ''hr'', ''super_admin'', ''verifier_assigned'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG verifier_assigned tanpa pelaku', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2f82'', ''00000000-0000-7000-8000-0000000a2f22'', ''00000000-0000-7000-8000-0000000a2f02'', ''00000000-0000-7000-8000-0000000a2f11'', ''hr'', ''super_admin'', ''verifier_assigned'')',
  '23514', 'ck_corp_member_role_event_reason');
SELECT pg_temp.uji_tolak('A20 NEG verifier_assigned menurunkan peran', 'rs_api',
  'INSERT INTO app.corporate_member_role_event (id, created_by, corporate_member_id, account_id, corporate_client_id, previous_role, new_role, reason) VALUES (''00000000-0000-7000-8000-0000000a2f82'', ''00000000-0000-7000-8000-0000000a2f03'', ''00000000-0000-7000-8000-0000000a2f21'', ''00000000-0000-7000-8000-0000000a2f01'', ''00000000-0000-7000-8000-0000000a2f11'', ''super_admin'', ''hr'', ''verifier_assigned'')',
  '23514', 'ck_corp_member_role_event_reason');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE pengajuan (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_legal_change_request SET new_legal_name = ''PT X''', '42501', 'permission denied for table corporate_legal_change_request');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE keputusan', 'rs_api',
  'DELETE FROM app.corporate_legal_change_decision', '42501', 'permission denied for table corporate_legal_change_decision');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE penetapan', 'rs_api',
  'DELETE FROM app.corporate_super_admin_assignment', '42501', 'permission denied for table corporate_super_admin_assignment');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE pengajuan ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_legal_change_request SET new_legal_name = ''PT X''', '42501', '^immutable_violation: UPDATE on app\.corporate_legal_change_request rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik DELETE dokumen ditolak trigger', 'rs_migration',
  'DELETE FROM app.corporate_legal_change_document', '42501', '^immutable_violation: DELETE on app\.corporate_legal_change_document rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE keputusan ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_legal_change_decision SET decision = ''rejected''', '42501', '^immutable_violation: UPDATE on app\.corporate_legal_change_decision rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE penetapan ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_super_admin_assignment', '42501', '^immutable_violation: TRUNCATE on app\.corporate_super_admin_assignment rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca pengajuan (NPWP baru)', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_legal_change_request', '42501', 'permission denied for table corporate_legal_change_request');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca pengajuan', 'rs_audit_relay_login',
  'SELECT id FROM app.corporate_legal_change_request', '42501', 'permission denied for table corporate_legal_change_request');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_legal_change_request) OR EXISTS (SELECT 1 FROM app.corporate_legal_change_document)
     OR EXISTS (SELECT 1 FROM app.corporate_legal_change_decision) OR EXISTS (SELECT 1 FROM app.corporate_super_admin_assignment)
     OR EXISTS (SELECT 1 FROM app.corporate_client) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 CR-054 P2B: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 CR-054 P2B: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 12. US-1908 (migrasi 20261209400000; ADR-028 butir 2, KEPUTUSAN-1415/1416): undangan peserta dan penautan akun pasien.
-- Struktur umum (kelas T/R/P, hak, trigger penolak) dijaga kelas-app.sql; di sini perilaku: FK komposit tenant ke
-- snapshot, satu undangan hidup per peserta pesanan, rantai versi riwayat, jawaban hanya oleh pasien, proyeksi maju
-- saja, hash token 32 byte unik, jawaban sekali per undangan, dan baris T/R tidak dapat diubah.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a3f01', 'corporate_admin', 'korporat', 'sub-a20-inv-hr', 'a20-inv-hr@contoh.invalid', 'active', now()),
         ('00000000-0000-7000-8000-0000000a3f02', 'patient', 'pasien', 'sub-a20-inv-pt', 'a@contoh.invalid', 'active', now());
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a3f03', 'PT Undangan Sintetis A', '9900000000911', '9900000000000911', 'Jl. Uji A', '0210000911', 'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a3f04', 'PT Undangan Sintetis B', '9900000000912', '9900000000000912', 'Jl. Uji B', '0210000912', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a3f05', 'PT Klinik Undangan Sintetis', 'Klinik Undangan', 'clinic', 'Jl. Uji 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind)
  VALUES ('00000000-0000-7000-8000-0000000a3f06', 'mcu_undangan_uji', 'MCU undangan uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available)
  VALUES ('00000000-0000-7000-8000-0000000a3f07', '00000000-0000-7000-8000-0000000a3f05', '00000000-0000-7000-8000-0000000a3f06', false);
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
  VALUES ('00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f01', '00000000-0000-7000-8000-0000000a3f03',
          '00000000-0000-7000-8000-0000000a3f07', '00000000-0000-7000-8000-0000000a3f05', 'partner_site', 2);
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
  VALUES ('00000000-0000-7000-8000-0000000a3f11', '00000000-0000-7000-8000-0000000a3f03', 'Peserta A', 'a@contoh.invalid', DATE '1990-01-01'),
         ('00000000-0000-7000-8000-0000000a3f12', '00000000-0000-7000-8000-0000000a3f03', 'Peserta A2', 'a2@contoh.invalid', DATE '1990-01-01');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
  VALUES ('00000000-0000-7000-8000-0000000a3f13', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f11', 'Peserta A', 'a@contoh.invalid', DATE '1990-01-01'),
         ('00000000-0000-7000-8000-0000000a3f14', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f12', 'Peserta A2', 'a2@contoh.invalid', DATE '1990-01-01');
RESET ROLE;
-- Undangan 21 (peserta 11) lalu riwayat queued -> sent dan proyeksinya.
SELECT pg_temp.uji_boleh('A20 rs_api membuat undangan peserta beku pesanan perusahaan sendiri', 'rs_api',
  $q$INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) VALUES ('00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11', now() + interval '3 days')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG undangan memakai perusahaan lain dari snapshot (FK komposit tenant)', 'rs_api',
  $q$INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) VALUES ('00000000-0000-7000-8000-0000000a3f29', '00000000-0000-7000-8000-0000000a3f04', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11', now() + interval '3 days')$q$,
  '23503', 'fk_corp_inv_order_participant_client');
SELECT pg_temp.uji_tolak('A20 NEG undangan dengan batas berlaku tidak sesudah dibuat', 'rs_api',
  $q$INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, created_at, expires_at) VALUES ('00000000-0000-7000-8000-0000000a3f29', '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11', now(), now())$q$,
  '23514', 'ck_corp_inv_expires_at');
SELECT pg_temp.uji_tolak('A20 NEG riwayat undangan versi 1 bukan queued', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f31', '00000000-0000-7000-8000-0000000a3f21', 1, 'sent', 'system', gen_random_uuid())$q$,
  '23514', 'ck_corp_inv_status_event_version_initial');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat riwayat undangan versi 1 queued (sistem)', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f31', '00000000-0000-7000-8000-0000000a3f21', 1, 'queued', 'system', gen_random_uuid())$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG proyeksi undangan lahir di versi 2', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id) VALUES ('00000000-0000-7000-8000-0000000a3f21', 'queued', 2, '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11')$q$,
  '23514', 'ck_corp_inv_state_forward_only');
SELECT pg_temp.uji_boleh('A20 rs_api menulis proyeksi undangan versi 1', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id) VALUES ('00000000-0000-7000-8000-0000000a3f21', 'queued', 1, '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG riwayat undangan melompati versi', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f32', '00000000-0000-7000-8000-0000000a3f21', 3, 'queued', 'sent', 'system', gen_random_uuid())$q$,
  '23514', 'ck_corp_inv_status_event_version_chain');
SELECT pg_temp.uji_tolak('A20 NEG jawaban undangan oleh sistem (hanya peserta)', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f32', '00000000-0000-7000-8000-0000000a3f21', 2, 'queued', 'accepted', 'system', gen_random_uuid())$q$,
  '23514', 'ck_corp_inv_status_event_patient_answer');
SELECT pg_temp.uji_tolak('A20 NEG pasien melakukan transisi selain menjawab', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f32', '00000000-0000-7000-8000-0000000a3f21', 2, 'queued', 'cancelled', 'patient', '00000000-0000-7000-8000-0000000a3f02', gen_random_uuid())$q$,
  '23514', 'ck_corp_inv_status_event_patient_answer');
SELECT pg_temp.uji_tolak('A20 NEG riwayat HR tanpa akun pelaku', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f32', '00000000-0000-7000-8000-0000000a3f21', 2, 'queued', 'cancelled', 'corporate_admin', gen_random_uuid())$q$,
  '23514', 'ck_corp_inv_status_event_actor_account');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat queued -> sent', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f32', '00000000-0000-7000-8000-0000000a3f21', 2, 'queued', 'sent', 'system', gen_random_uuid())$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG proyeksi undangan pindah peserta', 'rs_api',
  $q$UPDATE app.corporate_invitation_state SET status = 'sent', version = 2, corporate_participant_id = '00000000-0000-7000-8000-0000000a3f12' WHERE corporate_invitation_id = '00000000-0000-7000-8000-0000000a3f21'$q$,
  '23514', 'ck_corp_inv_state_forward_only');
SELECT pg_temp.uji_boleh('A20 rs_api memajukan proyeksi undangan ke sent versi 2', 'rs_api',
  $q$UPDATE app.corporate_invitation_state SET status = 'sent', version = 2, updated_at = now() WHERE corporate_invitation_id = '00000000-0000-7000-8000-0000000a3f21'$q$, 1);
-- Undangan kedua yang hidup untuk peserta pesanan yang sama ditolak indeks unik (AC1b, KEPUTUSAN-1415).
SET LOCAL ROLE rs_migration;
INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at)
  VALUES ('00000000-0000-7000-8000-0000000a3f22', '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11', now() + interval '3 days');
INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, actor_account_id, correlation_id)
  VALUES ('00000000-0000-7000-8000-0000000a3f33', '00000000-0000-7000-8000-0000000a3f22', 1, 'queued', 'corporate_admin', '00000000-0000-7000-8000-0000000a3f01', gen_random_uuid());
RESET ROLE;
SELECT pg_temp.uji_tolak('A20 NEG dua undangan hidup untuk satu peserta pesanan', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id) VALUES ('00000000-0000-7000-8000-0000000a3f22', 'queued', 1, '00000000-0000-7000-8000-0000000a3f03', '00000000-0000-7000-8000-0000000a3f08', '00000000-0000-7000-8000-0000000a3f11')$q$,
  '23505', 'uqp_corp_inv_state_live');
-- Token: hash 32 byte, unik, tenant sama dengan undangan.
SELECT pg_temp.uji_boleh('A20 rs_api menyimpan hash token undangan', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_token (id, corporate_invitation_id, corporate_client_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000a3f41', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', decode(repeat('ab', 32), 'hex'))$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG hash token undangan dipakai dua kali', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_token (id, corporate_invitation_id, corporate_client_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000a3f42', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', decode(repeat('ab', 32), 'hex'))$q$,
  '23505', 'uq_corp_inv_token_token_hash');
SELECT pg_temp.uji_tolak('A20 NEG hash token bukan 32 byte (token mentah)', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_token (id, corporate_invitation_id, corporate_client_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000a3f42', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', convert_to(repeat('A', 43), 'UTF8'))$q$,
  '23514', 'ck_corp_inv_token_token_hash');
SELECT pg_temp.uji_tolak('A20 NEG token undangan dengan perusahaan lain', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_token (id, corporate_invitation_id, corporate_client_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000a3f42', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f04', decode(repeat('cd', 32), 'hex'))$q$,
  '23503', 'fk_corp_inv_token_invitation_client');
-- Jawaban: diterima wajib penerima layanan; sekali per undangan.
SELECT pg_temp.uji_tolak('A20 NEG jawaban diterima tanpa penerima layanan (penautan wajib)', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id) VALUES ('00000000-0000-7000-8000-0000000a3f51', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', 'accepted', '00000000-0000-7000-8000-0000000a3f02')$q$,
  '23514', 'ck_corp_inv_response_care_recipient');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat jawaban ditolak tanpa penautan', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id) VALUES ('00000000-0000-7000-8000-0000000a3f51', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', 'declined', '00000000-0000-7000-8000-0000000a3f02')$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG jawaban kedua atas undangan yang sama', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id) VALUES ('00000000-0000-7000-8000-0000000a3f52', '00000000-0000-7000-8000-0000000a3f21', '00000000-0000-7000-8000-0000000a3f03', 'declined', '00000000-0000-7000-8000-0000000a3f02')$q$,
  '23505', 'uq_corp_inv_response_invitation_id');
SELECT pg_temp.uji_boleh('A20 rs_api mencatat sent -> declined oleh peserta', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f34', '00000000-0000-7000-8000-0000000a3f21', 3, 'sent', 'declined', 'patient', '00000000-0000-7000-8000-0000000a3f02', gen_random_uuid())$q$, 1);
SELECT pg_temp.uji_tolak('A20 NEG transisi dari status final (sekali pakai)', 'rs_api',
  $q$INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a3f35', '00000000-0000-7000-8000-0000000a3f21', 4, 'declined', 'accepted', 'patient', '00000000-0000-7000-8000-0000000a3f02', gen_random_uuid())$q$,
  '23514', 'ck_corp_inv_status_event_from_status_value');
-- T/R tidak dapat diubah atau dihapus; proyeksi tanpa DELETE.
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengubah undangan (T)', 'rs_api',
  $q$UPDATE app.corporate_invitation SET expires_at = expires_at + interval '1 day'$q$, '42501', 'permission denied for table corporate_invitation');
SELECT pg_temp.uji_tolak('A20 NEG rs_api menghapus riwayat undangan (R)', 'rs_api',
  $q$DELETE FROM app.corporate_invitation_status_event$q$, '42501', 'permission denied for table corporate_invitation_status_event');
SELECT pg_temp.uji_tolak('A20 NEG rs_api menghapus proyeksi undangan (P)', 'rs_api',
  $q$DELETE FROM app.corporate_invitation_state$q$, '42501', 'permission denied for table corporate_invitation_state');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengubah hash token', 'rs_api',
  $q$UPDATE app.corporate_invitation_token SET token_hash = token_hash$q$, '42501', 'permission denied for table corporate_invitation_token');
SELECT pg_temp.uji_tolak('A20 NEG rs_api mengubah jawaban peserta', 'rs_api',
  $q$UPDATE app.corporate_invitation_response SET decision = 'accepted'$q$, '42501', 'permission denied for table corporate_invitation_response');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca hash token undangan', 'rs_privacy_worker_login',
  $q$SELECT id FROM app.corporate_invitation_token$q$, '42501', 'permission denied for table corporate_invitation_token');
SELECT pg_temp.uji_tolak('A20 NEG relay audit membaca jawaban peserta', 'rs_audit_relay_login',
  $q$SELECT id FROM app.corporate_invitation_response$q$, '42501', 'permission denied for table corporate_invitation_response');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_invitation) OR EXISTS (SELECT 1 FROM app.corporate_invitation_state)
     OR EXISTS (SELECT 1 FROM app.corporate_invitation_response) OR EXISTS (SELECT 1 FROM app.corporate_order)
     OR EXISTS (SELECT 1 FROM app.corporate_client) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 US-1908: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 US-1908: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 13. US-1916 AC2 dan reaktivasi TD-51 (migrasi 20261211200000): corporate_client_status_change (T), riwayat penonaktifan
-- dan pengaktifan kembali perusahaan oleh Verifikator. Aturan kelas T generik juga diperiksa kelas-app.sql.
SELECT pg_temp.uji_nol('A20 US-1916: komentar kelas T, tanpa kolom berkomentar',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_client_status_change'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_client_status_change'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat'
        UNION ALL
        SELECT format('kolom berkomentar %s', attname) FROM pg_attribute
         WHERE attrelid = 'app.corporate_client_status_change'::regclass AND attnum > 0 AND NOT attisdropped
           AND col_description(attrelid, attnum) IS NOT NULL));
SELECT pg_temp.uji_nol('A20 US-1916: hak persis rs_app S,I (Transaksi); tanpa pekerja privasi, relay, PUBLIC, hak per kolom; dua trigger penolak',
  ARRAY(SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_client_status_change'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s', attname) FROM pg_attribute
         WHERE attrelid = 'app.corporate_client_status_change'::regclass AND attnum > 0 AND attacl IS NOT NULL
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.corporate_client_status_change'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_corporate_client_status_change_reject_truncate,tg_corporate_client_status_change_reject_ud'));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
  VALUES ('00000000-0000-7000-8000-0000000a4f01', 'rs_admin', 'admin', 'sub-a20-st-ver', 'a20-st-ver@contoh.invalid', 'active', now(),
          'Verifikator Status Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a4f11', 'PT Status Sintetis', '9900000000401', '9900000000000401', 'Jl. Uji Status', '0210000401',
          'inactive', 'self_registered');
RESET ROLE;
SELECT pg_temp.uji_boleh('A20 rs_api mencatat penonaktifan perusahaan beralasan', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f21'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f11'', ''active'', ''inactive'', ''Permintaan tertulis perusahaan'')', 1);
SELECT pg_temp.uji_boleh('A20 rs_api mencatat pengaktifan kembali perusahaan', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f22'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f11'', ''inactive'', ''active'', ''Dinonaktifkan karena salah pilih'')', 1);
SELECT pg_temp.uji_tolak('A20 NEG transisi verifikasi dicatat di tabel status perusahaan', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f23'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f11'', ''pending_verification'', ''active'', ''x'')',
  '23514', 'ck_corporate_client_status_change_transition');
SELECT pg_temp.uji_tolak('A20 NEG transisi ke status yang sama', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f23'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f11'', ''inactive'', ''inactive'', ''x'')',
  '23514', 'ck_corporate_client_status_change_transition');
SELECT pg_temp.uji_tolak('A20 NEG alasan kosong (hanya spasi)', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f23'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f11'', ''active'', ''inactive'', ''   '')',
  '23514', 'ck_corporate_client_status_change_reason_length');
SELECT pg_temp.uji_tolak('A20 NEG alasan lebih dari 500 karakter', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f23'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f11'', ''active'', ''inactive'', repeat(''a'', 501))',
  '23514', 'ck_corporate_client_status_change_reason_length');
SELECT pg_temp.uji_tolak('A20 NEG tanpa pelaku', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f23'', ''00000000-0000-7000-8000-0000000a4f11'', ''active'', ''inactive'', ''x'')',
  '23502', 'created_by');
SELECT pg_temp.uji_tolak('A20 NEG perusahaan tidak ada', 'rs_api',
  'INSERT INTO app.corporate_client_status_change (id, created_by, corporate_client_id, from_status, to_status, reason) VALUES (''00000000-0000-7000-8000-0000000a4f23'', ''00000000-0000-7000-8000-0000000a4f01'', ''00000000-0000-7000-8000-0000000a4f19'', ''active'', ''inactive'', ''x'')',
  '23503', 'fk_corporate_client_status_change_corporate_client_id');
SELECT pg_temp.uji_tolak('A20 NEG rs_api UPDATE riwayat status (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_client_status_change SET reason = ''x''', '42501', 'permission denied for table corporate_client_status_change');
SELECT pg_temp.uji_tolak('A20 NEG rs_api DELETE riwayat status', 'rs_api',
  'DELETE FROM app.corporate_client_status_change', '42501', 'permission denied for table corporate_client_status_change');
SELECT pg_temp.uji_tolak('A20 NEG pemilik UPDATE riwayat status ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_client_status_change SET reason = ''x''', '42501', '^immutable_violation: UPDATE on app\.corporate_client_status_change rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pemilik TRUNCATE riwayat status ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_client_status_change', '42501', '^immutable_violation: TRUNCATE on app\.corporate_client_status_change rejected$');
SELECT pg_temp.uji_tolak('A20 NEG pekerja privasi membaca riwayat status', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_client_status_change', '42501', 'permission denied for table corporate_client_status_change');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_client_status_change) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 US-1916: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 US-1916: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 14. US-1911 (migrasi 20261216900000; AB-40, AB-83): corporate_order_schedule (T), jadwal pelaksanaan pesanan korporat.
-- Aturan kelas T generik juga diperiksa kelas-app.sql; penjaga AB-83 terdaftar di tabel-app-a19.sql.
SELECT pg_temp.uji_nol('A20 US-1911: komentar kelas T, hak persis rs_app S,I, FK persis, trigger persis',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_order_schedule'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_order_schedule'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:co_schedule'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_order_schedule'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_schedule'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_co_schedule_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
           || 'fk_co_schedule_order_client=FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order(id, corporate_client_id)'
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.corporate_order_schedule'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_co_schedule_requires_paid,tg_corporate_order_schedule_reject_truncate,tg_corporate_order_schedule_reject_ud'));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a5f01', 'corporate_admin', 'korporat', 'sub-a20-jadwal-hr', 'a20-jadwal-hr@contoh.invalid', 'active', now(), NULL),
  ('00000000-0000-7000-8000-0000000a5f02', 'rs_admin', 'admin', 'sub-a20-jadwal-cs', 'a20-jadwal-cs@contoh.invalid', 'active', now(), 'Layanan Pelanggan Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a5f11', 'PT Jadwal Sintetis', '9900000000501', '9900000000000501', 'Jl. Uji Jadwal 1', '0210000501', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a5f21', 'PT Klinik Jadwal Sintetis', 'Klinik Jadwal', 'clinic', 'Jl. Uji 5', 'Bali', 'Denpasar', 'Asia/Makassar', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a5f31', 'mcu_jadwal_uji', 'MCU jadwal uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a5f41', '00000000-0000-7000-8000-0000000a5f21', '00000000-0000-7000-8000-0000000a5f31');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a5f51', '00000000-0000-7000-8000-0000000a5f01', '00000000-0000-7000-8000-0000000a5f11',
   '00000000-0000-7000-8000-0000000a5f41', '00000000-0000-7000-8000-0000000a5f21', 'partner_site', 5);
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) VALUES
  ('00000000-0000-7000-8000-0000000a5f61', '00000000-0000-7000-8000-0000000a5f51', 1, 'awaiting_payment', 'corporate_admin',
   '00000000-0000-7000-8000-0000000a5f01', '00000000-0000-7000-8000-0000000a5f62');
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a5f51', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a5f11');
RESET ROLE;
SELECT pg_temp.uji_tolak('A20 NEG US-1911 AC2: jadwal untuk pesanan yang belum Terjadwal/Lunas ditolak penjaga AB-83', 'rs_api',
  'INSERT INTO app.corporate_order_schedule (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) VALUES (''00000000-0000-7000-8000-0000000a5f71'', ''00000000-0000-7000-8000-0000000a5f02'', ''00000000-0000-7000-8000-0000000a5f51'', ''00000000-0000-7000-8000-0000000a5f11'', now() + interval ''7 days'', ''Asia/Makassar'')',
  '23514', 'ck_co_schedule_order_scheduled');
SELECT pg_temp.uji_tolak('A20 NEG US-1911: rs_api UPDATE jadwal (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_schedule SET time_zone = ''Asia/Jakarta''', '42501', 'permission denied for table corporate_order_schedule');
SELECT pg_temp.uji_tolak('A20 NEG US-1911: rs_api DELETE jadwal', 'rs_api',
  'DELETE FROM app.corporate_order_schedule', '42501', 'permission denied for table corporate_order_schedule');
SELECT pg_temp.uji_tolak('A20 NEG US-1911: pemilik TRUNCATE jadwal ditolak (dirujuk FK perubahan jadwal sejak KEPUTUSAN-1791; trigger penolak tetap terdaftar di kelas-app.sql)', 'rs_migration',
  'TRUNCATE app.corporate_order_schedule', '0A000', 'cannot truncate a table referenced in a foreign key constraint');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_order_schedule) OR EXISTS (SELECT 1 FROM app.corporate_order)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 US-1911: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 US-1911: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 15. US-1926 AC4-AC5 (migrasi 20261217200000; CR-057 Paket 4A, KEPUTUSAN-1637): b2b_invoice_tax_invoice_ref (T), nomor
-- faktur pajak klinik per invoice Lunas dengan baris pembalik. Aturan kelas T generik juga diperiksa kelas-app.sql;
-- penjaga terdaftar di tabel-app-a19.sql; perilaku (Lunas, satu nomor berlaku, pembalik) di blok bagian 6.
SELECT pg_temp.uji_nol('A20 US-1926: komentar kelas T, hak persis rs_app S,I, FK persis, CHECK persis, trigger persis',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.b2b_invoice_tax_invoice_ref'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.b2b_invoice_tax_invoice_ref'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:b2b_tax_inv_ref'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.b2b_invoice_tax_invoice_ref'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.b2b_invoice_tax_invoice_ref'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_b2b_tax_inv_ref_b2b_invoice_id_corporate_client_id=FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice(id, corporate_client_id);'
           || 'fk_b2b_tax_inv_ref_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
           || 'fk_b2b_tax_inv_ref_reverses_id_b2b_invoice_id=FOREIGN KEY (reverses_id, b2b_invoice_id) REFERENCES app.b2b_invoice_tax_invoice_ref(id, b2b_invoice_id)'
        UNION ALL
        SELECT format('CHECK/UQ: %s', coalesce(k.x, '<kosong>'))
          FROM (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.b2b_invoice_tax_invoice_ref'::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM
           'ck_b2b_tax_inv_ref_not_self,ck_b2b_tax_inv_ref_number,ck_b2b_tax_inv_ref_shape,uq_b2b_tax_inv_ref_id_b2b_invoice_id,uq_b2b_tax_inv_ref_reverses_id'
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.b2b_invoice_tax_invoice_ref'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_b2b_invoice_tax_invoice_ref_reject_truncate,tg_b2b_invoice_tax_invoice_ref_reject_ud,tg_b2b_tax_inv_ref_guard'
        UNION ALL
        SELECT 'fungsi penjaga bukan SECURITY INVOKER atau dapat dieksekusi PUBLIC'
          FROM pg_proc p WHERE p.oid = 'app.fn_b2b_tax_inv_ref_guard()'::regprocedure
           AND (p.prosecdef OR has_function_privilege('public', p.oid, 'EXECUTE'))));

-- 15b. CR-057 Paket 4A (migrasi 20261221100000; US-1909 AC1, AC7, ADR-036 butir 3): b2b_invoice_issuer (T) dan
-- pasangan kanal invoice (rekening NULL <=> ada penerbit). Perilaku di blok bagian 6.
SELECT pg_temp.uji_nol('A20 Paket 4A: komentar kelas T, kolom, hak persis rs_app S,I, FK, CHECK/UQ, index, trigger, fungsi penjaga',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.b2b_invoice_issuer'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.b2b_invoice_issuer'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:b2b_inv_issuer'
        UNION ALL
        SELECT format('kolom: %s', coalesce(c.x, '<kosong>'))
          FROM (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                  ',' ORDER BY attnum) AS x
                  FROM pg_attribute WHERE attrelid = 'app.b2b_invoice_issuer'::regclass AND attnum > 0 AND NOT attisdropped) c
         WHERE c.x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,b2b_invoice_id:uuid:nn,corporate_client_id:uuid:nn,'
           || 'partner_id:uuid:nn,issuer_legal_name:text:nn,issuer_address:text:nn,issuer_npwp:text:n'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.b2b_invoice_issuer'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.b2b_invoice_issuer'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_b2b_inv_issuer_b2b_invoice_id_corporate_client_id=FOREIGN KEY (b2b_invoice_id, corporate_client_id) REFERENCES app.b2b_invoice(id, corporate_client_id);'
           || 'fk_b2b_inv_issuer_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
           || 'fk_b2b_inv_issuer_partner_id=FOREIGN KEY (partner_id) REFERENCES app.partner(id)'
        UNION ALL
        SELECT format('CHECK/UQ: %s', coalesce(k.x, '<kosong>'))
          FROM (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.b2b_invoice_issuer'::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM
           'ck_b2b_inv_issuer_address,ck_b2b_inv_issuer_legal_name,ck_b2b_inv_issuer_npwp,uq_b2b_inv_issuer_b2b_invoice_id'
        UNION ALL
        SELECT pg_temp.uji_indeks('app.b2b_invoice_issuer', ARRAY[
          'CREATE UNIQUE INDEX pk_b2b_invoice_issuer ON app.b2b_invoice_issuer USING btree (id)',
          'CREATE UNIQUE INDEX uq_b2b_inv_issuer_b2b_invoice_id ON app.b2b_invoice_issuer USING btree (b2b_invoice_id)'])
        UNION ALL
        SELECT format('trigger: %s', coalesce(t.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.b2b_invoice_issuer'::regclass AND NOT tgisinternal) t
         WHERE t.x IS DISTINCT FROM 'tg_b2b_inv_issuer_guard,tg_b2b_invoice_issuer_reject_truncate,tg_b2b_invoice_issuer_reject_ud'
        UNION ALL
        SELECT 'b2b_invoice: ck_b2b_invoice_bank_all_or_none tidak ada atau belum VALID'
         WHERE NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'app.b2b_invoice'::regclass
                              AND conname = 'ck_b2b_invoice_bank_all_or_none' AND convalidated)
        UNION ALL
        SELECT 'tg_b2b_invoice_requires_issuer bukan constraint trigger AFTER INSERT DEFERRABLE INITIALLY DEFERRED'
         WHERE NOT EXISTS (SELECT 1 FROM pg_trigger g JOIN pg_constraint c ON c.oid = g.tgconstraint
                            WHERE g.tgrelid = 'app.b2b_invoice'::regclass AND g.tgname = 'tg_b2b_invoice_requires_issuer'
                              AND c.condeferrable AND c.condeferred
                              AND g.tgfoid = 'app.fn_b2b_invoice_requires_issuer'::regproc)
        UNION ALL
        SELECT format('fungsi %s SECURITY DEFINER atau dapat dieksekusi PUBLIC', p.oid::regprocedure)
          FROM pg_proc p WHERE p.oid IN ('app.fn_b2b_inv_issuer_guard()'::regprocedure, 'app.fn_b2b_invoice_requires_issuer()'::regprocedure)
           AND (p.prosecdef OR has_function_privilege('public', p.oid, 'EXECUTE'))));

-- TD-872 butir 2: alamat penerbit disalin dari baris alamat, kota, provinsi, dan kode pos rekanan (repo.rs
-- IssuerSource::address, pemisah ", ", ", ", " " = 5 karakter), paling banyak 500 + 100 + 100 + 16 + 5 = 721 karakter, di
-- bawah ck_b2b_inv_issuer_address (800). Bila batas sumber atau batas salinan diubah, test ini gagal supaya jumlahnya
-- dihitung ulang (kegagalan CHECK di sini menggagalkan konfirmasi pesanan).
SELECT pg_temp.uji_nol('A20 TD-872: batas panjang alamat sumber rekanan dan alamat penerbit tetap (721 <= 800)',
  ARRAY(SELECT format('%s: %s', v.c, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'))
          FROM (VALUES
            ('app.partner', 'ck_partner_address_line_length',
             'CHECK (((char_length(btrim(address_line)) >= 1) AND (char_length(btrim(address_line)) <= 500)))'),
            ('app.partner', 'ck_partner_city_name_length',
             'CHECK (((char_length(btrim(city_name)) >= 1) AND (char_length(btrim(city_name)) <= 100)))'),
            ('app.partner', 'ck_partner_province_name_length',
             'CHECK (((char_length(btrim(province_name)) >= 1) AND (char_length(btrim(province_name)) <= 100)))'),
            ('app.partner', 'ck_partner_postal_code_length',
             'CHECK (((postal_code IS NULL) OR ((char_length(postal_code) >= 1) AND (char_length(postal_code) <= 16))))'),
            ('app.b2b_invoice_issuer', 'ck_b2b_inv_issuer_address',
             'CHECK (((char_length(btrim(issuer_address)) >= 1) AND (char_length(btrim(issuer_address)) <= 800)))')) v(t, c, harap)
          LEFT JOIN pg_constraint k ON k.conrelid = v.t::regclass AND k.conname = v.c AND k.convalidated
         WHERE pg_get_constraintdef(k.oid) IS DISTINCT FROM v.harap));

-- 16. KEPUTUSAN-1791 (migrasi 20261217800000; PT-63 sebagian): corporate_order_schedule_change (T), perubahan jadwal
-- pesanan Terjadwal oleh Layanan Pelanggan. Aturan kelas T generik juga diperiksa kelas-app.sql; penjaga terdaftar di
-- tabel-app-a19.sql; jalur sukses (Terjadwal + invoice Lunas) diuji test integrasi corporate_order_schedule.rs.
SELECT pg_temp.uji_nol('A20 KEPUTUSAN-1791: komentar kelas T, hak persis rs_app S,I, FK persis, CHECK/UQ persis, trigger persis',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_order_schedule_change'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_order_schedule_change'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:co_schedule_change'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_order_schedule_change'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_schedule_change'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_co_schedule_change_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
           || 'fk_co_schedule_change_order_client=FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order(id, corporate_client_id);'
           || 'fk_co_schedule_change_schedule=FOREIGN KEY (corporate_order_id) REFERENCES app.corporate_order_schedule(corporate_order_id)'
        UNION ALL
        SELECT format('CHECK/UQ: %s', coalesce(k.x, '<kosong>'))
          FROM (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_schedule_change'::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM
           'ck_co_schedule_change_moved,ck_co_schedule_change_reason_code,ck_co_schedule_change_revision,ck_co_schedule_change_time_zone,uq_co_schedule_change_corporate_order_id_revision'
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.corporate_order_schedule_change'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_co_schedule_change_guard,tg_corporate_order_schedule_change_reject_truncate,tg_corporate_order_schedule_change_reject_ud'
        UNION ALL
        SELECT 'fungsi penjaga bukan SECURITY INVOKER atau dapat dieksekusi PUBLIC'
          FROM pg_proc p WHERE p.oid = 'app.fn_co_schedule_change_guard()'::regprocedure
           AND (p.prosecdef OR has_function_privilege('public', p.oid, 'EXECUTE'))));

-- TD-2817 (migrasi 20261229300000): fungsi bersama jadwal berlaku dipakai tiga penjaga dan gerbang aplikasi. Perilaku
-- (revisi 0/terakhir, tanpa baris, tenant lain, role tanpa EXECUTE) diuji di tabel-app-a20-kehadiran.sql.
SELECT pg_temp.uji_nol('A20 TD-2817: app.fn_co_effective_schedule sql STABLE SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya rs_app, hasil persis',
  ARRAY(SELECT format('atribut: %s', x)
          FROM (SELECT concat_ws(' ', l.lanname, p.provolatile, p.prosecdef, p.proretset, pg_get_userbyid(p.proowner),
                                 array_to_string(p.proconfig, ';'), pg_get_function_result(p.oid)) AS x
                  FROM pg_proc p JOIN pg_language l ON l.oid = p.prolang
                 WHERE p.oid = 'app.fn_co_effective_schedule(uuid, uuid)'::regprocedure) a
         WHERE a.x IS DISTINCT FROM
           'sql s f t rs_migration search_path=pg_catalog, pg_temp TABLE(revision integer, starts_at timestamp with time zone, time_zone text)'
        UNION ALL
        SELECT format('hak: %s', coalesce(h.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_proc p, aclexplode(p.proacl) x
                 WHERE p.oid = 'app.fn_co_effective_schedule(uuid, uuid)'::regprocedure AND x.grantee <> p.proowner) h
         WHERE h.k IS DISTINCT FROM 'rs_app:EXECUTE'));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a6f01', 'corporate_admin', 'korporat', 'sub-a20-ubah-jadwal-hr', 'a20-ubah-jadwal-hr@contoh.invalid', 'active', now(), NULL),
  ('00000000-0000-7000-8000-0000000a6f02', 'rs_admin', 'admin', 'sub-a20-ubah-jadwal-cs', 'a20-ubah-jadwal-cs@contoh.invalid', 'active', now(), 'Layanan Pelanggan Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a6f11', 'PT Ubah Jadwal Sintetis', '9900000000601', '9900000000000601', 'Jl. Uji Ubah Jadwal 1', '0210000601', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a6f21', 'PT Klinik Ubah Jadwal Sintetis', 'Klinik Ubah Jadwal', 'clinic', 'Jl. Uji 6', 'Bali', 'Denpasar', 'Asia/Makassar', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a6f31', 'mcu_ubah_jadwal_uji', 'MCU ubah jadwal uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f41', '00000000-0000-7000-8000-0000000a6f21', '00000000-0000-7000-8000-0000000a6f31');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a6f51', '00000000-0000-7000-8000-0000000a6f01', '00000000-0000-7000-8000-0000000a6f11',
   '00000000-0000-7000-8000-0000000a6f41', '00000000-0000-7000-8000-0000000a6f21', 'partner_site', 5);
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f61', '00000000-0000-7000-8000-0000000a6f51', 1, 'awaiting_payment', 'corporate_admin',
   '00000000-0000-7000-8000-0000000a6f01', '00000000-0000-7000-8000-0000000a6f62');
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f51', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a6f11');
RESET ROLE;
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791: perubahan jadwal untuk pesanan yang belum Terjadwal ditolak penjaga', 'rs_api',
  'INSERT INTO app.corporate_order_schedule_change (id, created_by, corporate_order_id, corporate_client_id, revision, starts_at, previous_starts_at, time_zone, reason_code) VALUES (''00000000-0000-7000-8000-0000000a6f71'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f11'', 1, now() + interval ''14 days'', now() + interval ''7 days'', ''Asia/Makassar'', ''clinic_declined'')',
  '23514', 'ck_co_schedule_change_order_scheduled');
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791: rs_api UPDATE perubahan jadwal (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_schedule_change SET reason_code = ''company_request''', '42501', 'permission denied for table corporate_order_schedule_change');
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791: rs_api DELETE perubahan jadwal', 'rs_api',
  'DELETE FROM app.corporate_order_schedule_change', '42501', 'permission denied for table corporate_order_schedule_change');
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791: pemilik TRUNCATE perubahan jadwal ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_order_schedule_change', '42501', '^immutable_violation: TRUNCATE on app\.corporate_order_schedule_change rejected$');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_order_schedule_change) OR EXISTS (SELECT 1 FROM app.corporate_order)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 KEPUTUSAN-1791: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 KEPUTUSAN-1791: tidak ada data uji tersisa (ROLLBACK)';
END $$;

-- 17. TD-573, KEPUTUSAN-1883 (migrasi 20261220500000): corporate_order_number (T), nomor pesanan PK-YYMMDD-XXXXXX.
-- Aturan kelas T generik juga diperiksa kelas-app.sql; perilaku UQ/FK/CHECK dengan role runtime diuji test integrasi
-- corporate_order_confirm.rs (order_numbers_are_unique_immutable_and_bound_to_the_order_company).
SELECT pg_temp.uji_nol('A20 TD-573: komentar kelas T, hak persis rs_app S,I, FK persis, CHECK/UQ persis, trigger persis',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_order_number'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_order_number'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:co_number'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_order_number'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_number'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_co_number_created_by=FOREIGN KEY (created_by) REFERENCES app.account(id);'
           || 'fk_co_number_order_client=FOREIGN KEY (corporate_order_id, corporate_client_id) REFERENCES app.corporate_order(id, corporate_client_id)'
        UNION ALL
        SELECT format('CHECK/UQ: %s', coalesce(k.x, '<kosong>'))
          FROM (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_number'::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM 'ck_co_number_date,ck_co_number_order_number,uq_co_number_corporate_order_id,uq_co_number_order_number'
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.corporate_order_number'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_corporate_order_number_reject_truncate,tg_corporate_order_number_reject_ud'));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a7001', 'corporate_admin', 'korporat', 'sub-a20-nomor-hr', 'a20-nomor-hr@contoh.invalid', 'active', now(), NULL);
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a7011', 'PT Nomor Pesanan Sintetis', '9900000000701', '9900000000000701', 'Jl. Uji Nomor 1', '0210000701', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a7021', 'PT Klinik Nomor Sintetis', 'Klinik Nomor', 'clinic', 'Jl. Uji 7', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a7031', 'mcu_nomor_uji', 'MCU nomor uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a7041', '00000000-0000-7000-8000-0000000a7021', '00000000-0000-7000-8000-0000000a7031');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a7051', '00000000-0000-7000-8000-0000000a7001', '00000000-0000-7000-8000-0000000a7011',
   '00000000-0000-7000-8000-0000000a7041', '00000000-0000-7000-8000-0000000a7021', 'partner_site', 5);
RESET ROLE;
-- Positif: rs_api menulis nomor bertanggal WIB hari ini untuk pesanan tenant yang sama.
SET LOCAL ROLE rs_api;
INSERT INTO app.corporate_order_number (id, created_by, corporate_order_id, corporate_client_id, order_number) VALUES
  ('00000000-0000-7000-8000-0000000a7061', '00000000-0000-7000-8000-0000000a7001', '00000000-0000-7000-8000-0000000a7051',
   '00000000-0000-7000-8000-0000000a7011', 'PK-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-7K3QXP');
RESET ROLE;
SELECT pg_temp.uji_tolak('A20 NEG TD-573: rs_api UPDATE nomor pesanan (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_number SET order_number = order_number', '42501', 'permission denied for table corporate_order_number');
SELECT pg_temp.uji_tolak('A20 NEG TD-573: rs_api DELETE nomor pesanan', 'rs_api',
  'DELETE FROM app.corporate_order_number', '42501', 'permission denied for table corporate_order_number');
SELECT pg_temp.uji_tolak('A20 NEG TD-573: pemilik UPDATE nomor pesanan ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_order_number SET order_number = order_number', '42501', '^immutable_violation: UPDATE on app\.corporate_order_number rejected$');
SELECT pg_temp.uji_tolak('A20 NEG TD-573: pemilik TRUNCATE nomor pesanan ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_order_number', '42501', '^immutable_violation: TRUNCATE on app\.corporate_order_number rejected$');
SELECT pg_temp.uji_tolak('A20 NEG TD-573: tanggal nomor berbeda dari tanggal WIB created_at', 'rs_api',
  'INSERT INTO app.corporate_order_number (id, corporate_order_id, corporate_client_id, order_number) VALUES (''00000000-0000-7000-8000-0000000a7062'', ''00000000-0000-7000-8000-0000000a7051'', ''00000000-0000-7000-8000-0000000a7011'', ''PK-000101-7K3QXP'')',
  '23514', 'ck_co_number_date');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_order_number) OR EXISTS (SELECT 1 FROM app.corporate_order)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20 TD-573: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20 TD-573: tidak ada data uji tersisa (ROLLBACK)';
END $$;
