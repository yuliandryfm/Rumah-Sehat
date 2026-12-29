-- db/test/tabel-app-a1.sql: test tabel A1 identitas dan akun (F1-T16) di database ruang_sehat:
-- account, rs_admin_role, session_revocation, ditambah idp_event_cursor dan idp_event_receipt (F1-T34,
-- pengambil event Keycloak; rancangan task, belum di DD), serta sejak ADR-030 langkah 1 status akun
-- pending_provisioning dan tabel niat penyediaan identitas (A1.5-A1.7). Didahului db/test/lib.sql; dijalankan superuser setelah
-- migrasi. Aturan kelas generik (T-06/T-07/T-08) diperiksa db/test/kelas-app.sql bagian A; berkas ini
-- menambah (1) ketentuan DDL umum §4.1 atas seluruh skema app beserta test negatif pemeriksanya,
-- (2) struktur per tabel yang tidak tertangkap aturan kelas (index, kolom anonymize, komentar kelas),
-- dan (3) perilaku dengan role sungguhan (positif dan negatif). Semua perubahan dalam satu transaksi
-- yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.4, §0.6 A, A1.1, A1.2, A1.4; docs/05-physical-schema.md §4.1,
-- §4.3, §4.8, §12 (T-06, T-07, T-09); ADR-003, ADR-008.

-- 1. Ketentuan DDL umum §4.1 butir 2-3 atas seluruh skema app (berlaku juga untuk tabel berikutnya).
SELECT pg_temp.uji_nol('KEPUTUSAN-93 (ruang_sehat) skema app: id tanpa default, created_at NOT NULL DEFAULT now(), FK NO ACTION',
  ARRAY(SELECT pg_temp.uji_ddl_umum('app')));

-- 2. Struktur per tabel.
SELECT pg_temp.uji_nol('A1 komentar kelas: account M, rs_admin_role M, session_revocation O, idp_event_cursor O, idp_event_receipt O (modul identitas)',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('account', 'class:M module:identitas'), ('rs_admin_role', 'class:M module:identitas'),
                       ('session_revocation', 'class:O module:identitas'), ('idp_event_cursor', 'class:O module:identitas'),
                       ('idp_event_receipt', 'class:O module:identitas')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A1.1 account: kolom anonymize persis email, full_name, staff_nik_bidx (DD A1.1 "Anonimkan"; KEPUTUSAN-294)',
  ARRAY(SELECT x FROM (
    SELECT 'kolom anonymize ' || coalesce(string_agg(attname::text, ',' ORDER BY attname), '<kosong>') AS x
      FROM pg_attribute WHERE attrelid = 'app.account'::regclass AND attnum > 0 AND NOT attisdropped
       AND col_description(attrelid, attnum) = 'anonymize') s
   WHERE x <> 'kolom anonymize email,full_name,staff_nik_bidx'));
SELECT pg_temp.uji_nol('A1 tabel lain tanpa kolom anonymize (rs_admin_role, session_revocation, idp_event_cursor, idp_event_receipt)',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.rs_admin_role'::regclass, 'app.session_revocation'::regclass,
                            'app.idp_event_cursor'::regclass, 'app.idp_event_receipt'::regclass)
           AND attnum > 0 AND col_description(attrelid, attnum) IS NOT NULL));
SELECT pg_temp.uji_nol('A1.1 account: index persis pk, uqp (idp_realm, idp_subject) aktif, ix status aktif, ix (realm, lower(email)) aktif (ADR-030)',
  ARRAY(SELECT pg_temp.uji_indeks('app.account', ARRAY[
    'CREATE UNIQUE INDEX pk_account ON app.account USING btree (id)',
    'CREATE UNIQUE INDEX uqp_account_idp_realm_idp_subject ON app.account USING btree (idp_realm, idp_subject) WHERE (deleted_at IS NULL)',
    'CREATE INDEX ix_account_status ON app.account USING btree (status) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_account_idp_realm_lower_email ON app.account USING btree (idp_realm, lower(email)) WHERE (deleted_at IS NULL)', 'CREATE UNIQUE INDEX uq_account_id_idp_realm ON app.account USING btree (id, idp_realm)', 'CREATE INDEX ix_account_patient_unactivated_created_at ON app.account USING btree (created_at) WHERE ((account_type = ''patient''::text) AND (status = ANY (ARRAY[''pending_provisioning''::text, ''pending_activation''::text])) AND (deleted_at IS NULL))'])));
SELECT pg_temp.uji_nol('A1.2 rs_admin_role: index persis pk, uqp (account_id, sub_role) aktif, ix sub_role aktif',
  ARRAY(SELECT pg_temp.uji_indeks('app.rs_admin_role', ARRAY[
    'CREATE UNIQUE INDEX pk_rs_admin_role ON app.rs_admin_role USING btree (id)',
    'CREATE UNIQUE INDEX uqp_rs_admin_role_account_id_sub_role ON app.rs_admin_role USING btree (account_id, sub_role) WHERE (deleted_at IS NULL)',
    'CREATE INDEX ix_rs_admin_role_sub_role ON app.rs_admin_role USING btree (sub_role) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('CR-063 rs_admin_app_access: kelas M modul identitas, tanpa kolom anonymize',
  ARRAY(SELECT x FROM (
    SELECT coalesce(obj_description('app.rs_admin_app_access'::regclass, 'pg_class'), '<tidak ada>') AS x
    UNION ALL
    SELECT format('kolom anonymize %s', attname) FROM pg_attribute
     WHERE attrelid = 'app.rs_admin_app_access'::regclass AND attnum > 0 AND col_description(attrelid, attnum) IS NOT NULL) s
   WHERE x <> 'class:M module:identitas'));
SELECT pg_temp.uji_nol('CR-063 rs_admin_app_access: index persis pk, uqp (account_id, app) aktif',
  ARRAY(SELECT pg_temp.uji_indeks('app.rs_admin_app_access', ARRAY[
    'CREATE UNIQUE INDEX pk_rs_admin_app_access ON app.rs_admin_app_access USING btree (id)',
    'CREATE UNIQUE INDEX uqp_rs_admin_app_access_account_id_app ON app.rs_admin_app_access USING btree (account_id, app) WHERE (deleted_at IS NULL)'])));
SELECT pg_temp.uji_nol('A1.4 session_revocation: index persis pk, uq idp_session_id, ix expires_at',
  ARRAY(SELECT pg_temp.uji_indeks('app.session_revocation', ARRAY[
    'CREATE UNIQUE INDEX pk_session_revocation ON app.session_revocation USING btree (id)',
    'CREATE UNIQUE INDEX uq_session_revocation_idp_session_id ON app.session_revocation USING btree (idp_session_id)',
    'CREATE INDEX ix_session_revocation_expires_at ON app.session_revocation USING btree (expires_at)'])));
SELECT pg_temp.uji_nol('F1-T34 idp_event_cursor: index persis pk, uq idp_realm (satu posisi per realm)',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_event_cursor', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_event_cursor ON app.idp_event_cursor USING btree (id)',
    'CREATE UNIQUE INDEX uq_idp_event_cursor_idp_realm ON app.idp_event_cursor USING btree (idp_realm)'])));
SELECT pg_temp.uji_nol('F1-T34 idp_event_receipt: index persis pk, uq (idp_realm, idp_event_id), ix (idp_realm, event_time) pemangkasan',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_event_receipt', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_event_receipt ON app.idp_event_receipt USING btree (id)',
    'CREATE UNIQUE INDEX uq_idp_event_receipt_idp_realm_idp_event_id ON app.idp_event_receipt USING btree (idp_realm, idp_event_id)',
    'CREATE INDEX ix_idp_event_receipt_idp_realm_event_time ON app.idp_event_receipt USING btree (idp_realm, event_time)'])));
SELECT pg_temp.uji_nol('A1 tanpa hak untuk rs_audit_relay dan rs_key_rotation (tabel maupun kolom)',
  ARRAY(SELECT format('%s: %s', c.relname, pg_get_userbyid(a.grantee))
          FROM pg_class c, aclexplode(c.relacl) a
         WHERE c.oid IN ('app.account'::regclass, 'app.rs_admin_role'::regclass, 'app.session_revocation'::regclass,
                         'app.idp_event_cursor'::regclass, 'app.idp_event_receipt'::regclass)
           AND pg_get_userbyid(a.grantee) IN ('rs_audit_relay', 'rs_key_rotation')
        UNION ALL
        SELECT format('%s.%s: %s', att.attrelid::regclass, att.attname, pg_get_userbyid(a.grantee))
          FROM pg_attribute att, aclexplode(att.attacl) a
         WHERE att.attrelid IN ('app.account'::regclass, 'app.rs_admin_role'::regclass, 'app.session_revocation'::regclass,
                                'app.idp_event_cursor'::regclass, 'app.idp_event_receipt'::regclass)
           AND pg_get_userbyid(a.grantee) <> 'rs_privacy_worker'));

-- 2b. ADR-030 langkah 1 (CR-026, migrasi 20261125100000): niat penyediaan identitas (T), riwayat status (R),
-- proyeksi (P). Hak per kelas diperiksa db/test/kelas-app.sql bagian A (uji_kelas_app); di sini komentar, index,
-- dan CHECK akun yang berubah.
SELECT pg_temp.uji_nol('ADR-030 komentar kelas: idp_provisioning_intent T, _status_event R, _state P (modul identitas)',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('idp_provisioning_intent', 'class:T module:identitas alias:idp_intent'),
                       ('idp_provisioning_intent_status_event', 'class:R module:identitas alias:idp_intent_event'),
                       ('idp_provisioning_intent_state', 'class:P module:identitas alias:idp_intent_state')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('ADR-030 idp_provisioning_intent: index persis pk, uq (id, account_id), ix (account_id, created_at), uqp niat asal send_wa_reenroll (A32-T14, KEPUTUSAN-1033), uqp satu create_user per akun (KEPUTUSAN-1045), ixp hitungan harian reset (review DBA bagian 3 D2), uqp niat asal end_other_sessions (review DBA US-105 N1)',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_provisioning_intent', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_provisioning_intent ON app.idp_provisioning_intent USING btree (id)',
    'CREATE UNIQUE INDEX uq_idp_provisioning_intent_id_account_id ON app.idp_provisioning_intent USING btree (id, account_id)',
    'CREATE INDEX ix_idp_provisioning_intent_account_id_created_at ON app.idp_provisioning_intent USING btree (account_id, created_at)',
    'CREATE UNIQUE INDEX uqp_idp_intent_origin_intent_id_send_wa_reenroll ON app.idp_provisioning_intent USING btree (origin_intent_id) WHERE (operation = ''send_wa_reenroll''::text)',
    'CREATE UNIQUE INDEX uqp_idp_intent_account_id_create_user ON app.idp_provisioning_intent USING btree (account_id) WHERE (operation = ''create_user''::text)',
    'CREATE INDEX ix_idp_intent_id_reset_wa_factor ON app.idp_provisioning_intent USING btree (id) WHERE (operation = ''reset_wa_factor''::text)',
    'CREATE UNIQUE INDEX uqp_idp_intent_origin_intent_id_end_other_sessions ON app.idp_provisioning_intent USING btree (origin_intent_id) WHERE (operation = ''end_other_sessions''::text)'])));
-- A32-T14 B5b (migrasi 20261206300000, KEPUTUSAN-1191, TD-259): tiket penerimaan batas harian reset lapis IdP (T).
SELECT pg_temp.uji_nol('A32-T14 tiket penerimaan reset: komentar kelas T modul identitas, hak persis rs_app S,I, trigger tolak U/D/T + jam server',
  ARRAY(SELECT x FROM (
    SELECT 'komentar: ' || coalesce(obj_description('app.idp_wa_reset_admission'::regclass, 'pg_class'), '<tidak ada>') AS x
     WHERE obj_description('app.idp_wa_reset_admission'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:identitas alias:idp_reset_admission'
    UNION ALL
    SELECT 'hak: ' || coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type, ',' ORDER BY pg_get_userbyid(a.grantee) || ':' || a.privilege_type), '<kosong>')
      FROM pg_class c, aclexplode(c.relacl) a
     WHERE c.oid = 'app.idp_wa_reset_admission'::regclass AND a.grantee <> c.relowner
    HAVING coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type, ',' ORDER BY pg_get_userbyid(a.grantee) || ':' || a.privilege_type), '') <> 'rs_app:INSERT,rs_app:SELECT'
    UNION ALL
    SELECT 'trigger: ' || coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '<kosong>') FROM pg_trigger
     WHERE tgrelid = 'app.idp_wa_reset_admission'::regclass AND NOT tgisinternal
    HAVING coalesce(string_agg(tgname::text, ',' ORDER BY tgname), '') <> 'tg_idp_reset_admission_reject_truncate,tg_idp_reset_admission_reject_ud,tg_idp_reset_admission_server_time'
    UNION ALL
    SELECT 'trigger jam server tidak sesuai' WHERE NOT EXISTS (
      SELECT 1 FROM pg_trigger g
       WHERE g.tgrelid = 'app.idp_wa_reset_admission'::regclass AND g.tgname = 'tg_idp_reset_admission_server_time'
         AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
         AND g.tgfoid = to_regprocedure('app.fn_idp_reset_admission_server_time()'))
    UNION ALL
    SELECT 'fungsi jam server tidak sesuai' WHERE NOT EXISTS (
      SELECT 1 FROM pg_proc p
       WHERE p.oid = to_regprocedure('app.fn_idp_reset_admission_server_time()')
         AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
         AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
         AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
         AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
         AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))) q));
