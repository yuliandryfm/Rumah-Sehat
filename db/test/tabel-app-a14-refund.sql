-- db/test/tabel-app-a14-refund.sql: test tabel A14 refund pasien dan kewajiban rekanan (refund, refund_status_event,
-- refund_state, refund_execution_attempt, partner_obligation, partner_obligation_status_event,
-- partner_obligation_state; US-805, US-806, US-808) di database ruang_sehat. Didahului db/test/lib.sql; dijalankan
-- superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql bagian A, T-01/T-20
-- generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus (komentar kelas, hak persis, trigger, index) dan
-- perilaku dengan role sungguhan (positif dan negatif, SQLSTATE dan pesan). Satu transaksi yang di-ROLLBACK. Data
-- sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A14.1-A14.4, A14.11-A14.13; docs/05-physical-schema.md §4, §11, §12;
-- PRD §3.5 (RF-01, AB-32, AB-34, AB-35, AB-36), US-806, US-808; ADR-004, ADR-015 butir 6; KEPUTUSAN-67, KEPUTUSAN-95.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A14 komentar kelas: refund dan kewajiban T, riwayat R, proyeksi P, catatan eksekusi T, modul pembayaran',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.refund', 'class:T module:pembayaran'),
                       ('app.refund_status_event', 'class:R module:pembayaran'),
                       ('app.refund_state', 'class:P module:pembayaran'),
                       ('app.refund_execution_attempt', 'class:T module:pembayaran'),
                       ('app.partner_obligation', 'class:T module:pembayaran'),
                       ('app.partner_obligation_status_event', 'class:R module:pembayaran'),
                       ('app.partner_obligation_state', 'class:P module:pembayaran')) v(t, harap)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM harap));
