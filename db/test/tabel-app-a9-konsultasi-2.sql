-- db/test/tabel-app-a9-konsultasi-2.sql: test tabel US-304 paket 2 (ADR-038; TD-1312, TD-1314) di database ruang_sehat.
-- Melengkapi db/test/tabel-app-a9-konsultasi.sql dengan kasus positif yang belum ada (review DBA US-304):
-- - slot dilepas (booked_order_id X -> NULL) sesudah pesanan "Dibatalkan pasien" dan "Dibatalkan rekanan" (butir 3.7);
-- - penjaga sumber harga di order_price_lock tanpa session_replication_role = replica (butir 4);
-- - percobaan bayar konsultasi DENGAN penahanan diterima penjaga fn_payment_attempt_order_guard (butir 3.5);
-- - snapshot parameter terikat ke baris business_parameter yang sama persis (kode, lingkup, nilai, satuan; TD-1312,
--   migrasi 20261224820000);
-- - kursor job acuan consultation_unpaid order_sweep_cursor (TD-1380, DD A8.14, migrasi 20261225810000).
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Satu transaksi yang di-ROLLBACK. Data sintetis.

-- 1. Struktur: FK komposit snapshot -> parameter (TD-1312).
SELECT pg_temp.uji_nol('A9 TD-1312: FK komposit order_parameter_snapshot -> business_parameter',
  ARRAY(SELECT format('FK snapshot: %s', coalesce(x, '<tidak ada>'))
          FROM (SELECT string_agg(pg_get_constraintdef(k.oid), ' | ') AS x
                  FROM pg_constraint k
                 WHERE k.conrelid = 'app.order_parameter_snapshot'::regclass
                   AND k.conname = 'fk_order_parameter_snapshot_business_parameter_value') t
         WHERE t.x IS DISTINCT FROM
           'FOREIGN KEY (business_parameter_id, param_code, scope_key, value_number, unit) REFERENCES app.business_parameter(id, param_code, scope_key, value_number, unit)'));

-- 2. Perilaku. Fixture (superuser, replica supaya riwayat status tidak perlu lengkap): pasien P; klinik K; nakes H
-- (dokter) dan H2 (psikolog); tarif R (H chat), R2 (H2 chat); slot S1, S2, S3 (H chat); pesanan konsultasi O1 (sesi
-- di S1), O2 (sesi di S2), O3 (sesi di S3), pendaftaran klinik OK; DEK sesi C1, C2, C3.
BEGIN;
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
  ('00000000-0000-7000-8000-000000a9b001', 'patient', 'pasien', 'sub-a9b-pasien', 'a9b-pasien@contoh.invalid', 'active', now()),
  ('00000000-0000-7000-8000-000000a9b004', 'health_worker', 'nakes', 'sub-a9b-nakes', 'a9b-nakes@contoh.invalid', 'active', now()),
  ('00000000-0000-7000-8000-000000a9b005', 'health_worker', 'nakes', 'sub-a9b-nakes2', 'a9b-nakes2@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES
  ('00000000-0000-7000-8000-000000a9b002', '00000000-0000-7000-8000-000000a9b001', 'normal', now());
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) VALUES
  ('00000000-0000-7000-8000-000000a9b003', '00000000-0000-7000-8000-000000a9b002', true, 'Pasien Konsultasi Sintetis', DATE '1990-01-01', 'female');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-000000a9b011', 'PT Klinik Konsultasi Sintetis B', 'Klinik Konsultasi B', 'clinic', 'Jl. Uji 10', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status, approved_at) VALUES
  ('00000000-0000-7000-8000-000000a9b021', '00000000-0000-7000-8000-000000a9b004', '00000000-0000-7000-8000-000000a9b011', 'Dokter Sintetis', 'doctor', 'approved', now()),
  ('00000000-0000-7000-8000-000000a9b022', '00000000-0000-7000-8000-000000a9b005', '00000000-0000-7000-8000-000000a9b011', 'Psikolog Sintetis', 'psychologist', 'approved', now());
