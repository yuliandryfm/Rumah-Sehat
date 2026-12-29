-- db/test/tabel-app-a9-konsultasi.sql: test tabel US-304 paket 1 (ADR-038; migrasi 20261224600000 dan 20261224610000)
-- di database ruang_sehat: consultation_tax_treatment (M), consultation_session (T, DD A9.1), order_parameter_snapshot
-- (T, DD A8.8), perluasan inventory_hold/order_price_quote/order_price_lock, trigger penjaga slot (ADR-038 butir 3.7),
-- penjaga wadah DEK sesi, penjaga sumber harga, penjaga percobaan bayar (butir 3.5), dan baris transisi konsultasi.
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik di db/test/kelas-app.sql. Satu
-- transaksi yang di-ROLLBACK. Data sintetis.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A9 US-304: komentar kelas, hak persis, trigger persis, transisi konsultasi persis',
  ARRAY(SELECT format('komentar %s: %s', v.t, coalesce(obj_description(v.t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.consultation_tax_treatment', 'class:M module:katalog'),
                       ('app.consultation_session', 'class:T module:konsultasi'),
                       ('app.order_parameter_snapshot', 'class:T module:pemesanan')) v(t, c)
         WHERE obj_description(v.t::regclass, 'pg_class') IS DISTINCT FROM v.c
        UNION ALL
        SELECT format('hak tabel %s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.consultation_tax_treatment', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE,rs_privacy_worker:SELECT'),
                       ('app.consultation_session', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.order_parameter_snapshot', 'rs_app:INSERT,rs_app:SELECT')) v(t, h),
               LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                          ',' ORDER BY 1) AS k
                          FROM pg_class c, aclexplode(c.relacl) x
                         WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) a
         WHERE a.k IS DISTINCT FROM v.h
        UNION ALL
        SELECT format('hak kolom consultation_session: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || a.attname || ':' || x.privilege_type, ',' ORDER BY a.attname, x.privilege_type) AS k
                  FROM pg_attribute a, aclexplode(a.attacl) x
                 WHERE a.attrelid = 'app.consultation_session'::regclass AND a.attnum > 0 AND NOT a.attisdropped) a
         WHERE a.k IS DISTINCT FROM 'rs_privacy_worker:chat_data_key_id:SELECT,rs_privacy_worker:clinical_data_key_id:SELECT,rs_privacy_worker:id:SELECT'
        UNION ALL
        SELECT format('trigger %s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES ('app.consultation_session', 'tg_consultation_session_container_guard,tg_consultation_session_reject_truncate,tg_consultation_session_reject_ud'),
                       ('app.order_parameter_snapshot', 'tg_order_parameter_snapshot_pb01_scope,tg_order_parameter_snapshot_reject_truncate,tg_order_parameter_snapshot_reject_ud'),
                       ('app.consultation_slot', 'tg_consultation_slot_booking_guard'),
                       ('app.consultation_tax_treatment', NULL)) v(t, harap),
               LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
                         WHERE tgrelid = v.t::regclass AND NOT tgisinternal) s
         WHERE s.x IS DISTINCT FROM v.harap
        UNION ALL
        SELECT format('transisi consultation: %s', coalesce(x, '<kosong>'))
          FROM (SELECT string_agg(coalesce(from_status, '_start') || '>' || to_status || '=' || array_to_string(allowed_actor_types, '+'),
                                  ',' ORDER BY coalesce(from_status, '_start') COLLATE "C", to_status COLLATE "C") AS x
                  FROM app.order_status_transition WHERE order_kind = 'consultation') t
         WHERE t.x IS DISTINCT FROM
           '_start>awaiting_payment=patient,awaiting_payment>cancelled_by_patient=patient,awaiting_payment>confirmed=system,'
           || 'awaiting_payment>expired=system,confirmed>cancelled_by_partner=health_worker+rs_admin+system,'
           || 'confirmed>cancelled_by_patient=patient,confirmed>health_worker_no_show=system,confirmed>in_progress=system,'
           || 'expired>confirmed=system,in_progress>completed=system,in_progress>health_worker_no_show=system,'
           || 'in_progress>patient_no_show=system'));

