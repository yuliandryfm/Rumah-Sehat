-- db/test/tabel-app-a22.sql: test tabel CR-057 Paket 1 di database ruang_sehat:
-- partner_bank_account (M), partner_bank_account_decision (T), partner_corporate_agreement (M berlaku) (migrasi
-- 20261209500000, DD A5.4/A5.5) dan partner_tax_profile, platform_tax_profile, corporate_fee_tax_treatment (M berlaku)
-- (migrasi 20261209510000, DD A22). Kunci pajak pesanan (corporate_order_tax_lock) diuji di tabel-app-a20.sql bagian 5b.
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08, berlaku-mulai)
-- di db/test/kelas-app.sql, T-01/T-20 di db/test/katalog.sql dan tabel-app-a2.sql. Berkas ini memeriksa struktur khusus
-- dan perilaku dengan role sungguhan: empat mata di database (US-1923 AC3), satu rekening Aktif per klinik, satu ID
-- settlement per rekening Aktif, transisi status hanya bersama keputusan, NPWP wajib bila PKP. Satu transaksi yang
-- di-ROLLBACK. Data sintetis (nilai PKP/NPWP bukan data pajak sungguhan).
-- Dasar: ADR-036 butir 4 dan 12; ADR-003, ADR-004, ADR-008, ADR-013, ADR-018; docs/05-physical-schema.md §16.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A22 komentar kelas dan alias (katalog; kunci pajak modul korporat)',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('partner_bank_account', 'class:M module:katalog alias:pba'),
                       ('partner_bank_account_decision', 'class:T module:katalog alias:pba_decision'),
                       ('partner_corporate_agreement', 'class:M module:katalog alias:partner_corp_agreement'),
                       ('partner_tax_profile', 'class:M module:katalog'),
                       ('platform_tax_profile', 'class:M module:katalog'),
                       ('corporate_fee_tax_treatment', 'class:M module:katalog alias:corp_fee_tax_treatment'),
                       ('corporate_order_tax_lock', 'class:T module:korporat alias:co_tax_lock')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A22 index rekening persis (satu Aktif, satu Menunggu per klinik, ID settlement Aktif unik, riwayat)',
  ARRAY(SELECT pg_temp.uji_indeks('app.partner_bank_account', ARRAY[
    'CREATE INDEX ix_partner_bank_account_partner_id_created_at ON app.partner_bank_account USING btree (partner_id, created_at DESC)',
    'CREATE UNIQUE INDEX pk_partner_bank_account ON app.partner_bank_account USING btree (id)',
    'CREATE UNIQUE INDEX uq_partner_bank_account_data_key_id ON app.partner_bank_account USING btree (data_key_id)',
    'CREATE UNIQUE INDEX uq_partner_bank_account_id_created_by ON app.partner_bank_account USING btree (id, created_by)',
    'CREATE UNIQUE INDEX uq_partner_bank_account_ownership_document_file_id ON app.partner_bank_account USING btree (ownership_document_file_id)',
    'CREATE UNIQUE INDEX uqp_partner_bank_account_gateway_recipient_ref_active ON app.partner_bank_account USING btree (gateway_recipient_ref) WHERE ((approval_status = ''active''::text) AND (deleted_at IS NULL))',
    'CREATE UNIQUE INDEX uqp_partner_bank_account_partner_id_active ON app.partner_bank_account USING btree (partner_id) WHERE ((approval_status = ''active''::text) AND (deleted_at IS NULL))',
    'CREATE UNIQUE INDEX uqp_partner_bank_account_partner_id_pending ON app.partner_bank_account USING btree (partner_id) WHERE ((approval_status = ''pending_approval''::text) AND (deleted_at IS NULL))'])));
SELECT pg_temp.uji_nol('A22 keputusan rekening: FK komposit pemasuk ke rekening (pemisahan tugas di database)',
  ARRAY(SELECT format('fk_pba_decision_account_entered_by: %s', coalesce(pg_get_constraintdef(k.oid), '<tidak ada>'))
          FROM (SELECT 1) d LEFT JOIN pg_constraint k
            ON k.conname = 'fk_pba_decision_account_entered_by' AND k.conrelid = 'app.partner_bank_account_decision'::regclass
         WHERE pg_get_constraintdef(k.oid) IS DISTINCT FROM
               'FOREIGN KEY (partner_bank_account_id, entered_by) REFERENCES app.partner_bank_account(id, created_by)'));
