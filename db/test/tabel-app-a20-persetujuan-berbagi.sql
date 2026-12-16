-- db/test/tabel-app-a20-persetujuan-berbagi.sql: test tabel A20 corporate_share_consent_record (L) dan seed teks
-- persetujuan berbagi ringkasan hasil (migrasi 20261217600000; US-1913, ADR-028 butir 3, KEPUTUSAN-257) di database
-- ruang_sehat. Aturan kelas L generik (hak tabel, trigger util) dijaga db/test/kelas-app.sql; di sini struktur khusus
-- (komentar, kolom, hak per kolom, index, FK, CHECK, fungsi dan trigger app.*) dan perilaku dengan role sungguhan
-- (positif dan negatif). Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Satu transaksi yang
-- di-ROLLBACK. Data sintetis.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A20 US-1913: komentar kelas L modul korporat, tanpa kolom berkomentar dan tanpa kolom *_enc',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_share_consent_record'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_share_consent_record'::regclass, 'pg_class')
               IS DISTINCT FROM 'class:L module:korporat alias:corp_share_consent log_category:pending_pt_24'
        UNION ALL
        SELECT format('kolom %s', attname) FROM pg_attribute
         WHERE attrelid = 'app.corporate_share_consent_record'::regclass AND attnum > 0 AND NOT attisdropped
           AND (col_description(attrelid, attnum) IS NOT NULL OR attname ~ '(_enc|_bidx)$')));
SELECT pg_temp.uji_nol('A20 US-1913: kolom persis',
  ARRAY(SELECT format('kolom: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                  ',' ORDER BY attnum) AS x
                  FROM pg_attribute WHERE attrelid = 'app.corporate_share_consent_record'::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE s.x IS DISTINCT FROM
           'id:uuid:nn,created_at:timestamp with time zone:nn,corporate_client_id:uuid:nn,corporate_order_id:uuid:nn,'
           || 'corporate_participant_id:uuid:nn,corporate_invitation_id:uuid:nn,consent_text_version_id:uuid:nn,action:text:nn,'
           || 'channel:text:nn,correlation_id:uuid:nn'));
SELECT pg_temp.uji_nol('A20 US-1913: hak persis (L: rs_app S,I; pekerja privasi DELETE + SELECT per kolom id, created_at, corporate_invitation_id); tanpa relay, PUBLIC',
  ARRAY(SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_share_consent_record'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT,rs_privacy_worker:DELETE'
        UNION ALL
        SELECT format('hak per kolom: %s', coalesce(b.k, '<kosong>'))
          FROM (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || x.privilege_type || ':' || att.attname, ','
                                  ORDER BY pg_get_userbyid(x.grantee) || ':' || x.privilege_type || ':' || att.attname) AS k
                  FROM pg_attribute att, aclexplode(att.attacl) x
                 WHERE att.attrelid = 'app.corporate_share_consent_record'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL) b
         WHERE b.k IS DISTINCT FROM
           'rs_privacy_worker:SELECT:corporate_invitation_id,rs_privacy_worker:SELECT:created_at,rs_privacy_worker:SELECT:id'));
SELECT pg_temp.uji_nol('A20 US-1913: CHECK, FK, dan index persis',
  ARRAY(SELECT x FROM (VALUES
      ('ck_corp_share_consent_action', 'CHECK ((action = ANY (ARRAY[''granted''::text, ''withdrawn''::text])))'),
      ('ck_corp_share_consent_channel', 'CHECK ((channel = ''patient_app''::text))'),
      ('fk_corp_share_consent_invitation_client_order_participant',
       'FOREIGN KEY (corporate_invitation_id, corporate_client_id, corporate_order_id, corporate_participant_id) REFERENCES app.corporate_invitation(id, corporate_client_id, corporate_order_id, corporate_participant_id)'),
      ('fk_corp_share_consent_invitation_response',
       'FOREIGN KEY (corporate_invitation_id) REFERENCES app.corporate_invitation_response(corporate_invitation_id)'),
      ('fk_corp_share_consent_consent_text_version_id',
       'FOREIGN KEY (consent_text_version_id) REFERENCES app.consent_text_version(id)')) v(n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k
                     ON k.conname = v.n AND k.conrelid = 'app.corporate_share_consent_record'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)
        UNION ALL
        SELECT format('jumlah constraint %s', count(*)) FROM pg_constraint
         WHERE conrelid = 'app.corporate_share_consent_record'::regclass AND contype <> 'n' HAVING count(*) <> 6
        UNION ALL
        SELECT format('index: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(pg_get_indexdef(indexrelid), ' | ' ORDER BY pg_get_indexdef(indexrelid)) AS x FROM pg_index
                 WHERE indrelid = 'app.corporate_share_consent_record'::regclass AND NOT indisprimary) s
         WHERE s.x IS DISTINCT FROM
           'CREATE INDEX ix_corp_share_consent_invitation_created_at ON app.corporate_share_consent_record USING btree (corporate_invitation_id, created_at DESC, id DESC)'));
