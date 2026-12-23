-- db/test/tabel-app-a8.sql: test tabel modul pemesanan untuk pendaftaran klinik/lab (US-402; migrasi 20261216200000):
-- A8.13 order_status_transition, A8.1 patient_order, A8.2 order_status_event, A8.3 order_state, A10.1 appointment,
-- order_price_quote (usulan), dan A8.9 inventory_hold di database ruang_sehat.
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A, T-01/T-20 generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus
-- (komentar kelas, hak persis, trigger) dan perilaku dengan role sungguhan (positif dan negatif). Satu transaksi yang
-- di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6, §0.9, A8.1-A8.3, A8.9, A8.13, A10.1; ADR-004; ADR-008; KU-05; AB-36.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A8/A10.1 komentar kelas dan modul',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.order_status_transition', 'class:M module:pemesanan'),
                       ('app.patient_order', 'class:T module:pemesanan'),
                       ('app.order_status_event', 'class:R module:pemesanan'),
                       ('app.order_state', 'class:P module:pemesanan'),
                       ('app.appointment', 'class:T module:pemesanan'),
                       ('app.order_price_quote', 'class:T module:pemesanan'),
                       ('app.inventory_hold', 'class:O module:pemesanan')) v(t, c)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM c));
SELECT pg_temp.uji_nol('A8/A10.1 hak tabel persis (M acuan: rs_app S + privasi S; T: S,I; R: S,I + privasi per kolom; P: S,I,U; O: S,I,U,D)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.order_status_transition', 'rs_app:SELECT,rs_privacy_worker:SELECT'),
                       ('app.patient_order', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.order_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.order_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'),
                       ('app.appointment', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.order_price_quote', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.inventory_hold', 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE')) v(t, h),
               LATERAL (SELECT string_agg(g, ',' ORDER BY g) AS k
                          FROM (SELECT CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type AS g
                                  FROM pg_class c, aclexplode(c.relacl) x
                                 WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) h) a
         WHERE a.k IS DISTINCT FROM v.h
        UNION ALL
        SELECT format('hak per kolom %s.%s', att.attrelid::regclass, att.attname) FROM pg_attribute att
         WHERE att.attrelid IN ('app.order_status_transition'::regclass, 'app.patient_order'::regclass,
                                'app.order_status_event'::regclass, 'app.order_state'::regclass, 'app.appointment'::regclass,
                                'app.order_price_quote'::regclass, 'app.inventory_hold'::regclass)
           AND att.attnum > 0 AND att.attacl IS NOT NULL
           AND NOT (att.attrelid = 'app.order_status_event'::regclass AND att.attname IN ('id', 'note_data_key_id'))));
SELECT pg_temp.uji_nol('A8/A10.1 trigger persis (T/R penolak ubah+truncate; rantai versi R; maju-saja P; M dan O tanpa trigger)',
  ARRAY(SELECT x FROM (
          SELECT format('%s.%s', tgrelid::regclass, tgname) AS x FROM pg_trigger
           WHERE tgrelid IN ('app.order_status_transition'::regclass, 'app.patient_order'::regclass,
                             'app.order_status_event'::regclass, 'app.order_state'::regclass, 'app.appointment'::regclass,
                             'app.order_price_quote'::regclass, 'app.inventory_hold'::regclass)
             AND NOT tgisinternal
          EXCEPT
          SELECT unnest(ARRAY[
            'app.patient_order.tg_patient_order_reject_ud', 'app.patient_order.tg_patient_order_reject_truncate',
            'app.order_status_event.tg_order_status_event_reject_ud', 'app.order_status_event.tg_order_status_event_reject_truncate',
            'app.order_status_event.tg_order_status_event_version_chain', 'app.order_state.tg_order_state_forward_only',
            -- US-802 slice 2: Terkonfirmasi dari Menunggu pembayaran/Kedaluwarsa hanya dengan capture (migrasi 20261217900000).
            'app.order_state.tg_order_state_paid_guard',
            'app.appointment.tg_appointment_reject_ud', 'app.appointment.tg_appointment_reject_truncate',
            'app.order_price_quote.tg_order_price_quote_reject_ud', 'app.order_price_quote.tg_order_price_quote_reject_truncate',
            -- US-304 (ADR-038 butir 4, migrasi 20261224600000): sumber harga sesuai jenis pesanan.
            'app.order_price_quote.tg_order_price_quote_source_guard'])) d
        UNION ALL
        SELECT format('jumlah trigger %s', count(*)) FROM pg_trigger
         WHERE tgrelid IN ('app.patient_order'::regclass, 'app.order_status_event'::regclass, 'app.order_state'::regclass,
                           'app.appointment'::regclass, 'app.order_price_quote'::regclass)
           AND NOT tgisinternal
        HAVING count(*) <> 12));