SELECT pg_temp.uji_nol('A22 hak pekerja privasi rekening hanya kolom anonymize (nama pemilik) + penanda',
  ARRAY(SELECT format('%s:%s', attname, coalesce(attacl::text, '<kosong>')) FROM pg_attribute
         WHERE attrelid = 'app.partner_bank_account'::regclass AND attnum > 0 AND attacl IS NOT NULL
           AND attname NOT IN ('account_holder_name', 'anonymized_at', 'updated_at', 'updated_by')
        UNION ALL
        SELECT format('kolom tanpa hak privasi: %s', c) FROM unnest(ARRAY['account_holder_name', 'anonymized_at', 'updated_at', 'updated_by']) c
         WHERE NOT has_column_privilege('rs_privacy_worker', 'app.partner_bank_account', c, 'UPDATE')));

SELECT pg_temp.uji_nol('A22 payment_method_fee (CR-057 Paket 1C, DD A6.4): komentar kelas, index persis, hak persis, trigger berlaku-mulai',
  ARRAY(SELECT x FROM (
    SELECT format('komentar: %s', coalesce(obj_description('app.payment_method_fee'::regclass, 'pg_class'), '<tidak ada>')) AS x
     WHERE obj_description('app.payment_method_fee'::regclass, 'pg_class') IS DISTINCT FROM 'class:M module:pembayaran'
    UNION ALL
    SELECT pg_temp.uji_indeks('app.payment_method_fee', ARRAY[
      'CREATE UNIQUE INDEX pk_payment_method_fee ON app.payment_method_fee USING btree (id)',
      'CREATE UNIQUE INDEX uqp_payment_method_fee_segment_method_code_effective_from ON app.payment_method_fee USING btree (segment, method_code, effective_from) WHERE (deleted_at IS NULL)'])
    UNION ALL
    SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
      FROM (SELECT string_agg(CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type,
                              ',' ORDER BY (CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type) COLLATE "C") AS k
              FROM pg_class c, aclexplode(c.relacl) g
             WHERE c.oid = 'app.payment_method_fee'::regclass AND g.grantee <> c.relowner) a
     WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'
    UNION ALL
    SELECT format('trigger: %s', coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '<tanpa trigger>'))
      FROM pg_trigger WHERE tgrelid = 'app.payment_method_fee'::regclass AND NOT tgisinternal
    HAVING coalesce(string_agg(tgname::text || CASE WHEN tgenabled <> 'O' THEN ':NONAKTIF' ELSE '' END, ',' ORDER BY tgname), '')
           IS DISTINCT FROM 'tg_payment_method_fee_effective_lock,tg_payment_method_fee_no_backdate'
    UNION ALL
    SELECT 'kolom segment punya nilai bawaan (penyisipan tanpa segmen harus ditolak)'
      FROM pg_attribute WHERE attrelid = 'app.payment_method_fee'::regclass AND attname = 'segment' AND atthasdef
    UNION ALL
    SELECT 'tabel tarif berisi nilai awal (tarif [TIDAK DIKETAHUI] sampai PT-36)' WHERE EXISTS (SELECT 1 FROM app.payment_method_fee)
  ) t));

-- 2. Perilaku. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a2a01', 'rs_admin', 'admin', 'sub-a22-fin', 'a22-fin@contoh.invalid', 'active', now(), 'Keuangan Sintetis'),
  ('00000000-0000-7000-8000-0000000a2a02', 'rs_admin', 'admin', 'sub-a22-ver', 'a22-ver@contoh.invalid', 'active', now(), 'Verifikator Sintetis');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a2a11', 'PT Klinik Rekening Satu', 'Klinik Rekening Satu', 'clinic', 'Jl. Uji 1', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now()),
  ('00000000-0000-7000-8000-0000000a2a12', 'PT Klinik Rekening Dua', 'Klinik Rekening Dua', 'clinic', 'Jl. Uji 2', 'DKI Jakarta', 'Jakarta Pusat', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at)
  SELECT ('00000000-0000-7000-8000-0000000a2a2' || n)::uuid, 'license_document', 'a22-objek-' || n, 'partner_bank_document',
         'application/pdf', 10, decode(repeat('b' || n, 32), 'hex'), now()
    FROM generate_series(1, 6) n;
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
  SELECT ('00000000-0000-7000-8000-0000000a2a4' || n)::uuid, 'partner_bank_account', ('00000000-0000-7000-8000-0000000a2a3' || n)::uuid,
         '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'
    FROM generate_series(1, 6) n;