SELECT pg_temp.uji_nol('A32-T14 tiket penerimaan reset: index persis pk, uq intent_id; FK intent_id ke niat',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_wa_reset_admission', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_wa_reset_admission ON app.idp_wa_reset_admission USING btree (id)',
    'CREATE UNIQUE INDEX uq_idp_reset_admission_intent_id ON app.idp_wa_reset_admission USING btree (intent_id)'])
        UNION ALL
        SELECT 'FK tidak sesuai' WHERE NOT EXISTS (
          SELECT 1 FROM pg_constraint WHERE conrelid = 'app.idp_wa_reset_admission'::regclass AND contype = 'f'
             AND conname = 'fk_idp_reset_admission_intent_id'
             AND pg_get_constraintdef(oid) = 'FOREIGN KEY (intent_id) REFERENCES app.idp_provisioning_intent(id)')));
-- CR-048 B48-T5 (migrasi 20261206900000, KEPUTUSAN-1350..1352): penyangga nomor WhatsApp belum terverifikasi (O).
SELECT pg_temp.uji_nol('B48-T5 idp_phone_pending: komentar kelas O modul identitas, hak persis rs_app S,I,D (tanpa UPDATE), tanpa trigger',
  ARRAY(SELECT x FROM (
    SELECT 'komentar: ' || coalesce(obj_description('app.idp_phone_pending'::regclass, 'pg_class'), '<tidak ada>') AS x
     WHERE obj_description('app.idp_phone_pending'::regclass, 'pg_class') IS DISTINCT FROM 'class:O module:identitas'
    UNION ALL
    SELECT 'hak: ' || coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type, ',' ORDER BY pg_get_userbyid(a.grantee) || ':' || a.privilege_type), '<kosong>')
      FROM pg_class c, aclexplode(c.relacl) a
     WHERE c.oid = 'app.idp_phone_pending'::regclass AND a.grantee <> c.relowner
    HAVING coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type, ',' ORDER BY pg_get_userbyid(a.grantee) || ':' || a.privilege_type), '') <> 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT'
    UNION ALL
    SELECT 'trigger: ' || string_agg(tgname::text, ',') FROM pg_trigger
     WHERE tgrelid = 'app.idp_phone_pending'::regclass AND NOT tgisinternal HAVING count(*) > 0) q));
SELECT pg_temp.uji_nol('B48-T5 idp_phone_pending: index persis pk, uq intent_id, ix expires_at; FK intent_id ke niat',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_phone_pending', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_phone_pending ON app.idp_phone_pending USING btree (id)',
    'CREATE UNIQUE INDEX uq_idp_phone_pending_intent_id ON app.idp_phone_pending USING btree (intent_id)',
    'CREATE INDEX ix_idp_phone_pending_expires_at ON app.idp_phone_pending USING btree (expires_at)'])
        UNION ALL
        SELECT 'FK tidak sesuai' WHERE NOT EXISTS (
          SELECT 1 FROM pg_constraint WHERE conrelid = 'app.idp_phone_pending'::regclass AND contype = 'f'
             AND conname = 'fk_idp_phone_pending_intent_id'
             AND pg_get_constraintdef(oid) = 'FOREIGN KEY (intent_id) REFERENCES app.idp_provisioning_intent(id)')));
SELECT pg_temp.uji_nol('ADR-030 idp_provisioning_intent_status_event: index persis pk, uq (niat, versi), uq (niat, versi, to_status)',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_provisioning_intent_status_event', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_provisioning_intent_status_event ON app.idp_provisioning_intent_status_event USING btree (id)',
    'CREATE UNIQUE INDEX uq_idp_intent_event_intent_id_version ON app.idp_provisioning_intent_status_event USING btree (idp_provisioning_intent_id, version)',
    'CREATE UNIQUE INDEX uq_idp_intent_event_intent_id_version_to_status ON app.idp_provisioning_intent_status_event USING btree (idp_provisioning_intent_id, version, to_status)'])));
SELECT pg_temp.uji_nol('ADR-030 idp_provisioning_intent_state: index persis pk, ix pending (rekonsiliasi)',
  ARRAY(SELECT pg_temp.uji_indeks('app.idp_provisioning_intent_state', ARRAY[
    'CREATE UNIQUE INDEX pk_idp_provisioning_intent_state ON app.idp_provisioning_intent_state USING btree (idp_provisioning_intent_id)',
    'CREATE INDEX ix_idp_intent_state_status_updated_at_pending ON app.idp_provisioning_intent_state USING btree (status, updated_at) WHERE (status = ''pending''::text)'])));
SELECT pg_temp.uji_nol('ADR-030 tabel niat tanpa kolom anonymize dan tanpa kolom email/nama/password',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.idp_provisioning_intent'::regclass, 'app.idp_provisioning_intent_status_event'::regclass,
                            'app.idp_provisioning_intent_state'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND (col_description(attrelid, attnum) IS NOT NULL
                OR attname ~ '(email|name|password|secret|token|credential|redirect)')));
SELECT pg_temp.uji_nol('ADR-030 tabel niat tanpa hak untuk rs_audit_relay dan rs_key_rotation',
  ARRAY(SELECT format('%s: %s', c.relname, pg_get_userbyid(a.grantee))
          FROM pg_class c, aclexplode(c.relacl) a
         WHERE c.oid IN ('app.idp_provisioning_intent'::regclass, 'app.idp_provisioning_intent_status_event'::regclass,
                         'app.idp_provisioning_intent_state'::regclass)
           AND pg_get_userbyid(a.grantee) IN ('rs_audit_relay', 'rs_key_rotation')));

