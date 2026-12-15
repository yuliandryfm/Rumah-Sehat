-- db/test/tabel-app-a4.sql: test tabel tenaga kesehatan US-202 bagian B1 (KEPUTUSAN-1742) di database ruang_sehat:
-- health_worker (A4.1) dan health_worker_license (A4.2), keduanya kelas M modul tenaga_kesehatan, serta tujuan niat IdP
-- `health_worker_self_registration` (migrasi 20261215100000, realm `nakes` saja).
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus
-- (komentar kelas, hak tabel persis tanpa DELETE, kolom anonymize dan hak per kolom pekerja privasi, index, CHECK) dan
-- perilaku dengan role sungguhan (positif dan negatif, SQLSTATE dan pesan). Satu transaksi yang di-ROLLBACK. Data
-- sintetis.
-- Dasar: docs/04-data-dictionary.md §0.4, §0.6 A, A4.1, A4.2; docs/05-physical-schema.md §1, §4.1, §12 (T-06, T-07);
-- ADR-003, ADR-030; PRD US-202 AC1, AC3.

-- 1. Struktur.
SELECT pg_temp.uji_nol('US-202 komentar kelas: dua tabel kelas M modul tenaga_kesehatan',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('health_worker'), ('health_worker_license')) v(t)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM 'class:M module:tenaga_kesehatan'));
SELECT pg_temp.uji_nol('US-202 kolom anonymize persis: health_worker.full_name, health_worker.phone, health_worker_license.document_number',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.health_worker'::regclass, 'app.health_worker_license'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND ((col_description(attrelid, attnum) IS NOT NULL
                 AND NOT ((attrelid = 'app.health_worker'::regclass AND attname IN ('full_name', 'phone'))
                          OR (attrelid = 'app.health_worker_license'::regclass AND attname = 'document_number')))
                OR (((attrelid = 'app.health_worker'::regclass AND attname IN ('full_name', 'phone'))
                     OR (attrelid = 'app.health_worker_license'::regclass AND attname = 'document_number'))
                    AND col_description(attrelid, attnum) IS DISTINCT FROM 'anonymize'))));
SELECT pg_temp.uji_nol('US-202 hak tabel persis (M: rs_app S,I,U + pekerja privasi S); tanpa DELETE, relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('health_worker'), ('health_worker_license')) v(t)
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                              ',' ORDER BY 1) AS k
              FROM pg_class c, aclexplode(c.relacl) x
             WHERE c.oid = to_regclass('app.' || v.t) AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'));
SELECT pg_temp.uji_nol('US-202 hak per kolom: hanya pekerja privasi UPDATE kolom anonymize + anonymized_at, updated_at, updated_by',
  ARRAY(SELECT format('%s.%s: %s', att.attrelid::regclass, att.attname, att.attacl::text) FROM pg_attribute att
         WHERE att.attrelid IN ('app.health_worker'::regclass, 'app.health_worker_license'::regclass)
           AND att.attnum > 0 AND att.attacl IS NOT NULL
           AND NOT (((att.attrelid = 'app.health_worker'::regclass
                      AND att.attname IN ('full_name', 'phone', 'anonymized_at', 'updated_at', 'updated_by'))
                     OR (att.attrelid = 'app.health_worker_license'::regclass
                      AND att.attname IN ('document_number', 'anonymized_at', 'updated_at', 'updated_by')))
                    AND (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY 1)
                           FROM aclexplode(att.attacl) x WHERE x.grantee <> (SELECT relowner FROM pg_class WHERE oid = att.attrelid))
                        = 'rs_privacy_worker:UPDATE')));