RESET ROLE;

-- Baris rekening sintetis n (1-6): id a2a3n, DEK a2a4n, dokumen a2a2n, dimasukkan Keuangan a2a01.
CREATE FUNCTION pg_temp.a22_pba(p_n int, p_ubah jsonb) RETURNS app.partner_bank_account
LANGUAGE sql AS $f$
  SELECT jsonb_populate_record(NULL::app.partner_bank_account, jsonb_build_object(
    'id', '00000000-0000-7000-8000-0000000a2a3' || p_n, 'created_at', now(), 'updated_at', now(),
    'created_by', '00000000-0000-7000-8000-0000000a2a01', 'partner_id', '00000000-0000-7000-8000-0000000a2a11',
    'bank_code', 'Bank Sintetis', 'account_holder_name', 'PT Klinik Rekening Satu',
    'account_number_enc', '\x01' || repeat('00', 28), 'account_number_last4', '1234',
    'data_key_id', '00000000-0000-7000-8000-0000000a2a4' || p_n,
    'gateway_recipient_ref', 'SETTLE-UJI-' || p_n,
    'ownership_document_file_id', '00000000-0000-7000-8000-0000000a2a2' || p_n,
    'approval_status', 'pending_approval') || p_ubah)
$f$;

SELECT pg_temp.uji_tolak(format('A22 NEG rekening: %s', v.label), 'rs_api',
         format('INSERT INTO app.partner_bank_account SELECT (pg_temp.a22_pba(1, %L::jsonb)).*', v.ubah), v.state, v.pola)
  FROM (VALUES
    ('langsung Aktif tanpa ID settlement', '{"approval_status": "active", "gateway_recipient_ref": null}', '23514', 'ck_partner_bank_account_active_ref'),
    ('status di luar daftar', '{"approval_status": "verified"}', '23514', 'ck_partner_bank_account_approval_status'),
    ('4 digit terakhir bukan angka', '{"account_number_last4": "12a4"}', '23514', 'ck_partner_bank_account_account_number_last4'),
    ('ID settlement dengan spasi', '{"gateway_recipient_ref": "SETTLE UJI"}', '23514', 'ck_partner_bank_account_gateway_recipient_ref'),
    ('amplop nomor rekening bukan format AEAD', '{"account_number_enc": "\\x02"}', '23514', 'ck_partner_bank_account_account_number_enc_format'),
    ('nama pemilik kosong', '{"account_holder_name": "  "}', '23514', 'ck_partner_bank_account_account_holder_name'),
    ('DEK milik wadah lain (FK komposit)', '{"data_key_id": "00000000-0000-7000-8000-0000000a2a42"}', '23503', 'fk_partner_bank_account_data_key_id_id'),
    ('tanpa pemasuk', '{"created_by": null}', '23502', 'created_by')
  ) v(label, ubah, state, pola);
SELECT pg_temp.uji_boleh('A22 Keuangan memasukkan rekening Menunggu persetujuan (US-1923 AC1)', 'rs_api',
  'INSERT INTO app.partner_bank_account SELECT (pg_temp.a22_pba(1, ''{}''::jsonb)).*', 1);
SELECT pg_temp.uji_tolak('A22 NEG rekening Menunggu kedua untuk klinik yang sama', 'rs_api',
  'INSERT INTO app.partner_bank_account SELECT (pg_temp.a22_pba(2, ''{}''::jsonb)).*', '23505', 'uqp_partner_bank_account_partner_id_pending');
SELECT pg_temp.uji_tolak('A22 NEG dokumen kepemilikan dipakai dua rekening', 'rs_api',
  $q$INSERT INTO app.partner_bank_account SELECT (pg_temp.a22_pba(2, '{"partner_id": "00000000-0000-7000-8000-0000000a2a12", "ownership_document_file_id": "00000000-0000-7000-8000-0000000a2a21"}'::jsonb)).*$q$,
  '23505', 'uq_partner_bank_account_ownership_document_file_id');
SELECT pg_temp.uji_tolak('A22 NEG status Aktif tanpa keputusan Verifikator', 'rs_api',
  $q$UPDATE app.partner_bank_account SET approval_status = 'active' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '23514', 'ck_pba_status_requires_decision');