INSERT INTO app.consultation_rate (id, health_worker_id, consultation_mode, fee_idr, duration_minutes, effective_from) VALUES
  ('00000000-0000-7000-8000-000000a9b031', '00000000-0000-7000-8000-000000a9b021', 'chat', 100000, 30, now() - interval '1 day'),
  ('00000000-0000-7000-8000-000000a9b032', '00000000-0000-7000-8000-000000a9b022', 'chat', 100000, 30, now() - interval '1 day');
INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) VALUES
  ('00000000-0000-7000-8000-000000a9b041', '00000000-0000-7000-8000-000000a9b021', 'chat', TIMESTAMPTZ '2030-02-01 09:00+07', TIMESTAMPTZ '2030-02-01 09:30+07'),
  ('00000000-0000-7000-8000-000000a9b042', '00000000-0000-7000-8000-000000a9b021', 'chat', TIMESTAMPTZ '2030-02-01 10:00+07', TIMESTAMPTZ '2030-02-01 10:30+07'),
  ('00000000-0000-7000-8000-000000a9b043', '00000000-0000-7000-8000-000000a9b021', 'chat', TIMESTAMPTZ '2030-02-01 11:00+07', TIMESTAMPTZ '2030-02-01 11:30+07');
INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES
  ('00000000-0000-7000-8000-000000a9b051', '00000000-0000-7000-8000-000000a9b001', 'RS-300201-A9B001', 'consultation',
   '00000000-0000-7000-8000-000000a9b002', '00000000-0000-7000-8000-000000a9b003', '00000000-0000-7000-8000-000000a9b011', gen_random_uuid()),
  ('00000000-0000-7000-8000-000000a9b052', '00000000-0000-7000-8000-000000a9b001', 'RS-300201-A9B002', 'consultation',
   '00000000-0000-7000-8000-000000a9b002', '00000000-0000-7000-8000-000000a9b003', '00000000-0000-7000-8000-000000a9b011', gen_random_uuid()),
  ('00000000-0000-7000-8000-000000a9b053', '00000000-0000-7000-8000-000000a9b001', 'RS-300201-A9B003', 'consultation',
   '00000000-0000-7000-8000-000000a9b002', '00000000-0000-7000-8000-000000a9b003', '00000000-0000-7000-8000-000000a9b011', gen_random_uuid()),
  ('00000000-0000-7000-8000-000000a9b054', '00000000-0000-7000-8000-000000a9b001', 'RS-300201-A9B004', 'clinic_registration',
   '00000000-0000-7000-8000-000000a9b002', '00000000-0000-7000-8000-000000a9b003', '00000000-0000-7000-8000-000000a9b011', gen_random_uuid());
INSERT INTO app.order_state (patient_order_id, status, version) VALUES
  ('00000000-0000-7000-8000-000000a9b051', 'confirmed', 2),
  ('00000000-0000-7000-8000-000000a9b052', 'confirmed', 2),
  ('00000000-0000-7000-8000-000000a9b053', 'awaiting_payment', 1),
  ('00000000-0000-7000-8000-000000a9b054', 'awaiting_payment', 1);
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-000000a9b061', 'consultation_chat', '00000000-0000-7000-8000-000000a9b071', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-000000a9b062', 'consultation_clinical', '00000000-0000-7000-8000-000000a9b071', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-000000a9b063', 'consultation_chat', '00000000-0000-7000-8000-000000a9b072', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-000000a9b064', 'consultation_clinical', '00000000-0000-7000-8000-000000a9b072', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-000000a9b065', 'consultation_chat', '00000000-0000-7000-8000-000000a9b073', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-000000a9b066', 'consultation_clinical', '00000000-0000-7000-8000-000000a9b073', '\x0102', 'uji-kek:v1');
INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES
  ('00000000-0000-7000-8000-000000a9b071', '00000000-0000-7000-8000-000000a9b051', 'consultation', '00000000-0000-7000-8000-000000a9b021', '00000000-0000-7000-8000-000000a9b041', 'chat', TIMESTAMPTZ '2030-02-01 09:00+07', TIMESTAMPTZ '2030-02-01 09:30+07', 30, '00000000-0000-7000-8000-000000a9b061', '00000000-0000-7000-8000-000000a9b062'),
  ('00000000-0000-7000-8000-000000a9b072', '00000000-0000-7000-8000-000000a9b052', 'consultation', '00000000-0000-7000-8000-000000a9b021', '00000000-0000-7000-8000-000000a9b042', 'chat', TIMESTAMPTZ '2030-02-01 10:00+07', TIMESTAMPTZ '2030-02-01 10:30+07', 30, '00000000-0000-7000-8000-000000a9b063', '00000000-0000-7000-8000-000000a9b064'),
  ('00000000-0000-7000-8000-000000a9b073', '00000000-0000-7000-8000-000000a9b053', 'consultation', '00000000-0000-7000-8000-000000a9b021', '00000000-0000-7000-8000-000000a9b043', 'chat', TIMESTAMPTZ '2030-02-01 11:00+07', TIMESTAMPTZ '2030-02-01 11:30+07', 30, '00000000-0000-7000-8000-000000a9b065', '00000000-0000-7000-8000-000000a9b066');
