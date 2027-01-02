-- db/test/tabel-app-a20-ringkasan.sql: test tabel US-1914 (migrasi 20261225200000; KEPUTUSAN-1789, KEPUTUSAN-258) di
-- database ruang_sehat: corporate_result_summary (T), kesimpulan kelaikan peserta beku pesanan korporat (isi terenkripsi,
-- satu DEK per baris). Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas T generik di
-- db/test/kelas-app.sql; penjaga terdaftar di tabel-app-a19.sql; kolom terenkripsi di tabel-app-a2.sql (T-20). Berkas ini
-- memeriksa struktur khusus dan perilaku dengan role sungguhan: rantai koreksi lurus (ADR-004), FK komposit ke snapshot
-- peserta dan tenant (ADR-028), FK ke DEK per baris (ADR-013), penjaga status pesanan dan hari layanan, serta hak
-- terbatas (tanpa UPDATE/DELETE; pekerja privasi hanya id dan data_key_id). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Migrasi 20261231500000 (KEPUTUSAN-4032): sebelum hari jadwal berlaku hanya peserta yang kehadiran
-- berlakunya Hadir.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A20 US-1914: komentar kelas T, hak persis rs_app S,I, FK persis, CHECK/UQ persis, index persis, trigger persis',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_result_summary'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_result_summary'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:co_result_summary'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_result_summary'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak kolom: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(att.attname || ':' || pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY att.attname) AS k
                  FROM pg_attribute att, aclexplode(att.attacl) x
                 WHERE att.attrelid = 'app.corporate_result_summary'::regclass AND att.attnum > 0) a
         WHERE a.k IS DISTINCT FROM 'data_key_id:rs_privacy_worker:SELECT,id:rs_privacy_worker:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_result_summary'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_co_result_summary_data_key_id_id=FOREIGN KEY (data_key_id, id) REFERENCES app.data_key(id, container_id);'
           || 'fk_co_result_summary_order_participant_client=FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id) REFERENCES app.corporate_order_participant(corporate_order_id, corporate_participant_id, corporate_client_id);'
           || 'fk_co_result_summary_previous=FOREIGN KEY (previous_id, corporate_order_id, corporate_participant_id) REFERENCES app.corporate_result_summary(id, corporate_order_id, corporate_participant_id);'
           || 'fk_co_result_summary_recorded_by=FOREIGN KEY (recorded_by) REFERENCES app.account(id)'
        UNION ALL
        SELECT format('CHECK/UQ: %s', coalesce(k.x, '<kosong>'))
          FROM (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_result_summary'::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM
           'ck_co_result_summary_enc_format,ck_co_result_summary_not_self,uq_co_result_summary_data_key_id,uq_co_result_summary_id_order_participant,uq_co_result_summary_previous'
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.corporate_result_summary'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_co_result_summary_guard,tg_corporate_result_summary_reject_truncate,tg_corporate_result_summary_reject_ud'
        UNION ALL
        SELECT 'fungsi penjaga bukan SECURITY INVOKER atau dapat dieksekusi PUBLIC'
          FROM pg_proc p WHERE p.oid = 'app.fn_co_result_summary_guard()'::regprocedure
           AND (p.prosecdef OR has_function_privilege('public', p.oid, 'EXECUTE'))));

-- 2. Perilaku. Fixture: O1 Terjadwal kemarin (hari layanan sudah tiba), O2 Menunggu pembayaran, O3 Terjadwal tiga hari
-- lagi, O4 jadwal dimajukan ke kemarin, O5 jadwal dimundurkan ke tiga hari lagi (jadwal berlaku, KEPUTUSAN-1791,
-- migrasi 20261228500000, TD-2760). Riwayat status dan jadwal ditulis superuser dengan session_replication_role = replica (fixture saja), lalu
-- trigger aktif kembali untuk semua pemeriksaan. Isi terenkripsi diwakili byte berformat sah (versi 1, >= 29 byte).
BEGIN;
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a7f01', 'corporate_admin', 'korporat', 'sub-a20-ringkasan-hr', 'a20-ringkasan-hr@contoh.invalid', 'active', now(), NULL),
  ('00000000-0000-7000-8000-0000000a7f02', 'rs_admin', 'admin', 'sub-a20-ringkasan-cs', 'a20-ringkasan-cs@contoh.invalid', 'active', now(), 'Layanan Pelanggan Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a7f11', 'PT Ringkasan Sintetis', '9900000000701', '9900000000000701', 'Jl. Uji Ringkasan 1', '0210000701', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a7f21', 'PT Klinik Ringkasan Sintetis', 'Klinik Ringkasan', 'clinic', 'Jl. Uji 8', 'Bali', 'Denpasar', 'Asia/Makassar', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a7f31', 'mcu_ringkasan_uji', 'MCU ringkasan uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a7f41', '00000000-0000-7000-8000-0000000a7f21', '00000000-0000-7000-8000-0000000a7f31');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