SELECT pg_temp.uji_tolak('A22 NEG nomor rekening diubah setelah dimasukkan', 'rs_api',
  $q$UPDATE app.partner_bank_account SET account_number_last4 = '9999' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '42501', 'immutable_violation');
SELECT pg_temp.uji_tolak('A22 NEG ID settlement diubah setelah dimasukkan', 'rs_api',
  $q$UPDATE app.partner_bank_account SET gateway_recipient_ref = 'LAIN' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '42501', 'immutable_violation');
SELECT pg_temp.uji_tolak('A22 NEG nama pemilik diubah aplikasi (hanya pekerja privasi)', 'rs_api',
  $q$UPDATE app.partner_bank_account SET account_holder_name = 'Lain' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '42501', 'immutable_violation');
SELECT pg_temp.uji_tolak('A22 NEG DELETE rekening untuk rs_api (Master, ADR-003)', 'rs_api',
  $q$DELETE FROM app.partner_bank_account$q$, '42501', 'permission denied for table partner_bank_account');

-- Empat mata (US-1923 AC3): pemasuk tidak dapat memutuskan; pemasuk yang dicatat harus pemasuk rekening.
SELECT pg_temp.uji_tolak('A22 NEG pemasuk memutuskan rekeningnya sendiri', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a51', '00000000-0000-7000-8000-0000000a2a01', '00000000-0000-7000-8000-0000000a2a31', 'approved', '00000000-0000-7000-8000-0000000a2a01', true)$q$,
  '23514', 'ck_pba_decision_four_eyes');
SELECT pg_temp.uji_tolak('A22 NEG pemasuk yang dicatat bukan pemasuk rekening (FK komposit)', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a51', '00000000-0000-7000-8000-0000000a2a01', '00000000-0000-7000-8000-0000000a2a31', 'approved', '00000000-0000-7000-8000-0000000a2a02', true)$q$,
  '23503', 'fk_pba_decision_account_entered_by');
SELECT pg_temp.uji_tolak('A22 NEG persetujuan tanpa centang verifikasi DOKU', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a51', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a31', 'approved', '00000000-0000-7000-8000-0000000a2a01', false)$q$,
  '23514', 'ck_pba_decision_gateway_checked');
SELECT pg_temp.uji_tolak('A22 NEG penolakan tanpa kode alasan', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a51', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a31', 'rejected', '00000000-0000-7000-8000-0000000a2a01', false)$q$,
  '23514', 'ck_pba_decision_reason');
SELECT pg_temp.uji_boleh('A22 Verifikator lain menyetujui rekening dengan alasan nama berbeda (AC1, AC3)', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked, holder_mismatch_reason)
     VALUES ('00000000-0000-7000-8000-0000000a2a51', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a31', 'approved', '00000000-0000-7000-8000-0000000a2a01', true, 'Rekening atas nama yayasan pemilik klinik');
     UPDATE app.partner_bank_account SET approval_status = 'active', updated_at = now(), updated_by = '00000000-0000-7000-8000-0000000a2a02'
      WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG keputusan kedua untuk rekening yang sama (keputusan pertama menang)', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, reason_code, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a52', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a31', 'rejected', 'other', '00000000-0000-7000-8000-0000000a2a01', false)$q$,
  '23505', 'uq_pba_decision_partner_bank_account_id');
SELECT pg_temp.uji_tolak('A22 NEG rekening Aktif kembali ke Menunggu', 'rs_api',
  $q$UPDATE app.partner_bank_account SET approval_status = 'pending_approval' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '23514', 'ck_pba_status_transition');
SELECT pg_temp.uji_tolak('A22 NEG rekening Aktif digantikan tanpa pengganti yang disetujui', 'rs_api',
  $q$UPDATE app.partner_bank_account SET approval_status = 'superseded' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '23514', 'ck_pba_status_requires_decision');
SELECT pg_temp.uji_tolak('A22 NEG UPDATE keputusan (Transaksi, ADR-004)', 'rs_api',
  $q$UPDATE app.partner_bank_account_decision SET decision = 'rejected'$q$, '42501', 'permission denied for table partner_bank_account_decision');
SELECT pg_temp.uji_tolak('A22 NEG pemilik UPDATE keputusan ditolak trigger', 'rs_migration',
  $q$UPDATE app.partner_bank_account_decision SET holder_mismatch_reason = NULL$q$, '42501', '^immutable_violation: UPDATE on app\.partner_bank_account_decision rejected$');

