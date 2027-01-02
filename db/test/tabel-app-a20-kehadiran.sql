-- db/test/tabel-app-a20-kehadiran.sql: test tabel US-1912 / US-1917 AC4 (migrasi 20261217700000; KEPUTUSAN-1788) di
-- database ruang_sehat: corporate_order_attendance (T), kehadiran peserta beku pesanan korporat. Didahului
-- db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas T generik di db/test/kelas-app.sql; penjaga
-- terdaftar di tabel-app-a19.sql. Berkas ini memeriksa struktur khusus dan perilaku dengan role sungguhan: rantai
-- koreksi lurus (ADR-004), FK komposit ke snapshot peserta dan tenant (ADR-028), penjaga status pesanan, hari layanan,
-- dan rekanan pelaksana (ADR-014 butir 3). Satu transaksi yang di-ROLLBACK. Data sintetis. Migrasi 20261227410000
-- (US-1915 AC4, UP-87): identity_confirmed hanya untuk status attended (ck_co_attendance_identity_confirmed). Migrasi
-- 20261231500000 (KEPUTUSAN-4032): sebelum hari jadwal berlaku hanya koreksi baris berlaku Hadir.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A20 US-1912: komentar kelas T, hak persis rs_app S,I, FK persis, CHECK/UQ persis, index persis, trigger persis',
  ARRAY(SELECT format('komentar: %s', coalesce(obj_description('app.corporate_order_attendance'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.corporate_order_attendance'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:korporat alias:co_attendance'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                  ',' ORDER BY 1) AS k
                  FROM pg_class c, aclexplode(c.relacl) x
                 WHERE c.oid = 'app.corporate_order_attendance'::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('FK: %s', coalesce(f.x, '<kosong>'))
          FROM (SELECT string_agg(conname || '=' || pg_get_constraintdef(oid), ';' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_attendance'::regclass AND contype = 'f') f
         WHERE f.x IS DISTINCT FROM
           'fk_co_attendance_order_participant_client=FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id) REFERENCES app.corporate_order_participant(corporate_order_id, corporate_participant_id, corporate_client_id);'
           || 'fk_co_attendance_partner_id=FOREIGN KEY (partner_id) REFERENCES app.partner(id);'
           || 'fk_co_attendance_previous=FOREIGN KEY (previous_id, corporate_order_id, corporate_participant_id) REFERENCES app.corporate_order_attendance(id, corporate_order_id, corporate_participant_id);'
           || 'fk_co_attendance_recorded_by=FOREIGN KEY (recorded_by) REFERENCES app.account(id)'
        UNION ALL
        SELECT format('CHECK/UQ: %s', coalesce(k.x, '<kosong>'))
          FROM (SELECT string_agg(conname, ',' ORDER BY conname) AS x FROM pg_constraint
                 WHERE conrelid = 'app.corporate_order_attendance'::regclass AND contype IN ('c', 'u')) k
         WHERE k.x IS DISTINCT FROM
           'ck_co_attendance_identity_confirmed,ck_co_attendance_not_self,ck_co_attendance_source,ck_co_attendance_status,uq_co_attendance_id_order_participant,uq_co_attendance_previous'
        UNION ALL
        SELECT pg_temp.uji_indeks('app.corporate_order_attendance', ARRAY[
          'CREATE INDEX ix_co_attendance_order_participant ON app.corporate_order_attendance USING btree (corporate_order_id, corporate_participant_id)',
          'CREATE UNIQUE INDEX pk_corporate_order_attendance ON app.corporate_order_attendance USING btree (id)',
          'CREATE UNIQUE INDEX uq_co_attendance_id_order_participant ON app.corporate_order_attendance USING btree (id, corporate_order_id, corporate_participant_id)',
          'CREATE UNIQUE INDEX uq_co_attendance_previous ON app.corporate_order_attendance USING btree (previous_id, corporate_order_id, corporate_participant_id) NULLS NOT DISTINCT'])
        UNION ALL
        SELECT format('trigger: %s', coalesce(s.x, '<kosong>'))
          FROM (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                 WHERE tgrelid = 'app.corporate_order_attendance'::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM 'tg_co_attendance_guard,tg_corporate_order_attendance_reject_truncate,tg_corporate_order_attendance_reject_ud'
        UNION ALL
        SELECT 'fungsi penjaga bukan SECURITY INVOKER atau dapat dieksekusi PUBLIC'
          FROM pg_proc p WHERE p.oid = 'app.fn_co_attendance_guard()'::regprocedure
           AND (p.prosecdef OR has_function_privilege('public', p.oid, 'EXECUTE'))));

-- 2. Perilaku. Fixture: O1 Terjadwal kemarin (hari layanan sudah tiba), O2 Menunggu pembayaran, O3 Terjadwal tiga hari
-- lagi, O4 jadwal dimajukan ke kemarin, O5 jadwal dimundurkan ke tiga hari lagi (jadwal berlaku, KEPUTUSAN-1791);
-- rekanan pelaksana R1 untuk semua, R2 rekanan lain. Riwayat status dan jadwal ditulis superuser dengan
-- session_replication_role = replica (fixture saja: invoice Lunas tidak relevan untuk tabel ini), lalu trigger aktif
-- kembali untuk semua pemeriksaan.
BEGIN;
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a6f01', 'corporate_admin', 'korporat', 'sub-a20-hadir-hr', 'a20-hadir-hr@contoh.invalid', 'active', now(), NULL),
  ('00000000-0000-7000-8000-0000000a6f02', 'rs_admin', 'admin', 'sub-a20-hadir-cs', 'a20-hadir-cs@contoh.invalid', 'active', now(), 'Layanan Pelanggan Sintetis');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a6f11', 'PT Hadir Sintetis', '9900000000601', '9900000000000601', 'Jl. Uji Hadir 1', '0210000601', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a6f21', 'PT Klinik Hadir Sintetis', 'Klinik Hadir', 'clinic', 'Jl. Uji 6', 'Bali', 'Denpasar', 'Asia/Makassar', 'own_system', 'active', 'active', now()),
  ('00000000-0000-7000-8000-0000000a6f22', 'PT Klinik Lain Sintetis', 'Klinik Lain', 'clinic', 'Jl. Uji 7', 'Bali', 'Denpasar', 'Asia/Makassar', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a6f31', 'mcu_hadir_uji', 'MCU hadir uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f41', '00000000-0000-7000-8000-0000000a6f21', '00000000-0000-7000-8000-0000000a6f31');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
SELECT o, '00000000-0000-7000-8000-0000000a6f01', '00000000-0000-7000-8000-0000000a6f11',
       '00000000-0000-7000-8000-0000000a6f41', '00000000-0000-7000-8000-0000000a6f21', 'partner_site', 5
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f51', '00000000-0000-7000-8000-0000000a6f52',
                    '00000000-0000-7000-8000-0000000a6f53']::uuid[]) o;
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), o, 1, NULL, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a6f01', gen_random_uuid()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f51', '00000000-0000-7000-8000-0000000a6f52',
                    '00000000-0000-7000-8000-0000000a6f53']::uuid[]) o;
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), o, v, f, t, a, CASE WHEN a = 'rs_admin' THEN '00000000-0000-7000-8000-0000000a6f02'::uuid END, gen_random_uuid()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f51', '00000000-0000-7000-8000-0000000a6f51',
                    '00000000-0000-7000-8000-0000000a6f53', '00000000-0000-7000-8000-0000000a6f53']::uuid[],
              ARRAY[2, 3, 2, 3], ARRAY['awaiting_payment', 'paid_awaiting_schedule', 'awaiting_payment', 'paid_awaiting_schedule'],
              ARRAY['paid_awaiting_schedule', 'scheduled', 'paid_awaiting_schedule', 'scheduled'],
              ARRAY['system', 'rs_admin', 'system', 'rs_admin']) z(o, v, f, t, a);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f51', 'scheduled', 3, '00000000-0000-7000-8000-0000000a6f11'),
  ('00000000-0000-7000-8000-0000000a6f52', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a6f11'),
  ('00000000-0000-7000-8000-0000000a6f53', 'scheduled', 3, '00000000-0000-7000-8000-0000000a6f11');
INSERT INTO app.corporate_order_schedule (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) VALUES
  ('00000000-0000-7000-8000-0000000a6f56', '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f51',
   '00000000-0000-7000-8000-0000000a6f11', now() - interval '1 day', 'Asia/Makassar'),
  ('00000000-0000-7000-8000-0000000a6f57', '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f53',
   '00000000-0000-7000-8000-0000000a6f11', now() + interval '3 days', 'Asia/Makassar');
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date)
SELECT p, '00000000-0000-7000-8000-0000000a6f11', 'Peserta Hadir ' || right(p::text, 2), 'hadir-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f61', '00000000-0000-7000-8000-0000000a6f62']::uuid[]) p;
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
SELECT gen_random_uuid(), o, '00000000-0000-7000-8000-0000000a6f11', p, 'Peserta Hadir ' || right(p::text, 2),
       'hadir-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f51', '00000000-0000-7000-8000-0000000a6f52',
                    '00000000-0000-7000-8000-0000000a6f53']::uuid[]) o,
       unnest(ARRAY['00000000-0000-7000-8000-0000000a6f61']::uuid[]) p;