SELECT pg_temp.uji_nol('US-202 index persis (DD A4.1, A4.2 + pelayan FK)',
  ARRAY(SELECT x FROM (VALUES
      ('uqp_health_worker_account_id',
       'CREATE UNIQUE INDEX uqp_health_worker_account_id ON app.health_worker USING btree (account_id) WHERE (deleted_at IS NULL)'),
      ('ix_health_worker_full_name_trgm',
       'CREATE INDEX ix_health_worker_full_name_trgm ON app.health_worker USING gin (full_name ext.gin_trgm_ops) WHERE (deleted_at IS NULL)'),
      ('ix_health_worker_account_id',
       'CREATE INDEX ix_health_worker_account_id ON app.health_worker USING btree (account_id)'),
      ('ix_health_worker_partner_id',
       'CREATE INDEX ix_health_worker_partner_id ON app.health_worker USING btree (partner_id)'),
      ('ix_health_worker_license_health_worker_id_document_type_code',
       'CREATE INDEX ix_health_worker_license_health_worker_id_document_type_code ON app.health_worker_license USING btree (health_worker_id, document_type_code) WHERE (deleted_at IS NULL)'),
      ('ix_health_worker_license_expires_on',
       'CREATE INDEX ix_health_worker_license_expires_on ON app.health_worker_license USING btree (expires_on) WHERE ((document_type_code = ''sip''::text) AND (review_status = ''approved''::text) AND (deleted_at IS NULL))'),
      ('ix_health_worker_license_health_worker_id',
       'CREATE INDEX ix_health_worker_license_health_worker_id ON app.health_worker_license USING btree (health_worker_id)'),
      ('uq_health_worker_license_file_id',
       'CREATE UNIQUE INDEX uq_health_worker_license_file_id ON app.health_worker_license USING btree (file_id)')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_indexdef(to_regclass('app.' || v.n)), '<tidak ada>')) AS x) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('US-202 CHECK daftar tertutup persis (urutan evaluasi CHECK tidak dijamin, jadi definisinya diperiksa di sini)',
  ARRAY(SELECT x FROM (VALUES
      ('ck_health_worker_profession',
       'CHECK ((profession = ANY (ARRAY[''doctor''::text, ''psychologist''::text, ''physiotherapist''::text, ''medical_staff''::text])))'),
      ('ck_health_worker_verification_status',
       'CHECK ((verification_status = ANY (ARRAY[''pending''::text, ''approved''::text, ''rejected''::text])))'),
      ('ck_health_worker_license_sip_expires_on',
       'CHECK (((document_type_code <> ''sip''::text) OR (expires_on IS NOT NULL)))'),
      ('ck_health_worker_license_file_review',
       'CHECK (((file_id IS NOT NULL) OR (review_status = ANY (ARRAY[''pending''::text, ''superseded''::text]))))')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = v.n), '<tidak ada>')) AS x) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));

SELECT pg_temp.uji_nol('US-203 komentar kelas: konfirmasi afiliasi M dan keputusan T modul tenaga_kesehatan',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('health_worker_affiliation_confirmation', 'class:M module:tenaga_kesehatan alias:hw_affil_conf'),
                       ('health_worker_verification_decision', 'class:T module:tenaga_kesehatan alias:hw_verif_decision')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('US-203 kolom anonymize persis: health_worker_affiliation_confirmation.clinic_officer_name (DD A4.3)',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.health_worker_affiliation_confirmation'::regclass, 'app.health_worker_verification_decision'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND (col_description(attrelid, attnum) IS NOT NULL) <> (attrelid = 'app.health_worker_affiliation_confirmation'::regclass AND attname = 'clinic_officer_name')));
SELECT pg_temp.uji_nol('US-203 CHECK keputusan persis (DD A4.4: persetujuan wajib konfirmasi, penolakan wajib kode alasan)',
  ARRAY(SELECT x FROM (VALUES
      ('ck_hw_verif_decision_decision',
       'CHECK ((decision = ANY (ARRAY[''approved''::text, ''rejected''::text])))'),
      ('ck_hw_verif_decision_affiliation',
       'CHECK (((decision <> ''approved''::text) OR (affiliation_confirmation_id IS NOT NULL)))'),
      ('ck_hw_verif_decision_reason_code',
       'CHECK (((decision = ''rejected''::text) = (reason_code IS NOT NULL)))')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = v.n), '<tidak ada>')) AS x) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));

-- 2. Perilaku. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a4001', 'health_worker', 'nakes', NULL, 'a4-nakes-1@contoh.invalid', 'pending_provisioning', now(), 'Nakes Sintetis'),
  ('00000000-0000-7000-8000-0000000a4002', 'rs_admin', 'admin', 'sub-a4-verifikator', 'a4-verifikator@contoh.invalid', 'active', now(), 'Verifikator Sintetis'),
  ('00000000-0000-7000-8000-0000000a4003', 'patient', 'pasien', NULL, 'a4-pasien@contoh.invalid', 'pending_provisioning', now(), NULL);
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a4011', 'PT Klinik A4', 'Klinik A4', 'clinic', 'Jl. Uji 4', 'DKI Jakarta', 'Jakarta Timur', 'Asia/Jakarta', 'rme_minimal', 'active', 'not_started', now());
INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES
  ('00000000-0000-7000-8000-0000000a4021', 'license_document', 'a4-objek-1', 'partner_license_document', 'application/pdf', 10, decode(repeat('ef', 32), 'hex'), now());