SELECT o, '00000000-0000-7000-8000-0000000a7f01', '00000000-0000-7000-8000-0000000a7f11',
       '00000000-0000-7000-8000-0000000a7f41', '00000000-0000-7000-8000-0000000a7f21', 'partner_site', 5
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f51', '00000000-0000-7000-8000-0000000a7f52',
                    '00000000-0000-7000-8000-0000000a7f53']::uuid[]) o;
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), o, 1, NULL, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a7f01', gen_random_uuid()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f51', '00000000-0000-7000-8000-0000000a7f52',
                    '00000000-0000-7000-8000-0000000a7f53']::uuid[]) o;
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), o, v, f, t, a, CASE WHEN a = 'rs_admin' THEN '00000000-0000-7000-8000-0000000a7f02'::uuid END, gen_random_uuid()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f51', '00000000-0000-7000-8000-0000000a7f51',
                    '00000000-0000-7000-8000-0000000a7f53', '00000000-0000-7000-8000-0000000a7f53']::uuid[],
              ARRAY[2, 3, 2, 3], ARRAY['awaiting_payment', 'paid_awaiting_schedule', 'awaiting_payment', 'paid_awaiting_schedule'],
              ARRAY['paid_awaiting_schedule', 'scheduled', 'paid_awaiting_schedule', 'scheduled'],
              ARRAY['system', 'rs_admin', 'system', 'rs_admin']) z(o, v, f, t, a);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a7f51', 'scheduled', 3, '00000000-0000-7000-8000-0000000a7f11'),
  ('00000000-0000-7000-8000-0000000a7f52', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a7f11'),
  ('00000000-0000-7000-8000-0000000a7f53', 'scheduled', 3, '00000000-0000-7000-8000-0000000a7f11');
INSERT INTO app.corporate_order_schedule (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) VALUES
  ('00000000-0000-7000-8000-0000000a7f56', '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f51',
   '00000000-0000-7000-8000-0000000a7f11', now() - interval '1 day', 'Asia/Makassar'),
  ('00000000-0000-7000-8000-0000000a7f57', '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f53',
   '00000000-0000-7000-8000-0000000a7f11', now() + interval '3 days', 'Asia/Makassar');
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
SELECT p, '00000000-0000-7000-8000-0000000a7f11', 'Peserta Ringkasan ' || right(p::text, 2), 'ringkasan-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f61', '00000000-0000-7000-8000-0000000a7f62']::uuid[]) p;
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
SELECT gen_random_uuid(), o, '00000000-0000-7000-8000-0000000a7f11', p, 'Peserta Ringkasan ' || right(p::text, 2),
       'ringkasan-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f51', '00000000-0000-7000-8000-0000000a7f52',
                    '00000000-0000-7000-8000-0000000a7f53']::uuid[]) o,
       unnest(ARRAY['00000000-0000-7000-8000-0000000a7f61']::uuid[]) p;
-- O4 dan O5 (migrasi 20261228500000, KEPUTUSAN-1791): jadwal berlaku = revisi terakhir corporate_order_schedule_change.
-- O4: jadwal awal tiga hari lagi, revisi 1 lima hari lagi, revisi 2 kemarin (dimajukan; revisi terakhir yang berlaku,
-- bukan revisi paling awal atau paling akhir tanggalnya). O5: jadwal awal kemarin, revisi 1 tiga hari lagi (dimundurkan).
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
SELECT o, '00000000-0000-7000-8000-0000000a7f01', '00000000-0000-7000-8000-0000000a7f11',
       '00000000-0000-7000-8000-0000000a7f41', '00000000-0000-7000-8000-0000000a7f21', 'partner_site', 5
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f54', '00000000-0000-7000-8000-0000000a7f55']::uuid[]) o;
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), o, v, f, t, a, CASE WHEN a = 'corporate_admin' THEN '00000000-0000-7000-8000-0000000a7f01'::uuid
                                              WHEN a = 'rs_admin' THEN '00000000-0000-7000-8000-0000000a7f02'::uuid END, gen_random_uuid()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f54', '00000000-0000-7000-8000-0000000a7f54', '00000000-0000-7000-8000-0000000a7f54',
                    '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f55']::uuid[],
              ARRAY[1, 2, 3, 1, 2, 3], ARRAY[NULL, 'awaiting_payment', 'paid_awaiting_schedule', NULL, 'awaiting_payment', 'paid_awaiting_schedule'],
              ARRAY['awaiting_payment', 'paid_awaiting_schedule', 'scheduled', 'awaiting_payment', 'paid_awaiting_schedule', 'scheduled'],
              ARRAY['corporate_admin', 'system', 'rs_admin', 'corporate_admin', 'system', 'rs_admin']) z(o, v, f, t, a);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a7f54', 'scheduled', 3, '00000000-0000-7000-8000-0000000a7f11'),
  ('00000000-0000-7000-8000-0000000a7f55', 'scheduled', 3, '00000000-0000-7000-8000-0000000a7f11');