SELECT pg_temp.uji_nol('A8.13 transisi pendaftaran klinik dan lab sesuai PRD §3.6 (11 per jenis, awal hanya ke awaiting_payment)',
  ARRAY(SELECT format('%s: %s transisi', order_kind, count(*)) FROM app.order_status_transition
         WHERE order_kind IN ('clinic_registration', 'lab_registration') AND deleted_at IS NULL
         GROUP BY order_kind HAVING count(*) <> 11
        UNION ALL
        SELECT format('transisi awal %s -> %s', order_kind, to_status) FROM app.order_status_transition
         WHERE from_status IS NULL AND to_status <> 'awaiting_payment'
        UNION ALL
        SELECT 'transisi awal tanpa pelaku pasien' FROM app.order_status_transition
         WHERE from_status IS NULL AND order_kind IN ('clinic_registration', 'lab_registration')
           AND NOT ('patient' = ANY (allowed_actor_types))));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a8001', 'patient', 'pasien', 'sub-a8-pasien', 'a8-pasien@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a8011', '00000000-0000-7000-8000-0000000a8001', 'normal');
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex)
  VALUES ('00000000-0000-7000-8000-0000000a8021', '00000000-0000-7000-8000-0000000a8011', true, 'Pasien Sintetis A8', '1990-01-01', 'female');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                         system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a8031', 'PT Klinik Sintetis A8', 'Klinik A8', 'clinic', 'Jl. Uji 8', 'DKI Jakarta',
   'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now()),
  ('00000000-0000-7000-8000-0000000a8032', 'PT Lab Sintetis A8', 'Lab A8', 'lab', 'Jl. Uji 9', 'DKI Jakarta',
   'Jakarta Pusat', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind)
  VALUES ('00000000-0000-7000-8000-0000000a8041', 'konsul_umum_a8', 'Konsultasi umum A8', NULL);
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) VALUES
  ('00000000-0000-7000-8000-0000000a8051', '00000000-0000-7000-8000-0000000a8031', '00000000-0000-7000-8000-0000000a8041', true),
  ('00000000-0000-7000-8000-0000000a8052', '00000000-0000-7000-8000-0000000a8032', '00000000-0000-7000-8000-0000000a8041', true);
INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from)
  VALUES ('00000000-0000-7000-8000-0000000a8061', '00000000-0000-7000-8000-0000000a8051', 100000, 1, 1, now());
INSERT INTO app.default_margin (id, percent_bp, effective_from)
  VALUES ('00000000-0000-7000-8000-0000000a8071', 500, now());
RESET ROLE;

-- A8.1
SELECT pg_temp.uji_boleh('A8.1 rs_api membuat pesanan pendaftaran klinik', 'rs_api',
  'INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8101'', ''00000000-0000-7000-8000-0000000a8001'', ''RS-270301-2HQ8WN'', ''clinic_registration'', '
  || '''00000000-0000-7000-8000-0000000a8011'', ''00000000-0000-7000-8000-0000000a8021'', ''00000000-0000-7000-8000-0000000a8031'', '
  || '''00000000-0000-7000-8000-0000000a81f1'')', 1);