-- O4 dan O5 (migrasi 20261227450000, KEPUTUSAN-1791): jadwal berlaku = revisi terakhir corporate_order_schedule_change.
-- O4: jadwal awal tiga hari lagi, revisi 1 lima hari lagi, revisi 2 kemarin (dimajukan; revisi terakhir yang berlaku,
-- bukan revisi paling awal atau paling akhir tanggalnya). O5: jadwal awal kemarin, revisi 1 tiga hari lagi (dimundurkan).
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
SELECT o, '00000000-0000-7000-8000-0000000a6f01', '00000000-0000-7000-8000-0000000a6f11',
       '00000000-0000-7000-8000-0000000a6f41', '00000000-0000-7000-8000-0000000a6f21', 'partner_site', 5
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f54', '00000000-0000-7000-8000-0000000a6f55']::uuid[]) o;
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), o, v, f, t, a, CASE WHEN a = 'corporate_admin' THEN '00000000-0000-7000-8000-0000000a6f01'::uuid
                                              WHEN a = 'rs_admin' THEN '00000000-0000-7000-8000-0000000a6f02'::uuid END, gen_random_uuid()
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f54', '00000000-0000-7000-8000-0000000a6f54', '00000000-0000-7000-8000-0000000a6f54',
                    '00000000-0000-7000-8000-0000000a6f55', '00000000-0000-7000-8000-0000000a6f55', '00000000-0000-7000-8000-0000000a6f55']::uuid[],
              ARRAY[1, 2, 3, 1, 2, 3], ARRAY[NULL, 'awaiting_payment', 'paid_awaiting_schedule', NULL, 'awaiting_payment', 'paid_awaiting_schedule'],
              ARRAY['awaiting_payment', 'paid_awaiting_schedule', 'scheduled', 'awaiting_payment', 'paid_awaiting_schedule', 'scheduled'],
              ARRAY['corporate_admin', 'system', 'rs_admin', 'corporate_admin', 'system', 'rs_admin']) z(o, v, f, t, a);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f54', 'scheduled', 3, '00000000-0000-7000-8000-0000000a6f11'),
  ('00000000-0000-7000-8000-0000000a6f55', 'scheduled', 3, '00000000-0000-7000-8000-0000000a6f11');