-- Rekening pengganti (n=2) dan rekening klinik lain dengan ID settlement sama (n=3).
SELECT pg_temp.uji_boleh('A22 Keuangan memasukkan rekening pengganti', 'rs_api',
  'INSERT INTO app.partner_bank_account SELECT (pg_temp.a22_pba(2, ''{}''::jsonb)).*', 1);
SELECT pg_temp.uji_tolak('A22 NEG rekening Aktif kedua untuk klinik yang sama (pengganti belum menggantikan)', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a52', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a32', 'approved', '00000000-0000-7000-8000-0000000a2a01', true);
     UPDATE app.partner_bank_account SET approval_status = 'active' WHERE id = '00000000-0000-7000-8000-0000000a2a32'$q$,
  '23505', 'uqp_partner_bank_account_partner_id_active');
SELECT pg_temp.uji_boleh('A22 persetujuan pengganti: rekening lama Digantikan lalu pengganti Aktif (satu transaksi)', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a52', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a32', 'approved', '00000000-0000-7000-8000-0000000a2a01', true);
     UPDATE app.partner_bank_account SET approval_status = 'superseded' WHERE id = '00000000-0000-7000-8000-0000000a2a31';
     UPDATE app.partner_bank_account SET approval_status = 'active' WHERE id = '00000000-0000-7000-8000-0000000a2a32'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG rekening Digantikan diaktifkan lagi', 'rs_api',
  $q$UPDATE app.partner_bank_account SET approval_status = 'active' WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$,
  '23514', 'ck_pba_status_transition');
SELECT pg_temp.uji_boleh('A22 rekening klinik lain dengan ID settlement yang sedang Aktif boleh Menunggu', 'rs_api',
  $q$INSERT INTO app.partner_bank_account SELECT (pg_temp.a22_pba(3, '{"partner_id": "00000000-0000-7000-8000-0000000a2a12", "gateway_recipient_ref": "SETTLE-UJI-2"}'::jsonb)).*$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG ID settlement yang sama Aktif untuk dua klinik', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a53', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a33', 'approved', '00000000-0000-7000-8000-0000000a2a01', true);
     UPDATE app.partner_bank_account SET approval_status = 'active' WHERE id = '00000000-0000-7000-8000-0000000a2a33'$q$,
  '23505', 'uqp_partner_bank_account_gateway_recipient_ref_active');
SELECT pg_temp.uji_boleh('A22 Verifikator menolak rekening dengan kode alasan', 'rs_api',
  $q$INSERT INTO app.partner_bank_account_decision (id, created_by, partner_bank_account_id, decision, reason_code, entered_by, gateway_verified_checked)
     VALUES ('00000000-0000-7000-8000-0000000a2a53', '00000000-0000-7000-8000-0000000a2a02', '00000000-0000-7000-8000-0000000a2a33', 'rejected', 'gateway_not_verified', '00000000-0000-7000-8000-0000000a2a01', false);
     UPDATE app.partner_bank_account SET approval_status = 'rejected' WHERE id = '00000000-0000-7000-8000-0000000a2a33'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG rekening Ditolak diaktifkan', 'rs_api',
  $q$UPDATE app.partner_bank_account SET approval_status = 'active' WHERE id = '00000000-0000-7000-8000-0000000a2a33'$q$,
  '23514', 'ck_pba_status_transition');
SELECT pg_temp.uji_tolak('A22 NEG rekening Aktif dihapus lunak (hanya berakhir lewat pengganti yang disetujui)', 'rs_api',
  $q$UPDATE app.partner_bank_account SET deleted_at = now(), deleted_by = '00000000-0000-7000-8000-0000000a2a01',
         delete_reason = 'uji' WHERE id = '00000000-0000-7000-8000-0000000a2a32'$q$,
  '23514', 'ck_pba_soft_delete_guard');
SELECT pg_temp.uji_boleh('A22 rekening Ditolak dihapus lunak', 'rs_api',
  $q$UPDATE app.partner_bank_account SET deleted_at = now(), deleted_by = '00000000-0000-7000-8000-0000000a2a01',
         delete_reason = 'uji' WHERE id = '00000000-0000-7000-8000-0000000a2a33'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG rekening terhapus dipulihkan', 'rs_api',
  $q$UPDATE app.partner_bank_account SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL
      WHERE id = '00000000-0000-7000-8000-0000000a2a33'$q$,
  '23514', 'ck_pba_soft_delete_guard');