-- 3. Test negatif atas pemeriksa DDL umum dan pemeriksa index, lalu perilaku. Semua di-ROLLBACK.
BEGIN;
DO $$
DECLARE
  c record;
  ddl text := $q$SELECT pg_temp.uji_ddl_umum('app')$q$;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('KEPUTUSAN-93 id dengan default', 'ALTER TABLE app.session_revocation ALTER COLUMN id SET DEFAULT uuidv7()', ddl, 'session_revocation.id: kolom id punya nilai bawaan'),
      ('KEPUTUSAN-93 created_at tanpa default', 'ALTER TABLE app.account ALTER COLUMN created_at DROP DEFAULT', ddl, 'account.created_at: bukan NOT NULL DEFAULT now'),
      ('KEPUTUSAN-93 created_at boleh NULL', 'ALTER TABLE app.rs_admin_role ALTER COLUMN created_at DROP NOT NULL', ddl, 'rs_admin_role.created_at: bukan NOT NULL'),
      ('KEPUTUSAN-93 FK ON DELETE CASCADE', 'ALTER TABLE app.session_revocation DROP CONSTRAINT fk_session_revocation_account_id; ALTER TABLE app.session_revocation ADD CONSTRAINT fk_session_revocation_account_id FOREIGN KEY (account_id) REFERENCES app.account (id) ON DELETE CASCADE', ddl, 'FK fk_session_revocation_account_id ON DELETE/UPDATE bukan NO ACTION'),
      ('KEPUTUSAN-93 FK ON UPDATE SET NULL', 'ALTER TABLE app.rs_admin_role DROP CONSTRAINT fk_rs_admin_role_updated_by; ALTER TABLE app.rs_admin_role ADD CONSTRAINT fk_rs_admin_role_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id) ON UPDATE SET NULL', ddl, 'fk_rs_admin_role_updated_by ON DELETE/UPDATE bukan NO ACTION'),
      ('index tambahan terdeteksi', 'CREATE INDEX ix_account_email ON app.account (email)', $q$SELECT pg_temp.uji_indeks('app.account', ARRAY['CREATE UNIQUE INDEX pk_account ON app.account USING btree (id)', 'CREATE UNIQUE INDEX uqp_account_idp_realm_idp_subject ON app.account USING btree (idp_realm, idp_subject) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_account_status ON app.account USING btree (status) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_account_idp_realm_lower_email ON app.account USING btree (idp_realm, lower(email)) WHERE (deleted_at IS NULL)', 'CREATE UNIQUE INDEX uq_account_id_idp_realm ON app.account USING btree (id, idp_realm)', 'CREATE INDEX ix_account_patient_unactivated_created_at ON app.account USING btree (created_at) WHERE ((account_type = ''patient''::text) AND (status = ANY (ARRAY[''pending_provisioning''::text, ''pending_activation''::text])) AND (deleted_at IS NULL))'])$q$, 'index app.account lebih: CREATE INDEX ix_account_email'),
      ('uqp tanpa WHERE deleted_at terdeteksi', 'DROP INDEX app.uqp_account_idp_realm_idp_subject; CREATE UNIQUE INDEX uqp_account_idp_realm_idp_subject ON app.account (idp_realm, idp_subject)', $q$SELECT pg_temp.uji_indeks('app.account', ARRAY['CREATE UNIQUE INDEX pk_account ON app.account USING btree (id)', 'CREATE UNIQUE INDEX uqp_account_idp_realm_idp_subject ON app.account USING btree (idp_realm, idp_subject) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_account_status ON app.account USING btree (status) WHERE (deleted_at IS NULL)', 'CREATE INDEX ix_account_idp_realm_lower_email ON app.account USING btree (idp_realm, lower(email)) WHERE (deleted_at IS NULL)', 'CREATE UNIQUE INDEX uq_account_id_idp_realm ON app.account USING btree (id, idp_realm)', 'CREATE INDEX ix_account_patient_unactivated_created_at ON app.account USING btree (created_at) WHERE ((account_type = ''patient''::text) AND (status = ANY (ARRAY[''pending_provisioning''::text, ''pending_activation''::text])) AND (deleted_at IS NULL))'])$q$, 'index app.account kurang: .*WHERE \(deleted_at IS NULL\)'),
      ('T-07 UPDATE kolom non-anonymize account untuk pekerja privasi', 'GRANT UPDATE (status) ON app.account TO rs_privacy_worker', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-07 account'),
      ('T-06 DELETE account untuk rs_app', 'GRANT DELETE ON app.account TO rs_app', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-06 account .*lebih rs_app:DELETE'),
      ('T-06 SELECT session_revocation untuk pekerja privasi (O tanpa data pribadi)', 'GRANT SELECT ON app.session_revocation TO rs_privacy_worker', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-06 session_revocation .*lebih rs_privacy_worker:SELECT')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

-- Data awal oleh pemilik skema (seperti seed migrasi). Data sintetis.
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
  VALUES ('00000000-0000-7000-8000-00000000a001', 'rs_admin', 'admin', 'sub-admin-1', 'admin1@contoh.invalid', 'active', now(), 'Admin Sintetis'),
         ('00000000-0000-7000-8000-00000000a002', 'patient', 'pasien', 'sub-pasien-1', 'pasien1@contoh.invalid', 'active', now(), NULL);
RESET ROLE;

-- account (M): S, I, U untuk rs_app; tanpa DELETE/TRUNCATE.
SELECT pg_temp.uji_boleh('A1.1 rs_api INSERT account pasien', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a003'', ''patient'', ''pasien'', ''sub-pasien-2'', ''p2@contoh.invalid'', ''pending_activation'', now())', 1);
SELECT pg_temp.uji_boleh('A1.1 rs_api UPDATE status account (KU-10)', 'rs_api',
  'UPDATE app.account SET status = ''inactive'', status_reason = ''uji'', status_changed_at = now(), updated_at = now() WHERE id = ''00000000-0000-7000-8000-00000000a003''', 1);
SELECT pg_temp.uji_tolak('A1.1 NEG rs_api DELETE account (Master, ADR-003)', 'rs_api', 'DELETE FROM app.account', '42501', 'permission denied for table account');
SELECT pg_temp.uji_tolak('A1.1 NEG rs_worker TRUNCATE account', 'rs_worker', 'TRUNCATE app.account CASCADE', '42501', 'permission denied for table');
SELECT pg_temp.uji_tolak('A1.1 NEG pasangan account_type/idp_realm salah (patient di realm admin)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a004'', ''patient'', ''admin'', ''sub-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_account_type_idp_realm');
-- PostgreSQL memeriksa CHECK menurut urutan nama, sehingga CHECK pasangan dapat menolak lebih dulu.
SELECT pg_temp.uji_tolak('A1.1 NEG realm di luar daftar', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a004'', ''patient'', ''rme'', ''sub-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_(account_type_)?idp_realm');
SELECT pg_temp.uji_tolak('A1.1 NEG admin tanpa full_name', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a004'', ''partner_admin'', ''admin'', ''sub-x'', ''x@contoh.invalid'', ''active'', now())',
  '23514', 'ck_account_full_name');
SELECT pg_temp.uji_tolak('A1.1 NEG status di luar daftar', 'rs_api',
  'UPDATE app.account SET status = ''banned'' WHERE id = ''00000000-0000-7000-8000-00000000a002''', '23514', 'ck_account_status');
SELECT pg_temp.uji_tolak('A1.1 NEG subjek IdP ganda di realm yang sama (akun aktif)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a005'', ''patient'', ''pasien'', ''sub-pasien-1'', ''lain@contoh.invalid'', ''active'', now())',
  '23505', 'uqp_account_idp_realm_idp_subject');
SELECT pg_temp.uji_boleh('A1.1 subjek sama di realm lain diterima', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a006'', ''health_worker'', ''nakes'', ''sub-pasien-1'', ''nakes@contoh.invalid'', ''active'', now())', 1);
SELECT pg_temp.uji_boleh('A1.1 email sama diterima (tanpa unik, KEPUTUSAN-45)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a007'', ''patient'', ''pasien'', ''sub-pasien-3'', ''pasien1@contoh.invalid'', ''active'', now())', 1);
SELECT pg_temp.uji_tolak('A1.1 NEG soft delete tanpa delete_reason', 'rs_api',
  'UPDATE app.account SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-00000000a007''', '23514', 'ck_account_soft_delete');
SELECT pg_temp.uji_tolak('A1.1 NEG delete_reason tanpa deleted_at', 'rs_api',
  'UPDATE app.account SET delete_reason = ''x'' WHERE id = ''00000000-0000-7000-8000-00000000a007''', '23514', 'ck_account_soft_delete');
SELECT pg_temp.uji_boleh('A1.1 soft delete dengan alasan dan pelaku', 'rs_api',
  'UPDATE app.account SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-00000000a001'', delete_reason = ''uji'' WHERE id = ''00000000-0000-7000-8000-00000000a007''', 1);
SELECT pg_temp.uji_boleh('A1.1 subjek IdP akun terhapus dapat dipakai ulang (partial unique)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a008'', ''patient'', ''pasien'', ''sub-pasien-3'', ''p3@contoh.invalid'', ''active'', now())', 1);
SELECT pg_temp.uji_tolak('A1.1 NEG FK created_by ke akun yang tidak ada', 'rs_api',
  'INSERT INTO app.account (id, created_by, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a009'', ''00000000-0000-7000-8000-00000000ffff'', ''patient'', ''pasien'', ''sub-x'', ''x@contoh.invalid'', ''active'', now())',
  '23503', 'fk_account_created_by');
-- Pekerja privasi: hanya kolom anonymize + anonymized_at, updated_at, updated_by (T-07).
SELECT pg_temp.uji_boleh('A1.1 pekerja privasi menganonimkan email dan full_name', 'rs_privacy_worker_login',
  'UPDATE app.account SET email = ''anon@contoh.invalid'', full_name = ''Anonim'', anonymized_at = now(), updated_at = now(), updated_by = NULL WHERE id = ''00000000-0000-7000-8000-00000000a001''', 1);
SELECT pg_temp.uji_tolak('A1.1 NEG pekerja privasi mengubah status', 'rs_privacy_worker_login',
  'UPDATE app.account SET status = ''inactive'' WHERE id = ''00000000-0000-7000-8000-00000000a002''', '42501', 'permission denied for table account');
SELECT pg_temp.uji_tolak('A1.1 NEG pekerja privasi mengubah idp_subject', 'rs_privacy_worker_login',
  'UPDATE app.account SET idp_subject = ''lain'' WHERE id = ''00000000-0000-7000-8000-00000000a002''', '42501', 'permission denied for table account');
SELECT pg_temp.uji_tolak('A1.1 NEG pekerja privasi INSERT account', 'rs_privacy_worker_login',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a00a'', ''patient'', ''pasien'', ''sub-y'', ''y@contoh.invalid'', ''active'', now())',
  '42501', 'permission denied for table account');
SELECT pg_temp.uji_tolak('A1.1 NEG relay audit membaca account (di luar haknya)', 'rs_audit_relay_login', 'SELECT * FROM app.account', '42501', 'permission denied for table account');
SELECT pg_temp.uji_tolak('A1.1 NEG rotasi kunci membaca account (di luar haknya)', 'rs_key_rotation', 'SELECT id FROM app.account', '42501', 'permission denied for table account');

-- rs_admin_role (M).
SELECT pg_temp.uji_boleh('A1.2 rs_api INSERT sub-peran', 'rs_api',
  'INSERT INTO app.rs_admin_role (id, created_by, account_id, sub_role) VALUES (''00000000-0000-7000-8000-00000000b001'', ''00000000-0000-7000-8000-00000000a001'', ''00000000-0000-7000-8000-00000000a001'', ''super_admin'')', 1);
SELECT pg_temp.uji_tolak('A1.2 NEG sub-peran ganda yang masih aktif', 'rs_api',
  'INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES (''00000000-0000-7000-8000-00000000b002'', ''00000000-0000-7000-8000-00000000a001'', ''super_admin'')',
  '23505', 'uqp_rs_admin_role_account_id_sub_role');
SELECT pg_temp.uji_tolak('A1.2 NEG sub-peran di luar daftar', 'rs_api',
  'INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES (''00000000-0000-7000-8000-00000000b002'', ''00000000-0000-7000-8000-00000000a001'', ''root'')',
  '23514', 'ck_rs_admin_role_sub_role');
SELECT pg_temp.uji_tolak('A1.2 NEG akun yang tidak ada', 'rs_api',
  'INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES (''00000000-0000-7000-8000-00000000b002'', ''00000000-0000-7000-8000-00000000ffff'', ''auditor'')',
  '23503', 'fk_rs_admin_role_account_id');
SELECT pg_temp.uji_boleh('A1.2 pencabutan sub-peran = soft delete', 'rs_api',
  'UPDATE app.rs_admin_role SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-00000000a001'', delete_reason = ''dicabut'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-00000000b001''', 1);
SELECT pg_temp.uji_boleh('A1.2 sub-peran yang dicabut dapat diberikan ulang', 'rs_api',
  'INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES (''00000000-0000-7000-8000-00000000b003'', ''00000000-0000-7000-8000-00000000a001'', ''super_admin'')', 1);
SELECT pg_temp.uji_tolak('A1.2 NEG rs_api DELETE sub-peran', 'rs_api', 'DELETE FROM app.rs_admin_role', '42501', 'permission denied for table rs_admin_role');
SELECT pg_temp.uji_tolak('A1.2 NEG pekerja privasi UPDATE sub-peran (tanpa kolom anonymize)', 'rs_privacy_worker_login',
  'UPDATE app.rs_admin_role SET updated_at = now()', '42501', 'permission denied for table rs_admin_role');
-- rs_admin_app_access (M, CR-063): pola sama dengan rs_admin_role.
SELECT pg_temp.uji_boleh('CR-063 rs_api INSERT akses aplikasi', 'rs_api',
  'INSERT INTO app.rs_admin_app_access (id, created_by, account_id, app) VALUES (''00000000-0000-7000-8000-00000000b101'', ''00000000-0000-7000-8000-00000000a001'', ''00000000-0000-7000-8000-00000000a001'', ''general'')', 1);
SELECT pg_temp.uji_tolak('CR-063 NEG akses aplikasi ganda yang masih aktif', 'rs_api',
  'INSERT INTO app.rs_admin_app_access (id, account_id, app) VALUES (''00000000-0000-7000-8000-00000000b102'', ''00000000-0000-7000-8000-00000000a001'', ''general'')',
  '23505', 'uqp_rs_admin_app_access_account_id_app');
SELECT pg_temp.uji_tolak('CR-063 NEG aplikasi di luar daftar', 'rs_api',
  'INSERT INTO app.rs_admin_app_access (id, account_id, app) VALUES (''00000000-0000-7000-8000-00000000b102'', ''00000000-0000-7000-8000-00000000a001'', ''all_apps'')',
  '23514', 'ck_rs_admin_app_access_app');
SELECT pg_temp.uji_tolak('CR-063 NEG pencabutan tanpa alasan', 'rs_api',
  'UPDATE app.rs_admin_app_access SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-00000000b101''',
  '23514', 'ck_rs_admin_app_access_soft_delete');
SELECT pg_temp.uji_boleh('CR-063 pencabutan akses aplikasi = soft delete', 'rs_api',
  'UPDATE app.rs_admin_app_access SET deleted_at = now(), deleted_by = ''00000000-0000-7000-8000-00000000a001'', delete_reason = ''dicabut'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-00000000b101''', 1);
SELECT pg_temp.uji_boleh('CR-063 akses aplikasi yang dicabut dapat diberikan ulang', 'rs_api',
  'INSERT INTO app.rs_admin_app_access (id, account_id, app) VALUES (''00000000-0000-7000-8000-00000000b103'', ''00000000-0000-7000-8000-00000000a001'', ''general'')', 1);
SELECT pg_temp.uji_tolak('CR-063 NEG rs_api DELETE akses aplikasi', 'rs_api', 'DELETE FROM app.rs_admin_app_access', '42501', 'permission denied for table rs_admin_app_access');
SELECT pg_temp.uji_tolak('CR-063 NEG pekerja privasi UPDATE akses aplikasi', 'rs_privacy_worker_login',
  'UPDATE app.rs_admin_app_access SET updated_at = now()', '42501', 'permission denied for table rs_admin_app_access');
SELECT pg_temp.uji_tolak('A1.2 NEG akun aktif tidak dapat dihapus keras walau oleh pemilik (FK NO ACTION)', 'rs_migration',
  'DELETE FROM app.account WHERE id = ''00000000-0000-7000-8000-00000000a001''', '23503', 'fk_');

-- session_revocation (O): S, I, U, D untuk rs_app; tanpa hak pekerja privasi.
SELECT pg_temp.uji_boleh('A1.4 rs_api mencatat pencabutan sesi', 'rs_api',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-00000000c001'', ''00000000-0000-7000-8000-00000000a002'', ''sid-1'', ''logout'', now() + interval ''1 hour'')', 1);
SELECT pg_temp.uji_tolak('A1.4 NEG sid yang sama dicatat dua kali', 'rs_api',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-00000000c002'', ''00000000-0000-7000-8000-00000000a002'', ''sid-1'', ''admin_revoke'', now() + interval ''1 hour'')',
  '23505', 'uq_session_revocation_idp_session_id');
SELECT pg_temp.uji_tolak('A1.4 NEG reason_code di luar daftar', 'rs_api',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-00000000c002'', ''00000000-0000-7000-8000-00000000a002'', ''sid-2'', ''lupa'', now())',
  '23514', 'ck_session_revocation_reason_code');
SELECT pg_temp.uji_tolak('A1.4 NEG expires_at wajib', 'rs_api',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code) VALUES (''00000000-0000-7000-8000-00000000c002'', ''00000000-0000-7000-8000-00000000a002'', ''sid-2'', ''logout'')',
  '23502', 'expires_at');
SELECT pg_temp.uji_boleh('A1.4 rs_worker membersihkan baris kedaluwarsa (DELETE, kelas O)', 'rs_worker',
  'DELETE FROM app.session_revocation WHERE expires_at < now() + interval ''2 hours''', 1);
SELECT pg_temp.uji_tolak('A1.4 NEG pekerja privasi membaca session_revocation', 'rs_privacy_worker_login', 'SELECT * FROM app.session_revocation', '42501', 'permission denied for table session_revocation');
SELECT pg_temp.uji_tolak('A1.4 NEG relay audit membaca session_revocation', 'rs_audit_relay_login', 'SELECT * FROM app.session_revocation', '42501', 'permission denied for table session_revocation');
SELECT pg_temp.uji_tolak('A1.4 NEG rs_api TRUNCATE session_revocation', 'rs_api', 'TRUNCATE app.session_revocation', '42501', 'permission denied for table session_revocation');

-- idp_event_cursor, idp_event_receipt (O, F1-T34): S, I, U, D untuk rs_app (login rs_worker); tanpa data pribadi.
SELECT pg_temp.uji_boleh('F1-T34 rs_worker mencatat posisi baca realm pasien', 'rs_worker',
  'INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms) VALUES (''00000000-0000-7000-8000-00000000e001'', ''pasien'', 1795168199998)', 1);
SELECT pg_temp.uji_boleh('F1-T34 rs_worker memajukan posisi (ON CONFLICT DO UPDATE, GREATEST)', 'rs_worker',
  'INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms) VALUES (''00000000-0000-7000-8000-00000000e002'', ''pasien'', 1795168200000) ON CONFLICT (idp_realm) DO UPDATE SET position_ms = GREATEST(app.idp_event_cursor.position_ms, EXCLUDED.position_ms)', 1);
SELECT pg_temp.uji_tolak('F1-T34 NEG posisi kedua untuk realm yang sama', 'rs_worker',
  'INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms) VALUES (''00000000-0000-7000-8000-00000000e003'', ''pasien'', 0)',
  '23505', 'uq_idp_event_cursor_idp_realm');
SELECT pg_temp.uji_tolak('F1-T34 NEG realm di luar daftar (rme bukan milik backend Ruang Sehat, ADR-011 butir 11)', 'rs_worker',
  'INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms) VALUES (''00000000-0000-7000-8000-00000000e003'', ''rme'', 0)',
  '23514', 'ck_idp_event_cursor_idp_realm');
SELECT pg_temp.uji_tolak('F1-T34 NEG posisi negatif', 'rs_worker',
  'INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms) VALUES (''00000000-0000-7000-8000-00000000e003'', ''admin'', -1)',
  '23514', 'ck_idp_event_cursor_position_ms');