INSERT INTO app.corporate_order_schedule (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) VALUES
  ('00000000-0000-7000-8000-0000000a6f58', '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f54',
   '00000000-0000-7000-8000-0000000a6f11', date_trunc('minute', now()) + interval '3 days', 'Asia/Makassar'),
  ('00000000-0000-7000-8000-0000000a6f59', '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f55',
   '00000000-0000-7000-8000-0000000a6f11', date_trunc('minute', now()) - interval '1 day', 'Asia/Makassar');
INSERT INTO app.corporate_order_schedule_change (id, created_by, corporate_order_id, corporate_client_id, revision, starts_at, previous_starts_at, time_zone, reason_code) VALUES
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f54', '00000000-0000-7000-8000-0000000a6f11', 1,
   date_trunc('minute', now()) + interval '5 days', date_trunc('minute', now()) + interval '3 days', 'Asia/Makassar', 'company_request'),
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f54', '00000000-0000-7000-8000-0000000a6f11', 2,
   date_trunc('minute', now()) - interval '1 day', date_trunc('minute', now()) + interval '5 days', 'Asia/Makassar', 'clinic_declined'),
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a6f02', '00000000-0000-7000-8000-0000000a6f55', '00000000-0000-7000-8000-0000000a6f11', 1,
   date_trunc('minute', now()) + interval '3 days', date_trunc('minute', now()) - interval '1 day', 'Asia/Makassar', 'company_request');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
SELECT gen_random_uuid(), o, '00000000-0000-7000-8000-0000000a6f11', '00000000-0000-7000-8000-0000000a6f61', 'Peserta Hadir 61',
       'hadir-61@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f54', '00000000-0000-7000-8000-0000000a6f55']::uuid[]) o;