SELECT pg_temp.uji_nol('A14 hak tabel persis: T dan R rs_app S,I; P rs_app S,I,U; tanpa DELETE, TRUNCATE, PUBLIC, pekerja privasi',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.refund', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.refund_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.refund_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'),
                       ('app.refund_execution_attempt', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.partner_obligation', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.partner_obligation_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.partner_obligation_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                               ',' ORDER BY 1) AS k
                               FROM pg_class c, aclexplode(c.relacl) x
                              WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A14 tanpa hak per kolom dan tanpa kolom *_enc/*_bidx/anonymize (refund tanpa data pribadi)',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.refund'::regclass, 'app.refund_status_event'::regclass, 'app.refund_state'::regclass,
                            'app.refund_execution_attempt'::regclass, 'app.partner_obligation'::regclass,
                            'app.partner_obligation_status_event'::regclass, 'app.partner_obligation_state'::regclass)
           AND attnum > 0 AND NOT attisdropped
           AND (attacl IS NOT NULL OR col_description(attrelid, attnum) IS NOT NULL OR attname ~ '(_enc|_bidx)$')));
SELECT pg_temp.uji_nol('A14 trigger persis per tabel (penolak T/R, penjaga refund, rantai status, maju saja, catatan eksekusi, kewajiban)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<tanpa trigger>'))
          FROM (VALUES
            ('refund', 'tg_refund_guard,tg_refund_reject_truncate,tg_refund_reject_ud'),
            ('refund_status_event', 'tg_refund_status_event_chain,tg_refund_status_event_reject_truncate,tg_refund_status_event_reject_ud'),
            ('refund_state', 'tg_refund_state_forward_only'),
            ('refund_execution_attempt', 'tg_refund_execution_attempt_guard,tg_refund_execution_attempt_reject_truncate,tg_refund_execution_attempt_reject_ud'),
            ('partner_obligation', 'tg_partner_obligation_guard,tg_partner_obligation_reject_truncate,tg_partner_obligation_reject_ud'),
            ('partner_obligation_status_event', 'tg_partner_obligation_status_event_chain,tg_partner_obligation_status_event_reject_truncate,tg_partner_obligation_status_event_reject_ud'),
            ('partner_obligation_state', 'tg_partner_obligation_state_forward_only')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A14 fungsi penjaga: plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT f FROM unnest(ARRAY['app.fn_refund_guard()', 'app.fn_refund_status_chain()',
                                   'app.fn_refund_execution_attempt_guard()', 'app.fn_partner_obligation_guard()',
                                   'app.fn_partner_obligation_status_chain()']) f
         WHERE NOT EXISTS (
           SELECT 1 FROM pg_proc p
            WHERE p.oid = to_regprocedure(f)
              AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
              AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
              AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
              AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_nol('A14 CHECK kunci (DD A14.1, A14.2, A14.4, A14.11, A14.12)',
  ARRAY(SELECT x FROM (VALUES
      ('app.refund', 'ck_refund_amount_idr', 'CHECK (((amount_idr >= 1) AND (amount_idr <= ''999999999999''::bigint)))'),
      ('app.refund', 'ck_refund_rf_18_pending', 'CHECK (((refund_case = ''rf_18''::text) = (liability_group = ''pending_determination''::text)))'),
      ('app.refund', 'ck_refund_rf_01_patient_cancellation', 'CHECK (((refund_case = ''rf_01''::text) = (liability_group = ''patient_cancellation''::text)))'),
      ('app.refund_status_event', 'ck_refund_status_event_version_initial', 'CHECK (((version <> 1) OR (to_status = ''processing''::text)))'),
      ('app.refund_execution_attempt', 'ck_refund_execution_attempt_dispatch_blank', 'CHECK (((phase = ''result''::text) OR ((outcome = ''unknown''::text) AND (gateway_refund_ref IS NULL) AND (error_code IS NULL))))'),
      ('app.partner_obligation', 'ck_partner_obligation_amount_idr', 'CHECK (((amount_idr >= 1) AND (amount_idr <= ''999999999999''::bigint)))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('A14 index persis refund (DD A14.1: UQ penerimaan, UQp pesanan kecuali RF-12/13/14, ix pesanan)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.refund'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_refund ON app.refund USING btree (id)',
          'CREATE UNIQUE INDEX uq_refund_payment_receipt_id ON app.refund USING btree (payment_receipt_id)',
          'CREATE UNIQUE INDEX uq_refund_id_liability_group ON app.refund USING btree (id, liability_group)',
          'CREATE UNIQUE INDEX uqp_refund_patient_order_id ON app.refund USING btree (patient_order_id) WHERE (refund_case <> ALL (ARRAY[''rf_12''::text, ''rf_13''::text, ''rf_14''::text]))',
          'CREATE INDEX ix_refund_patient_order_id ON app.refund USING btree (patient_order_id)',
          'CREATE INDEX ix_refund_created_by ON app.refund USING btree (created_by) WHERE (created_by IS NOT NULL)',
          'CREATE INDEX ix_refund_payment_attempt_id ON app.refund USING btree (payment_attempt_id)'])));

-- 2. Perilaku. Semua di-ROLLBACK.
BEGIN;
-- Dasar sintetis: pasien, rekanan, harga, margin, tarif.
SELECT pg_temp.uji_boleh('A14 dasar sintetis: pasien, rekanan, harga, margin, tarif', 'rs_api',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
       ('00000000-0000-7000-8000-0000000a1401', 'patient', 'pasien', 'uji-a14-pasien', 'uji-a14@example.com', 'active', now());
     INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
       ('00000000-0000-7000-8000-0000000a1409', 'rs_admin', 'admin', 'uji-a14-admin', 'uji-a14-admin@example.com', 'active', now(), 'Admin Uji A14');
     INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES
       ('00000000-0000-7000-8000-0000000a1402', '00000000-0000-7000-8000-0000000a1401', 'normal', now());
     INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) VALUES
       ('00000000-0000-7000-8000-0000000a140a', '00000000-0000-7000-8000-0000000a1402', true, 'Pasien Uji A14', DATE '1990-01-01', 'female');
     INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
       ('00000000-0000-7000-8000-0000000a1403', 'PT Klinik A14', 'Klinik A14', 'clinic', 'Jl. Uji 14', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now()),
       ('00000000-0000-7000-8000-0000000a140b', 'PT Klinik Lain A14', 'Klinik Lain A14', 'clinic', 'Jl. Uji 15', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
     INSERT INTO app.service_type (id, code, name) VALUES ('00000000-0000-7000-8000-0000000a1404', 'uji_a14', 'Pemeriksaan umum');
     INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) VALUES
       ('00000000-0000-7000-8000-0000000a1405', '00000000-0000-7000-8000-0000000a1403', '00000000-0000-7000-8000-0000000a1404', true);
     INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) VALUES
       ('00000000-0000-7000-8000-0000000a1406', '00000000-0000-7000-8000-0000000a1405', 100000, 1, 1, TIMESTAMPTZ '2999-01-01 00:00:00+00');
     INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) VALUES
       ('00000000-0000-7000-8000-0000000a1407', '00000000-0000-7000-8000-0000000a1403', 'percent', 1000, TIMESTAMPTZ '2999-01-01 00:00:00+00');
     INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, effective_from) VALUES
       ('00000000-0000-7000-8000-0000000a1408', 'patient', 'VIRTUAL_ACCOUNT_A14', 'Uji', 'none', 'patient', TIMESTAMPTZ '2999-01-01 00:00:00+00')$q$);

-- Dua pesanan terbayar: A (akan dibatalkan pasien) dan B (tetap Terkonfirmasi), masing-masing dengan harga terkunci,
-- percobaan, penerimaan, dan tangkapan dana (114.000 = harga layanan 110.000 + biaya VA 4.000).
SELECT pg_temp.uji_boleh('A14 pesanan terbayar A dan B', 'rs_api',
  $q$INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES
       ('00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1401', 'RS-261225-A14AAA', 'clinic_registration', '00000000-0000-7000-8000-0000000a1402', '00000000-0000-7000-8000-0000000a140a', '00000000-0000-7000-8000-0000000a1403', '00000000-0000-7000-8000-0000000a14c1'),
       ('00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1401', 'RS-261225-A14BBB', 'clinic_registration', '00000000-0000-7000-8000-0000000a1402', '00000000-0000-7000-8000-0000000a140a', '00000000-0000-7000-8000-0000000a1403', '00000000-0000-7000-8000-0000000a14c2');
     INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000a14e1', '00000000-0000-7000-8000-0000000a1411', 'clinic_registration', 1, NULL, 'awaiting_payment', 'patient', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a14d1'),
       ('00000000-0000-7000-8000-0000000a14e2', '00000000-0000-7000-8000-0000000a1421', 'clinic_registration', 1, NULL, 'awaiting_payment', 'patient', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a14d2');
     INSERT INTO app.order_state (patient_order_id, status, version) VALUES
       ('00000000-0000-7000-8000-0000000a1411', 'awaiting_payment', 1), ('00000000-0000-7000-8000-0000000a1421', 'awaiting_payment', 1);
     INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, margin_rule_id, margin_type, margin_percent_bp,
         service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code,
         transaction_fee_idr, expected_partner_share_idr, total_idr) VALUES
       ('00000000-0000-7000-8000-0000000a1412', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1406', '00000000-0000-7000-8000-0000000a1407', 'percent', 1000, 100000, 10000, 110000, 0, '00000000-0000-7000-8000-0000000a1408', 'VIRTUAL_ACCOUNT_A14', 4000, 100000, 114000),
       ('00000000-0000-7000-8000-0000000a1422', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1406', '00000000-0000-7000-8000-0000000a1407', 'percent', 1000, 100000, 10000, 110000, 0, '00000000-0000-7000-8000-0000000a1408', 'VIRTUAL_ACCOUNT_A14', 4000, 100000, 114000);
     INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) VALUES
       ('00000000-0000-7000-8000-0000000a1413', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1412', '00000000-0000-7000-8000-0000000a14f1', 'doku_simulation', 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-A14AAA', 'VIRTUAL_ACCOUNT_A14', 114000, 1, now() + interval '1 second'),
       ('00000000-0000-7000-8000-0000000a1423', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1422', '00000000-0000-7000-8000-0000000a14f2', 'doku_simulation', 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-A14BBB', 'VIRTUAL_ACCOUNT_A14', 114000, 1, now() + interval '1 second');
     INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, received_at, outcome) VALUES
       ('00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', '00000000-0000-7000-8000-0000000a1411', 114000, now(), 'captured'),
       ('00000000-0000-7000-8000-0000000a1424', '00000000-0000-7000-8000-0000000a1423', '00000000-0000-7000-8000-0000000a1421', 114000, now(), 'captured');
     INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr) VALUES
       ('00000000-0000-7000-8000-0000000a1415', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 114000),
       ('00000000-0000-7000-8000-0000000a1425', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1424', '00000000-0000-7000-8000-0000000a1423', 114000);
     INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id) VALUES
       ('00000000-0000-7000-8000-0000000a14e3', '00000000-0000-7000-8000-0000000a1411', 'clinic_registration', 2, 'awaiting_payment', 'confirmed', 'system', '00000000-0000-7000-8000-0000000a14d3'),
       ('00000000-0000-7000-8000-0000000a14e4', '00000000-0000-7000-8000-0000000a1421', 'clinic_registration', 2, 'awaiting_payment', 'confirmed', 'system', '00000000-0000-7000-8000-0000000a14d4');
     UPDATE app.order_state SET status = 'confirmed', version = 2 WHERE patient_order_id IN
       ('00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1421')$q$);

-- RF-01 hanya untuk pesanan yang dibatalkan pasien (pesanan A masih Terkonfirmasi).
SELECT pg_temp.uji_tolak('A14 NEG RF-01 untuk pesanan yang belum dibatalkan pasien ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_01', 'patient_cancellation', 110000)$q$,
  '23514', '^ck_refund_rf_01_order_cancelled:');
SELECT pg_temp.uji_boleh('A14 pasien membatalkan pesanan A (Terkonfirmasi -> Dibatalkan pasien)', 'rs_api',
  $q$INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a14e5', '00000000-0000-7000-8000-0000000a1411', 'clinic_registration', 3, 'confirmed', 'cancelled_by_patient', 'patient', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a14d5');
     UPDATE app.order_state SET status = 'cancelled_by_patient', version = 3 WHERE patient_order_id = '00000000-0000-7000-8000-0000000a1411'$q$);

-- Nominal: paling banyak harga layanan tanpa biaya transaksi (110.000) dan tidak melebihi dana diterima (114.000).
SELECT pg_temp.uji_tolak('A14 NEG RF-01 menyertakan biaya transaksi (114.000) ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_01', 'patient_cancellation', 114000)$q$,
  '23514', '^ck_refund_rf_01_service_price:');
SELECT pg_temp.uji_tolak('A14 NEG refund melebihi dana diterima ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_01', 'patient_cancellation', 114001)$q$,
  '23514', '^ck_refund_within_received:');
SELECT pg_temp.uji_tolak('A14 NEG kasus RF-01 dengan kelompok penanggung lain ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_01', 'platform_cause', 110000)$q$,
  '23514', 'ck_refund_rf_01_patient_cancellation');
SELECT pg_temp.uji_tolak('A14 NEG RF-12 atas penerimaan yang captured ditolak (RF-12 hanya penerimaan duplicate)', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_12', 'platform_cause', 114000)$q$,
  '23514', '^ck_refund_receipt_outcome:');
SELECT pg_temp.uji_tolak('A14 NEG pembayar membuat refund atas penerimaan pesanan lain ditolak (FK komposit)', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1424', '00000000-0000-7000-8000-0000000a1423', 'rf_01', 'patient_cancellation', 110000)$q$,
  '23503', 'fk_refund_receipt');

SELECT pg_temp.uji_boleh('A14 refund RF-01 110.000 Diproses (riwayat v1 oleh sistem, proyeksi v1) dan kewajiban rekanan 100.000 Terbuka', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_01', 'patient_cancellation', 110000);
     INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1451', '00000000-0000-7000-8000-0000000a1431', 1, NULL, 'processing', 'system', '00000000-0000-7000-8000-0000000a14d6');
     INSERT INTO app.refund_state (refund_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a1431', 'processing', 1);
     INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1441', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000);
     INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1452', '00000000-0000-7000-8000-0000000a1441', 1, NULL, 'open', 'system', '00000000-0000-7000-8000-0000000a14d7');
     INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a1441', 'open', 1)$q$);

-- Satu refund per penerimaan dana dan per pesanan (AB-36).
SELECT pg_temp.uji_tolak('A14 NEG refund kedua atas penerimaan yang sama ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1432', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1414', '00000000-0000-7000-8000-0000000a1413', 'rf_01', 'patient_cancellation', 110000)$q$,
  '23505', 'uq_refund_payment_receipt_id|uqp_refund_patient_order_id');

-- Immutabilitas transaksi (ADR-004).
SELECT pg_temp.uji_tolak('A14 NEG ubah refund oleh aplikasi tanpa hak UPDATE', 'rs_api',
  $q$UPDATE app.refund SET amount_idr = 1 WHERE id = '00000000-0000-7000-8000-0000000a1431'$q$, '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A14 NEG ubah refund ditolak trigger penolak (pemilik skema)', 'rs_migration',
  $q$UPDATE app.refund SET amount_idr = 1 WHERE id = '00000000-0000-7000-8000-0000000a1431'$q$, '42501', '^immutable_violation:');
SELECT pg_temp.uji_tolak('A14 NEG hapus refund ditolak trigger penolak (pemilik skema)', 'rs_migration',
  $q$DELETE FROM app.refund WHERE id = '00000000-0000-7000-8000-0000000a1431'$q$, '42501', '^immutable_violation:');
SELECT pg_temp.uji_tolak('A14 NEG ubah riwayat status ditolak trigger penolak (pemilik skema)', 'rs_migration',
  $q$UPDATE app.refund_status_event SET reason_code = 'x' WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$, '42501', '^immutable_violation:');
SELECT pg_temp.uji_tolak('A14 NEG hapus kewajiban rekanan ditolak trigger penolak (pemilik skema)', 'rs_migration',
  $q$DELETE FROM app.partner_obligation WHERE id = '00000000-0000-7000-8000-0000000a1441'$q$, '42501', '^immutable_violation:');
SELECT pg_temp.uji_tolak('A14 NEG pekerja privasi tidak punya hak atas refund', 'rs_privacy_worker',
  $q$SELECT * FROM app.refund$q$, '42501', 'permission denied');

-- Kewajiban rekanan: rekanan pesanan dan tidak melebihi refund; satu per rekanan per refund.
SELECT pg_temp.uji_tolak('A14 NEG kewajiban untuk rekanan lain ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1442', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a140b', 'patient_cancellation', 1)$q$,
  '23514', '^ck_partner_obligation_matches_refund:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban melebihi nominal refund ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1442', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 110001)$q$,
  '23514', '^ck_partner_obligation_matches_refund:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban kedua untuk rekanan dan refund yang sama ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1442', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 1)$q$,
  '23505', 'uq_partner_obligation_refund_id_partner_id');

-- Riwayat status refund: rantai versi dan tabel transisi (AB-32, AB-35).
SELECT pg_temp.uji_tolak('A14 NEG status processing -> processing ditolak', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1453', '00000000-0000-7000-8000-0000000a1431', 2, 'processing', 'processing', 'system', '00000000-0000-7000-8000-0000000a14d8')$q$,
  '23514', '^ck_refund_status_event_version_chain:');
SELECT pg_temp.uji_tolak('A14 NEG versi melompat ditolak', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1453', '00000000-0000-7000-8000-0000000a1431', 3, 'processing', 'succeeded', 'system', '00000000-0000-7000-8000-0000000a14d8')$q$,
  '23514', '^ck_refund_status_event_version_chain:');
SELECT pg_temp.uji_tolak('A14 NEG pelaku rs_admin tanpa akun ditolak', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1453', '00000000-0000-7000-8000-0000000a1431', 2, 'processing', 'failed', 'rs_admin', '00000000-0000-7000-8000-0000000a14d8')$q$,
  '23514', 'ck_refund_status_event_actor_account');
SELECT pg_temp.uji_tolak('A14 NEG proyeksi melompat tanpa riwayat ditolak (maju satu versi)', 'rs_api',
  $q$UPDATE app.refund_state SET status = 'succeeded', version = 3 WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$,
  '23514', '^ck_refund_state_forward_only:');

-- Catatan eksekusi: nomor berurutan; satu dispatch per putaran processing.
SELECT pg_temp.uji_tolak('A14 NEG nomor catatan melompat ditolak', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 2, 'dispatch', 'unknown')$q$,
  '23514', '^ck_refund_execution_attempt_sequence:');
SELECT pg_temp.uji_boleh('A14 dispatch pertama pada putaran processing diterima', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 1, 'dispatch', 'unknown')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG dispatch kedua pada putaran yang sama ditolak (tidak dikirim ganda)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome)
       VALUES ('00000000-0000-7000-8000-0000000a1462', '00000000-0000-7000-8000-0000000a1431', 2, 'dispatch', 'unknown')$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
SELECT pg_temp.uji_tolak('A14 NEG catatan result memuat kode galat tak sah ditolak', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, error_code)
       VALUES ('00000000-0000-7000-8000-0000000a1463', '00000000-0000-7000-8000-0000000a1431', 2, 'result', 'failed', 'Galat Besar')$q$,
  '23514', 'ck_refund_execution_attempt_error_code');
SELECT pg_temp.uji_boleh('A14 catatan result diterima', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, gateway_refund_ref)
       VALUES ('00000000-0000-7000-8000-0000000a1463', '00000000-0000-7000-8000-0000000a1431', 2, 'result', 'accepted', 'SIMRF-uji')$q$, 1);

-- Refund menjadi "Perlu dicek" (PB-19): tidak ada dispatch baru sampai status penyedia diketahui (AB-35).
SELECT pg_temp.uji_boleh('A14 refund Diproses -> Perlu dicek (riwayat v2, proyeksi v2)', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1454', '00000000-0000-7000-8000-0000000a1431', 2, 'processing', 'needs_review', 'pb_19_elapsed', 'system', '00000000-0000-7000-8000-0000000a14d9');
     UPDATE app.refund_state SET status = 'needs_review', version = 2, updated_at = now() WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$);
SELECT pg_temp.uji_tolak('A14 NEG dispatch saat Perlu dicek ditolak (AB-35)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome)
       VALUES ('00000000-0000-7000-8000-0000000a1464', '00000000-0000-7000-8000-0000000a1431', 3, 'dispatch', 'unknown')$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
SELECT pg_temp.uji_tolak('A14 NEG Perlu dicek tidak kembali ke Diproses (tanpa status penyedia)', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1455', '00000000-0000-7000-8000-0000000a1431', 3, 'needs_review', 'processing', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14da')$q$,
  '23514', '^ck_refund_status_event_version_chain:');
SELECT pg_temp.uji_boleh('A14 status penyedia diketahui: Perlu dicek -> Gagal lalu Keuangan memproses ulang -> Diproses', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1456', '00000000-0000-7000-8000-0000000a1431', 3, 'needs_review', 'failed', 'system', '00000000-0000-7000-8000-0000000a14db');
     UPDATE app.refund_state SET status = 'failed', version = 3, updated_at = now() WHERE refund_id = '00000000-0000-7000-8000-0000000a1431';
     INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1457', '00000000-0000-7000-8000-0000000a1431', 4, 'failed', 'processing', 'finance_requeue', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14dc');
     UPDATE app.refund_state SET status = 'processing', version = 4, updated_at = clock_timestamp() WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$);
SELECT pg_temp.uji_boleh('A14 putaran processing baru: dispatch berikutnya diterima (catatan nomor 3)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, created_at)
       VALUES ('00000000-0000-7000-8000-0000000a1465', '00000000-0000-7000-8000-0000000a1431', 3, 'dispatch', 'unknown', clock_timestamp() + interval '1 second')$q$, 1);

-- Kewajiban rekanan Selesai wajib rujukan bukti (US-808 AC5).
SELECT pg_temp.uji_tolak('A14 NEG kewajiban Selesai tanpa rujukan bukti ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1471', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14dd')$q$,
  '23514', 'ck_partner_obligation_status_event_evidence');
SELECT pg_temp.uji_boleh('A14 kewajiban Selesai dengan rujukan bukti oleh Keuangan (riwayat v2, proyeksi v2)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1472', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', 'BUKTI-TRF-1', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14de');
     UPDATE app.partner_obligation_state SET status = 'settled', version = 2, updated_at = now() WHERE partner_obligation_id = '00000000-0000-7000-8000-0000000a1441'$q$);
SELECT pg_temp.uji_tolak('A14 NEG kewajiban Selesai tidak kembali Terbuka', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1473', '00000000-0000-7000-8000-0000000a1441', 3, 'settled', 'open', 'system', '00000000-0000-7000-8000-0000000a14df')$q$,
  '23514', 'ck_partner_obligation_status_event_(version_chain|from_status_value)');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.refund) OR EXISTS (SELECT 1 FROM app.refund_status_event)
     OR EXISTS (SELECT 1 FROM app.refund_state) OR EXISTS (SELECT 1 FROM app.refund_execution_attempt)
     OR EXISTS (SELECT 1 FROM app.partner_obligation) OR EXISTS (SELECT 1 FROM app.partner_obligation_status_event)
     OR EXISTS (SELECT 1 FROM app.partner_obligation_state) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a14-refund: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a14-refund: tidak ada data uji tersisa (ROLLBACK)';
END $$;