INSERT INTO app.corporate_order_schedule (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) VALUES
  ('00000000-0000-7000-8000-0000000a7f58', '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f54',
   '00000000-0000-7000-8000-0000000a7f11', date_trunc('minute', now()) + interval '3 days', 'Asia/Makassar'),
  ('00000000-0000-7000-8000-0000000a7f59', '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f55',
   '00000000-0000-7000-8000-0000000a7f11', date_trunc('minute', now()) - interval '1 day', 'Asia/Makassar');
INSERT INTO app.corporate_order_schedule_change (id, created_by, corporate_order_id, corporate_client_id, revision, starts_at, previous_starts_at, time_zone, reason_code) VALUES
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f54', '00000000-0000-7000-8000-0000000a7f11', 1,
   date_trunc('minute', now()) + interval '5 days', date_trunc('minute', now()) + interval '3 days', 'Asia/Makassar', 'company_request'),
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f54', '00000000-0000-7000-8000-0000000a7f11', 2,
   date_trunc('minute', now()) - interval '1 day', date_trunc('minute', now()) + interval '5 days', 'Asia/Makassar', 'clinic_declined'),
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f11', 1,
   date_trunc('minute', now()) + interval '3 days', date_trunc('minute', now()) - interval '1 day', 'Asia/Makassar', 'company_request');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
SELECT gen_random_uuid(), o, '00000000-0000-7000-8000-0000000a7f11', '00000000-0000-7000-8000-0000000a7f61', 'Peserta Ringkasan 61',
       'ringkasan-61@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f54', '00000000-0000-7000-8000-0000000a7f55']::uuid[]) o;
-- O6 (TD-2816, TD-2817): Terjadwal TANPA jadwal awal dan tanpa revisi (data rusak yang tidak dapat dibuat lewat API);
-- app.fn_co_effective_schedule tidak mengembalikan baris dan penjaga wajib menolak dengan galat hari layanan.
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a7f5a', '00000000-0000-7000-8000-0000000a7f01', '00000000-0000-7000-8000-0000000a7f11', '00000000-0000-7000-8000-0000000a7f41', '00000000-0000-7000-8000-0000000a7f21', 'partner_site', 5);
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), '00000000-0000-7000-8000-0000000a7f5a', v, f, t, a, CASE WHEN a = 'corporate_admin' THEN '00000000-0000-7000-8000-0000000a7f01'::uuid
                                              WHEN a = 'rs_admin' THEN '00000000-0000-7000-8000-0000000a7f02'::uuid END, gen_random_uuid()
  FROM unnest(ARRAY[1, 2, 3], ARRAY[NULL, 'awaiting_payment', 'paid_awaiting_schedule'],
              ARRAY['awaiting_payment', 'paid_awaiting_schedule', 'scheduled'],
              ARRAY['corporate_admin', 'system', 'rs_admin']) z(v, f, t, a);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a7f5a', 'scheduled', 3, '00000000-0000-7000-8000-0000000a7f11');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a7f5a', '00000000-0000-7000-8000-0000000a7f11', '00000000-0000-7000-8000-0000000a7f61', 'Peserta Ringkasan 61', 'ringkasan-61@contoh.invalid', DATE '1990-01-01');
-- O5 sesudah jadwal diundur (KEPUTUSAN-4032: peserta yang sudah tercatat Hadir langsung diproses): P62
-- tercatat Hadir pada hari jadwal lama; P63 tercatat Hadir lalu dikoreksi Tidak hadir (baris berlaku = Tidak hadir);
-- P61 tanpa kehadiran. Ditulis sebelum jadwal diundur (fixture replica).
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) VALUES
  ('00000000-0000-7000-8000-0000000a7f63', '00000000-0000-7000-8000-0000000a7f11', 'Peserta Ringkasan 63', 'ringkasan-63@contoh.invalid', DATE '1990-01-01');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