RESET ROLE;

-- Tujuan niat IdP (migrasi 20261215100000).
SELECT pg_temp.uji_boleh('US-202 rs_api mencatat niat create_user bertujuan health_worker_self_registration di realm nakes', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a4031'', ''00000000-0000-7000-8000-0000000a4001'', ''nakes'', ''create_user'', ''health_worker_self_registration'', ''00000000-0000-7000-8000-0000000a40c1'')', 1);
SELECT pg_temp.uji_boleh('US-202 rs_api mencatat niat send_activation bertujuan sama dengan niat asal', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a4032'', ''00000000-0000-7000-8000-0000000a4001'', ''nakes'', ''send_activation'', ''health_worker_self_registration'', ''00000000-0000-7000-8000-0000000a4031'', ''00000000-0000-7000-8000-0000000a40c1'')', 1);
SELECT pg_temp.uji_boleh('US-202 kompensasi delete_orphan berlaku di realm nakes', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a4033'', ''00000000-0000-7000-8000-0000000a4001'', ''nakes'', ''delete_orphan'', ''provisioning_compensation'', ''00000000-0000-7000-8000-0000000a4031'', ''00000000-0000-7000-8000-0000000a40c1'')', 1);
SELECT pg_temp.uji_tolak('US-202 NEG tujuan tenaga kesehatan di realm pasien', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a4034'', ''00000000-0000-7000-8000-0000000a4003'', ''pasien'', ''create_user'', ''health_worker_self_registration'', ''00000000-0000-7000-8000-0000000a40c1'')',
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('US-202 NEG tujuan pasien di realm nakes', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a4034'', ''00000000-0000-7000-8000-0000000a4001'', ''nakes'', ''create_user'', ''patient_self_registration'', ''00000000-0000-7000-8000-0000000a40c1'')',
  '23514', 'ck_idp_provisioning_intent_purpose_realm');
SELECT pg_temp.uji_tolak('US-202 NEG tujuan tenaga kesehatan untuk operasi selain buat dan aktivasi', 'rs_api',
  'INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a4034'', ''00000000-0000-7000-8000-0000000a4001'', ''nakes'', ''disable_user'', ''health_worker_self_registration'', ''00000000-0000-7000-8000-0000000a40c1'')',
  '23514', 'ck_idp_provisioning_intent_purpose');

-- health_worker dan health_worker_license oleh rs_api (role runtime).
SELECT pg_temp.uji_boleh('US-202 rs_api membuat profil menunggu verifikasi dengan nomor STR dan SIP tanpa berkas (KEPUTUSAN-1742)', 'rs_api',
  'INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a4041'', ''00000000-0000-7000-8000-0000000a4001'', ''00000000-0000-7000-8000-0000000a4011'', ''dr. Nakes Sintetis'', ''doctor'', ''pending''); '
  || 'INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, expires_on, file_id, review_status) VALUES '
  || '(''00000000-0000-7000-8000-0000000a4051'', ''00000000-0000-7000-8000-0000000a4041'', ''str'', ''STR-A4'', NULL, NULL, ''pending''), '
  || '(''00000000-0000-7000-8000-0000000a4052'', ''00000000-0000-7000-8000-0000000a4041'', ''sip'', ''SIP-A4'', ''2030-12-31'', NULL, ''pending'')', 2);
SELECT pg_temp.uji_boleh('US-202 berkas menyusul lalu dokumen disetujui dengan pemutus dan waktunya', 'rs_api',
  'UPDATE app.health_worker_license SET file_id = ''00000000-0000-7000-8000-0000000a4021'', review_status = ''approved'', reviewed_at = now(), reviewed_by = ''00000000-0000-7000-8000-0000000a4002'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a4052''', 1);
SELECT pg_temp.uji_boleh('US-202 pekerja privasi menganonimkan nama dan nomor (kolom anonymize + anonymized_at)', 'rs_privacy_worker_login',
  'UPDATE app.health_worker SET full_name = ''Anonim'', phone = NULL, anonymized_at = now(), updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a4041''; '
  || 'UPDATE app.health_worker_license SET document_number = NULL, anonymized_at = now(), updated_at = now() WHERE health_worker_id = ''00000000-0000-7000-8000-0000000a4041''', 2);