SELECT pg_temp.uji_nol('A20 US-1913: fungsi jam server plpgsql, SECURITY INVOKER, search_path persis, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'app.fn_corporate_share_consent_record_server_time()' WHERE NOT EXISTS (
           SELECT 1 FROM pg_proc p
            WHERE p.oid = to_regprocedure('app.fn_corporate_share_consent_record_server_time()')
              AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
              AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
              AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
              AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_nol('A20 US-1913: trigger persis (reject_update, reject_truncate, server_time, guard_delete pending_pt_24 + end_action kosong)',
  ARRAY(SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(g.tgname || ':' || g.tgtype || ':' || g.tgfoid::regproc::text || ':'
                                  || regexp_replace(encode(g.tgargs, 'escape'), '\\000', ',', 'g') || ':' || g.tgenabled::text,
                                  ' | ' ORDER BY g.tgname) AS x
                  FROM pg_trigger g
                 WHERE g.tgrelid = 'app.corporate_share_consent_record'::regclass AND NOT g.tgisinternal) s
         WHERE s.x IS DISTINCT FROM
           'tg_corporate_share_consent_record_guard_delete:11:util.fn_guard_log_delete:pending_pt_24,created_at,{},rs_privacy_worker,:O'
           || ' | tg_corporate_share_consent_record_reject_truncate:34:util.fn_reject_modification::O'
           || ' | tg_corporate_share_consent_record_reject_update:18:util.fn_reject_modification::O'
           || ' | tg_corporate_share_consent_record_server_time:7:app.fn_corporate_share_consent_record_server_time::O'));
-- Seed teks DRAF: satu versi terbit jenis corporate_result_sharing dengan satu butir wajib bukan butir utama.
SELECT pg_temp.uji_nol('A20 US-1913: seed teks persetujuan berbagi (DRAF, terbit, satu butir wajib bukan utama)',
  ARRAY(SELECT 'versi seed tidak ada atau belum terbit' WHERE NOT EXISTS (
           SELECT 1 FROM app.consent_text_version
            WHERE id = '01a2008d-7400-7000-8000-000000000d01' AND consent_type = 'corporate_result_sharing'
              AND published_at IS NOT NULL AND deleted_at IS NULL AND content::jsonb ? 'draft_notice')
        UNION ALL
        SELECT 'butir seed tidak sesuai' WHERE NOT EXISTS (
           SELECT 1 FROM app.consent_item
            WHERE id = '01a2008d-7400-7000-8000-000000000d02' AND consent_text_version_id = '01a2008d-7400-7000-8000-000000000d01'
              AND item_code = 'corporate_result_sharing' AND is_required AND NOT is_primary AND deleted_at IS NULL)
        UNION ALL
        SELECT format('jumlah butir %s', count(*)) FROM app.consent_item
         WHERE consent_text_version_id = '01a2008d-7400-7000-8000-000000000d01' HAVING count(*) <> 1));