-- O6 (TD-2816, TD-2817): Terjadwal TANPA jadwal awal dan tanpa revisi (data rusak yang tidak dapat dibuat lewat API);
-- app.fn_co_effective_schedule tidak mengembalikan baris dan penjaga wajib menolak dengan galat hari layanan.
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a6f5a', '00000000-0000-7000-8000-0000000a6f01', '00000000-0000-7000-8000-0000000a6f11', '00000000-0000-7000-8000-0000000a6f41', '00000000-0000-7000-8000-0000000a6f21', 'partner_site', 5);
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
SELECT gen_random_uuid(), '00000000-0000-7000-8000-0000000a6f5a', v, f, t, a, CASE WHEN a = 'corporate_admin' THEN '00000000-0000-7000-8000-0000000a6f01'::uuid
                                              WHEN a = 'rs_admin' THEN '00000000-0000-7000-8000-0000000a6f02'::uuid END, gen_random_uuid()
  FROM unnest(ARRAY[1, 2, 3], ARRAY[NULL, 'awaiting_payment', 'paid_awaiting_schedule'],
              ARRAY['awaiting_payment', 'paid_awaiting_schedule', 'scheduled'],
              ARRAY['corporate_admin', 'system', 'rs_admin']) z(v, f, t, a);
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f5a', 'scheduled', 3, '00000000-0000-7000-8000-0000000a6f11');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) VALUES
  (gen_random_uuid(), '00000000-0000-7000-8000-0000000a6f5a', '00000000-0000-7000-8000-0000000a6f11', '00000000-0000-7000-8000-0000000a6f61', 'Peserta Hadir 61', 'hadir-61@contoh.invalid', DATE '1990-01-01');
-- O5 sesudah jadwal diundur (KEPUTUSAN-4032: peserta yang sudah tercatat Hadir langsung diproses): P62
-- tercatat Hadir dan P63 Tidak hadir pada hari jadwal lama (ditulis sebelum jadwal diundur; fixture replica).
INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) VALUES
  ('00000000-0000-7000-8000-0000000a6f63', '00000000-0000-7000-8000-0000000a6f11', 'Peserta Hadir 63', 'hadir-63@contoh.invalid', DATE '1990-01-01');
INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
SELECT gen_random_uuid(), '00000000-0000-7000-8000-0000000a6f55', '00000000-0000-7000-8000-0000000a6f11', p, 'Peserta Hadir ' || right(p::text, 2),
       'hadir-' || right(p::text, 2) || '@contoh.invalid', DATE '1990-01-01'
  FROM unnest(ARRAY['00000000-0000-7000-8000-0000000a6f62', '00000000-0000-7000-8000-0000000a6f63']::uuid[]) p;
INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES
  ('00000000-0000-7000-8000-0000000a6f81', '00000000-0000-7000-8000-0000000a6f55', '00000000-0000-7000-8000-0000000a6f62', '00000000-0000-7000-8000-0000000a6f11', 'attended', 'backoffice', '00000000-0000-7000-8000-0000000a6f02', gen_random_uuid()),
  ('00000000-0000-7000-8000-0000000a6f82', '00000000-0000-7000-8000-0000000a6f55', '00000000-0000-7000-8000-0000000a6f63', '00000000-0000-7000-8000-0000000a6f11', 'absent', 'backoffice', '00000000-0000-7000-8000-0000000a6f02', gen_random_uuid());
SET LOCAL session_replication_role = origin;

SELECT pg_temp.uji_boleh('A20 US-1912: Layanan Pelanggan mencatat hadir (baris pertama) sejak hari layanan', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a6f71'', ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1912: baris pertama kedua untuk peserta yang sama (riwayat bercabang)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', gen_random_uuid())',
  '23505', 'uq_co_attendance_previous');
SELECT pg_temp.uji_boleh('A20 US-1912: koreksi oleh rekanan pelaksana menggantikan baris berlaku (ADR-004)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a6f72'', ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', ''00000000-0000-7000-8000-0000000a6f71'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1912: pengganti kedua untuk baris yang sama (dua pencatat bersamaan)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f71'', gen_random_uuid())',
  '23505', 'uq_co_attendance_previous');