SELECT pg_temp.uji_tolak('A8.1 NEG kunci idempotensi yang sama untuk pasien yang sama (KU-05)', 'rs_api',
  'INSERT INTO app.patient_order (id, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8102'', ''RS-270301-2HQ8WP'', ''clinic_registration'', ''00000000-0000-7000-8000-0000000a8011'', '
  || '''00000000-0000-7000-8000-0000000a8021'', ''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a81f1'')',
  '23505', 'uq_patient_order_patient_id_client_request_id');
SELECT pg_temp.uji_tolak('A8.1 NEG nomor pesanan ganda', 'rs_api',
  'INSERT INTO app.patient_order (id, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8102'', ''RS-270301-2HQ8WN'', ''clinic_registration'', ''00000000-0000-7000-8000-0000000a8011'', '
  || '''00000000-0000-7000-8000-0000000a8021'', ''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a81f2'')',
  '23505', 'uq_patient_order_order_number');
SELECT pg_temp.uji_tolak('A8.1 NEG nomor pesanan dengan huruf I/L/O/U', 'rs_api',
  'INSERT INTO app.patient_order (id, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8102'', ''RS-270301-2HQ8WO'', ''clinic_registration'', ''00000000-0000-7000-8000-0000000a8011'', '
  || '''00000000-0000-7000-8000-0000000a8021'', ''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a81f2'')',
  '23514', 'ck_patient_order_order_number');
SELECT pg_temp.uji_tolak('A8.1 NEG pendaftaran tanpa penerima layanan', 'rs_api',
  'INSERT INTO app.patient_order (id, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8102'', ''RS-270301-2HQ8WP'', ''lab_registration'', ''00000000-0000-7000-8000-0000000a8011'', '
  || 'NULL, ''00000000-0000-7000-8000-0000000a8032'', ''00000000-0000-7000-8000-0000000a81f2'')',
  '23514', 'ck_patient_order_care_recipient');
SELECT pg_temp.uji_tolak('A8.1 NEG rs_api UPDATE pesanan (kelas T, ADR-004)', 'rs_api',
  'UPDATE app.patient_order SET partner_id = ''00000000-0000-7000-8000-0000000a8032''', '42501', 'permission denied for table patient_order');
SELECT pg_temp.uji_tolak('A8.1 NEG rs_api DELETE pesanan (kelas T)', 'rs_api',
  'DELETE FROM app.patient_order', '42501', 'permission denied for table patient_order');

-- A8.2 / A8.3
SELECT pg_temp.uji_tolak('A8.2 NEG transisi awal selain awaiting_payment (FK tabel transisi)', 'rs_api',
  'INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8201'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', 1, NULL, ''confirmed'', '
  || '''patient'', ''00000000-0000-7000-8000-0000000a8001'', ''00000000-0000-7000-8000-0000000a82f1'')',
  '23503', 'fk_order_status_event_order_kind_from_status_key_to_status');
SELECT pg_temp.uji_tolak('A8.2 NEG jenis pesanan berbeda dari pesanan', 'rs_api',
  'INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8201'', ''00000000-0000-7000-8000-0000000a8101'', ''lab_registration'', 1, NULL, ''awaiting_payment'', '
  || '''patient'', ''00000000-0000-7000-8000-0000000a8001'', ''00000000-0000-7000-8000-0000000a82f1'')',
  '23503', 'fk_order_status_event_patient_order_id_order_kind');
SELECT pg_temp.uji_tolak('A8.2 NEG pelaku pasien tanpa akun', 'rs_api',
  'INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8201'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', 1, NULL, ''awaiting_payment'', '
  || '''patient'', ''00000000-0000-7000-8000-0000000a82f1'')',
  '23514', 'ck_order_status_event_actor_account');
SELECT pg_temp.uji_tolak('A8.2 NEG versi pertama bukan 1 (rantai versi)', 'rs_api',
  'INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8201'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', 2, ''awaiting_payment'', ''expired'', '
  || '''system'', ''00000000-0000-7000-8000-0000000a82f1'')',
  '23514', 'ck_order_status_event_version_chain');
SELECT pg_temp.uji_boleh('A8.2 rs_api mencatat status awal "Menunggu pembayaran" oleh pasien', 'rs_api',
  'INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8201'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', 1, NULL, ''awaiting_payment'', '
  || '''patient'', ''00000000-0000-7000-8000-0000000a8001'', ''00000000-0000-7000-8000-0000000a82f1'')', 1);
SELECT pg_temp.uji_boleh('A8.2 versi yang sama dari transaksi lain tidak disisipkan (AB-36, ON CONFLICT)', 'rs_api',
  'INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8202'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', 1, NULL, ''awaiting_payment'', '
  || '''patient'', ''00000000-0000-7000-8000-0000000a8001'', ''00000000-0000-7000-8000-0000000a82f1'') '
  || 'ON CONFLICT ON CONSTRAINT uq_order_status_event_patient_order_id_version DO NOTHING', 0);