-- 2. Perilaku. Fixture (superuser, session_replication_role = replica supaya riwayat status tidak perlu lengkap):
-- pasien P; klinik K; nakes H (chat) dan H2; tarif R (H chat), R2 (H2 chat); slot S1, S2 (H chat), S3 (H2 chat);
-- pesanan konsultasi O1 (Menunggu pembayaran), O3 (Menunggu pembayaran, tanpa sesi), klinik O2; DEK sesi C1 (K1 chat,
-- K2 klinis) dan C3 (K3 chat, K4 klinis).
BEGIN;
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a9001', 'patient', 'pasien', 'sub-a9-pasien', 'a9-pasien@contoh.invalid', 'active', now()),
  ('00000000-0000-7000-8000-0000000a9004', 'health_worker', 'nakes', 'sub-a9-nakes', 'a9-nakes@contoh.invalid', 'active', now()),
  ('00000000-0000-7000-8000-0000000a9005', 'health_worker', 'nakes', 'sub-a9-nakes2', 'a9-nakes2@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES
  ('00000000-0000-7000-8000-0000000a9002', '00000000-0000-7000-8000-0000000a9001', 'normal', now());
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) VALUES
  ('00000000-0000-7000-8000-0000000a9003', '00000000-0000-7000-8000-0000000a9002', true, 'Pasien Konsultasi Sintetis', DATE '1990-01-01', 'female');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a9011', 'PT Klinik Konsultasi Sintetis', 'Klinik Konsultasi', 'clinic', 'Jl. Uji 9', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status, approved_at) VALUES
  ('00000000-0000-7000-8000-0000000a9021', '00000000-0000-7000-8000-0000000a9004', '00000000-0000-7000-8000-0000000a9011', 'Dokter Sintetis', 'doctor', 'approved', now()),
  ('00000000-0000-7000-8000-0000000a9022', '00000000-0000-7000-8000-0000000a9005', '00000000-0000-7000-8000-0000000a9011', 'Psikolog Sintetis', 'psychologist', 'approved', now());
INSERT INTO app.consultation_rate (id, health_worker_id, consultation_mode, fee_idr, duration_minutes, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a9031', '00000000-0000-7000-8000-0000000a9021', 'chat', 100000, 30, now() - interval '1 day'),
  ('00000000-0000-7000-8000-0000000a9032', '00000000-0000-7000-8000-0000000a9022', 'chat', 100000, 30, now() - interval '1 day');
INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) VALUES
  ('00000000-0000-7000-8000-0000000a9041', '00000000-0000-7000-8000-0000000a9021', 'chat', TIMESTAMPTZ '2030-01-01 09:00+07', TIMESTAMPTZ '2030-01-01 09:30+07'),
  ('00000000-0000-7000-8000-0000000a9042', '00000000-0000-7000-8000-0000000a9021', 'chat', TIMESTAMPTZ '2030-01-01 10:00+07', TIMESTAMPTZ '2030-01-01 10:30+07'),
  ('00000000-0000-7000-8000-0000000a9043', '00000000-0000-7000-8000-0000000a9022', 'chat', TIMESTAMPTZ '2030-01-01 09:00+07', TIMESTAMPTZ '2030-01-01 09:30+07');
INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES
  ('00000000-0000-7000-8000-0000000a9051', '00000000-0000-7000-8000-0000000a9001', 'RS-300101-A9K001', 'consultation',
   '00000000-0000-7000-8000-0000000a9002', '00000000-0000-7000-8000-0000000a9003', '00000000-0000-7000-8000-0000000a9011', gen_random_uuid()),
  ('00000000-0000-7000-8000-0000000a9052', '00000000-0000-7000-8000-0000000a9001', 'RS-300101-A9K002', 'clinic_registration',
   '00000000-0000-7000-8000-0000000a9002', '00000000-0000-7000-8000-0000000a9003', '00000000-0000-7000-8000-0000000a9011', gen_random_uuid()),
  ('00000000-0000-7000-8000-0000000a9053', '00000000-0000-7000-8000-0000000a9001', 'RS-300101-A9K003', 'consultation',
   '00000000-0000-7000-8000-0000000a9002', '00000000-0000-7000-8000-0000000a9003', '00000000-0000-7000-8000-0000000a9011', gen_random_uuid());
INSERT INTO app.order_state (patient_order_id, status, version) VALUES
  ('00000000-0000-7000-8000-0000000a9051', 'awaiting_payment', 1),
  ('00000000-0000-7000-8000-0000000a9052', 'awaiting_payment', 1),
  ('00000000-0000-7000-8000-0000000a9053', 'awaiting_payment', 1);
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a9061', 'consultation_chat', '00000000-0000-7000-8000-0000000a9071', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a9062', 'consultation_clinical', '00000000-0000-7000-8000-0000000a9071', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a9063', 'consultation_chat', '00000000-0000-7000-8000-0000000a9073', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a9064', 'consultation_clinical', '00000000-0000-7000-8000-0000000a9073', '\x0102', 'uji-kek:v1');
SET LOCAL session_replication_role = origin;