SELECT pg_temp.uji_boleh('A22 pekerja privasi menganonimkan nama pemilik rekening', 'rs_privacy_worker_login',
  $q$UPDATE app.partner_bank_account SET account_holder_name = 'anonim', anonymized_at = now(), updated_at = now()
      WHERE id = '00000000-0000-7000-8000-0000000a2a31'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG pekerja privasi mengubah status rekening', 'rs_privacy_worker_login',
  $q$UPDATE app.partner_bank_account SET approval_status = 'rejected' WHERE id = '00000000-0000-7000-8000-0000000a2a32'$q$,
  '42501', 'permission denied for table partner_bank_account');
SELECT pg_temp.uji_tolak('A22 NEG relay audit membaca rekening', 'rs_audit_relay_login',
  'SELECT id FROM app.partner_bank_account', '42501', 'permission denied for table partner_bank_account');

-- Perjanjian korporat dan profil pajak (berlaku-mulai, E-14).
SELECT pg_temp.uji_boleh('A22 Keuangan menandai perjanjian korporat berlaku (segera)', 'rs_api',
  $q$INSERT INTO app.partner_corporate_agreement (id, created_by, partner_id, in_effect, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2a61', '00000000-0000-7000-8000-0000000a2a01', '00000000-0000-7000-8000-0000000a2a11', true, now())$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG perjanjian bertanggal mundur', 'rs_api',
  $q$INSERT INTO app.partner_corporate_agreement (id, partner_id, in_effect, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2a62', '00000000-0000-7000-8000-0000000a2a12', true, now() - interval '1 day')$q$,
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('A22 NEG perjanjian berlaku diubah', 'rs_api',
  $q$UPDATE app.partner_corporate_agreement SET in_effect = false WHERE id = '00000000-0000-7000-8000-0000000a2a61'$q$,
  '42501', 'effective_row_locked');
SELECT pg_temp.uji_tolak('A22 NEG profil pajak PKP tanpa NPWP (KEPUTUSAN-1628)', 'rs_api',
  $q$INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2a71', '00000000-0000-7000-8000-0000000a2a11', true, NULL, now())$q$,
  '23514', 'ck_partner_tax_profile_pkp_npwp');
SELECT pg_temp.uji_tolak('A22 NEG NPWP klinik bukan 16 angka', 'rs_api',
  $q$INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2a71', '00000000-0000-7000-8000-0000000a2a11', true, '12.345.678.9-012.000', now())$q$,
  '23514', 'ck_partner_tax_profile_npwp');
SELECT pg_temp.uji_boleh('A22 Keuangan mengisi profil pajak klinik (sekarang dan mendatang)', 'rs_api',
  $q$INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from) VALUES
     ('00000000-0000-7000-8000-0000000a2a71', '00000000-0000-7000-8000-0000000a2a11', true, '0000000000000011', now()),
     ('00000000-0000-7000-8000-0000000a2a72', '00000000-0000-7000-8000-0000000a2a11', false, NULL, now() + interval '30 days')$q$, 2);
SELECT pg_temp.uji_tolak('A22 NEG profil pajak klinik ganda pada waktu berlaku yang sama', 'rs_api',
  $q$INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2a73', '00000000-0000-7000-8000-0000000a2a11', false, now())$q$,
  '23505', 'uqp_partner_tax_profile_partner_id_effective_from');
SELECT pg_temp.uji_tolak('A22 NEG profil pajak berlaku diubah', 'rs_api',
  $q$UPDATE app.partner_tax_profile SET is_pkp = false, npwp = NULL WHERE id = '00000000-0000-7000-8000-0000000a2a71'$q$,
  '42501', 'effective_row_locked');
SELECT pg_temp.uji_boleh('A22 profil pajak mendatang boleh dibatalkan (hapus lunak) selama belum berlaku', 'rs_api',
  $q$UPDATE app.partner_tax_profile SET deleted_at = now(), delete_reason = 'batal' WHERE id = '00000000-0000-7000-8000-0000000a2a72'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG profil pajak Ruang Sehat PKP tanpa NPWP', 'rs_api',
  $q$INSERT INTO app.platform_tax_profile (id, is_pkp, effective_from) VALUES ('00000000-0000-7000-8000-0000000a2a81', true, now())$q$,
  '23514', 'ck_platform_tax_profile_pkp_npwp');
SELECT pg_temp.uji_tolak('A22 NEG jenis biaya di luar daftar', 'rs_api',
  $q$INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) VALUES ('00000000-0000-7000-8000-0000000a2a91', 'admin_fee', 'taxable', now())$q$,
  '23514', 'ck_corp_fee_tax_treatment_fee_kind');
SELECT pg_temp.uji_tolak('A22 NEG perlakuan biaya di luar daftar (tidak ada "nol persen")', 'rs_api',
  $q$INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) VALUES ('00000000-0000-7000-8000-0000000a2a91', 'platform_fee', 'zero', now())$q$,
  '23514', 'ck_corp_fee_tax_treatment_tax_treatment');