SELECT pg_temp.uji_tolak('A8.3 NEG proyeksi lahir bukan di versi 1', 'rs_api',
  'INSERT INTO app.order_state (patient_order_id, status, version) VALUES (''00000000-0000-7000-8000-0000000a8101'', ''awaiting_payment'', 2)',
  '23514', 'ck_order_state_forward_only');
SELECT pg_temp.uji_boleh('A8.3 rs_api memproyeksikan status awal', 'rs_api',
  'INSERT INTO app.order_state (patient_order_id, status, version) VALUES (''00000000-0000-7000-8000-0000000a8101'', ''awaiting_payment'', 1)', 1);
SELECT pg_temp.uji_tolak('A8.3 NEG proyeksi ke status tanpa riwayat', 'rs_api',
  'UPDATE app.order_state SET status = ''expired'', version = 2 WHERE patient_order_id = ''00000000-0000-7000-8000-0000000a8101''',
  '23503', 'fk_order_state_patient_order_id_version_status');
-- US-802 slice 2 (migrasi 20261217900000): riwayat "Terkonfirmasi" oleh sistem ada, tetapi pesanan belum punya
-- tangkapan dana, jadi proyeksi menolak (pembayaran sungguhan diuji di payment_patient_registration.rs).
SELECT pg_temp.uji_tolak('A8.3 NEG Terkonfirmasi dari Menunggu pembayaran tanpa tangkapan dana (US-802 AC2)', 'rs_api',
  'WITH e AS (INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, '
  || 'reason_code, actor_type, correlation_id) VALUES (''00000000-0000-7000-8000-0000000a8203'', '
  || '''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', 2, ''awaiting_payment'', ''confirmed'', '
  || '''payment_captured'', ''system'', ''00000000-0000-7000-8000-0000000a82f1'') RETURNING 1) '
  || 'UPDATE app.order_state SET status = ''confirmed'', version = 2 '
  || 'WHERE patient_order_id = ''00000000-0000-7000-8000-0000000a8101'' AND EXISTS (SELECT 1 FROM e)',
  '23514', 'ck_order_state_confirmed_requires_capture');
SELECT pg_temp.uji_tolak('A8.2 NEG rs_api UPDATE riwayat (kelas R)', 'rs_api',
  'UPDATE app.order_status_event SET reason_code = ''x''', '42501', 'permission denied for table order_status_event');
SELECT pg_temp.uji_tolak('A8.3 NEG rs_api DELETE proyeksi (kelas P)', 'rs_api',
  'DELETE FROM app.order_state', '42501', 'permission denied for table order_state');
SELECT pg_temp.uji_tolak('A8.2 NEG pekerja privasi membaca status riwayat', 'rs_privacy_worker_login',
  'SELECT to_status FROM app.order_status_event', '42501', 'permission denied for table order_status_event');
SELECT pg_temp.uji_tolak('A8.13 NEG rs_api menambah transisi (acuan hanya dibaca)', 'rs_api',
  'INSERT INTO app.order_status_transition (id, order_kind, from_status, to_status, allowed_actor_types) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8301'', ''clinic_registration'', NULL, ''confirmed'', ARRAY[''patient''])',
  '42501', 'permission denied for table order_status_transition');