SELECT pg_temp.uji_tolak('US-202 NEG profesi di luar daftar', 'rs_api',
  'UPDATE app.health_worker SET profession = ''bidan'' WHERE id = ''00000000-0000-7000-8000-0000000a4041''',
  '23514', 'ck_health_worker_profession');
SELECT pg_temp.uji_tolak('US-202 NEG status verifikasi di luar daftar', 'rs_api',
  'UPDATE app.health_worker SET verification_status = ''active'' WHERE id = ''00000000-0000-7000-8000-0000000a4041''',
  '23514', 'ck_health_worker_verification_status');
SELECT pg_temp.uji_tolak('US-202 NEG disetujui tanpa approved_at', 'rs_api',
  'UPDATE app.health_worker SET verification_status = ''approved'' WHERE id = ''00000000-0000-7000-8000-0000000a4041''',
  '23514', 'ck_health_worker_approved_at');
SELECT pg_temp.uji_tolak('US-202 NEG nomor HP bukan bentuk +62', 'rs_api',
  'UPDATE app.health_worker SET phone = ''081200001111'' WHERE id = ''00000000-0000-7000-8000-0000000a4041''',
  '23514', 'ck_health_worker_phone');
SELECT pg_temp.uji_tolak('US-202 NEG nama dengan spasi tepi', 'rs_api',
  'UPDATE app.health_worker SET full_name = '' dr. X'' WHERE id = ''00000000-0000-7000-8000-0000000a4041''',
  '23514', 'ck_health_worker_full_name');
SELECT pg_temp.uji_tolak('US-202 NEG profil hidup kedua untuk akun yang sama', 'rs_api',
  'INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status) VALUES (''00000000-0000-7000-8000-0000000a4042'', ''00000000-0000-7000-8000-0000000a4001'', ''00000000-0000-7000-8000-0000000a4011'', ''Nakes Kedua'', ''psychologist'', ''pending'')',
  '23505', 'uqp_health_worker_account_id');
SELECT pg_temp.uji_tolak('US-202 NEG klinik penaung tidak ada (FK)', 'rs_api',
  'INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status) VALUES (''00000000-0000-7000-8000-0000000a4043'', ''00000000-0000-7000-8000-0000000a4003'', ''00000000-0000-7000-8000-0000000a4099'', ''Nakes Ketiga'', ''doctor'', ''pending'')',
  '23503', 'fk_health_worker_partner_id');
SELECT pg_temp.uji_tolak('US-202 NEG SIP tanpa tanggal berakhir (DD A4.2)', 'rs_api',
  'INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, review_status) VALUES (''00000000-0000-7000-8000-0000000a4053'', ''00000000-0000-7000-8000-0000000a4041'', ''sip'', ''SIP-X'', ''pending'')',
  '23514', 'ck_health_worker_license_sip_expires_on');
SELECT pg_temp.uji_tolak('US-202 NEG dokumen tanpa berkas tidak dapat disetujui (KEPUTUSAN-1742)', 'rs_api',
  'UPDATE app.health_worker_license SET review_status = ''approved'', reviewed_at = now(), reviewed_by = ''00000000-0000-7000-8000-0000000a4002'' WHERE id = ''00000000-0000-7000-8000-0000000a4051''',
  '23514', 'ck_health_worker_license_file_review');
SELECT pg_temp.uji_tolak('US-202 NEG ditolak tanpa alasan', 'rs_api',
  'UPDATE app.health_worker_license SET review_status = ''rejected'', reviewed_at = now(), reviewed_by = ''00000000-0000-7000-8000-0000000a4002'' WHERE id = ''00000000-0000-7000-8000-0000000a4052''',
  '23514', 'ck_health_worker_license_review_decision');
SELECT pg_temp.uji_tolak('US-202 NEG kode jenis dokumen bukan bentuk kode', 'rs_api',
  'INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, review_status) VALUES (''00000000-0000-7000-8000-0000000a4054'', ''00000000-0000-7000-8000-0000000a4041'', ''STR Baru'', ''pending'')',
  '23514', 'ck_health_worker_license_document_type_code');
SELECT pg_temp.uji_tolak('US-202 NEG satu berkas untuk dua dokumen', 'rs_api',
  'UPDATE app.health_worker_license SET file_id = ''00000000-0000-7000-8000-0000000a4021'' WHERE id = ''00000000-0000-7000-8000-0000000a4051''',
  '23505', 'uq_health_worker_license_file_id');