-- Sesi (DD A9.1, ADR-038 butir 5).
SELECT pg_temp.uji_tolak('A9 NEG KEPUTUSAN-2291: kunci chat dan klinis tertukar', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9051'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''chat'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 30, ''00000000-0000-7000-8000-0000000a9062'', ''00000000-0000-7000-8000-0000000a9061'')',
  '23514', 'ck_consultation_session_container_type');
SELECT pg_temp.uji_tolak('A9 NEG DD §0.2: DEK wadah sesi lain', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9051'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''chat'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 30, ''00000000-0000-7000-8000-0000000a9063'', ''00000000-0000-7000-8000-0000000a9062'')',
  '23503', 'fk_consultation_session_chat_data_key_id_id');
SELECT pg_temp.uji_tolak('A9 NEG ADR-038 3.7: jenis sesi berbeda dari slot', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9051'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''video'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 30, ''00000000-0000-7000-8000-0000000a9061'', ''00000000-0000-7000-8000-0000000a9062'')',
  '23503', 'fk_consultation_session_slot_health_worker_mode');
SELECT pg_temp.uji_tolak('A9 NEG DD A9.1: sesi untuk pendaftaran klinik', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9052'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''chat'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 30, ''00000000-0000-7000-8000-0000000a9061'', ''00000000-0000-7000-8000-0000000a9062'')',
  '23503', 'fk_consultation_session_patient_order_id_order_kind');
SELECT pg_temp.uji_tolak('A9 NEG: durasi tidak sama dengan jam sesi', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9051'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''chat'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 25, ''00000000-0000-7000-8000-0000000a9061'', ''00000000-0000-7000-8000-0000000a9062'')',
  '23514', 'ck_consultation_session_duration');
SELECT pg_temp.uji_tolak('A9 NEG T-20: keluhan bukan amplop v1', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chief_complaint_enc, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9051'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''chat'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 30, ''\x0102'', ''00000000-0000-7000-8000-0000000a9061'', ''00000000-0000-7000-8000-0000000a9062'')',
  '23514', 'ck_consultation_session_chief_complaint_enc_format');
SELECT pg_temp.uji_boleh('A9 US-304 AC1: sesi pesanan konsultasi pada slotnya', 'rs_api',
  'INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chief_complaint_enc, chat_data_key_id, clinical_data_key_id) VALUES (''00000000-0000-7000-8000-0000000a9071'', ''00000000-0000-7000-8000-0000000a9051'', ''consultation'', ''00000000-0000-7000-8000-0000000a9021'', ''00000000-0000-7000-8000-0000000a9041'', ''chat'', TIMESTAMPTZ ''2030-01-01 09:00+07'', TIMESTAMPTZ ''2030-01-01 09:30+07'', 30, ''\x0100000000000000000000000000000000000000000000000000000000'', ''00000000-0000-7000-8000-0000000a9061'', ''00000000-0000-7000-8000-0000000a9062'')', 1);
SELECT pg_temp.uji_tolak('A9 NEG ADR-004: UPDATE sesi', 'rs_api',
  'UPDATE app.consultation_session SET duration_minutes = 30', '42501', 'permission denied');

-- Penahanan slot konsultasi (DD A8.9, KU-09).
SELECT pg_temp.uji_tolak('A9 NEG DD A8.9: penahanan konsultasi dengan kolom rekanan', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, consultation_slot_id, partner_id, quantity) VALUES (gen_random_uuid(), now() + interval ''30 minutes'', ''consultation_slot'', ''00000000-0000-7000-8000-0000000a9051'', ''00000000-0000-7000-8000-0000000a9041'', ''00000000-0000-7000-8000-0000000a9011'', 1)',
  '23514', 'ck_inventory_hold_target');
SELECT pg_temp.uji_tolak('A9 NEG KEPUTUSAN-2291: penahanan atas slot selain slot sesi pesanan', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, consultation_slot_id, quantity) VALUES (gen_random_uuid(), now() + interval ''30 minutes'', ''consultation_slot'', ''00000000-0000-7000-8000-0000000a9051'', ''00000000-0000-7000-8000-0000000a9042'', 1)',
  '23503', 'fk_inventory_hold_patient_order_id_slot_id');