SELECT pg_temp.uji_tolak('A22 NEG DELETE profil pajak untuk rs_api (Master, ADR-003)', 'rs_api',
  'DELETE FROM app.partner_tax_profile', '42501', 'permission denied for table partner_tax_profile');
-- Tarif biaya layanan pembayaran (CR-057 Paket 1C, US-1927, DD A6.4).
SELECT pg_temp.uji_tolak(format('A22 NEG tarif metode: %s', v.label), 'rs_api',
  format($q$INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, percent_bp,
            charged_to, effective_from) VALUES ('00000000-0000-7000-8000-0000000a2ab1', %s, now())$q$, v.isi),
  '23514', v.ck)
  FROM (VALUES
    ('QRIS korporat dibebankan ke pembayar (US-1927 AC2) [SRC-24]', $v$'corporate', 'QRIS', 'QRIS', 'percent', NULL, 70, 'payer'$v$, 'ck_payment_method_fee_qris_charged_to'),
    ('QRIS pasien dibebankan ke pasien [SRC-24]', $v$'patient', 'QRIS', 'QRIS', 'percent', NULL, 70, 'patient'$v$, 'ck_payment_method_fee_qris_charged_to'),
    ('korporat non-QRIS dipotong dari bagian klinik (ADR-036 butir 5)', $v$'corporate', 'CREDIT_CARD', 'Kartu', 'fixed', 1, NULL, 'partner_share'$v$, 'ck_payment_method_fee_corporate_non_qris'),
    ('korporat dibebankan ke pasien', $v$'corporate', 'CREDIT_CARD', 'Kartu', 'fixed', 1, NULL, 'patient'$v$, 'ck_payment_method_fee_corporate_non_qris'),
    ('pasien dibebankan ke pembayar korporat', $v$'patient', 'CREDIT_CARD', 'Kartu', 'fixed', 1, NULL, 'payer'$v$, 'ck_payment_method_fee_segment_charged_to'),
    ('korporat metode di luar VA/QRIS/kartu ([USER] P3)', $v$'corporate', 'OVO', 'OVO', 'none', NULL, NULL, 'payer'$v$, 'ck_payment_method_fee_corporate_method'),
    ('kode metode huruf kecil', $v$'patient', 'qris', 'QRIS', 'none', NULL, NULL, 'partner_share'$v$, 'ck_payment_method_fee_method_code'),
    ('segmen di luar daftar', $v$'b2c', 'CREDIT_CARD', 'Kartu', 'none', NULL, NULL, 'patient'$v$, 'ck_payment_method_fee_segment'),
    ('jenis tarif persen tanpa persen', $v$'corporate', 'CREDIT_CARD', 'Kartu', 'percent', NULL, NULL, 'payer'$v$, 'ck_payment_method_fee_components'),
    ('tanpa biaya tetapi berkomponen nol', $v$'corporate', 'CREDIT_CARD', 'Kartu', 'none', 0, NULL, 'payer'$v$, 'ck_payment_method_fee_components'),
    ('persen di atas 100%', $v$'corporate', 'CREDIT_CARD', 'Kartu', 'percent', NULL, 10001, 'payer'$v$, 'ck_payment_method_fee_percent_bp'),
    ('biaya tetap negatif', $v$'corporate', 'CREDIT_CARD', 'Kartu', 'fixed', -1, NULL, 'payer'$v$, 'ck_payment_method_fee_fixed_idr'),
    ('nama tampilan berspasi tepi', $v$'corporate', 'CREDIT_CARD', ' Kartu', 'none', NULL, NULL, 'payer'$v$, 'ck_payment_method_fee_display_name')
  ) v(label, isi, ck);