SELECT pg_temp.uji_tolak('US-202 NEG hapus lunak tanpa alasan', 'rs_api',
  'UPDATE app.health_worker SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a4041''',
  '23514', 'ck_health_worker_soft_delete');
SELECT pg_temp.uji_tolak('US-202 NEG DELETE profil untuk rs_api (ADR-003)', 'rs_api',
  'DELETE FROM app.health_worker WHERE id = ''00000000-0000-7000-8000-0000000a4041''', '42501', 'permission denied for table health_worker');
SELECT pg_temp.uji_tolak('US-202 NEG DELETE izin untuk rs_api (ADR-003)', 'rs_api',
  'DELETE FROM app.health_worker_license WHERE id = ''00000000-0000-7000-8000-0000000a4051''', '42501', 'permission denied for table health_worker_license');
SELECT pg_temp.uji_tolak('US-202 NEG pekerja privasi mengubah status verifikasi', 'rs_privacy_worker_login',
  'UPDATE app.health_worker SET verification_status = ''rejected'' WHERE id = ''00000000-0000-7000-8000-0000000a4041''', '42501', 'permission denied for table health_worker');
SELECT pg_temp.uji_tolak('US-202 NEG pekerja privasi mengubah tanggal berakhir SIP', 'rs_privacy_worker_login',
  'UPDATE app.health_worker_license SET expires_on = ''2031-01-01'' WHERE id = ''00000000-0000-7000-8000-0000000a4052''', '42501', 'permission denied for table health_worker_license');
SELECT pg_temp.uji_tolak('US-202 NEG relay audit membaca profil', 'rs_audit_relay_login',
  'SELECT id FROM app.health_worker', '42501', 'permission denied for table health_worker');
SELECT pg_temp.uji_tolak('US-202 NEG rotasi kunci membaca izin', 'rs_key_rotation',
  'SELECT id FROM app.health_worker_license', '42501', 'permission denied for table health_worker_license');

-- US-203 (migrasi 20261215510000): konfirmasi afiliasi (M) dan keputusan verifikasi (T). Profil kedua milik akun pasien
-- sintetis hanya sebagai pemilik konfirmasi "asing" untuk FK komposit.
SELECT pg_temp.uji_boleh('US-203 rs_api membuat profil kedua (pemilik konfirmasi lain)', 'rs_api',
  'INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status) VALUES (''00000000-0000-7000-8000-0000000a4044'', ''00000000-0000-7000-8000-0000000a4003'', ''00000000-0000-7000-8000-0000000a4011'', ''Nakes Kedua'', ''psychologist'', ''pending'')', 1);
SELECT pg_temp.uji_boleh('US-203 rs_api mencatat konfirmasi afiliasi (tanggal, cara, nama petugas klinik) lalu memperbaruinya', 'rs_api',
  'INSERT INTO app.health_worker_affiliation_confirmation (id, created_by, updated_by, health_worker_id, confirmed_on, confirmation_method, clinic_officer_name) VALUES '
  || '(''00000000-0000-7000-8000-0000000a4061'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4041'', ''2026-12-14'', ''Telepon ke klinik'', ''Petugas Sintetis''), '
  || '(''00000000-0000-7000-8000-0000000a4062'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4044'', ''2026-12-14'', ''Email klinik'', ''Petugas Lain''); '
  || 'UPDATE app.health_worker_affiliation_confirmation SET confirmation_method = ''Surat klinik'', updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a4061''', 1);
SELECT pg_temp.uji_boleh('US-203 rs_api mencatat penolakan ber-kode alasan dan persetujuan yang merujuk konfirmasi miliknya', 'rs_api',
  'INSERT INTO app.health_worker_verification_decision (id, created_by, health_worker_id, decision, affiliation_confirmation_id, reason_code) VALUES '
  || '(''00000000-0000-7000-8000-0000000a4071'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4041'', ''rejected'', NULL, ''str_document_invalid''), '
  || '(''00000000-0000-7000-8000-0000000a4072'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4041'', ''approved'', ''00000000-0000-7000-8000-0000000a4061'', NULL)', 2);
SELECT pg_temp.uji_boleh('US-203 pekerja privasi menganonimkan nama petugas klinik', 'rs_privacy_worker_login',
  'UPDATE app.health_worker_affiliation_confirmation SET clinic_officer_name = ''Anonim'', anonymized_at = now(), updated_at = now() WHERE id = ''00000000-0000-7000-8000-0000000a4061''', 1);