SELECT pg_temp.uji_boleh('A9 ADR-038 3.3: penahanan slot sesi', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, consultation_slot_id, quantity) VALUES (''00000000-0000-7000-8000-0000000a9081'', now() + interval ''30 minutes'', ''consultation_slot'', ''00000000-0000-7000-8000-0000000a9051'', ''00000000-0000-7000-8000-0000000a9041'', 1)', 1);
SELECT pg_temp.uji_tolak('A9 NEG KU-09: slot ditahan dua pesanan', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, consultation_slot_id, quantity) VALUES (gen_random_uuid(), now() + interval ''30 minutes'', ''consultation_slot'', ''00000000-0000-7000-8000-0000000a9053'', ''00000000-0000-7000-8000-0000000a9041'', 1)',
  '23505', 'uqp_inventory_hold_consultation_slot_id');

-- Penjaga slot (ADR-038 butir 3.6, 3.7).
SELECT pg_temp.uji_tolak('A9 NEG 3.6: jam slot yang ditahan digeser', 'rs_api',
  'UPDATE app.consultation_slot SET start_at = start_at + interval ''5 minutes'' WHERE id = ''00000000-0000-7000-8000-0000000a9041''',
  '23514', 'ck_consultation_slot_held_frozen');
SELECT pg_temp.uji_tolak('A9 NEG 3.6: slot yang ditahan dihapus lunak', 'rs_api',
  'UPDATE app.consultation_slot SET deleted_at = now(), delete_reason = ''uji'' WHERE id = ''00000000-0000-7000-8000-0000000a9041''',
  '23514', 'ck_consultation_slot_held_frozen');
SELECT pg_temp.uji_tolak('A9 NEG 3.7: slot dipesan pesanan yang belum Terkonfirmasi', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-0000000a9051'' WHERE id = ''00000000-0000-7000-8000-0000000a9041''',
  '23514', 'ck_consultation_slot_booking');
SELECT pg_temp.uji_boleh('A9 3.7: slot bebas tanpa penahanan dapat digeser', 'rs_api',
  'UPDATE app.consultation_slot SET start_at = start_at + interval ''5 minutes'', end_at = end_at + interval ''5 minutes'' WHERE id = ''00000000-0000-7000-8000-0000000a9042''', 1);
SET LOCAL session_replication_role = replica;
UPDATE app.order_state SET status = 'confirmed', version = 2 WHERE patient_order_id = '00000000-0000-7000-8000-0000000a9051';
SET LOCAL session_replication_role = origin;
SELECT pg_temp.uji_tolak('A9 NEG 3.7: slot dipesan pesanan yang sesinya di slot lain', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-0000000a9051'' WHERE id = ''00000000-0000-7000-8000-0000000a9043''',
  '23514', 'ck_consultation_slot_booking');
SELECT pg_temp.uji_boleh('A9 3.4 langkah 6: slot dipesan pesanan Terkonfirmasi berjam sama', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-0000000a9051'' WHERE id = ''00000000-0000-7000-8000-0000000a9041'' AND booked_order_id IS NULL AND deleted_at IS NULL', 1);
SELECT pg_temp.uji_tolak('A9 NEG 3.7: slot dipesan pindah pesanan', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-0000000a9053'' WHERE id = ''00000000-0000-7000-8000-0000000a9041''',
  '23514', 'ck_consultation_slot_booking');
SELECT pg_temp.uji_tolak('A9 NEG 3.7: slot dilepas pesanan yang tidak dibatalkan', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = NULL WHERE id = ''00000000-0000-7000-8000-0000000a9041''',
  '23514', 'ck_consultation_slot_booking');
SELECT pg_temp.uji_tolak('A9 NEG 3.7: tenaga kesehatan slot yang dipesan diganti', 'rs_api',
  'UPDATE app.consultation_slot SET health_worker_id = ''00000000-0000-7000-8000-0000000a9022'' WHERE id = ''00000000-0000-7000-8000-0000000a9041''',
  '23514', 'ck_consultation_slot_held_frozen');

-- Sumber harga (ADR-038 butir 4).
SELECT pg_temp.uji_tolak('A9 NEG butir 4: tarif tenaga kesehatan lain untuk sesi ini', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9051'', ''00000000-0000-7000-8000-0000000a9032'', d.id, ''percent'', 0, 100000, 0, 100000, true FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1',
  '23514', 'ck_order_price_source_kind');