-- A10.1
SELECT pg_temp.uji_tolak('A10.1 NEG pilihan layanan milik rekanan lain', 'rs_api',
  'INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, partner_service_external_id, '
  || 'partner_slot_external_id, service_name_snapshot, scheduled_start_at, scheduled_end_at, time_zone, check_in_code) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8402'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', '
  || '''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a8052'', ''svc-umum'', ''slot-2'', ''Konsultasi umum A8'', '
  || 'now() + interval ''1 day'', now() + interval ''1 day 30 minutes'', ''Asia/Jakarta'', ''2HQ8WN4M'')',
  '23503', 'fk_appointment_partner_service_offer_id_partner_id');
SELECT pg_temp.uji_tolak('A10.1 NEG rekanan berbeda dari pesanan', 'rs_api',
  'INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, partner_service_external_id, '
  || 'partner_slot_external_id, service_name_snapshot, scheduled_start_at, scheduled_end_at, time_zone, check_in_code) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8402'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', '
  || '''00000000-0000-7000-8000-0000000a8032'', ''00000000-0000-7000-8000-0000000a8052'', ''svc-umum'', ''slot-2'', ''Konsultasi umum A8'', '
  || 'now() + interval ''1 day'', now() + interval ''1 day 30 minutes'', ''Asia/Jakarta'', ''2HQ8WN4M'')',
  '23503', 'fk_appointment_patient_order_id_order_kind_partner_id');
SELECT pg_temp.uji_tolak('A10.1 NEG kode check-in bukan alfabet 32 karakter', 'rs_api',
  'INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, partner_service_external_id, '
  || 'partner_slot_external_id, service_name_snapshot, scheduled_start_at, scheduled_end_at, time_zone, check_in_code) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8402'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', '
  || '''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a8051'', ''svc-umum'', ''slot-2'', ''Konsultasi umum A8'', '
  || 'now() + interval ''1 day'', now() + interval ''1 day 30 minutes'', ''Asia/Jakarta'', ''2HQ8WNIL'')',
  '23514', 'ck_appointment_check_in_code');
SELECT pg_temp.uji_tolak('A10.1 NEG jadwal berakhir sebelum mulai', 'rs_api',
  'INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, partner_service_external_id, '
  || 'partner_slot_external_id, service_name_snapshot, scheduled_start_at, scheduled_end_at, time_zone, check_in_code) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8402'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', '
  || '''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a8051'', ''svc-umum'', ''slot-2'', ''Konsultasi umum A8'', '
  || 'now() + interval ''1 day'', now(), ''Asia/Jakarta'', ''2HQ8WN4M'')',
  '23514', 'ck_appointment_schedule');
-- Baris positif sesudah kasus NEG: setiap NEG memakai pesanan yang sama, jadi UQ satu appointment per pesanan
-- (23505) tidak boleh mendahului FK yang diuji.
SELECT pg_temp.uji_boleh('A10.1 rs_api membuat appointment dengan kode check-in', 'rs_api',
  'INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, partner_service_external_id, '
  || 'partner_slot_external_id, service_name_snapshot, scheduled_start_at, scheduled_end_at, time_zone, check_in_code) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8401'', ''00000000-0000-7000-8000-0000000a8101'', ''clinic_registration'', '
  || '''00000000-0000-7000-8000-0000000a8031'', ''00000000-0000-7000-8000-0000000a8051'', ''svc-umum'', ''slot-1'', ''Konsultasi umum A8'', '
  || 'now() + interval ''1 day'', now() + interval ''1 day 30 minutes'', ''Asia/Jakarta'', ''2HQ8WN4K'')', 1);
SELECT pg_temp.uji_tolak('A10.1 NEG rs_api UPDATE appointment (kelas T)', 'rs_api',
  'UPDATE app.appointment SET time_zone = ''Asia/Makassar''', '42501', 'permission denied for table appointment');

-- order_price_quote
SELECT pg_temp.uji_boleh('Salinan harga: harga rekanan + margin default 5%, PPN belum dihitung', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, partner_service_offer_id, partner_service_price_id, default_margin_id, margin_type, '
  || 'margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8501'', ''00000000-0000-7000-8000-0000000a8101'', ''00000000-0000-7000-8000-0000000a8051'', '
  || '''00000000-0000-7000-8000-0000000a8061'', ''00000000-0000-7000-8000-0000000a8071'', ''percent'', 500, 100000, 5000, 105000, true)', 1);
SELECT pg_temp.uji_tolak('Salinan harga NEG harga bayar bukan jumlah harga rekanan + margin', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, partner_service_offer_id, partner_service_price_id, default_margin_id, margin_type, '
  || 'margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8502'', ''00000000-0000-7000-8000-0000000a8101'', ''00000000-0000-7000-8000-0000000a8051'', '
  || '''00000000-0000-7000-8000-0000000a8061'', ''00000000-0000-7000-8000-0000000a8071'', ''percent'', 500, 100000, 5000, 104000, true)',
  '23514', 'ck_order_price_quote_amounts');