SET LOCAL session_replication_role = origin;
INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, effective_from) VALUES
  ('00000000-0000-7000-8000-000000a9b091', 'patient', 'VIRTUAL_ACCOUNT_A9B', 'Uji', 'none', 'patient', now() - interval '1 day');

-- Slot dilepas sesudah pembatalan (ADR-038 butir 3.7, US-805 AC2, DD A4.8): O1 dan O2 Terkonfirmasi memesan slotnya.
SELECT pg_temp.uji_boleh('A9 3.4 langkah 6: O1 Terkonfirmasi memesan S1', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-000000a9b051'' WHERE id = ''00000000-0000-7000-8000-000000a9b041'' AND booked_order_id IS NULL', 1);
SELECT pg_temp.uji_boleh('A9 3.4 langkah 6: O2 Terkonfirmasi memesan S2', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-000000a9b052'' WHERE id = ''00000000-0000-7000-8000-000000a9b042'' AND booked_order_id IS NULL', 1);
SET LOCAL session_replication_role = replica;
UPDATE app.order_state SET status = 'cancelled_by_patient', version = 3 WHERE patient_order_id = '00000000-0000-7000-8000-000000a9b051';
UPDATE app.order_state SET status = 'cancelled_by_partner', version = 3 WHERE patient_order_id = '00000000-0000-7000-8000-000000a9b052';
SET LOCAL session_replication_role = origin;
SELECT pg_temp.uji_boleh('A9 3.7 US-805 AC2: slot dilepas sesudah Dibatalkan pasien', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = NULL WHERE id = ''00000000-0000-7000-8000-000000a9b041'' AND booked_order_id = ''00000000-0000-7000-8000-000000a9b051''', 1);
SELECT pg_temp.uji_boleh('A9 3.7 US-307 AC4: slot dilepas sesudah Dibatalkan rekanan', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = NULL WHERE id = ''00000000-0000-7000-8000-000000a9b042'' AND booked_order_id = ''00000000-0000-7000-8000-000000a9b052''', 1);
SELECT pg_temp.uji_tolak('A9 NEG 3.7: pesanan yang sudah dibatalkan tidak dapat memesan slotnya lagi', 'rs_api',
  'UPDATE app.consultation_slot SET booked_order_id = ''00000000-0000-7000-8000-000000a9b051'' WHERE id = ''00000000-0000-7000-8000-000000a9b041''',
  '23514', 'ck_consultation_slot_booking');
SELECT pg_temp.uji_boleh('A9 3.6: slot yang dilepas tanpa penahanan dapat dihapus lunak', 'rs_api',
  'UPDATE app.consultation_slot SET deleted_at = now(), delete_reason = ''uji'' WHERE id = ''00000000-0000-7000-8000-000000a9b042''', 1);

-- Penjaga sumber harga di order_price_lock tanpa replica (ADR-038 butir 4).
SELECT pg_temp.uji_tolak('A9 NEG butir 4: harga terkunci dari tarif tenaga kesehatan lain', 'rs_api',
  'INSERT INTO app.order_price_lock (id, created_by, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b001'', ''00000000-0000-7000-8000-000000a9b053'', ''00000000-0000-7000-8000-000000a9b032'', d.id, ''percent'', 0, 100000, 0, 100000, 0, ''00000000-0000-7000-8000-000000a9b091'', ''VIRTUAL_ACCOUNT_A9B'', 0, 100000, 100000 FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1',
  '23514', 'ck_order_price_source_kind');
SELECT pg_temp.uji_tolak('A9 NEG butir 4: harga terkunci tarif konsultasi untuk pendaftaran klinik', 'rs_api',
  'INSERT INTO app.order_price_lock (id, created_by, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b001'', ''00000000-0000-7000-8000-000000a9b054'', ''00000000-0000-7000-8000-000000a9b031'', d.id, ''percent'', 0, 100000, 0, 100000, 0, ''00000000-0000-7000-8000-000000a9b091'', ''VIRTUAL_ACCOUNT_A9B'', 0, 100000, 100000 FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1',
  '23514', 'ck_order_price_source_kind');
SELECT pg_temp.uji_tolak('A9 NEG butir 4: harga terkunci tanpa sumber', 'rs_api',
  'INSERT INTO app.order_price_lock (id, created_by, patient_order_id, default_margin_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b001'', ''00000000-0000-7000-8000-000000a9b053'', d.id, ''percent'', 0, 100000, 0, 100000, 0, ''00000000-0000-7000-8000-000000a9b091'', ''VIRTUAL_ACCOUNT_A9B'', 0, 100000, 100000 FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1',
  '23514', 'ck_order_price_lock_single_source');
SELECT pg_temp.uji_boleh('A9 butir 4: harga terkunci dari tarif tenaga kesehatan dan jenis sesi (role runtime)', 'rs_api',
  'INSERT INTO app.order_price_lock (id, created_by, patient_order_id, consultation_rate_id, default_margin_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr) SELECT ''00000000-0000-7000-8000-000000a9b092'', ''00000000-0000-7000-8000-000000a9b001'', ''00000000-0000-7000-8000-000000a9b053'', ''00000000-0000-7000-8000-000000a9b031'', d.id, ''percent'', 0, 100000, 0, 100000, 0, ''00000000-0000-7000-8000-000000a9b091'', ''VIRTUAL_ACCOUNT_A9B'', 0, 100000, 100000 FROM app.default_margin d WHERE d.deleted_at IS NULL LIMIT 1', 1);

-- Percobaan bayar konsultasi dengan penahanan (ADR-038 butir 3.5): O3 "Menunggu pembayaran" menahan S3 30 menit.
SELECT pg_temp.uji_boleh('A9 3.3: O3 menahan slot sesinya', 'rs_api',
  'INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, consultation_slot_id, quantity) VALUES (''00000000-0000-7000-8000-000000a9b081'', now() + interval ''30 minutes'', ''consultation_slot'', ''00000000-0000-7000-8000-000000a9b053'', ''00000000-0000-7000-8000-000000a9b043'', 1)', 1);
SELECT pg_temp.uji_tolak('A9 NEG 3.1: instruksi melewati batas bayar penahanan', 'rs_api',
  'INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b001'', ''00000000-0000-7000-8000-000000a9b053'', ''00000000-0000-7000-8000-000000a9b092'', gen_random_uuid(), ''doku_simulation'', ''PP-'' || to_char(now() AT TIME ZONE ''Asia/Jakarta'', ''YYMMDD'') || ''-A9B9B8'', ''VIRTUAL_ACCOUNT_A9B'', 100000, 31, now() + interval ''31 minutes'')',
  '23514', 'ck_payment_attempt_within_hold');
SELECT pg_temp.uji_boleh('A9 3.5 US-802 AC4: percobaan bayar konsultasi di dalam penahanan', 'rs_api',
  'INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) VALUES (gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b001'', ''00000000-0000-7000-8000-000000a9b053'', ''00000000-0000-7000-8000-000000a9b092'', gen_random_uuid(), ''doku_simulation'', ''PP-'' || to_char(now() AT TIME ZONE ''Asia/Jakarta'', ''YYMMDD'') || ''-A9B9B9'', ''VIRTUAL_ACCOUNT_A9B'', 100000, 20, now() + interval ''20 minutes'')', 1);

-- Snapshot parameter = salinan persis satu baris business_parameter (TD-1312, DD A8.8, AB-17).
SELECT pg_temp.uji_tolak('A9 NEG TD-1312: nilai snapshot berbeda dari baris parameter yang dirujuk', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b092'', b.id, b.param_code, b.scope_key, b.value_number + 1, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_02'' AND b.deleted_at IS NULL ORDER BY b.effective_from DESC LIMIT 1',
  '23503', 'fk_order_parameter_snapshot_business_parameter_value');
SELECT pg_temp.uji_tolak('A9 NEG TD-1312: kode snapshot berbeda dari baris parameter yang dirujuk', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b092'', b.id, ''pb_03'', b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_02'' AND b.deleted_at IS NULL ORDER BY b.effective_from DESC LIMIT 1',
  '23503', 'fk_order_parameter_snapshot_business_parameter_value');
SELECT pg_temp.uji_boleh('A9 TD-1312: snapshot PB-01 konsultasi = salinan baris parameter', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b092'', b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_01'' AND b.scope_key = ''consultation'' AND b.deleted_at IS NULL ORDER BY b.effective_from DESC LIMIT 1', 1);
-- Salinan PB-01 berlingkup jenis pesanan harga terkunci (TD-2805, migrasi 20261229100000): harga terkunci a9b092 milik
-- pesanan konsultasi O3, jadi PB-01 lingkup klinik/lab ditolak; PB-02 (lingkup kosong) tidak disentuh penjaga ini.
SELECT pg_temp.uji_tolak('A8.8 NEG TD-2805: salinan PB-01 lingkup clinic_registration untuk harga terkunci konsultasi', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b092'', b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_01'' AND b.scope_key = ''clinic_registration'' AND b.deleted_at IS NULL AND b.effective_from <= now() ORDER BY b.effective_from DESC LIMIT 1',
  '23514', 'ck_order_parameter_snapshot_pb01_scope');
SELECT pg_temp.uji_tolak('A8.8 NEG TD-2805: salinan PB-01 lingkup lab_registration untuk harga terkunci konsultasi', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b092'', b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_01'' AND b.scope_key = ''lab_registration'' AND b.deleted_at IS NULL AND b.effective_from <= now() ORDER BY b.effective_from DESC LIMIT 1',
  '23514', 'ck_order_parameter_snapshot_pb01_scope');
SELECT pg_temp.uji_boleh('A8.8 TD-2805: salinan PB-02 (lingkup kosong) tidak disentuh penjaga lingkup PB-01', 'rs_api',
  'INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) SELECT gen_random_uuid(), ''00000000-0000-7000-8000-000000a9b092'', b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b WHERE b.param_code = ''pb_02'' AND b.deleted_at IS NULL AND b.effective_from <= now() ORDER BY b.effective_from DESC LIMIT 1', 1);
-- 3. Kursor job acuan consultation_unpaid (TD-1380, DD A8.14, migrasi 20261225810000): kelas O, rs_app S/I/U/D, satu
-- baris per sweep_name, UPSERT tidak pernah mundur, tanpa data pribadi.
SELECT pg_temp.uji_nol('A8.14 order_sweep_cursor: komentar kelas O modul pemesanan',
  ARRAY(SELECT coalesce(obj_description('app.order_sweep_cursor'::regclass, 'pg_class'), '<tidak ada>')
         WHERE obj_description('app.order_sweep_cursor'::regclass, 'pg_class') IS DISTINCT FROM 'class:O module:pemesanan'));
SELECT pg_temp.uji_nol('A8.14 order_sweep_cursor: hak tabel persis (O: rs_app S,I,U,D; tanpa hak per kolom)',
  ARRAY(SELECT coalesce(a.k, '<kosong>')
          FROM (SELECT string_agg(g, ',' ORDER BY g) AS k
                  FROM (SELECT CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type AS g
                          FROM pg_class c, aclexplode(c.relacl) x
                         WHERE c.oid = 'app.order_sweep_cursor'::regclass AND x.grantee <> c.relowner) h) a
         WHERE a.k IS DISTINCT FROM 'rs_app:DELETE,rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'
        UNION ALL
        SELECT format('hak per kolom %s', att.attname) FROM pg_attribute att
         WHERE att.attrelid = 'app.order_sweep_cursor'::regclass AND att.attnum > 0 AND att.attacl IS NOT NULL
        UNION ALL
        SELECT format('trigger %s', tgname) FROM pg_trigger
         WHERE tgrelid = 'app.order_sweep_cursor'::regclass AND NOT tgisinternal));
SELECT pg_temp.uji_nol('A8.14 order_sweep_cursor: index persis pk, uq sweep_name (satu posisi per kursor)',
  ARRAY(SELECT pg_temp.uji_indeks('app.order_sweep_cursor', ARRAY[
    'CREATE UNIQUE INDEX pk_order_sweep_cursor ON app.order_sweep_cursor USING btree (id)',
    'CREATE UNIQUE INDEX uq_order_sweep_cursor_sweep_name ON app.order_sweep_cursor USING btree (sweep_name)'])));
SELECT pg_temp.uji_boleh('A8.14 rs_worker mencatat posisi kursor pertama', 'rs_worker',
  'INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) VALUES (''00000000-0000-7000-8000-000000a9bc01'', ''consultation_unpaid_anchor'', TIMESTAMPTZ ''2027-03-01 08:00+07'', ''00000000-0000-7000-8000-000000a9bc11'')', 1);
SELECT pg_temp.uji_boleh('A8.14 rs_worker memajukan kursor (ON CONFLICT DO UPDATE bila posisi baru lebih jauh)', 'rs_worker',
  'INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) VALUES (''00000000-0000-7000-8000-000000a9bc02'', ''consultation_unpaid_anchor'', TIMESTAMPTZ ''2027-03-01 09:00+07'', ''00000000-0000-7000-8000-000000a9bc12'') ON CONFLICT (sweep_name) DO UPDATE SET position_updated_at = EXCLUDED.position_updated_at, position_order_id = EXCLUDED.position_order_id, updated_at = now() WHERE (order_sweep_cursor.position_updated_at, order_sweep_cursor.position_order_id) < (EXCLUDED.position_updated_at, EXCLUDED.position_order_id)', 1);
SELECT pg_temp.uji_boleh('A8.14 posisi yang lebih awal tidak memundurkan kursor (0 baris)', 'rs_worker',
  'INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) VALUES (''00000000-0000-7000-8000-000000a9bc03'', ''consultation_unpaid_anchor'', TIMESTAMPTZ ''2027-03-01 08:30+07'', ''00000000-0000-7000-8000-000000a9bc13'') ON CONFLICT (sweep_name) DO UPDATE SET position_updated_at = EXCLUDED.position_updated_at, position_order_id = EXCLUDED.position_order_id, updated_at = now() WHERE (order_sweep_cursor.position_updated_at, order_sweep_cursor.position_order_id) < (EXCLUDED.position_updated_at, EXCLUDED.position_order_id)', 0);
SELECT pg_temp.uji_nol('A8.14 kursor tetap di posisi terjauh',
  ARRAY(SELECT format('posisi %s %s', position_updated_at, position_order_id) FROM app.order_sweep_cursor
         WHERE sweep_name = 'consultation_unpaid_anchor'
           AND (position_updated_at, position_order_id)
               IS DISTINCT FROM (TIMESTAMPTZ '2027-03-01 09:00+07', '00000000-0000-7000-8000-000000a9bc12'::uuid)));
SELECT pg_temp.uji_tolak('A8.14 NEG posisi kedua untuk kursor yang sama', 'rs_worker',
  'INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) VALUES (''00000000-0000-7000-8000-000000a9bc04'', ''consultation_unpaid_anchor'', now(), ''00000000-0000-7000-8000-000000a9bc14'')',
  '23505', 'uq_order_sweep_cursor_sweep_name');
SELECT pg_temp.uji_tolak('A8.14 NEG nama kursor di luar daftar', 'rs_worker',
  'INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) VALUES (''00000000-0000-7000-8000-000000a9bc05'', ''registration_attendance'', now(), ''00000000-0000-7000-8000-000000a9bc15'')',
  '23514', 'ck_order_sweep_cursor_sweep_name');
SELECT pg_temp.uji_tolak('A8.14 NEG pekerja privasi membaca kursor', 'rs_privacy_worker_login',
  'SELECT * FROM app.order_sweep_cursor', '42501', 'permission denied for table order_sweep_cursor');
SELECT pg_temp.uji_tolak('A8.14 NEG rs_api TRUNCATE kursor', 'rs_api',
  'TRUNCATE app.order_sweep_cursor', '42501', 'permission denied for table order_sweep_cursor');
ROLLBACK;