SELECT pg_temp.uji_boleh('F1-T34 rs_api mencatat tanda terima event Keycloak', 'rs_api',
  'INSERT INTO app.idp_event_receipt (id, idp_realm, idp_event_id, event_time) VALUES (''00000000-0000-7000-8000-00000000e101'', ''pasien'', ''67a5bdd7-ac56-4601-9235-8a0ca7a400c3'', now())', 1);
SELECT pg_temp.uji_tolak('F1-T34 NEG event Keycloak yang sama dicatat dua kali (idempotensi)', 'rs_api',
  'INSERT INTO app.idp_event_receipt (id, idp_realm, idp_event_id, event_time) VALUES (''00000000-0000-7000-8000-00000000e102'', ''pasien'', ''67a5bdd7-ac56-4601-9235-8a0ca7a400c3'', now())',
  '23505', 'uq_idp_event_receipt_idp_realm_idp_event_id');
SELECT pg_temp.uji_boleh('F1-T34 ID event sama di realm lain adalah event lain', 'rs_api',
  'INSERT INTO app.idp_event_receipt (id, idp_realm, idp_event_id, event_time) VALUES (''00000000-0000-7000-8000-00000000e103'', ''admin'', ''67a5bdd7-ac56-4601-9235-8a0ca7a400c3'', now())', 1);
SELECT pg_temp.uji_tolak('F1-T34 NEG ID event bukan UUID', 'rs_api',
  'INSERT INTO app.idp_event_receipt (id, idp_realm, idp_event_id, event_time) VALUES (''00000000-0000-7000-8000-00000000e104'', ''pasien'', ''budi@example.invalid'', now())',
  '22P02', 'uuid');
SELECT pg_temp.uji_boleh('F1-T34 rs_worker memangkas tanda terima di luar jendela (DELETE, kelas O)', 'rs_worker',
  'DELETE FROM app.idp_event_receipt WHERE idp_realm = ''admin'' AND event_time < now() + interval ''1 minute''', 1);
SELECT pg_temp.uji_tolak('F1-T34 NEG pekerja privasi membaca idp_event_receipt', 'rs_privacy_worker_login', 'SELECT * FROM app.idp_event_receipt', '42501', 'permission denied for table idp_event_receipt');
SELECT pg_temp.uji_tolak('F1-T34 NEG relay audit membaca idp_event_cursor', 'rs_audit_relay_login', 'SELECT * FROM app.idp_event_cursor', '42501', 'permission denied for table idp_event_cursor');
SELECT pg_temp.uji_tolak('F1-T34 NEG rs_api TRUNCATE idp_event_receipt', 'rs_api', 'TRUNCATE app.idp_event_receipt', '42501', 'permission denied for table idp_event_receipt');

-- ADR-030 langkah 1: akun pending_provisioning dan niat penyediaan identitas.
SELECT pg_temp.uji_boleh('ADR-030 rs_api INSERT akun HR pending_provisioning tanpa idp_subject', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a010'', ''corporate_admin'', ''korporat'', NULL, ''hr1@contoh.invalid'', ''pending_provisioning'', now())', 1);
SELECT pg_temp.uji_boleh('ADR-030 akun kedua pending_provisioning tanpa subjek di realm sama (NULL tidak bentrok uqp)', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a011'', ''corporate_admin'', ''korporat'', NULL, ''hr2@contoh.invalid'', ''pending_provisioning'', now())', 1);
SELECT pg_temp.uji_tolak('ADR-030 NEG idp_subject kosong di luar pending_provisioning', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES (''00000000-0000-7000-8000-00000000a012'', ''corporate_admin'', ''korporat'', NULL, ''hr3@contoh.invalid'', ''pending_activation'', now())',
  '23514', 'ck_account_idp_subject');
SELECT pg_temp.uji_tolak('ADR-030 NEG akun pending_provisioning naik status tanpa idp_subject', 'rs_api',
  'UPDATE app.account SET status = ''pending_activation'' WHERE id = ''00000000-0000-7000-8000-00000000a011''',
  '23514', 'ck_account_idp_subject');
SELECT pg_temp.uji_boleh('ADR-030 adopsi idp_subject dan naik ke pending_activation', 'rs_api',
  'UPDATE app.account SET idp_subject = ''sub-hr-2'', status = ''pending_activation'', status_changed_at = now() WHERE id = ''00000000-0000-7000-8000-00000000a011'' AND status = ''pending_provisioning''', 1);