SELECT pg_temp.uji_tolak('Salinan harga NEG PPN dinyatakan sudah dihitung (KEPUTUSAN-669 belum diputuskan)', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, partner_service_offer_id, partner_service_price_id, default_margin_id, margin_type, '
  || 'margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8502'', ''00000000-0000-7000-8000-0000000a8101'', ''00000000-0000-7000-8000-0000000a8051'', '
  || '''00000000-0000-7000-8000-0000000a8061'', ''00000000-0000-7000-8000-0000000a8071'', ''percent'', 500, 100000, 5000, 105000, false)',
  '23514', 'ck_order_price_quote_tax_pending');
SELECT pg_temp.uji_tolak('Salinan harga NEG tanpa sumber margin', 'rs_api',
  'INSERT INTO app.order_price_quote (id, patient_order_id, partner_service_offer_id, partner_service_price_id, margin_type, '
  || 'margin_percent_bp, unit_partner_price_idr, unit_margin_idr, unit_price_idr, tax_pending) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8502'', ''00000000-0000-7000-8000-0000000a8101'', ''00000000-0000-7000-8000-0000000a8051'', '
  || '''00000000-0000-7000-8000-0000000a8061'', ''percent'', 500, 100000, 5000, 105000, true)',
  '23514', 'ck_order_price_quote_margin_source');
SELECT pg_temp.uji_tolak('Salinan harga NEG UPDATE (kelas T)', 'rs_api',
  'UPDATE app.order_price_quote SET unit_price_idr = 1', '42501', 'permission denied for table order_price_quote');

SELECT pg_temp.uji_tolak('A8.1 NEG pemilik UPDATE pesanan ditolak trigger', 'rs_migration',
  'UPDATE app.patient_order SET partner_id = partner_id', '42501', '^immutable_violation: UPDATE on app\.patient_order rejected$');
SELECT pg_temp.uji_tolak('A8.2 NEG pemilik DELETE riwayat ditolak trigger', 'rs_migration',
  'DELETE FROM app.order_status_event', '42501', '^immutable_violation: DELETE on app\.order_status_event rejected$');
SELECT pg_temp.uji_tolak('Salinan harga NEG pemilik UPDATE ditolak trigger', 'rs_migration',
  'UPDATE app.order_price_quote SET unit_price_idr = unit_price_idr', '42501', '^immutable_violation: UPDATE on app\.order_price_quote rejected$');

-- A8.9
SELECT pg_temp.uji_boleh('A8.9 rs_api menyimpan penahanan slot rekanan sampai PB-07', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, partner_id, partner_slot_external_id, quantity, partner_hold_ref) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8601'', now() + interval ''30 minutes'', ''partner_slot'', ''00000000-0000-7000-8000-0000000a8101'', '
  || '''00000000-0000-7000-8000-0000000a8031'', ''slot-1'', 1, ''hold-abc'')', 1);
SELECT pg_temp.uji_tolak('A8.9 NEG penahanan kedua untuk pesanan yang sama', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, partner_id, partner_slot_external_id, quantity, partner_hold_ref) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8602'', now() + interval ''30 minutes'', ''partner_slot'', ''00000000-0000-7000-8000-0000000a8101'', '
  || '''00000000-0000-7000-8000-0000000a8031'', ''slot-1'', 1, ''hold-abd'')',
  '23505', 'uq_inventory_hold_patient_order_id');
SELECT pg_temp.uji_tolak('A8.9 NEG berakhir sebelum dibuat', 'rs_api',
  'UPDATE app.inventory_hold SET expires_at = created_at - interval ''1 second'' WHERE id = ''00000000-0000-7000-8000-0000000a8601''',
  '23514', 'ck_inventory_hold_expires_at');
SELECT pg_temp.uji_tolak('A8.9 NEG ID penahanan rekanan tidak aman path', 'rs_api',
  'UPDATE app.inventory_hold SET partner_hold_ref = ''../x'' WHERE id = ''00000000-0000-7000-8000-0000000a8601''',
  '23514', 'ck_inventory_hold_partner_hold_ref');