SELECT pg_temp.uji_tolak('A22 NEG tarif tanpa segmen (tanpa nilai bawaan "patient")', 'rs_api',
  $q$INSERT INTO app.payment_method_fee (id, method_code, display_name, fee_type, charged_to, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2ab1', 'CREDIT_CARD', 'Kartu', 'none', 'patient', now())$q$,
  '23502', 'segment');
SELECT pg_temp.uji_boleh('A22 Keuangan mengisi tarif korporat (VA ke pembayar, QRIS ke bagian klinik) dan tarif pasien', 'rs_api',
  $q$INSERT INTO app.payment_method_fee (id, created_by, segment, method_code, display_name, fee_type, fixed_idr, percent_bp,
            charged_to, effective_from) VALUES
     ('00000000-0000-7000-8000-0000000a2ab1', '00000000-0000-7000-8000-0000000a2a01', 'corporate', 'VIRTUAL_ACCOUNT_BCA', 'Virtual account BCA', 'fixed', 4000, NULL, 'payer', now()),
     ('00000000-0000-7000-8000-0000000a2ab2', '00000000-0000-7000-8000-0000000a2a01', 'corporate', 'QRIS', 'QRIS', 'percent', NULL, 70, 'partner_share', now()),
     ('00000000-0000-7000-8000-0000000a2ab3', '00000000-0000-7000-8000-0000000a2a01', 'patient', 'QRIS', 'QRIS', 'percent', NULL, 70, 'partner_share', now()),
     ('00000000-0000-7000-8000-0000000a2ab4', '00000000-0000-7000-8000-0000000a2a01', 'corporate', 'VIRTUAL_ACCOUNT_BCA', 'Virtual account BCA', 'fixed_plus_percent', 1000, 25, 'payer', now() + interval '30 days')$q$, 4);
SELECT pg_temp.uji_tolak('A22 NEG tarif ganda per segmen, metode, dan waktu berlaku', 'rs_api',
  $q$INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2ab5', 'corporate', 'QRIS', 'QRIS', 'none', 'partner_share',
             (SELECT effective_from FROM app.payment_method_fee WHERE id = '00000000-0000-7000-8000-0000000a2ab2'))$q$,
  '23505', 'uqp_payment_method_fee_segment_method_code_effective_from');
SELECT pg_temp.uji_tolak('A22 NEG tarif bertanggal mundur', 'rs_api',
  $q$INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, effective_from)
     VALUES ('00000000-0000-7000-8000-0000000a2ab5', 'corporate', 'CREDIT_CARD', 'Kartu', 'none', 'payer', now() - interval '1 day')$q$,
  '42501', 'effective_row_backdated');
SELECT pg_temp.uji_tolak('A22 NEG tarif berlaku diubah (percobaan lama memakai tarif terkunci, US-1927 AC1)', 'rs_api',
  $q$UPDATE app.payment_method_fee SET fixed_idr = 1 WHERE id = '00000000-0000-7000-8000-0000000a2ab1'$q$,
  '42501', 'effective_row_locked');
SELECT pg_temp.uji_boleh('A22 tarif mendatang boleh dibatalkan (hapus lunak) selama belum berlaku', 'rs_api',
  $q$UPDATE app.payment_method_fee SET deleted_at = now(), delete_reason = 'batal' WHERE id = '00000000-0000-7000-8000-0000000a2ab4'$q$, 1);
SELECT pg_temp.uji_tolak('A22 NEG DELETE tarif untuk rs_api (Master, ADR-003)', 'rs_api',
  'DELETE FROM app.payment_method_fee', '42501', 'permission denied for table payment_method_fee');
SELECT pg_temp.uji_tolak('A22 NEG relay audit membaca tarif', 'rs_audit_relay_login',
  'SELECT id FROM app.payment_method_fee', '42501', 'permission denied for table payment_method_fee');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.partner_bank_account) OR EXISTS (SELECT 1 FROM app.partner_bank_account_decision)
     OR EXISTS (SELECT 1 FROM app.partner_corporate_agreement) OR EXISTS (SELECT 1 FROM app.partner_tax_profile)
     OR EXISTS (SELECT 1 FROM app.platform_tax_profile) OR EXISTS (SELECT 1 FROM app.corporate_fee_tax_treatment)
     OR EXISTS (SELECT 1 FROM app.payment_method_fee)
     OR EXISTS (SELECT 1 FROM app.partner) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a22: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a22: tidak ada data uji tersisa (ROLLBACK)';
END $$;