SELECT gen_random_uuid(), '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f11', p, 'Peserta Ringkasan ' || right(p::text, 2),
       'ringkasan-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a7f62', '00000000-0000-7000-8000-0000000a7f63']::uuid[]) p;
INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES
  ('00000000-0000-7000-8000-0000000a7f81', '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f62', '00000000-0000-7000-8000-0000000a7f11', 'attended', 'backoffice', '00000000-0000-7000-8000-0000000a7f02', NULL, gen_random_uuid()),
  ('00000000-0000-7000-8000-0000000a7f82', '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f63', '00000000-0000-7000-8000-0000000a7f11', 'attended', 'backoffice', '00000000-0000-7000-8000-0000000a7f02', NULL, gen_random_uuid()),
  ('00000000-0000-7000-8000-0000000a7f83', '00000000-0000-7000-8000-0000000a7f55', '00000000-0000-7000-8000-0000000a7f63', '00000000-0000-7000-8000-0000000a7f11', 'absent', 'backoffice', '00000000-0000-7000-8000-0000000a7f02', '00000000-0000-7000-8000-0000000a7f82', gen_random_uuid());
SET LOCAL session_replication_role = origin;
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
SELECT d, 'corporate_result_summary', s, '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'
  FROM (VALUES ('00000000-0000-7000-8000-0000000a7f91'::uuid, '00000000-0000-7000-8000-0000000a7f71'::uuid),
               ('00000000-0000-7000-8000-0000000a7f92', '00000000-0000-7000-8000-0000000a7f72'),
               ('00000000-0000-7000-8000-0000000a7f93', '00000000-0000-7000-8000-0000000a7f73'),
               ('00000000-0000-7000-8000-0000000a7f94', '00000000-0000-7000-8000-0000000a7f74'),
               ('00000000-0000-7000-8000-0000000a7f95', '00000000-0000-7000-8000-0000000a7f75'),
               ('00000000-0000-7000-8000-0000000a7f96', '00000000-0000-7000-8000-0000000a7f76'),
               ('00000000-0000-7000-8000-0000000a7f97', '00000000-0000-7000-8000-0000000a7f77'),
               ('00000000-0000-7000-8000-0000000a7f98', '00000000-0000-7000-8000-0000000a7f78'),
               ('00000000-0000-7000-8000-0000000a7f99', '00000000-0000-7000-8000-0000000a7f79'),
               ('00000000-0000-7000-8000-0000000a7f9a', '00000000-0000-7000-8000-0000000a7f7a'),
               ('00000000-0000-7000-8000-0000000a7f9b', '00000000-0000-7000-8000-0000000a7f7b'),
               ('00000000-0000-7000-8000-0000000a7f9c', '00000000-0000-7000-8000-0000000a7f7c')) v(d, s);

SELECT pg_temp.uji_boleh('A20 US-1914: Layanan Pelanggan mencatat ringkasan (baris pertama) sejak hari layanan', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f71'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f91'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1914: baris pertama kedua untuk peserta yang sama (riwayat bercabang)', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f72'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f92'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23505', 'uq_co_result_summary_previous');
SELECT pg_temp.uji_boleh('A20 US-1914: koreksi menggantikan baris berlaku (ADR-004)', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f73'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f93'', ''00000000-0000-7000-8000-0000000a7f02'', ''00000000-0000-7000-8000-0000000a7f71'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1914: pengganti kedua untuk baris yang sama (dua pencatat bersamaan)', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f74'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f94'', ''00000000-0000-7000-8000-0000000a7f02'', ''00000000-0000-7000-8000-0000000a7f71'', gen_random_uuid())',
  '23505', 'uq_co_result_summary_previous');
SELECT pg_temp.uji_tolak('A20 NEG ADR-028: peserta yang tidak ada di snapshot pesanan', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f75'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f62'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f95'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23503', 'fk_co_result_summary_order_participant_client');
SELECT pg_temp.uji_tolak('A20 NEG ADR-013: DEK milik baris lain (wadah tidak cocok)', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f76'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f95'', ''00000000-0000-7000-8000-0000000a7f02'', ''00000000-0000-7000-8000-0000000a7f73'', gen_random_uuid())',
  '23503', 'fk_co_result_summary_data_key_id_id');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: pesanan Menunggu pembayaran', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f76'', ''00000000-0000-7000-8000-0000000a7f52'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f96'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_order_status');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: sebelum hari layanan', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f77'', ''00000000-0000-7000-8000-0000000a7f53'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f97'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_service_day');