SELECT pg_temp.uji_boleh('A8.9 rs_api menghapus penahanan berakhir (kelas O)', 'rs_api',
  'DELETE FROM app.inventory_hold WHERE id = ''00000000-0000-7000-8000-0000000a8601''', 1);
ROLLBACK;

-- 3. order_reminder (US-1002, migrasi 20261217100000; T usulan di luar DD): struktur, hak, trigger, dan perilaku.
SELECT pg_temp.uji_nol('order_reminder komentar kelas, hak persis (T: rs_app S,I), dan trigger penolak',
  ARRAY(SELECT format('kelas: %s', coalesce(obj_description('app.order_reminder'::regclass, 'pg_class'), '<tidak ada>'))
         WHERE obj_description('app.order_reminder'::regclass, 'pg_class') IS DISTINCT FROM 'class:T module:pemesanan'
        UNION ALL
        SELECT format('hak: %s', coalesce(a.k, '<kosong>'))
          FROM (SELECT string_agg(g, ',' ORDER BY g) AS k
                  FROM (SELECT CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type AS g
                          FROM pg_class c, aclexplode(c.relacl) x
                         WHERE c.oid = 'app.order_reminder'::regclass AND x.grantee <> c.relowner) h) a
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'
        UNION ALL
        SELECT format('hak per kolom %s', att.attname) FROM pg_attribute att
         WHERE att.attrelid = 'app.order_reminder'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL
        UNION ALL
        SELECT x FROM (
          SELECT format('%s.%s', tgrelid::regclass, tgname) AS x FROM pg_trigger
           WHERE tgrelid = 'app.order_reminder'::regclass AND NOT tgisinternal
          EXCEPT
          SELECT unnest(ARRAY['app.order_reminder.tg_order_reminder_reject_ud',
                              'app.order_reminder.tg_order_reminder_reject_truncate'])) d
        UNION ALL
        SELECT format('jumlah trigger %s', count(*)) FROM pg_trigger
         WHERE tgrelid = 'app.order_reminder'::regclass AND NOT tgisinternal
        HAVING count(*) <> 2));

BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a8701', 'patient', 'pasien', 'sub-a8-pengingat', 'a8-pengingat@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a8711', '00000000-0000-7000-8000-0000000a8701', 'normal');
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex)
  VALUES ('00000000-0000-7000-8000-0000000a8721', '00000000-0000-7000-8000-0000000a8711', true, 'Pasien Sintetis Pengingat', '1990-01-01', 'male');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone,
                         system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a8731', 'PT Klinik Sintetis Pengingat', 'Klinik Pengingat', 'clinic', 'Jl. Uji 10',
   'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.patient_order (id, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id)
  VALUES ('00000000-0000-7000-8000-0000000a8741', 'RS-270301-2HQ8WR', 'clinic_registration', '00000000-0000-7000-8000-0000000a8711',
          '00000000-0000-7000-8000-0000000a8721', '00000000-0000-7000-8000-0000000a8731', '00000000-0000-7000-8000-0000000a87f1');
RESET ROLE;

SELECT pg_temp.uji_boleh('order_reminder rs_api mencatat pengingat reminder_1 terkirim dengan baris PB-08', 'rs_api',
  'INSERT INTO app.order_reminder (id, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8751'', ''00000000-0000-7000-8000-0000000a8741'', ''reminder_1'', ''sent'', now(), '
  || '(SELECT id FROM app.business_parameter WHERE param_code = ''pb_08'' AND scope_key = ''reminder_1'' AND deleted_at IS NULL '
  || 'ORDER BY effective_from DESC LIMIT 1))', 1);
SELECT pg_temp.uji_boleh('order_reminder lingkup yang sama dari transaksi lain tidak disisipkan (ON CONFLICT)', 'rs_api',
  'INSERT INTO app.order_reminder (id, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a8752'', patient_order_id, reminder_key, ''skipped'', due_at, business_parameter_id '
  || 'FROM app.order_reminder WHERE id = ''00000000-0000-7000-8000-0000000a8751'' '
  || 'ON CONFLICT ON CONSTRAINT uq_order_reminder_patient_order_id_reminder_key DO NOTHING', 0);