SELECT pg_temp.uji_tolak('A9 NEG butir 4: tarif konsultasi untuk pendaftaran klinik', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9052'', ''00000000-0000-7000-8000-0000000a9031'', d.id, ''percent'', 0, 100000, 0, 100000, true FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1',
  '23514', 'ck_order_price_source_kind');
SELECT pg_temp.uji_tolak('A9 NEG butir 4: tanpa sumber harga', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, default_margin_id, margin_type, margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9051'', d.id, ''percent'', 0, 100000, 0, 100000, true FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1',
  '23514', 'ck_order_price_quote_single_source');
SELECT pg_temp.uji_boleh('A9 butir 4: ringkasan harga dari tarif sesi', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9051'', ''00000000-0000-7000-8000-0000000a9031'', d.id, ''percent'', 0, 100000, 0, 100000, true FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1', 1);

-- Penjaga percobaan bayar (butir 3.5): pesanan konsultasi tanpa penahanan tidak pernah mendapat instruksi. O3 tanpa
-- penahanan; harga terkunci ditulis replica (penjaga tarif metode dan sumber harga bukan sasaran di sini).
SET LOCAL session_replication_role = replica;
INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a9091', 'patient', 'VIRTUAL_ACCOUNT_A9', 'Uji', 'none', 'patient', now() - interval '1 day');
INSERT INTO app.order_price_lock (id, created_by, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp,
    service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id,
    payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr)
SELECT '00000000-0000-7000-8000-0000000a9092', '00000000-0000-7000-8000-0000000a9001', '00000000-0000-7000-8000-0000000a9053', '00000000-0000-7000-8000-0000000a9031',
       d.id, 'percent', 0, 100000, 0, 100000, 0, '00000000-0000-7000-8000-0000000a9091', 'VIRTUAL_ACCOUNT_A9', 0, 100000, 100000
  FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1;
SET LOCAL session_replication_role = origin;
SELECT pg_temp.uji_tolak('A9 NEG 3.5: percobaan bayar konsultasi tanpa penahanan', 'rs_api',
  'INSERT INTO app.payment_attempt (id, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9053'', ''00000000-0000-7000-8000-0000000a9092'', gen_random_uuid(), ''doku_simulation'', ''PP-'' || to_char(now() AT TIME ZONE ''Asia/Jakarta'', ''YYMMDD'') || ''-A9A9A9'', ''VIRTUAL_ACCOUNT_A9'', 100000, 1, now() + interval ''1 minute'')',
  '23514', 'ck_payment_attempt_within_hold');

-- Snapshot parameter (DD A8.8).
SELECT pg_temp.uji_tolak('A9 NEG DD A8.8: PB-07 tidak disimpan', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9092'', b.id, ''pb_07'', '''', 30, ''minute'' FROM app.business_parameter b LIMIT 1',
  '23514', 'ck_order_parameter_snapshot_(param_code|definition)');
SELECT pg_temp.uji_boleh('A9 DD A8.8: snapshot PB-02', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9092'', b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_02'' AND b.deleted_at IS NULL ORDER BY b.effective_from DESC LIMIT 1', 1);
SELECT pg_temp.uji_tolak('A9 NEG DD A8.8: parameter sama dua kali', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-0000000a9092'', b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_02'' AND b.deleted_at IS NULL ORDER BY b.effective_from DESC LIMIT 1',
  '23505', 'uq_order_parameter_snapshot_lock_param_scope');

-- PPN per profesi (KEPUTUSAN-2025).
SELECT pg_temp.uji_boleh('A9 KEPUTUSAN-2025: tanda PPN profesi', 'rs_api',
  'INSERT INTO app.consultation_tax_treatment (id, profession, tax_treatment) VALUES (gen_random_uuid(), ''psychologist'', ''exempt'')', 1);
SELECT pg_temp.uji_tolak('A9 NEG: dua tanda hidup untuk satu profesi', 'rs_api',
  'INSERT INTO app.consultation_tax_treatment (id, profession, tax_treatment) VALUES (gen_random_uuid(), ''psychologist'', NULL)',
  '23505', 'uqp_consultation_tax_treatment_profession');
SELECT pg_temp.uji_tolak('A9 NEG: nilai PPN di luar daftar', 'rs_api',
  'INSERT INTO app.consultation_tax_treatment (id, profession, tax_treatment) VALUES (gen_random_uuid(), ''doctor'', ''zero'')',
  '23514', 'ck_consultation_tax_treatment_tax_treatment');
ROLLBACK;