-- 2. Perilaku dengan role sungguhan.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a5f01', 'corporate_admin', 'korporat', 'sub-a20-share-hr', 'a20-share-hr@contoh.invalid', 'active', now()),
         ('00000000-0000-7000-8000-0000000a5f02', 'patient', 'pasien', 'sub-a20-share-pt', 'a20-share-pt@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a5f0a', '00000000-0000-7000-8000-0000000a5f02', 'normal');
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex)
  VALUES ('00000000-0000-7000-8000-0000000a5f0b', '00000000-0000-7000-8000-0000000a5f0a', true, NULL, 'Pasien Berbagi', DATE '1990-01-01', 'female');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin)
  VALUES ('00000000-0000-7000-8000-0000000a5f03', 'PT Berbagi Sintetis A', '9900000000951', '9900000000000951', 'Jl. Uji A', '0210000951', 'active', 'self_registered'),
         ('00000000-0000-7000-8000-0000000a5f04', 'PT Berbagi Sintetis B', '9900000000952', '9900000000000952', 'Jl. Uji B', '0210000952', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a5f05', 'PT Klinik Berbagi Sintetis', 'Klinik Berbagi', 'clinic', 'Jl. Uji 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind)
  VALUES ('00000000-0000-7000-8000-0000000a5f06', 'mcu_berbagi_uji', 'MCU berbagi uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available)
  VALUES ('00000000-0000-7000-8000-0000000a5f07', '00000000-0000-7000-8000-0000000a5f05', '00000000-0000-7000-8000-0000000a5f06', false);
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
  VALUES ('00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f01', '00000000-0000-7000-8000-0000000a5f03',
          '00000000-0000-7000-8000-0000000a5f07', '00000000-0000-7000-8000-0000000a5f05', 'partner_site', 2);
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
  VALUES ('00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f03', 'Peserta Berbagi', 'a20-share-pt@contoh.invalid', DATE '1990-01-01'),
         ('00000000-0000-7000-8000-0000000a5f12', '00000000-0000-7000-8000-0000000a5f03', 'Peserta Berbagi 2', 'a20-share-pt2@contoh.invalid', DATE '1990-01-01');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
  VALUES ('00000000-0000-7000-8000-0000000a5f13', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f11', 'Peserta Berbagi', 'a20-share-pt@contoh.invalid', DATE '1990-01-01'),
         ('00000000-0000-7000-8000-0000000a5f14', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f12', 'Peserta Berbagi 2', 'a20-share-pt2@contoh.invalid', DATE '1990-01-01');
-- Undangan 21 diterima (penautan), undangan 22 belum dijawab.
INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at)
  VALUES ('00000000-0000-7000-8000-0000000a5f21', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', now() + interval '3 days'),
         ('00000000-0000-7000-8000-0000000a5f22', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f12', now() + interval '3 days');
INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id)
  VALUES ('00000000-0000-7000-8000-0000000a5f31', '00000000-0000-7000-8000-0000000a5f21', '00000000-0000-7000-8000-0000000a5f03', 'accepted',
          '00000000-0000-7000-8000-0000000a5f02', '00000000-0000-7000-8000-0000000a5f0b');
RESET ROLE;

SELECT pg_temp.uji_boleh('A20 US-1913 rs_api mencatat persetujuan berbagi peserta tertaut', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f41', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'granted', 'patient_app', gen_random_uuid())$q$, 1);
SELECT pg_temp.uji_boleh('A20 US-1913 rs_api mencatat penarikan sebagai baris baru (berlaku ke depan)', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f42', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'withdrawn', 'patient_app', gen_random_uuid())$q$, 1);
SELECT pg_temp.uji_boleh('A20 US-1913 created_at mundur dari klien diganti jam server', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, created_at, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f43', now() - interval '30 days', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'granted', 'patient_app', gen_random_uuid())$q$, 1);
SELECT pg_temp.uji_nol('A20 US-1913 baris dengan created_at mundur tersimpan dengan jam server',
  ARRAY(SELECT 'created_at mundur tersimpan' FROM app.corporate_share_consent_record
         WHERE id = '00000000-0000-7000-8000-0000000a5f43' AND created_at < now()));
SELECT pg_temp.uji_tolak('A20 US-1913 NEG perusahaan lain dari undangan (FK komposit tenant)', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f49', '00000000-0000-7000-8000-0000000a5f04', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'granted', 'patient_app', gen_random_uuid())$q$,
  '23503', 'fk_corp_share_consent_invitation_client_order_participant');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG peserta lain dari undangan (FK komposit)', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f49', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f12', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'granted', 'patient_app', gen_random_uuid())$q$,
  '23503', 'fk_corp_share_consent_invitation_client_order_participant');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG undangan tanpa jawaban (belum tertaut)', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f49', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f12', '00000000-0000-7000-8000-0000000a5f22', '01a2008d-7400-7000-8000-000000000d01', 'granted', 'patient_app', gen_random_uuid())$q$,
  '23503', 'fk_corp_share_consent_invitation_response');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG aksi di luar daftar', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f49', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'shared', 'patient_app', gen_random_uuid())$q$,
  '23514', 'ck_corp_share_consent_action');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG kanal member area HR (hanya peserta lewat aplikasi pasien)', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f49', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '01a2008d-7400-7000-8000-000000000d01', 'granted', 'corporate_portal', gen_random_uuid())$q$,
  '23514', 'ck_corp_share_consent_channel');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG versi teks tidak ada', 'rs_api',
  $q$INSERT INTO app.corporate_share_consent_record (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, consent_text_version_id, action, channel, correlation_id) VALUES ('00000000-0000-7000-8000-0000000a5f49', '00000000-0000-7000-8000-0000000a5f03', '00000000-0000-7000-8000-0000000a5f08', '00000000-0000-7000-8000-0000000a5f11', '00000000-0000-7000-8000-0000000a5f21', '00000000-0000-7000-8000-0000000a5fff', 'granted', 'patient_app', gen_random_uuid())$q$,
  '23503', 'fk_corp_share_consent_consent_text_version_id');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG rs_api mengubah bukti (L)', 'rs_api',
  $q$UPDATE app.corporate_share_consent_record SET action = 'granted'$q$, '42501', 'permission denied for table corporate_share_consent_record');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG rs_api menghapus bukti', 'rs_api',
  $q$DELETE FROM app.corporate_share_consent_record$q$, '42501', 'permission denied for table corporate_share_consent_record');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG pemilik mengubah bukti ditolak trigger', 'rs_migration',
  $q$UPDATE app.corporate_share_consent_record SET action = 'granted'$q$, '42501', '^immutable_violation: UPDATE on app\.corporate_share_consent_record rejected$');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG pemilik TRUNCATE bukti ditolak trigger', 'rs_migration',
  $q$TRUNCATE app.corporate_share_consent_record$q$, '42501', '^immutable_violation: TRUNCATE on app\.corporate_share_consent_record rejected$');