SELECT pg_temp.uji_tolak('order_reminder NEG lingkup di luar PB-08', 'rs_api',
  'INSERT INTO app.order_reminder (id, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a8753'', patient_order_id, ''reminder_3'', outcome, due_at, business_parameter_id '
  || 'FROM app.order_reminder WHERE id = ''00000000-0000-7000-8000-0000000a8751''',
  '23514', 'ck_order_reminder_reminder_key');
SELECT pg_temp.uji_tolak('order_reminder NEG hasil di luar sent/skipped', 'rs_api',
  'INSERT INTO app.order_reminder (id, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a8753'', patient_order_id, ''reminder_2'', ''queued'', due_at, business_parameter_id '
  || 'FROM app.order_reminder WHERE id = ''00000000-0000-7000-8000-0000000a8751''',
  '23514', 'ck_order_reminder_outcome');
SELECT pg_temp.uji_tolak('order_reminder NEG pelaku akun (pengingat selalu oleh sistem)', 'rs_api',
  'INSERT INTO app.order_reminder (id, created_by, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a8753'', ''00000000-0000-7000-8000-0000000a8701'', patient_order_id, ''reminder_2'', '
  || 'outcome, due_at, business_parameter_id FROM app.order_reminder WHERE id = ''00000000-0000-7000-8000-0000000a8751''',
  '23514', 'ck_order_reminder_created_by');
SELECT pg_temp.uji_tolak('order_reminder NEG pesanan tidak ada', 'rs_api',
  'INSERT INTO app.order_reminder (id, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) '
  || 'SELECT ''00000000-0000-7000-8000-0000000a8753'', ''00000000-0000-7000-8000-0000000a87ff'', ''reminder_2'', outcome, due_at, '
  || 'business_parameter_id FROM app.order_reminder WHERE id = ''00000000-0000-7000-8000-0000000a8751''',
  '23503', 'fk_order_reminder_patient_order_id');
SELECT pg_temp.uji_tolak('order_reminder NEG baris parameter tidak ada', 'rs_api',
  'INSERT INTO app.order_reminder (id, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) VALUES '
  || '(''00000000-0000-7000-8000-0000000a8753'', ''00000000-0000-7000-8000-0000000a8741'', ''reminder_2'', ''sent'', now(), '
  || '''00000000-0000-7000-8000-0000000a87fe'')',
  '23503', 'fk_order_reminder_business_parameter_id');
SELECT pg_temp.uji_tolak('order_reminder NEG rs_api UPDATE (kelas T, ADR-004)', 'rs_api',
  'UPDATE app.order_reminder SET outcome = ''skipped''', '42501', 'permission denied for table order_reminder');
SELECT pg_temp.uji_tolak('order_reminder NEG rs_api DELETE (kelas T)', 'rs_api',
  'DELETE FROM app.order_reminder', '42501', 'permission denied for table order_reminder');
SELECT pg_temp.uji_tolak('order_reminder NEG pemilik UPDATE ditolak trigger', 'rs_migration',
  'UPDATE app.order_reminder SET outcome = outcome', '42501', '^immutable_violation: UPDATE on app\.order_reminder rejected$');
SELECT pg_temp.uji_tolak('order_reminder NEG pekerja privasi membaca', 'rs_privacy_worker_login',
  'SELECT outcome FROM app.order_reminder', '42501', 'permission denied for table order_reminder');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.patient_order) OR EXISTS (SELECT 1 FROM app.order_status_event)
     OR EXISTS (SELECT 1 FROM app.order_state) OR EXISTS (SELECT 1 FROM app.appointment)
     OR EXISTS (SELECT 1 FROM app.order_price_quote) OR EXISTS (SELECT 1 FROM app.inventory_hold)
     OR EXISTS (SELECT 1 FROM app.order_reminder)
     OR EXISTS (SELECT 1 FROM app.partner WHERE id = '00000000-0000-7000-8000-0000000a8031')
     OR EXISTS (SELECT 1 FROM app.partner WHERE id = '00000000-0000-7000-8000-0000000a8731') THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a8: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a8: tidak ada data uji tersisa (ROLLBACK)';
END $$;