SELECT pg_temp.uji_boleh('ADR-030 rs_api INSERT niat create_user (hr_self_registration, korporat)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b001'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''create_user'', ''hr_self_registration'', ''00000000-0000-7000-8000-00000000c001'')', 1);
-- A32-T14 perbaikan review B3-B4 (review keamanan M-1, KEPUTUSAN-1045): satu niat create_user per akun; niat kedua
-- (akun dikembalikan ke pending_provisioning oleh rs_app yang diretas) ditolak indeks untuk semua role.
SELECT pg_temp.uji_tolak('A32-T14 NEG niat create_user kedua untuk akun yang sama (23505, rs_api)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b00e'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''create_user'', ''hr_invitation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23505', 'uqp_idp_intent_account_id_create_user');
SELECT pg_temp.uji_tolak('A32-T14 NEG niat create_user kedua untuk akun yang sama (pemilik; indeks, bukan hak)', 'rs_migration',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b00e'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''create_user'', ''hr_self_registration'', ''00000000-0000-7000-8000-00000000c001'')',
  '23505', 'uqp_idp_intent_account_id_create_user');
SELECT pg_temp.uji_boleh('ADR-030 niat send_activation dengan niat asal akun yang sama', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b002'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''send_activation'', ''hr_self_registration'', ''00000000-0000-7000-8000-00000000b001'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_tolak('ADR-030 NEG niat asal milik akun lain (FK komposit)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b003'', ''00000000-0000-7000-8000-00000000a011'', ''korporat'', ''delete_orphan'', ''provisioning_compensation'', ''00000000-0000-7000-8000-00000000b001'', ''00000000-0000-7000-8000-00000000c001'')',
  '23503', 'fk_idp_intent_origin_intent_id_account_id');
SELECT pg_temp.uji_tolak('ADR-030 NEG niat realm korporat untuk akun realm pasien (FK komposit realm)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b008'', ''00000000-0000-7000-8000-00000000a002'', ''korporat'', ''disable_user'', ''account_deactivation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23503', 'fk_idp_intent_account_id_idp_realm');
SELECT pg_temp.uji_tolak('ADR-030 NEG akun berniat tidak dapat pindah realm (FK komposit realm)', 'rs_api',
  'UPDATE app.account SET idp_realm = ''pasien'', account_type = ''patient'' WHERE id = ''00000000-0000-7000-8000-00000000a010''',
  '23503', 'fk_idp_intent_account_id_idp_realm');
SELECT pg_temp.uji_tolak('ADR-030 NEG send_activation tanpa niat asal', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b004'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''send_activation'', ''hr_invitation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_origin');
SELECT pg_temp.uji_tolak('ADR-030 NEG operasi di luar daftar tertutup (reset_password)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b005'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''reset_password'', ''hr_invitation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_(operation|purpose)');
SELECT pg_temp.uji_tolak('ADR-030 NEG pasangan operasi/tujuan tidak sah (delete_orphan untuk undangan)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b006'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''delete_orphan'', ''hr_invitation'', ''00000000-0000-7000-8000-00000000b001'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('ADR-030 NEG tujuan HR di realm pasien', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b007'', ''00000000-0000-7000-8000-00000000a002'', ''pasien'', ''create_user'', ''hr_invitation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('ADR-030 NEG tujuan pasien di realm korporat (KEPUTUSAN-495)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b00a'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''create_user'', ''patient_self_registration'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('ADR-030 NEG rs_api UPDATE niat (T, trigger)', 'rs_api',
  'UPDATE app.idp_provisioning_intent SET purpose = ''hr_invitation''', '42501', 'permission denied for table idp_provisioning_intent');
SELECT pg_temp.uji_tolak('ADR-030 NEG rs_worker DELETE niat (T)', 'rs_worker',
  'DELETE FROM app.idp_provisioning_intent', '42501', 'permission denied for table idp_provisioning_intent');
SELECT pg_temp.uji_boleh('ADR-030 riwayat status v1 pending', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d001'', ''00000000-0000-7000-8000-00000000b001'', 1, NULL, ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_boleh('ADR-030 proyeksi v1 pending', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_state (idp_provisioning_intent_id, status, version) VALUES (''00000000-0000-7000-8000-00000000b001'', ''pending'', 1)', 1);
SELECT pg_temp.uji_tolak('ADR-030 NEG versi sama tercatat dua kali (hasil ganda, AB-36)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d002'', ''00000000-0000-7000-8000-00000000b001'', 1, NULL, ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23505', 'uq_idp_intent_event_intent_id_version');
SELECT pg_temp.uji_tolak('ADR-030 NEG rejected tanpa reason_code', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d003'', ''00000000-0000-7000-8000-00000000b001'', 2, ''pending'', ''rejected'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_intent_event_reason_code');
SELECT pg_temp.uji_tolak('ADR-030 NEG reason_code teks bebas (bukan kode)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d004'', ''00000000-0000-7000-8000-00000000b001'', 2, ''pending'', ''failed'', ''Email hr1@contoh.invalid dipakai'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_intent_event_reason_code');
SELECT pg_temp.uji_tolak('ADR-030 NEG proyeksi ke status tanpa riwayat (FK komposit)', 'rs_api',
  'UPDATE app.idp_provisioning_intent_state SET status = ''succeeded'', version = 2 WHERE idp_provisioning_intent_id = ''00000000-0000-7000-8000-00000000b001''',
  '23503', 'fk_idp_intent_state_intent_id_version_status');
SELECT pg_temp.uji_tolak('ADR-030 NEG rs_api UPDATE riwayat status (R)', 'rs_api',
  'UPDATE app.idp_provisioning_intent_status_event SET to_status = ''succeeded''', '42501', 'permission denied for table idp_provisioning_intent_status_event');
SELECT pg_temp.uji_tolak('ADR-030 NEG rs_api DELETE proyeksi (P tanpa DELETE)', 'rs_api',
  'DELETE FROM app.idp_provisioning_intent_state', '42501', 'permission denied for table idp_provisioning_intent_state');
SELECT pg_temp.uji_boleh('ADR-030 pekerja privasi membaca ID/akun/waktu niat', 'rs_privacy_worker_login',
  'SELECT id, created_at, account_id FROM app.idp_provisioning_intent', 2);
SELECT pg_temp.uji_tolak('ADR-030 NEG pekerja privasi membaca operasi niat', 'rs_privacy_worker_login',
  'SELECT operation FROM app.idp_provisioning_intent', '42501', 'permission denied for table idp_provisioning_intent');
SELECT pg_temp.uji_tolak('ADR-030 NEG pekerja privasi membaca riwayat status niat', 'rs_privacy_worker_login',
  'SELECT * FROM app.idp_provisioning_intent_status_event', '42501', 'permission denied for table idp_provisioning_intent_status_event');
-- A32-T14 B2 (KEPUTUSAN-1024, review keamanan S-1): status niat terminal final, ditegakkan trigger untuk semua
-- jenis niat (skenario H-replay DB: rs_app diretas menyisipkan transisi keluar dari status terminal).
-- tgtype 7 = ROW | BEFORE | INSERT.
SELECT pg_temp.uji_nol('A32-T14 trigger status niat terminal final: BEFORE INSERT FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_idp_intent_event_terminal_final (KEPUTUSAN-1024)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.idp_provisioning_intent_status_event'::regclass AND g.tgname = 'tg_idp_intent_event_terminal_final'
       AND g.tgenabled = 'O' AND g.tgtype = 7 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_idp_intent_event_terminal_final()'))));
SELECT pg_temp.uji_nol('A32-T14 fungsi status niat terminal final: plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'fungsi tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure('app.fn_idp_intent_event_terminal_final()')
       AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
       AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_boleh('A32-T14 niat b001 pending -> succeeded (jalur sah)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d005'', ''00000000-0000-7000-8000-00000000b001'', 2, ''pending'', ''succeeded'', ''system'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_boleh('A32-T14 proyeksi b001 succeeded v2', 'rs_api',
  'UPDATE app.idp_provisioning_intent_state SET status = ''succeeded'', version = 2 WHERE idp_provisioning_intent_id = ''00000000-0000-7000-8000-00000000b001''', 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG H-replay: succeeded -> pending (rs_api)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d006'', ''00000000-0000-7000-8000-00000000b001'', 3, ''succeeded'', ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_tolak('A32-T14 NEG H-replay: from_status berbohong (pending) sesudah succeeded tercatat (rs_worker)', 'rs_worker',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d006'', ''00000000-0000-7000-8000-00000000b001'', 3, ''pending'', ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_tolak('A32-T14 NEG H-replay: from_status berbohong ke hasil kedua (succeeded -> failed lewat pending)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d006'', ''00000000-0000-7000-8000-00000000b001'', 3, ''pending'', ''failed'', ''idp_unavailable'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_tolak('A32-T14 NEG pemilik pun ditolak (trigger, bukan hak)', 'rs_migration',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d006'', ''00000000-0000-7000-8000-00000000b001'', 3, ''succeeded'', ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_boleh('A32-T14 niat b002 v1 pending, lalu rejected (jalur sah)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d007'', ''00000000-0000-7000-8000-00000000b002'', 1, NULL, ''pending'', NULL, ''system'', ''00000000-0000-7000-8000-00000000c001''), (''00000000-0000-7000-8000-00000000d008'', ''00000000-0000-7000-8000-00000000b002'', 2, ''pending'', ''rejected'', ''idp_conflict'', ''system'', ''00000000-0000-7000-8000-00000000c001'')', 2);
SELECT pg_temp.uji_tolak('A32-T14 NEG H-replay: rejected -> pending', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d009'', ''00000000-0000-7000-8000-00000000b002'', 3, ''rejected'', ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_boleh('A32-T14 niat b00b disable_user dengan riwayat v1 pending lalu failed (jalur sah)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b00b'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''disable_user'', ''account_deactivation'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_boleh('A32-T14 riwayat b00b v1 pending, v2 failed', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d00a'', ''00000000-0000-7000-8000-00000000b00b'', 1, NULL, ''pending'', NULL, ''system'', ''00000000-0000-7000-8000-00000000c001''), (''00000000-0000-7000-8000-00000000d00b'', ''00000000-0000-7000-8000-00000000b00b'', 2, ''pending'', ''failed'', ''idp_unavailable'', ''system'', ''00000000-0000-7000-8000-00000000c001'')', 2);
SELECT pg_temp.uji_tolak('A32-T14 NEG H-replay: failed -> succeeded', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d00c'', ''00000000-0000-7000-8000-00000000b00b'', 3, ''failed'', ''succeeded'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_boleh('A32-T14 niat b00c disable_user dengan riwayat v1 pending saja', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b00c'', ''00000000-0000-7000-8000-00000000a010'', ''korporat'', ''disable_user'', ''account_deactivation'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_boleh('A32-T14 riwayat b00c v1 pending', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d00d'', ''00000000-0000-7000-8000-00000000b00c'', 1, NULL, ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG from_status terminal walau riwayat belum terminal (succeeded -> pending)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d00e'', ''00000000-0000-7000-8000-00000000b00c'', 2, ''succeeded'', ''pending'', ''system'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', '^ck_idp_intent_event_terminal_final:');
SELECT pg_temp.uji_boleh('A32-T14 niat b00c pending -> succeeded tetap boleh sesudah penolakan', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-00000000d00e'', ''00000000-0000-7000-8000-00000000b00c'', 2, ''pending'', ''succeeded'', ''system'', ''00000000-0000-7000-8000-00000000c001'')', 1);
-- A32-T14 perbaikan review B0-B2 (review keamanan K-2, K-3; review DBA S1; KEPUTUSAN-1031): rantai versi ketat.
-- Versi yang sudah ada diserahkan ke UQ/ON CONFLICT (AB-36), selain itu versi = max+1 dan from_status = to_status
-- pendahulu; event pertama versi 1. Konkurensi lintas koneksi diuji apps/rs-backend/tests/identity_intent_history.rs.
SELECT pg_temp.uji_boleh('A32-T14 ON CONFLICT DO NOTHING atas versi yang sudah ada sesudah terminal (b001 v2): 0 baris, bukan 23514 (AB-36 Lost)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d010', '00000000-0000-7000-8000-00000000b001', 2, 'pending', 'failed', 'idp_unavailable', 'system', '00000000-0000-7000-8000-00000000c001')
       ON CONFLICT ON CONSTRAINT uq_idp_intent_event_intent_id_version DO NOTHING$q$, 0);
SELECT pg_temp.uji_tolak('A32-T14 NEG INSERT biasa atas versi yang sudah ada sesudah terminal: 23505 UQ, bukan 23514', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d010', '00000000-0000-7000-8000-00000000b001', 2, 'pending', 'failed', 'idp_unavailable', 'system', '00000000-0000-7000-8000-00000000c001')$q$,
  '23505', 'uq_idp_intent_event_intent_id_version');
SELECT pg_temp.uji_boleh('A32-T14 niat b00d disable_user tanpa riwayat', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000b00d', '00000000-0000-7000-8000-00000000a010', 'korporat', 'disable_user', 'account_deactivation', '00000000-0000-7000-8000-00000000c001')$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG event pertama bukan versi 1 (rantai versi)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d011', '00000000-0000-7000-8000-00000000b00d', 2, 'pending', 'pending', 'system', '00000000-0000-7000-8000-00000000c001')$q$,
  '23514', '^ck_idp_intent_event_version_chain:');
SELECT pg_temp.uji_boleh('A32-T14 riwayat b00d v1 pending', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d011', '00000000-0000-7000-8000-00000000b00d', 1, NULL, 'pending', 'system', '00000000-0000-7000-8000-00000000c001')$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG versi melompat (v1 -> v3, rs_api)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d012', '00000000-0000-7000-8000-00000000b00d', 3, 'pending', 'succeeded', 'system', '00000000-0000-7000-8000-00000000c001')$q$,
  '23514', '^ck_idp_intent_event_version_chain:');
SELECT pg_temp.uji_tolak('A32-T14 NEG versi melompat oleh pemilik (trigger, bukan hak)', 'rs_migration',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d012', '00000000-0000-7000-8000-00000000b00d', 3, 'pending', 'succeeded', 'system', '00000000-0000-7000-8000-00000000c001')$q$,
  '23514', '^ck_idp_intent_event_version_chain:');
SELECT pg_temp.uji_tolak('A32-T14 NEG from_status palsu (bukan to_status pendahulu, rs_worker)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d012', '00000000-0000-7000-8000-00000000b00d', 2, 'approved', 'succeeded', 'system', '00000000-0000-7000-8000-00000000c001')$q$,
  '23514', '^ck_idp_intent_event_version_chain:');
-- Catatan (review kode B0-B2 ulang R3): VALUES banyak baris ini bergantung pada urutan pemrosesan baris oleh
-- PostgreSQL; trigger BEFORE baris v3 melihat v2 karena v2 diproses lebih dulu di perintah yang sama, dan urutan itu
-- tidak dijamin dokumentasi (SRC-1730: "the ordering of these change events is not in general predictable"). Bila
-- urutan berubah, v3 ditolak ck_idp_intent_event_version_chain (gagal-tertutup), dan test ini perlu dipecah per baris.
SELECT pg_temp.uji_boleh('A32-T14 riwayat b00d v2, v3 pending (rantai sah, satu pernyataan)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_status_event (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-00000000d012', '00000000-0000-7000-8000-00000000b00d', 2, 'pending', 'pending', 'system', '00000000-0000-7000-8000-00000000c001'),
              ('00000000-0000-7000-8000-00000000d013', '00000000-0000-7000-8000-00000000b00d', 3, 'pending', 'pending', 'system', '00000000-0000-7000-8000-00000000c001')$q$, 2);
-- A32-T14 perbaikan review B0-B2 (review keamanan K-1, KEPUTUSAN-1032): proyeksi hanya maju satu versi dari status
-- non-terminal dan tidak berpindah niat. Setiap UPDATE NEG di bawah lolos FK komposit (riwayat versi sasaran ada),
-- jadi hanya trigger yang menolak. b001 sudah succeeded v2 (di atas).
SELECT pg_temp.uji_nol('A32-T14 trigger proyeksi maju saja: BEFORE UPDATE FOR EACH ROW, aktif, tanpa argumen, fungsi app.fn_idp_intent_state_forward_only (KEPUTUSAN-1032)',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.idp_provisioning_intent_state'::regclass AND g.tgname = 'tg_idp_intent_state_forward_only'
       AND g.tgenabled = 'O' AND g.tgtype = 19 AND g.tgnargs = 0
       AND g.tgfoid = to_regprocedure('app.fn_idp_intent_state_forward_only()'))));
SELECT pg_temp.uji_nol('A32-T14 fungsi proyeksi maju saja: plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'fungsi tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure('app.fn_idp_intent_state_forward_only()')
       AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
       AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi b001 succeeded v2 kembali ke pending v1 (rs_api)', 'rs_api',
  $q$UPDATE app.idp_provisioning_intent_state SET status = 'pending', version = 1 WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b001'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi b001 succeeded v2 kembali ke pending v1 (pemilik; trigger, bukan hak)', 'rs_migration',
  $q$UPDATE app.idp_provisioning_intent_state SET status = 'pending', version = 1 WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b001'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
SELECT pg_temp.uji_boleh('A32-T14 proyeksi b00d v1 pending', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent_state (idp_provisioning_intent_id, status, version) VALUES ('00000000-0000-7000-8000-00000000b00d', 'pending', 1)$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi melompat v1 -> v3 (rs_api)', 'rs_api',
  $q$UPDATE app.idp_provisioning_intent_state SET version = 3 WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00d'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi versi tidak naik (rs_worker)', 'rs_worker',
  $q$UPDATE app.idp_provisioning_intent_state SET updated_at = now() WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00d'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi berpindah niat (b00d -> b00c v2 succeeded, rs_api)', 'rs_api',
  $q$UPDATE app.idp_provisioning_intent_state SET idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00c', status = 'succeeded', version = 2 WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00d'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi berpindah niat (pemilik)', 'rs_migration',
  $q$UPDATE app.idp_provisioning_intent_state SET idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00c', status = 'succeeded', version = 2 WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00d'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
SELECT pg_temp.uji_boleh('A32-T14 jalur project() tetap: b00d v1 -> v2 (rs_worker)', 'rs_worker',
  $q$UPDATE app.idp_provisioning_intent_state SET status = 'pending', version = 2, updated_at = now() WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00d' AND version = 1$q$, 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG K-1: proyeksi mundur v2 -> v1 (rs_api)', 'rs_api',
  $q$UPDATE app.idp_provisioning_intent_state SET version = 1 WHERE idp_provisioning_intent_id = '00000000-0000-7000-8000-00000000b00d'$q$,
  '23514', '^ck_idp_intent_state_forward_only:');
-- A32-T14 B2 (KEPUTUSAN-1023, review keamanan S-4): alasan pencabutan sesudah reset faktor WhatsApp.
SELECT pg_temp.uji_boleh('A32-T14 rs_worker mencatat pencabutan sesi alasan factor_reset', 'rs_worker',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-00000000c003'', ''00000000-0000-7000-8000-00000000a002'', ''sid-3'', ''factor_reset'', now() + interval ''6 minutes'')', 1);
SELECT pg_temp.uji_tolak('A32-T14 NEG alasan pencabutan tak dikenal (factor_changed)', 'rs_worker',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-00000000c004'', ''00000000-0000-7000-8000-00000000a002'', ''sid-4'', ''factor_changed'', now() + interval ''6 minutes'')',
  '23514', 'ck_session_revocation_reason_code');
-- A32-T14 B5b (KEPUTUSAN-1191, TD-259): tiket penerimaan batas harian reset; created_at pemanggil diabaikan (jam server),
-- satu tiket per niat, niat tidak dikenal ditolak FK, dan tiket tidak dapat diubah atau dihapus (juga oleh pemilik).
SELECT pg_temp.uji_boleh('A32-T14 rs_worker menyisipkan tiket penerimaan reset niat b001 (created_at 2020 diabaikan)', 'rs_worker',
  $q$INSERT INTO app.idp_wa_reset_admission (id, created_at, intent_id) VALUES ('00000000-0000-7000-8000-00000000d001', '2020-01-01 00:00:00+00', '00000000-0000-7000-8000-00000000b001')$q$, 1);
SELECT pg_temp.uji_nol('A32-T14 created_at tiket penerimaan = jam server',
  ARRAY(SELECT 'created_at bukan now()' FROM app.idp_wa_reset_admission
         WHERE id = '00000000-0000-7000-8000-00000000d001' AND created_at <> now()));
SELECT pg_temp.uji_tolak('A32-T14 NEG tiket kedua untuk niat yang sama (23505)', 'rs_api',
  $q$INSERT INTO app.idp_wa_reset_admission (id, intent_id) VALUES ('00000000-0000-7000-8000-00000000d002', '00000000-0000-7000-8000-00000000b001')$q$,
  '23505', 'uq_idp_reset_admission_intent_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG tiket untuk niat tidak dikenal (23503)', 'rs_api',
  $q$INSERT INTO app.idp_wa_reset_admission (id, intent_id) VALUES ('00000000-0000-7000-8000-00000000d003', '00000000-0000-7000-8000-00000000dfff')$q$,
  '23503', 'fk_idp_reset_admission_intent_id');
SELECT pg_temp.uji_tolak('A32-T14 NEG tiket dimundurkan (UPDATE, pemilik; trigger, bukan hak)', 'rs_migration',
  $q$UPDATE app.idp_wa_reset_admission SET created_at = now() - interval '25 hours'$q$,
  '42501', 'immutable_violation');
SELECT pg_temp.uji_tolak('A32-T14 NEG tiket dihapus (DELETE, pemilik)', 'rs_migration',
  $q$DELETE FROM app.idp_wa_reset_admission$q$,
  '42501', 'immutable_violation');
-- CR-048 B48-T5 (KEPUTUSAN-1352): penyangga nomor. api menyisipkan, worker membaca dan menghapus; tidak ada UPDATE
-- untuk siapa pun selain pemilik; bentuk ciphertext Transit, versi kunci, dan masa berlaku dijaga CHECK.
SELECT pg_temp.uji_boleh('B48-T5 rs_api menyisipkan penyangga nomor niat b001', 'rs_api',
  $q$INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) VALUES ('00000000-0000-7000-8000-00000000e001', '00000000-0000-7000-8000-00000000b001', 'vault:v1:c2ludGV0aXM=', 1, now() + interval '48 hours')$q$, 1);
SELECT pg_temp.uji_tolak('B48-T5 NEG penyangga kedua untuk niat yang sama (23505)', 'rs_api',
  $q$INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) VALUES ('00000000-0000-7000-8000-00000000e002', '00000000-0000-7000-8000-00000000b001', 'vault:v1:eA==', 1, now() + interval '48 hours')$q$,
  '23505', 'uq_idp_phone_pending_intent_id');
SELECT pg_temp.uji_tolak('B48-T5 NEG niat tidak dikenal (23503)', 'rs_api',
  $q$INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) VALUES ('00000000-0000-7000-8000-00000000e003', '00000000-0000-7000-8000-00000000efff', 'vault:v1:eA==', 1, now() + interval '48 hours')$q$,
  '23503', 'fk_idp_phone_pending_intent_id');
SELECT pg_temp.uji_tolak('B48-T5 NEG nomor terbuka, bukan ciphertext Transit (23514)', 'rs_api',
  $q$INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) VALUES ('00000000-0000-7000-8000-00000000e004', '00000000-0000-7000-8000-00000000b002', '+6281200000000', 1, now() + interval '48 hours')$q$,
  '23514', 'ck_idp_phone_pending_ciphertext');
SELECT pg_temp.uji_tolak('B48-T5 NEG versi kunci 0 (23514)', 'rs_api',
  $q$INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) VALUES ('00000000-0000-7000-8000-00000000e005', '00000000-0000-7000-8000-00000000b002', 'vault:v1:eA==', 0, now() + interval '48 hours')$q$,
  '23514', 'ck_idp_phone_pending_key_version');
SELECT pg_temp.uji_tolak('B48-T5 NEG kedaluwarsa tidak sesudah dibuat (23514)', 'rs_api',
  $q$INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) VALUES ('00000000-0000-7000-8000-00000000e006', '00000000-0000-7000-8000-00000000b002', 'vault:v1:eA==', 1, now())$q$,
  '23514', 'ck_idp_phone_pending_expires_at');
SELECT pg_temp.uji_tolak('B48-T5 NEG rs_api mengubah penyangga (tanpa hak UPDATE)', 'rs_api',
  $q$UPDATE app.idp_phone_pending SET expires_at = now() + interval '30 days'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('B48-T5 NEG rs_worker mengubah penyangga (tanpa hak UPDATE)', 'rs_worker',
  $q$UPDATE app.idp_phone_pending SET intent_id = '00000000-0000-7000-8000-00000000b002'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('B48-T5 NEG pekerja privasi membaca penyangga (tanpa hak)', 'rs_privacy_worker_login',
  $q$SELECT count(*) FROM app.idp_phone_pending$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_boleh('B48-T5 rs_worker menghapus penyangga sesudah dipakai', 'rs_worker',
  $q$DELETE FROM app.idp_phone_pending WHERE intent_id = '00000000-0000-7000-8000-00000000b001'$q$, 1);

-- F1-T57 (migrasi 20261207900000, DD A1.10-A1.13; ADR-030 amandemen 2026-12-07 Diusulkan): ubah email pasien.
SELECT pg_temp.uji_nol('F1-T57 tabel ubah email: komentar kelas O modul identitas, hak persis rs_app S,I,D (tanpa UPDATE)',
  ARRAY(SELECT format('%s: komentar %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM unnest(ARRAY['app.email_change_request','app.email_change_token','app.email_change_confirmation','app.email_change_notice']) t
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM 'class:O module:identitas'
        UNION ALL
        SELECT format('%s: hak %s', t, h) FROM (
          SELECT t, (SELECT coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type, ',' ORDER BY pg_get_userbyid(a.grantee) || ':' || a.privilege_type), '')
                       FROM pg_class c, aclexplode(c.relacl) a WHERE c.oid = t::regclass AND a.grantee <> c.relowner) AS h
            FROM unnest(ARRAY['app.email_change_request','app.email_change_token','app.email_change_confirmation','app.email_change_notice']) t) q
         WHERE h <> 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT'));
SELECT pg_temp.uji_nol('F1-T57 trigger: jam server hanya di pengajuan dan konfirmasi; token dan pemberitahuan tanpa trigger',
  ARRAY(SELECT format('%s: trigger %s', t, coalesce(g, '<kosong>')) FROM (
          SELECT t, e, (SELECT string_agg(tgname::text, ',' ORDER BY tgname) FROM pg_trigger
                         WHERE tgrelid = t::regclass AND NOT tgisinternal) AS g
            FROM (VALUES ('app.email_change_request', 'tg_email_change_request_server_time'),
                         ('app.email_change_confirmation', 'tg_email_change_confirmation_server_time'),
                         ('app.email_change_token', NULL), ('app.email_change_notice', NULL)) v(t, e)) q
         WHERE g IS DISTINCT FROM e
        UNION ALL
        SELECT 'trigger jam server tidak sesuai: ' || tgname FROM pg_trigger
         WHERE tgname IN ('tg_email_change_request_server_time', 'tg_email_change_confirmation_server_time')
           AND NOT (tgenabled = 'O' AND tgtype = 7 AND tgnargs = 0 AND tgfoid = to_regprocedure('app.fn_email_change_server_time()'))
        UNION ALL
        SELECT 'fungsi jam server tidak sesuai' WHERE NOT EXISTS (
          SELECT 1 FROM pg_proc p
           WHERE p.oid = to_regprocedure('app.fn_email_change_server_time()')
             AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
             AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
             AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_nol('F1-T57 email_change_request: index persis pk, uq (id, account_id), ix (account_id, created_at), ix created_at (penyapu retensi)',
  ARRAY(SELECT pg_temp.uji_indeks('app.email_change_request', ARRAY[
    'CREATE UNIQUE INDEX pk_email_change_request ON app.email_change_request USING btree (id)',
    'CREATE UNIQUE INDEX uq_email_change_request_id_account_id ON app.email_change_request USING btree (id, account_id)',
    'CREATE INDEX ix_email_change_request_account_id_created_at ON app.email_change_request USING btree (account_id, created_at)',
    'CREATE INDEX ix_email_change_request_created_at ON app.email_change_request USING btree (created_at)'])));
SELECT pg_temp.uji_nol('F1-T57 email_change_token: index persis pk, uq token_hash, ix request_id',
  ARRAY(SELECT pg_temp.uji_indeks('app.email_change_token', ARRAY[
    'CREATE UNIQUE INDEX pk_email_change_token ON app.email_change_token USING btree (id)',
    'CREATE UNIQUE INDEX uq_email_change_token_token_hash ON app.email_change_token USING btree (token_hash)',
    'CREATE INDEX ix_email_change_token_request_id ON app.email_change_token USING btree (request_id)'])));
SELECT pg_temp.uji_nol('F1-T57 email_change_confirmation: index persis pk, uq request_id, uq intent_id; FK komposit ke pengajuan dan niat',
  ARRAY(SELECT pg_temp.uji_indeks('app.email_change_confirmation', ARRAY[
    'CREATE UNIQUE INDEX pk_email_change_confirmation ON app.email_change_confirmation USING btree (id)',
    'CREATE UNIQUE INDEX uq_email_change_confirmation_request_id ON app.email_change_confirmation USING btree (request_id)',
    'CREATE UNIQUE INDEX uq_email_change_confirmation_intent_id ON app.email_change_confirmation USING btree (intent_id)'])
        UNION ALL
        SELECT 'FK ' || e FROM unnest(ARRAY[
          'FOREIGN KEY (request_id, account_id) REFERENCES app.email_change_request(id, account_id)',
          'FOREIGN KEY (intent_id, account_id) REFERENCES app.idp_provisioning_intent(id, account_id)']) e
         WHERE NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'app.email_change_confirmation'::regclass
                              AND contype = 'f' AND pg_get_constraintdef(oid) = e)));
SELECT pg_temp.uji_nol('F1-T57 email_change_notice: index persis pk, uq confirmation_id',
  ARRAY(SELECT pg_temp.uji_indeks('app.email_change_notice', ARRAY[
    'CREATE UNIQUE INDEX pk_email_change_notice ON app.email_change_notice USING btree (id)',
    'CREATE UNIQUE INDEX uq_email_change_notice_confirmation_id ON app.email_change_notice USING btree (confirmation_id)'])));
-- Perilaku. Akun pasien a002 (aktif) ada di awal berkas.
SELECT pg_temp.uji_boleh('F1-T57 rs_api mencatat pengajuan (created_at 2020 diabaikan: jam server)', 'rs_api',
  $q$INSERT INTO app.email_change_request (id, created_at, account_id, new_email, delivery, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec001', '2020-01-01 00:00:00+00', '00000000-0000-7000-8000-00000000a002', 'baru@contoh.invalid', 'link', '00000000-0000-7000-8000-0000000ec0ff')$q$, 1);
SELECT pg_temp.uji_nol('F1-T57 created_at pengajuan = jam server',
  ARRAY(SELECT 'created_at bukan now()' FROM app.email_change_request
         WHERE id = '00000000-0000-7000-8000-0000000ec001' AND created_at <> now()));
SELECT pg_temp.uji_tolak('F1-T57 NEG email huruf besar (23514)', 'rs_api',
  $q$INSERT INTO app.email_change_request (id, account_id, new_email, delivery, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec002', '00000000-0000-7000-8000-00000000a002', 'Baru@contoh.invalid', 'link', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_email_change_request_new_email');
SELECT pg_temp.uji_tolak('F1-T57 NEG delivery di luar daftar (23514)', 'rs_api',
  $q$INSERT INTO app.email_change_request (id, account_id, new_email, delivery, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec002', '00000000-0000-7000-8000-00000000a002', 'baru@contoh.invalid', 'sms', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_email_change_request_delivery');
-- Review DBA US-105 B1 a: alamat hanya untuk pengajuan tautan; alamat milik akun lain tidak disimpan.
SELECT pg_temp.uji_boleh('F1-T57 rs_api mencatat pengajuan address_taken tanpa alamat', 'rs_api',
  $q$INSERT INTO app.email_change_request (id, account_id, new_email, delivery, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec003', '00000000-0000-7000-8000-00000000a002', NULL, 'address_taken', '00000000-0000-7000-8000-0000000ec0ff')$q$, 1);
SELECT pg_temp.uji_tolak('F1-T57 NEG pengajuan address_taken menyimpan alamat (23514)', 'rs_api',
  $q$INSERT INTO app.email_change_request (id, account_id, new_email, delivery, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec004', '00000000-0000-7000-8000-00000000a002', 'milik-orang@contoh.invalid', 'address_taken', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_email_change_request_delivery_new_email');
SELECT pg_temp.uji_tolak('F1-T57 NEG pengajuan tautan tanpa alamat (23514)', 'rs_api',
  $q$INSERT INTO app.email_change_request (id, account_id, new_email, delivery, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec005', '00000000-0000-7000-8000-00000000a002', NULL, 'link', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_email_change_request_delivery_new_email');
SELECT pg_temp.uji_tolak('F1-T57 NEG rs_api mengubah pengajuan (tanpa hak UPDATE)', 'rs_api',
  $q$UPDATE app.email_change_request SET new_email = 'lain@contoh.invalid'$q$, '42501', 'permission denied');
SELECT pg_temp.uji_tolak('F1-T57 NEG rs_worker memundurkan created_at pengajuan (tanpa hak UPDATE)', 'rs_worker',
  $q$UPDATE app.email_change_request SET created_at = now() - interval '1 hour'$q$, '42501', 'permission denied');
SELECT pg_temp.uji_boleh('F1-T57 rs_worker mencatat hash token 32 byte', 'rs_worker',
  $q$INSERT INTO app.email_change_token (id, request_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000ec101', '00000000-0000-7000-8000-0000000ec001', decode(repeat('ab', 32), 'hex'))$q$, 1);
SELECT pg_temp.uji_tolak('F1-T57 NEG hash token bukan 32 byte (23514)', 'rs_worker',
  $q$INSERT INTO app.email_change_token (id, request_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000ec102', '00000000-0000-7000-8000-0000000ec001', decode('abcd', 'hex'))$q$,
  '23514', 'ck_email_change_token_token_hash');
SELECT pg_temp.uji_tolak('F1-T57 NEG hash token kembar (23505)', 'rs_worker',
  $q$INSERT INTO app.email_change_token (id, request_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000ec103', '00000000-0000-7000-8000-0000000ec001', decode(repeat('ab', 32), 'hex'))$q$,
  '23505', 'uq_email_change_token_token_hash');
SELECT pg_temp.uji_tolak('F1-T57 NEG rs_api mengganti hash token (tanpa hak UPDATE)', 'rs_api',
  $q$UPDATE app.email_change_token SET token_hash = decode(repeat('cd', 32), 'hex')$q$, '42501', 'permission denied');
SELECT pg_temp.uji_boleh('F1-T57 niat update_email realm pasien tujuan email_change', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec201', '00000000-0000-7000-8000-00000000a002', 'pasien', 'update_email', 'email_change', '00000000-0000-7000-8000-0000000ec0ff')$q$, 1);
SELECT pg_temp.uji_tolak('F1-T57 NEG niat update_email dengan tujuan lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec202', '00000000-0000-7000-8000-00000000a002', 'pasien', 'update_email', 'session_revocation', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('F1-T57 NEG niat email_change di realm korporat (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec203', '00000000-0000-7000-8000-00000000a010', 'korporat', 'update_email', 'email_change', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('F1-T57 NEG niat update_email dengan niat asal (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec204', '00000000-0000-7000-8000-00000000a002', 'pasien', 'update_email', 'email_change', '00000000-0000-7000-8000-0000000ec201', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');
-- Niat lanjutan end_other_sessions (review keamanan US-105 BLOKIR-1 b): tujuan email_change, niat asal wajib.
SELECT pg_temp.uji_boleh('F1-T57 niat end_other_sessions dengan niat asal update_email', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec205', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_other_sessions', 'email_change', '00000000-0000-7000-8000-0000000ec201', '00000000-0000-7000-8000-0000000ec0ff')$q$, 1);
SELECT pg_temp.uji_tolak('F1-T57 NEG niat end_other_sessions kedua untuk niat asal yang sama (23505)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec208', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_other_sessions', 'email_change', '00000000-0000-7000-8000-0000000ec201', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23505', 'uqp_idp_intent_origin_intent_id_end_other_sessions');
SELECT pg_temp.uji_tolak('F1-T57 NEG niat end_other_sessions tanpa niat asal (23514)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec206', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_other_sessions', 'email_change', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');
SELECT pg_temp.uji_tolak('F1-T57 NEG niat end_other_sessions tujuan lain (23514)', 'rs_worker',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec207', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_other_sessions', 'session_revocation', NULL, '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
-- Sebelum konfirmasi sah: sesudahnya UQ(request_id) menolak lebih dulu (23505) dan FK tidak teruji.
SELECT pg_temp.uji_tolak('F1-T57 NEG konfirmasi pengajuan akun lain (FK komposit, 23503)', 'rs_api',
  $q$INSERT INTO app.email_change_confirmation (id, request_id, account_id, intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec303', '00000000-0000-7000-8000-0000000ec001', '00000000-0000-7000-8000-00000000a010', '00000000-0000-7000-8000-0000000ec201', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23503', 'fk_email_change_confirmation_');
SELECT pg_temp.uji_boleh('F1-T57 rs_api mencatat konfirmasi (sesi yang dipertahankan)', 'rs_api',
  $q$INSERT INTO app.email_change_confirmation (id, request_id, account_id, intent_id, keep_session_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec301', '00000000-0000-7000-8000-0000000ec001', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000ec201', 'b1c2d3e4-sesi', '00000000-0000-7000-8000-0000000ec0ff')$q$, 1);
SELECT pg_temp.uji_tolak('F1-T57 NEG konfirmasi kedua untuk pengajuan yang sama: sekali pakai (23505)', 'rs_api',
  $q$INSERT INTO app.email_change_confirmation (id, request_id, account_id, intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec302', '00000000-0000-7000-8000-0000000ec001', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000ec201', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23505', 'uq_email_change_confirmation_');
SELECT pg_temp.uji_tolak('F1-T57 NEG ID sesi berisi karakter di luar pola (23514)', 'rs_api',
  $q$INSERT INTO app.email_change_confirmation (id, request_id, account_id, intent_id, keep_session_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000ec304', '00000000-0000-7000-8000-0000000ec001', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000ec201', 'sesi; DROP', '00000000-0000-7000-8000-0000000ec0ff')$q$,
  '23514', 'ck_email_change_confirmation_keep_session_id');
SELECT pg_temp.uji_boleh('F1-T57 rs_worker mencatat alamat lama yang diberi tahu', 'rs_worker',
  $q$INSERT INTO app.email_change_notice (id, confirmation_id, previous_email) VALUES ('00000000-0000-7000-8000-0000000ec401', '00000000-0000-7000-8000-0000000ec301', 'pasien1@contoh.invalid')$q$, 1);
SELECT pg_temp.uji_boleh('F1-T57 rs_worker mencatat pencabutan sesi alasan email_changed', 'rs_worker',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-0000000ec501'', ''00000000-0000-7000-8000-00000000a002'', ''sid-ec-1'', ''email_changed'', now() + interval ''6 minutes'')', 1);
SELECT pg_temp.uji_tolak('F1-T57 NEG pekerja privasi membaca pengajuan (belum diberi hak)', 'rs_privacy_worker_login',
  $q$SELECT count(*) FROM app.email_change_request$q$, '42501', 'permission denied');

-- US-208 TD-102 (migrasi 20261210600000; ADR-030 langkah 5): undangan admin lewat worker IdP, realm `admin` saja.
SELECT pg_temp.uji_boleh('US-208 akun admin pending_provisioning tanpa idp_subject', 'rs_api',
  'INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES (''00000000-0000-7000-8000-00000000a020'', ''rs_admin'', ''admin'', NULL, ''admin-baru@contoh.invalid'', ''pending_provisioning'', now(), ''Admin Baru Sintetis'')', 1);
SELECT pg_temp.uji_boleh('US-208 rs_api INSERT niat create_user (admin_invitation, admin)', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b020'', ''00000000-0000-7000-8000-00000000a020'', ''admin'', ''create_user'', ''admin_invitation'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_boleh('US-208 rs_api INSERT niat send_activation (admin_invitation, admin) dengan niat asal', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b021'', ''00000000-0000-7000-8000-00000000a020'', ''admin'', ''send_activation'', ''admin_invitation'', ''00000000-0000-7000-8000-00000000b020'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_tolak('US-208 NEG admin_invitation di realm korporat', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b022'', ''00000000-0000-7000-8000-00000000a011'', ''korporat'', ''create_user'', ''admin_invitation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('US-208 NEG admin_invitation untuk operasi selain create_user/send_activation', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b023'', ''00000000-0000-7000-8000-00000000a020'', ''admin'', ''disable_user'', ''admin_invitation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose');

-- US-208 TD-653 (migrasi 20261211500000): pembatalan undangan admin = delete_orphan realm `admin` dengan niat asal.
SELECT pg_temp.uji_boleh('TD-653 rs_api INSERT niat delete_orphan (admin_invitation_cancellation, admin) dengan niat asal', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b024'', ''00000000-0000-7000-8000-00000000a020'', ''admin'', ''delete_orphan'', ''admin_invitation_cancellation'', ''00000000-0000-7000-8000-00000000b020'', ''00000000-0000-7000-8000-00000000c001'')', 1);
SELECT pg_temp.uji_tolak('TD-653 NEG admin_invitation_cancellation di realm korporat', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b025'', ''00000000-0000-7000-8000-00000000a011'', ''korporat'', ''delete_orphan'', ''admin_invitation_cancellation'', ''00000000-0000-7000-8000-00000000b020'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('TD-653 NEG admin_invitation_cancellation untuk operasi selain delete_orphan', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b026'', ''00000000-0000-7000-8000-00000000a020'', ''admin'', ''disable_user'', ''admin_invitation_cancellation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('TD-653 NEG admin_invitation_cancellation tanpa niat asal', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-00000000b027'', ''00000000-0000-7000-8000-00000000a020'', ''admin'', ''delete_orphan'', ''admin_invitation_cancellation'', ''00000000-0000-7000-8000-00000000c001'')',
  '23514', 'ck_idp_provisioning_intent_origin');
-- US-110 bagian pasien (migrasi 20261213100000; ADR-030 amandemen 2026-12-13): sesi aktif lewat worker IdP.
SELECT pg_temp.uji_nol('US-110 idp_session_request dan idp_session_list_entry: komentar kelas O modul identitas, index persis',
  ARRAY(SELECT x FROM (
    SELECT 'komentar ' || t || ': ' || coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>') AS x
      FROM unnest(ARRAY['app.idp_session_request','app.idp_session_list_entry']) t
     WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM 'class:O module:identitas'
    UNION ALL
    SELECT pg_temp.uji_indeks('app.idp_session_request', ARRAY[
      'CREATE UNIQUE INDEX pk_idp_session_request ON app.idp_session_request USING btree (id)',
      'CREATE UNIQUE INDEX uq_idp_session_request_intent_id ON app.idp_session_request USING btree (intent_id)',
      'CREATE INDEX ix_idp_session_request_account_id_created_at ON app.idp_session_request USING btree (account_id, created_at)',
      'CREATE INDEX ix_idp_session_request_created_at ON app.idp_session_request USING btree (created_at)'])
    UNION ALL
    SELECT pg_temp.uji_indeks('app.idp_session_list_entry', ARRAY[
      'CREATE UNIQUE INDEX pk_idp_session_list_entry ON app.idp_session_list_entry USING btree (id)',
      'CREATE UNIQUE INDEX uq_idp_session_list_entry_request_id_idp_session_id ON app.idp_session_list_entry USING btree (request_id, idp_session_id)'])
  ) q));
SELECT pg_temp.uji_boleh('US-110 rs_api INSERT niat list_sessions (user_request, pasien) tanpa niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f1101', '00000000-0000-7000-8000-00000000a002', 'pasien', 'list_sessions', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$, 1);
SELECT pg_temp.uji_boleh('US-110 rs_api INSERT niat end_session (user_request, pasien)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f1102', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_session', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$, 1);
SELECT pg_temp.uji_boleh('US-110 rs_api INSERT niat end_other_sessions (user_request) tanpa niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f1103', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_other_sessions', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$, 1);
SELECT pg_temp.uji_tolak('US-110 NEG user_request di realm korporat (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f1104', '00000000-0000-7000-8000-00000000a010', 'korporat', 'list_sessions', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_boleh('US-110 Back Office rs_api INSERT niat list_sessions (user_request, admin) (migrasi 20261225430000)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f11a1', '00000000-0000-7000-8000-00000000a001', 'admin', 'list_sessions', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$, 1);
SELECT pg_temp.uji_boleh('US-110 Back Office rs_api INSERT niat end_other_sessions (user_request, admin) tanpa niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f11a2', '00000000-0000-7000-8000-00000000a001', 'admin', 'end_other_sessions', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$, 1);
SELECT pg_temp.uji_tolak('US-110 NEG user_request di realm nakes (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f11a3', '00000000-0000-7000-8000-00000000a006', 'nakes', 'end_session', 'user_request', '00000000-0000-7000-8000-0000000f11ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('US-110 NEG tujuan pasien lain tetap realm pasien saja: email_change di realm admin (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f11a4', '00000000-0000-7000-8000-00000000a001', 'admin', 'update_email', 'email_change', '00000000-0000-7000-8000-0000000f11ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('US-110 NEG end_session dengan tujuan lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f1105', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_session', 'email_change', '00000000-0000-7000-8000-0000000f11ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('US-110 NEG end_other_sessions user_request dengan niat asal (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f1106', '00000000-0000-7000-8000-00000000a002', 'pasien', 'end_other_sessions', 'user_request', '00000000-0000-7000-8000-0000000f1101', '00000000-0000-7000-8000-0000000f11ff')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');
SELECT pg_temp.uji_boleh('US-110 rs_api mencatat permintaan daftar sesi', 'rs_api',
  $q$INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id) VALUES ('00000000-0000-7000-8000-0000000f1201', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000f1101', 'sesi-uji')$q$, 1);
SELECT pg_temp.uji_tolak('US-110 NEG permintaan untuk niat akun lain (FK komposit, 23503)', 'rs_api',
  $q$INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id) VALUES ('00000000-0000-7000-8000-0000000f1202', '00000000-0000-7000-8000-00000000a010', '00000000-0000-7000-8000-0000000f1102', 'sesi-uji')$q$,
  '23503', 'fk_idp_session_request_intent_id_account_id');
SELECT pg_temp.uji_tolak('US-110 NEG sasaran sama dengan sesi pemohon (23514)', 'rs_api',
  $q$INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id, target_session_id) VALUES ('00000000-0000-7000-8000-0000000f1203', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000f1102', 'sesi-uji', 'sesi-uji')$q$,
  '23514', 'ck_idp_session_request_target_session_id');
SELECT pg_temp.uji_tolak('US-110 NEG ID sesi di luar pola (23514)', 'rs_api',
  $q$INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id, target_session_id) VALUES ('00000000-0000-7000-8000-0000000f1204', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000f1102', 'sesi-uji', 'sesi; DROP')$q$,
  '23514', 'ck_idp_session_request_target_session_id');
SELECT pg_temp.uji_tolak('US-110 NEG permintaan kedua untuk niat yang sama (23505)', 'rs_api',
  $q$INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id) VALUES ('00000000-0000-7000-8000-0000000f1205', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000f1101', 'sesi-uji')$q$,
  '23505', 'uq_idp_session_request_intent_id');
SELECT pg_temp.uji_boleh('US-110 rs_worker menulis entri potret', 'rs_worker',
  $q$INSERT INTO app.idp_session_list_entry (id, request_id, idp_session_id, ip_address, started_at, last_access_at, client_ids) VALUES ('00000000-0000-7000-8000-0000000f1301', '00000000-0000-7000-8000-0000000f1201', 'sesi-uji', '203.0.113.9', now(), now(), ARRAY['rs-pasien-mobile'])$q$, 1);
SELECT pg_temp.uji_tolak('US-110 NEG entri ganda per daftar (23505)', 'rs_worker',
  $q$INSERT INTO app.idp_session_list_entry (id, request_id, idp_session_id) VALUES ('00000000-0000-7000-8000-0000000f1302', '00000000-0000-7000-8000-0000000f1201', 'sesi-uji')$q$,
  '23505', 'uq_idp_session_list_entry_request_id_idp_session_id');
SELECT pg_temp.uji_tolak('US-110 NEG pekerja privasi membaca entri potret (belum diberi hak)', 'rs_privacy_worker_login',
  $q$SELECT count(*) FROM app.idp_session_list_entry$q$, '42501', 'permission denied');
-- Review DBA US-110: tanpa UPDATE (created_at jam server hanya saat INSERT; entri tidak boleh berpindah daftar).
SELECT pg_temp.uji_tolak('US-110 NEG rs_api memajukan created_at permintaan (42501)', 'rs_api',
  $q$UPDATE app.idp_session_request SET created_at = now() + interval '1 day' WHERE id = '00000000-0000-7000-8000-0000000f1201'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('US-110 NEG rs_worker memajukan created_at permintaan (42501)', 'rs_worker',
  $q$UPDATE app.idp_session_request SET created_at = now() + interval '1 day' WHERE id = '00000000-0000-7000-8000-0000000f1201'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('US-110 NEG rs_worker memindahkan entri ke daftar lain lewat request_id (42501)', 'rs_worker',
  $q$UPDATE app.idp_session_list_entry SET request_id = '00000000-0000-7000-8000-0000000f1201' WHERE id = '00000000-0000-7000-8000-0000000f1301'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_boleh('US-110 rs_api mencatat pencabutan sesi alasan user_revoke', 'rs_api',
  'INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) VALUES (''00000000-0000-7000-8000-0000000f1401'', ''00000000-0000-7000-8000-00000000a002'', ''sesi-ur-1'', ''user_revoke'', now() + interval ''90 days'')', 1);
SELECT pg_temp.uji_boleh('US-110 rs_worker menghapus entri potret (penyapu)', 'rs_worker',
  $q$DELETE FROM app.idp_session_list_entry WHERE id = '00000000-0000-7000-8000-0000000f1301'$q$, 1);
-- US-207 AC4 (migrasi 20261215000000): niat enable_user hanya bertujuan account_reactivation dan tanpa niat asal.
SELECT pg_temp.uji_boleh('US-207 rs_api INSERT niat enable_user (account_reactivation, pasien) tanpa niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2071', '00000000-0000-7000-8000-00000000a002', 'pasien', 'enable_user', 'account_reactivation', '00000000-0000-7000-8000-0000000f20ff')$q$, 1);
SELECT pg_temp.uji_tolak('US-207 NEG enable_user dengan tujuan lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2072', '00000000-0000-7000-8000-00000000a002', 'pasien', 'enable_user', 'account_deactivation', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('US-207 NEG account_reactivation untuk operasi lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2073', '00000000-0000-7000-8000-00000000a002', 'pasien', 'disable_user', 'account_reactivation', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('US-207 NEG enable_user dengan niat asal (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2074', '00000000-0000-7000-8000-00000000a002', 'pasien', 'enable_user', 'account_reactivation', '00000000-0000-7000-8000-0000000f2071', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');

-- KEPUTUSAN-752/TD-460 (migrasi 20261229200000; ADR-030 amandemen 2026-12-28 Diusulkan): niat sync_wa_phone hanya
-- bertujuan wa_phone_sync, hanya realm pasien, tanpa niat asal.
SELECT pg_temp.uji_boleh('TD-460 rs_api INSERT niat sync_wa_phone (wa_phone_sync, pasien) tanpa niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f7521', '00000000-0000-7000-8000-00000000a002', 'pasien', 'sync_wa_phone', 'wa_phone_sync', '00000000-0000-7000-8000-0000000f75ff')$q$, 1);
SELECT pg_temp.uji_tolak('TD-460 NEG wa_phone_sync di realm korporat (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f7522', '00000000-0000-7000-8000-00000000a010', 'korporat', 'sync_wa_phone', 'wa_phone_sync', '00000000-0000-7000-8000-0000000f75ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('TD-460 NEG sync_wa_phone dengan tujuan lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f7523', '00000000-0000-7000-8000-00000000a002', 'pasien', 'sync_wa_phone', 'reconciliation', '00000000-0000-7000-8000-0000000f75ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('TD-460 NEG wa_phone_sync untuk operasi lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f7524', '00000000-0000-7000-8000-00000000a002', 'pasien', 'logout_user', 'wa_phone_sync', '00000000-0000-7000-8000-0000000f75ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('TD-460 NEG sync_wa_phone dengan niat asal (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f7525', '00000000-0000-7000-8000-00000000a002', 'pasien', 'sync_wa_phone', 'wa_phone_sync', '00000000-0000-7000-8000-0000000f7521', '00000000-0000-7000-8000-0000000f75ff')$q$,
  '23514', 'ck_idp_provisioning_intent_origin');

-- US-207 AC5 (migrasi 20261215300000; ADR-030 amandemen 2026-12-14b Diusulkan): atur ulang verifikasi WhatsApp pasien.
SELECT pg_temp.uji_nol('US-207 AC5 tabel atur ulang: komentar kelas O modul identitas, hak persis rs_app S,I,D (tanpa UPDATE)',
  ARRAY(SELECT format('%s: komentar %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM unnest(ARRAY['app.patient_factor_reset_request','app.patient_factor_reset_token','app.patient_factor_reset_confirmation']) t
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM 'class:O module:identitas'
        UNION ALL
        SELECT format('%s: hak %s', t, h) FROM (
          SELECT t, (SELECT coalesce(string_agg(pg_get_userbyid(a.grantee) || ':' || a.privilege_type, ',' ORDER BY pg_get_userbyid(a.grantee) || ':' || a.privilege_type), '')
                       FROM pg_class c, aclexplode(c.relacl) a WHERE c.oid = t::regclass AND a.grantee <> c.relowner) AS h
            FROM unnest(ARRAY['app.patient_factor_reset_request','app.patient_factor_reset_token','app.patient_factor_reset_confirmation']) t) q
         WHERE h <> 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT'));
SELECT pg_temp.uji_nol('US-207 AC5 trigger: jam server hanya di permintaan dan konfirmasi; token tanpa trigger',
  ARRAY(SELECT format('%s: trigger %s', t, coalesce(g, '<kosong>')) FROM (
          SELECT t, e, (SELECT string_agg(tgname::text, ',' ORDER BY tgname) FROM pg_trigger
                         WHERE tgrelid = t::regclass AND NOT tgisinternal) AS g
            FROM (VALUES ('app.patient_factor_reset_request', 'tg_patient_factor_reset_request_server_time'),
                         ('app.patient_factor_reset_confirmation', 'tg_patient_factor_reset_confirmation_server_time'),
                         ('app.patient_factor_reset_token', NULL)) v(t, e)) q
         WHERE g IS DISTINCT FROM e
        UNION ALL
        SELECT 'trigger jam server tidak sesuai: ' || tgname FROM pg_trigger
         WHERE tgname IN ('tg_patient_factor_reset_request_server_time', 'tg_patient_factor_reset_confirmation_server_time')
           AND NOT (tgenabled = 'O' AND tgtype = 7 AND tgnargs = 0 AND tgfoid = to_regprocedure('app.fn_patient_factor_reset_server_time()'))
        UNION ALL
        SELECT 'fungsi jam server tidak sesuai' WHERE NOT EXISTS (
          SELECT 1 FROM pg_proc p
           WHERE p.oid = to_regprocedure('app.fn_patient_factor_reset_server_time()')
             AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
             AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
             AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_boleh('US-207 AC5 rs_api INSERT niat reset_wa_factor (patient_factor_reset, pasien)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2081', '00000000-0000-7000-8000-00000000a002', 'pasien', 'reset_wa_factor', 'patient_factor_reset', '00000000-0000-7000-8000-0000000f20ff')$q$, 1);
SELECT pg_temp.uji_boleh('US-207 AC5 rs_api INSERT niat send_wa_reenroll (patient_factor_reset, pasien) dengan niat asal', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2082', '00000000-0000-7000-8000-00000000a002', 'pasien', 'send_wa_reenroll', 'patient_factor_reset', '00000000-0000-7000-8000-0000000f2081', '00000000-0000-7000-8000-0000000f20ff')$q$, 1);
SELECT pg_temp.uji_tolak('US-207 AC5 NEG patient_factor_reset di realm korporat (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2083', '00000000-0000-7000-8000-00000000a002', 'korporat', 'reset_wa_factor', 'patient_factor_reset', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('US-207 AC5 NEG patient_factor_reset untuk operasi lain (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2084', '00000000-0000-7000-8000-00000000a002', 'pasien', 'disable_user', 'patient_factor_reset', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose');
SELECT pg_temp.uji_tolak('US-207 AC5 NEG hr_access_recovery di realm pasien tetap ditolak (23514)', 'rs_api',
  $q$INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2085', '00000000-0000-7000-8000-00000000a002', 'pasien', 'reset_wa_factor', 'hr_access_recovery', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_boleh('US-207 AC5 rs_api INSERT permintaan atur ulang oleh admin', 'rs_api',
  $q$INSERT INTO app.patient_factor_reset_request (id, account_id, requested_by, reason, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2091', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-00000000a001', 'Ponsel hilang', '00000000-0000-7000-8000-0000000f20ff')$q$, 1);
SELECT pg_temp.uji_tolak('US-207 AC5 NEG alasan kosong (23514)', 'rs_api',
  $q$INSERT INTO app.patient_factor_reset_request (id, account_id, requested_by, reason, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2092', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-00000000a001', '   ', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_patient_factor_reset_request_reason');
SELECT pg_temp.uji_tolak('US-207 AC5 NEG pemohon = akun sasaran (23514)', 'rs_api',
  $q$INSERT INTO app.patient_factor_reset_request (id, account_id, requested_by, reason, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2093', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-00000000a002', 'Ponsel hilang', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23514', 'ck_patient_factor_reset_request_not_self');
SELECT pg_temp.uji_tolak('US-207 AC5 NEG hash token bukan 32 byte (23514)', 'rs_api',
  $q$INSERT INTO app.patient_factor_reset_token (id, request_id, token_hash) VALUES ('00000000-0000-7000-8000-0000000f2094', '00000000-0000-7000-8000-0000000f2091', '\x00')$q$,
  '23514', 'ck_patient_factor_reset_token_token_hash');
SELECT pg_temp.uji_tolak('US-207 AC5 NEG konfirmasi mengikat niat akun lain (23503)', 'rs_api',
  $q$INSERT INTO app.patient_factor_reset_confirmation (id, request_id, account_id, intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2095', '00000000-0000-7000-8000-0000000f2091', '00000000-0000-7000-8000-00000000a010', '00000000-0000-7000-8000-0000000f2081', '00000000-0000-7000-8000-0000000f20ff')$q$,
  '23503', 'fk_patient_factor_reset_confirmation_');
SELECT pg_temp.uji_boleh('US-207 AC5 rs_api INSERT konfirmasi yang mengikat niat akun sama', 'rs_api',
  $q$INSERT INTO app.patient_factor_reset_confirmation (id, request_id, account_id, intent_id, correlation_id) VALUES ('00000000-0000-7000-8000-0000000f2096', '00000000-0000-7000-8000-0000000f2091', '00000000-0000-7000-8000-00000000a002', '00000000-0000-7000-8000-0000000f2081', '00000000-0000-7000-8000-0000000f20ff')$q$, 1);
SELECT pg_temp.uji_tolak('US-207 AC5 NEG rs_api UPDATE permintaan (42501)', 'rs_api',
  $q$UPDATE app.patient_factor_reset_request SET reason = 'ubah' WHERE id = '00000000-0000-7000-8000-0000000f2091'$q$,
  '42501', 'permission denied');

ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.account) OR EXISTS (SELECT 1 FROM app.rs_admin_role) OR EXISTS (SELECT 1 FROM app.session_revocation)
     OR EXISTS (SELECT 1 FROM app.rs_admin_app_access)
     OR EXISTS (SELECT 1 FROM app.idp_event_cursor) OR EXISTS (SELECT 1 FROM app.idp_event_receipt)
     OR EXISTS (SELECT 1 FROM app.idp_provisioning_intent) OR EXISTS (SELECT 1 FROM app.idp_provisioning_intent_status_event)
     OR EXISTS (SELECT 1 FROM app.idp_provisioning_intent_state) OR EXISTS (SELECT 1 FROM app.idp_wa_reset_admission)
     OR EXISTS (SELECT 1 FROM app.idp_phone_pending) OR EXISTS (SELECT 1 FROM app.email_change_request)
     OR EXISTS (SELECT 1 FROM app.email_change_token) OR EXISTS (SELECT 1 FROM app.email_change_confirmation)
     OR EXISTS (SELECT 1 FROM app.email_change_notice) OR EXISTS (SELECT 1 FROM app.idp_session_request)
     OR EXISTS (SELECT 1 FROM app.idp_session_list_entry) OR EXISTS (SELECT 1 FROM app.patient_factor_reset_request)
     OR EXISTS (SELECT 1 FROM app.patient_factor_reset_token) OR EXISTS (SELECT 1 FROM app.patient_factor_reset_confirmation) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a1: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a1: tidak ada data uji tersisa (ROLLBACK)';
END $$;