SELECT pg_temp.uji_tolak('A20 NEG US-1917 AC3: rekanan lain mencatat kehadiran peserta pesanan ini', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''partner'', ''00000000-0000-7000-8000-0000000a6f22'', ''00000000-0000-7000-8000-0000000a6f72'', gen_random_uuid())',
  '23514', 'ck_co_attendance_executing_partner');
SELECT pg_temp.uji_tolak('A20 NEG ADR-028: peserta yang tidak ada di snapshot pesanan', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f62'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', gen_random_uuid())',
  '23503', 'fk_co_attendance_order_participant_client');
SELECT pg_temp.uji_tolak('A20 NEG US-1912 AC1: pesanan Menunggu pembayaran', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f52'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', gen_random_uuid())',
  '23514', 'ck_co_attendance_order_status');
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1788: sebelum hari layanan', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f53'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_boleh('A20 KEPUTUSAN-1791: jadwal dimajukan ke kemarin (revisi terakhir) membuka pencatatan walau jadwal awal dan revisi sebelumnya belum tiba', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f54'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791: jadwal dimundurkan tiga hari lagi menolak pencatatan walau jadwal awal sudah lewat (Back Office)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_tolak('A20 NEG KEPUTUSAN-1791: jadwal dimundurkan menolak pencatatan rekanan pelaksana', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
-- Jadwal diundur sesudah sebagian peserta hadir (KEPUTUSAN-4032, migrasi 20261231500000): sebelum hari
-- jadwal berlaku hanya baris berlaku Hadir peserta yang sama yang dapat dikoreksi.
SELECT pg_temp.uji_boleh('A20 jadwal diundur: rekanan pelaksana mengoreksi baris berlaku Hadir sebelum hari jadwal baru', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, identity_confirmed, source, partner_id, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a6f84'', ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f62'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', true, ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', ''00000000-0000-7000-8000-0000000a6f81'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG jadwal diundur: pengganti baris Hadir yang sudah digantikan (bukan baris berlaku)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f62'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f81'', gen_random_uuid())',
  '23505', 'uq_co_attendance_previous');
SELECT pg_temp.uji_tolak('A20 NEG jadwal diundur: baris Hadir peserta lain tidak membuka pencatatan peserta ini', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f63'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f84'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_tolak('A20 NEG ADR-028 jadwal diundur: baris Hadir dengan perusahaan lain', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f62'', ''00000000-0000-7000-8000-0000000a6f12'', ''absent'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f84'', gen_random_uuid())',
  '23514', 'ck_co_attendance_order_status');
SELECT pg_temp.uji_boleh('A20 jadwal diundur: Layanan Pelanggan mengoreksi baris berlaku Hadir menjadi Tidak hadir', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a6f85'', ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f62'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f84'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG jadwal diundur: baris berlaku kini Tidak hadir, koreksi menunggu hari jadwal baru', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f62'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f85'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_tolak('A20 NEG jadwal diundur: peserta Tidak hadir di hari lama tidak dapat dikoreksi rekanan sebelum hari jadwal baru', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f63'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', ''00000000-0000-7000-8000-0000000a6f82'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_tolak('A20 NEG TD-2816: pesanan Terjadwal tanpa jadwal awal dan tanpa revisi (Back Office)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f5a'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_tolak('A20 NEG TD-2816: pesanan Terjadwal tanpa jadwal awal dan tanpa revisi (rekanan pelaksana)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f5a'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', ''partner'', ''00000000-0000-7000-8000-0000000a6f21'', gen_random_uuid())',
  '23514', 'ck_co_attendance_service_day');
SELECT pg_temp.uji_boleh('A20 TD-2817: fungsi jadwal berlaku O1 = jadwal awal (revisi 0)', 'rs_api',
  'SELECT 1 FROM app.fn_co_effective_schedule(''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f11'') WHERE revision = 0', 1);
SELECT pg_temp.uji_boleh('A20 TD-2817: fungsi jadwal berlaku O4 = revisi terakhir (2, kemarin), bukan revisi 1 atau jadwal awal', 'rs_api',
  'SELECT 1 FROM app.fn_co_effective_schedule(''00000000-0000-7000-8000-0000000a6f54'', ''00000000-0000-7000-8000-0000000a6f11'') WHERE revision = 2 AND starts_at < now()', 1);
SELECT pg_temp.uji_boleh('A20 TD-2817: fungsi jadwal berlaku O5 = revisi 1 (tiga hari lagi)', 'rs_api',
  'SELECT 1 FROM app.fn_co_effective_schedule(''00000000-0000-7000-8000-0000000a6f55'', ''00000000-0000-7000-8000-0000000a6f11'') WHERE revision = 1 AND starts_at > now()', 1);
SELECT pg_temp.uji_boleh('A20 NEG TD-2816: fungsi jadwal berlaku O6 tanpa jadwal awal dan tanpa revisi = tanpa baris', 'rs_api',
  'SELECT 1 FROM app.fn_co_effective_schedule(''00000000-0000-7000-8000-0000000a6f5a'', ''00000000-0000-7000-8000-0000000a6f11'')', 0);
SELECT pg_temp.uji_boleh('A20 NEG ADR-028: fungsi jadwal berlaku dengan perusahaan lain = tanpa baris (O4)', 'rs_api',
  'SELECT 1 FROM app.fn_co_effective_schedule(''00000000-0000-7000-8000-0000000a6f54'', ''00000000-0000-7000-8000-0000000a6f12'')', 0);
SELECT pg_temp.uji_tolak('A20 NEG TD-2817: role tanpa hak EXECUTE (pekerja privasi) memanggil fungsi jadwal berlaku', 'rs_privacy_worker_login',
  'SELECT 1 FROM app.fn_co_effective_schedule(''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f11'')', '42501', 'permission denied for function fn_co_effective_schedule');
SELECT pg_temp.uji_tolak('A20 NEG US-1912: pelaku tidak sesuai sumber (Back Office tanpa akun)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, partner_id, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f21'', ''00000000-0000-7000-8000-0000000a6f72'', gen_random_uuid())',
  '23514', 'ck_co_attendance_source');
SELECT pg_temp.uji_tolak('A20 NEG US-1915 AC4: konfirmasi identitas untuk peserta tidak hadir', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, identity_confirmed, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''absent'', true, ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f72'', gen_random_uuid())',
  '23514', 'ck_co_attendance_identity_confirmed');
SELECT pg_temp.uji_tolak('A20 NEG US-1912: status di luar hadir/tidak hadir', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''result_available'', ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f72'', gen_random_uuid())',
  '23514', 'ck_co_attendance_status');
SELECT pg_temp.uji_boleh('A20 US-1915 AC4: koreksi menjadi hadir dengan identitas dicocokkan (UP-87)', 'rs_api',
  'INSERT INTO app.corporate_order_attendance (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, identity_confirmed, source, recorded_by, previous_id, correlation_id) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a6f51'', ''00000000-0000-7000-8000-0000000a6f61'', ''00000000-0000-7000-8000-0000000a6f11'', ''attended'', true, ''backoffice'', ''00000000-0000-7000-8000-0000000a6f02'', ''00000000-0000-7000-8000-0000000a6f72'', gen_random_uuid())', 1);
SELECT pg_temp.uji_tolak('A20 NEG US-1912: rs_api UPDATE kehadiran (Transaksi, ADR-004)', 'rs_api',
  'UPDATE app.corporate_order_attendance SET status = ''attended''', '42501', 'permission denied for table corporate_order_attendance');
SELECT pg_temp.uji_tolak('A20 NEG US-1912: rs_api DELETE kehadiran', 'rs_api',
  'DELETE FROM app.corporate_order_attendance', '42501', 'permission denied for table corporate_order_attendance');
SELECT pg_temp.uji_tolak('A20 NEG US-1912: pemilik UPDATE kehadiran ditolak trigger', 'rs_migration',
  'UPDATE app.corporate_order_attendance SET status = ''attended''', '42501', '^immutable_violation: UPDATE on app\.corporate_order_attendance rejected$');
SELECT pg_temp.uji_tolak('A20 NEG US-1912: pemilik TRUNCATE kehadiran ditolak trigger', 'rs_migration',
  'TRUNCATE app.corporate_order_attendance', '42501', '^immutable_violation: TRUNCATE on app\.corporate_order_attendance rejected$');
SELECT pg_temp.uji_tolak('A20 NEG US-1912: pekerja privasi membaca kehadiran', 'rs_privacy_worker_login',
  'SELECT id FROM app.corporate_order_attendance', '42501', 'permission denied for table corporate_order_attendance');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_order_attendance) OR EXISTS (SELECT 1 FROM app.corporate_order)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a20-kehadiran: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a20-kehadiran: tidak ada data uji tersisa (ROLLBACK)';
END $$;