SELECT pg_temp.uji_boleh('A20 KEPUTUSAN-1791 TD-2760: jadwal dimajukan ke kemarin (revisi terakhir) membuka pencatatan walau jadwal awal dan revisi sebelumnya belum tiba', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f78'', ''00000000-0000-7000-8000-0000000a7f54'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f98'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791 TD-2760: jadwal dimundurkan tiga hari lagi menolak pencatatan peserta tanpa kehadiran walau jadwal awal sudah lewat', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f79'', ''00000000-0000-7000-8000-0000000a7f55'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f99'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_service_day');
-- Jadwal diundur sesudah sebagian peserta hadir (KEPUTUSAN-4032, migrasi 20261231500000): sebelum hari
-- jadwal berlaku hanya peserta yang kehadiran berlakunya Hadir.
SELECT pg_temp.uji_boleh('A20 jadwal diundur: ringkasan peserta yang sudah tercatat Hadir sebelum hari jadwal baru', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f7a'', ''00000000-0000-7000-8000-0000000a7f55'', ''00000000-0000-7000-8000-0000000a7f62'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f9a'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG jadwal diundur: peserta yang Hadir-nya sudah dikoreksi menjadi Tidak hadir', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f7b'', ''00000000-0000-7000-8000-0000000a7f55'', ''00000000-0000-7000-8000-0000000a7f63'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f9b'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_service_day');
SELECT pg_temp.uji_tolak('A20 NEG ADR-028 jadwal diundur: peserta Hadir dengan perusahaan lain', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f7c'', ''00000000-0000-7000-8000-0000000a7f55'', ''00000000-0000-7000-8000-0000000a7f62'', ''00000000-0000-7000-8000-0000000a7f12'', decode(repeat(''01'', 40), ''hex''), ''00000000-0000-7000-8000-0000000a7f9c'', ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_order_status');
SELECT pg_temp.uji_tolak('A20 NEG TD-2816: pesanan Terjadwal tanpa jadwal awal dan tanpa revisi', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a7f5a'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', decode(repeat(''01'', 40), ''hex''), gen_random_uuid(), ''00000000-0000-7000-8000-0000000a7f02'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_service_day');
SELECT pg_temp.uji_tolak('A20 NEG ADR-013: isi bukan format terenkripsi (teks polos)', 'rs_api',
  'INSERT INTO app.corporate_result_summary (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, recorded_by, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a7f77'', ''00000000-0000-7000-8000-0000000a7f51'', ''00000000-0000-7000-8000-0000000a7f61'', ''00000000-0000-7000-8000-0000000a7f11'', ''\x666974'', ''00000000-0000-7000-8000-0000000a7f97'', ''00000000-0000-7000-8000-0000000a7f02'', ''00000000-0000-7000-8000-0000000a7f73'', gen_random_uuid())',
  '23514', 'ck_co_result_summary_enc_format');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: rs_api UPDATE ringkasan (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_result_summary SET recorded_by = recorded_by', '42501', 'permission denied for table corporate_result_summary');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: rs_api DELETE ringkasan', 'rs_api',
  'DELETE FROM app.corporate_result_summary', '42501', 'permission denied for table corporate_result_summary');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: pemilik UPDATE ringkasan ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_result_summary SET recorded_by = recorded_by', '42501', '^immutable_violation: UPDATE on app\.corporate_result_summary rejected$');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: pemilik TRUNCATE ringkasan ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_result_summary', '42501', '^immutable_violation: TRUNCATE on app\.corporate_result_summary rejected$');
SELECT pg_temp.uji_tolak('A20 NEG US-1914: pekerja privasi membaca isi terenkripsi', 'rs_privacy_worker_login',
  'SELECT summary_enc FROM app.corporate_result_summary', '42501', 'permission denied for table corporate_result_summary');
SELECT pg_temp.uji_boleh('A20 US-1914: pekerja privasi hanya membaca id dan data_key_id untuk pemusnahan DEK', 'rs_privacy_worker_login',
  'SELECT id, data_key_id FROM app.corporate_result_summary', 4);
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_result_summary) OR EXISTS (SELECT 1 FROM app.corporate_order)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20-ringkasan: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20-ringkasan: tidak ada data uji tersisa (ROLLBACK)';
END $$;