SELECT pg_temp.uji_tolak('US-203 NEG persetujuan tanpa konfirmasi afiliasi (AC2, DD A4.4)', 'rs_api',
  'INSERT INTO app.health_worker_verification_decision (id, created_by, health_worker_id, decision) VALUES (''00000000-0000-7000-8000-0000000a4073'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4041'', ''approved'')',
  '23514', 'ck_hw_verif_decision_affiliation');
SELECT pg_temp.uji_tolak('US-203 NEG persetujuan merujuk konfirmasi tenaga kesehatan lain (FK komposit)', 'rs_api',
  'INSERT INTO app.health_worker_verification_decision (id, created_by, health_worker_id, decision, affiliation_confirmation_id) VALUES (''00000000-0000-7000-8000-0000000a4073'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4041'', ''approved'', ''00000000-0000-7000-8000-0000000a4062'')',
  '23503', 'fk_hw_verif_decision_affiliation_confirmation');
SELECT pg_temp.uji_tolak('US-203 NEG penolakan tanpa kode alasan (AC3)', 'rs_api',
  'INSERT INTO app.health_worker_verification_decision (id, created_by, health_worker_id, decision) VALUES (''00000000-0000-7000-8000-0000000a4073'', ''00000000-0000-7000-8000-0000000a4002'', ''00000000-0000-7000-8000-0000000a4041'', ''rejected'')',
  '23514', 'ck_hw_verif_decision_reason_code');
SELECT pg_temp.uji_tolak('US-203 NEG keputusan tanpa Verifikator (created_by)', 'rs_api',
  'INSERT INTO app.health_worker_verification_decision (id, health_worker_id, decision, reason_code) VALUES (''00000000-0000-7000-8000-0000000a4073'', ''00000000-0000-7000-8000-0000000a4041'', ''rejected'', ''str_document_invalid'')',
  '23514', 'ck_hw_verif_decision_created_by');
SELECT pg_temp.uji_tolak('US-203 NEG konfirmasi hidup kedua untuk tenaga kesehatan yang sama', 'rs_api',
  'INSERT INTO app.health_worker_affiliation_confirmation (id, health_worker_id, confirmed_on, confirmation_method, clinic_officer_name) VALUES (''00000000-0000-7000-8000-0000000a4063'', ''00000000-0000-7000-8000-0000000a4041'', ''2026-12-14'', ''Telepon'', ''Petugas'')',
  '23505', 'uqp_hw_affil_conf_health_worker_id');
SELECT pg_temp.uji_tolak('US-203 NEG cara konfirmasi kosong', 'rs_api',
  'UPDATE app.health_worker_affiliation_confirmation SET confirmation_method = '''' WHERE id = ''00000000-0000-7000-8000-0000000a4061''',
  '23514', 'ck_hw_affil_conf_confirmation_method');
SELECT pg_temp.uji_tolak('US-203 NEG keputusan tidak dapat diubah (T, ADR-004)', 'rs_api',
  'UPDATE app.health_worker_verification_decision SET decision = ''rejected'' WHERE id = ''00000000-0000-7000-8000-0000000a4072''',
  '42501', 'permission denied for table health_worker_verification_decision');
SELECT pg_temp.uji_tolak('US-203 NEG DELETE konfirmasi untuk rs_api (ADR-003)', 'rs_api',
  'DELETE FROM app.health_worker_affiliation_confirmation', '42501', 'permission denied for table health_worker_affiliation_confirmation');
SELECT pg_temp.uji_tolak('US-203 NEG pekerja privasi membaca keputusan', 'rs_privacy_worker_login',
  'SELECT id FROM app.health_worker_verification_decision', '42501', 'permission denied for table health_worker_verification_decision');
SELECT pg_temp.uji_tolak('US-203 NEG pekerja privasi mengubah tanggal konfirmasi', 'rs_privacy_worker_login',
  'UPDATE app.health_worker_affiliation_confirmation SET confirmed_on = ''2026-01-01'' WHERE id = ''00000000-0000-7000-8000-0000000a4061''', '42501', 'permission denied for table health_worker_affiliation_confirmation');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.health_worker) OR EXISTS (SELECT 1 FROM app.health_worker_license)
     OR EXISTS (SELECT 1 FROM app.health_worker_affiliation_confirmation)
     OR EXISTS (SELECT 1 FROM app.health_worker_verification_decision)
     OR EXISTS (SELECT 1 FROM app.account WHERE email LIKE 'a4-%@contoh.invalid') THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a4: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a4: tidak ada data uji tersisa (ROLLBACK)';
END $$;