-- Penjaga DELETE Log dengan fixture app.retention_policy (DD A6.6) selama tabel nyata belum ada (pola tabel-app-a3.sql);
-- bila sudah ada, berkas ini GAGAL supaya test diperbarui ke tabel nyata.
DO $$
BEGIN
  IF to_regclass('app.retention_policy') IS NOT NULL THEN
    RAISE EXCEPTION 'GAGAL fixture: app.retention_policy sudah ada; perbarui db/test/tabel-app-a20-persetujuan-berbagi.sql bagian penjaga DELETE';
  END IF;
END $$;
SET LOCAL ROLE rs_migration;
CREATE TABLE app.retention_policy (
  id uuid NOT NULL, data_category text NOT NULL, retention_months integer NOT NULL, end_action text NOT NULL,
  effective_from timestamptz NOT NULL, deleted_at timestamptz NULL,
  CONSTRAINT pk_retention_policy PRIMARY KEY (id));
GRANT SELECT ON app.retention_policy TO rs_privacy_worker;
RESET ROLE;
SELECT pg_temp.uji_tolak('A20 US-1913 NEG pekerja privasi menghapus bukti selama retensi menunggu PT-24', 'rs_privacy_worker_login',
  $q$DELETE FROM app.corporate_share_consent_record WHERE id = '00000000-0000-7000-8000-0000000a5f41'$q$, '42501', '^retention_not_set: pending_pt_24');
INSERT INTO app.retention_policy VALUES ('00000000-0000-7000-8000-0000000a5f91', 'pending_pt_24', 1, 'delete_row', now() - interval '1 day', NULL);
SELECT pg_temp.uji_tolak('A20 US-1913 NEG pekerja privasi menghapus bukti walau ada kebijakan: daftar end_action trigger kosong sampai PT-24', 'rs_privacy_worker_login',
  $q$DELETE FROM app.corporate_share_consent_record WHERE id = '00000000-0000-7000-8000-0000000a5f41'$q$, '42501', '^retention_action_not_allowed: pending_pt_24 delete_row');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG pekerja privasi membaca kolom aksi', 'rs_privacy_worker_login',
  $q$SELECT action FROM app.corporate_share_consent_record$q$, '42501', 'permission denied for table corporate_share_consent_record');
SELECT pg_temp.uji_tolak('A20 US-1913 NEG relay audit membaca bukti', 'rs_audit_relay_login',
  $q$SELECT id FROM app.corporate_share_consent_record$q$, '42501', 'permission denied for table corporate_share_consent_record');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_share_consent_record) OR EXISTS (SELECT 1 FROM app.corporate_invitation)
     OR EXISTS (SELECT 1 FROM app.corporate_order) OR EXISTS (SELECT 1 FROM app.corporate_client)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20-persetujuan-berbagi: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20-persetujuan-berbagi: tidak ada data uji tersisa (ROLLBACK)';
END $$;
