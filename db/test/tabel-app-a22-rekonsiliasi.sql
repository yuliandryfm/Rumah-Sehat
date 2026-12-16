-- db/test/tabel-app-a22-rekonsiliasi.sql: test tabel CR-057 Paket 5 (US-1924, rekonsiliasi harian pembayaran korporat)
-- di database ruang_sehat: b2b_payment_reconciliation_run (T), b2b_payment_reconciliation_item (T), dan perubahan
-- b2b_payment_receipt (sumber konfirmasi) (migrasi 20261217500000, DD A22). Didahului db/test/lib.sql; dijalankan
-- superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08: trigger penolak, hak dasar) di db/test/kelas-app.sql.
-- Berkas ini memeriksa struktur khusus dan perilaku dengan role sungguhan: satu putaran terjadwal per tanggal bisnis,
-- putaran manual wajib berpelaku, tingkat temuan terkunci per jenis, temuan biaya diturunkan dari nominalnya, sumber
-- konfirmasi berpasangan dengan notifikasi. Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: ADR-004, ADR-008, ADR-015 butir 8 dan 9, ADR-036 butir 8; docs/05-physical-schema.md §16.1.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A22 rekonsiliasi: komentar kelas dan alias',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('b2b_payment_reconciliation_run', 'class:T module:korporat alias:b2b_pay_recon_run'),
                       ('b2b_payment_reconciliation_item', 'class:T module:korporat alias:b2b_pay_recon_item')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A22 rekonsiliasi: index persis (satu putaran terjadwal per tanggal bisnis, daftar, pelayan FK)',
  ARRAY(SELECT pg_temp.uji_indeks('app.b2b_payment_reconciliation_run', ARRAY[
    'CREATE INDEX ix_b2b_pay_recon_run_created_at_id ON app.b2b_payment_reconciliation_run USING btree (created_at, id)',
    'CREATE INDEX ix_b2b_pay_recon_run_created_by ON app.b2b_payment_reconciliation_run USING btree (created_by)',
    'CREATE UNIQUE INDEX pk_b2b_payment_reconciliation_run ON app.b2b_payment_reconciliation_run USING btree (id)',
    'CREATE UNIQUE INDEX uqp_b2b_pay_recon_run_business_date_scheduled ON app.b2b_payment_reconciliation_run USING btree (business_date) WHERE (trigger_kind = ''scheduled''::text)'])
        UNION ALL
        SELECT pg_temp.uji_indeks('app.b2b_payment_reconciliation_item', ARRAY[
    'CREATE INDEX ix_b2b_pay_recon_item_attempt ON app.b2b_payment_reconciliation_item USING btree (b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id)',
    'CREATE UNIQUE INDEX pk_b2b_payment_reconciliation_item ON app.b2b_payment_reconciliation_item USING btree (id)',
    'CREATE UNIQUE INDEX uq_b2b_pay_recon_item_run_attempt_check_kind ON app.b2b_payment_reconciliation_item USING btree (b2b_payment_reconciliation_run_id, b2b_payment_attempt_id, check_kind)'])));
SELECT pg_temp.uji_nol('A22 rekonsiliasi: hak persis (T: rs_app SELECT, INSERT; tanpa PUBLIC)',
  ARRAY(SELECT format('%s hak: %s', t, coalesce(a.k, '<kosong>'))
          FROM unnest(ARRAY['b2b_payment_reconciliation_run', 'b2b_payment_reconciliation_item']) t
          LEFT JOIN LATERAL (
            SELECT string_agg(CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type,
                              ',' ORDER BY (CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(g.grantee) END || ':' || g.privilege_type) COLLATE "C") AS k
              FROM pg_class c, aclexplode(c.relacl) g
             WHERE c.oid = to_regclass('app.' || t) AND g.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM 'rs_app:INSERT,rs_app:SELECT'));
SELECT pg_temp.uji_nol('A22 rekonsiliasi: penerimaan bersumber konfirmasi, notifikasi opsional, tangkapan per waktu',
  ARRAY(SELECT x FROM (
    SELECT 'payment_gateway_notification_id masih NOT NULL' AS x FROM pg_attribute
     WHERE attrelid = 'app.b2b_payment_receipt'::regclass AND attname = 'payment_gateway_notification_id' AND attnotnull
    UNION ALL
    SELECT 'confirmation_source tidak NOT NULL atau masih bernilai bawaan' FROM pg_attribute
     WHERE attrelid = 'app.b2b_payment_receipt'::regclass AND attname = 'confirmation_source'
       AND (NOT attnotnull OR atthasdef)
    UNION ALL
    SELECT format('constraint %s tidak ada', n) FROM unnest(ARRAY['ck_b2b_pay_receipt_confirmation_source',
                                                                 'ck_b2b_pay_receipt_source_notification']) n
     WHERE NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = n AND conrelid = 'app.b2b_payment_receipt'::regclass)
    UNION ALL
    SELECT 'ix_b2b_pay_capture_created_at tidak ada' WHERE to_regclass('app.ix_b2b_pay_capture_created_at') IS NULL) s));

-- 2. Perilaku dengan role sungguhan.
BEGIN;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
VALUES ('00000000-0000-7000-8000-0000000a2c01', 'rs_admin', 'admin', 'uji-rekon-keuangan', 'uji-rekon@example.com',
        'active', now(), 'Keuangan Sintetis');

SELECT pg_temp.uji_boleh('A22 rekonsiliasi: putaran terjadwal tanpa pelaku dan putaran manual Keuangan', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, created_by, trigger_kind, business_date, period_start, period_end,
         started_at, finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count,
         high_count, truncated) VALUES
     ('00000000-0000-7000-8000-0000000a2c11', NULL, 'scheduled', '2030-01-01', '2029-12-31 17:00Z', '2030-01-01 17:00Z',
      '2030-01-02 00:10Z', '2030-01-02 00:11Z', 'doku_simulation', 3, 1, 1, 1, false),
     ('00000000-0000-7000-8000-0000000a2c12', '00000000-0000-7000-8000-0000000a2c01', 'manual', '2030-01-02',
      '2030-01-01 17:00Z', '2030-01-02 03:00Z', '2030-01-02 03:00Z', '2030-01-02 03:00Z', 'doku', 0, 0, 0, 0, false),
     ('00000000-0000-7000-8000-0000000a2c13', '00000000-0000-7000-8000-0000000a2c01', 'manual', '2030-01-02',
      '2030-01-01 17:00Z', '2030-01-02 04:00Z', '2030-01-02 04:00Z', '2030-01-02 04:00Z', 'doku', 0, 0, 0, 0, false)$q$, 3);
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG putaran terjadwal kedua untuk tanggal bisnis yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, trigger_kind, business_date, period_start, period_end, started_at,
         finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count, high_count, truncated)
     VALUES ('00000000-0000-7000-8000-0000000a2c14', 'scheduled', '2030-01-01', '2029-12-31 17:00Z', '2030-01-01 17:00Z',
             '2030-01-02 00:20Z', '2030-01-02 00:21Z', 'doku_simulation', 0, 0, 0, 0, false)$q$,
  '23505', 'uqp_b2b_pay_recon_run_business_date_scheduled');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG putaran manual tanpa pelaku', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, trigger_kind, business_date, period_start, period_end, started_at,
         finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count, high_count, truncated)
     VALUES ('00000000-0000-7000-8000-0000000a2c14', 'manual', '2030-01-03', '2030-01-02 17:00Z', '2030-01-03 01:00Z',
             '2030-01-03 01:00Z', '2030-01-03 01:00Z', 'doku', 0, 0, 0, 0, false)$q$,
  '23514', 'ck_b2b_pay_recon_run_actor');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG putaran terjadwal berpelaku', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, created_by, trigger_kind, business_date, period_start, period_end,
         started_at, finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count,
         high_count, truncated)
     VALUES ('00000000-0000-7000-8000-0000000a2c14', '00000000-0000-7000-8000-0000000a2c01', 'scheduled', '2030-01-05',
             '2030-01-04 17:00Z', '2030-01-05 17:00Z', '2030-01-06 00:10Z', '2030-01-06 00:10Z', 'doku', 0, 0, 0, 0, false)$q$,
  '23514', 'ck_b2b_pay_recon_run_actor');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG temuan lebih banyak dari yang diperiksa', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, trigger_kind, business_date, period_start, period_end, started_at,
         finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count, high_count, truncated)
     VALUES ('00000000-0000-7000-8000-0000000a2c14', 'scheduled', '2030-01-06', '2030-01-05 17:00Z', '2030-01-06 17:00Z',
             '2030-01-07 00:10Z', '2030-01-07 00:10Z', 'doku', 1, 0, 1, 1, false)$q$,
  '23514', 'ck_b2b_pay_recon_run_counts');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG periode kosong', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, trigger_kind, business_date, period_start, period_end, started_at,
         finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count, high_count, truncated)
     VALUES ('00000000-0000-7000-8000-0000000a2c14', 'scheduled', '2030-01-07', '2030-01-06 17:00Z', '2030-01-06 17:00Z',
             '2030-01-08 00:10Z', '2030-01-08 00:10Z', 'doku', 0, 0, 0, 0, false)$q$,
  '23514', 'ck_b2b_pay_recon_run_period');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG penyedia tidak dikenal', 'rs_api',
  $q$INSERT INTO app.b2b_payment_reconciliation_run (id, trigger_kind, business_date, period_start, period_end, started_at,
         finished_at, gateway_provider, checked_attempt_count, checked_capture_count, warning_count, high_count, truncated)
     VALUES ('00000000-0000-7000-8000-0000000a2c14', 'scheduled', '2030-01-08', '2030-01-07 17:00Z', '2030-01-08 17:00Z',
             '2030-01-09 00:10Z', '2030-01-09 00:10Z', 'midtrans', 0, 0, 0, 0, false)$q$,
  '23514', 'ck_b2b_pay_recon_run_gateway_provider');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG putaran diubah (T, ADR-004)', 'rs_api',
  $q$UPDATE app.b2b_payment_reconciliation_run SET high_count = 0 WHERE id = '00000000-0000-7000-8000-0000000a2c11'$q$,
  '42501', 'permission denied for table b2b_payment_reconciliation_run');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG putaran dihapus (T, ADR-004)', 'rs_api',
  $q$DELETE FROM app.b2b_payment_reconciliation_run$q$,
  '42501', 'permission denied for table b2b_payment_reconciliation_run');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG relay audit membaca putaran', 'rs_audit_relay_login',
  'SELECT id FROM app.b2b_payment_reconciliation_run', '42501', 'permission denied for table b2b_payment_reconciliation_run');

-- Item: CHECK dievaluasi sebelum FK (trigger AFTER), sehingga ID percobaan sintetis cukup untuk negatif CHECK.
CREATE FUNCTION pg_temp.uji_item(p_kind text, p_gateway text, p_amount bigint, p_finding text, p_severity text,
                                 p_locked bigint, p_actual bigint) RETURNS text
LANGUAGE sql AS $f$
  SELECT format($q$INSERT INTO app.b2b_payment_reconciliation_item (id, b2b_payment_reconciliation_run_id,
           b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id, check_kind, attempt_status, gateway_status,
           gateway_amount_idr, finding, severity, locked_fee_idr, actual_fee_idr)
         VALUES ('00000000-0000-7000-8000-0000000a2c21', '00000000-0000-7000-8000-0000000a2c11',
                 '00000000-0000-7000-8000-0000000a2c31', '00000000-0000-7000-8000-0000000a2c32',
                 '00000000-0000-7000-8000-0000000a2c33', %L, %L, %L, %s, %L, %L, %s, %s)$q$,
    p_kind, CASE p_kind WHEN 'capture' THEN 'captured' ELSE 'instruction_issued' END, p_gateway,
    coalesce(p_amount::text, 'NULL'), p_finding, p_severity, coalesce(p_locked::text, 'NULL'),
    coalesce(p_actual::text, 'NULL'))
$f$;
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG dana tanpa notifikasi diturunkan menjadi info (ADR-036 butir 8)', 'rs_api',
  pg_temp.uji_item('status_check', 'paid', 1221000, 'settled_without_notification', 'info', NULL, NULL),
  '23514', 'ck_b2b_pay_recon_item_severity');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG selisih biaya diturunkan menjadi info', 'rs_api',
  pg_temp.uji_item('capture', NULL, NULL, 'fee_difference', 'info', 4000, 4440),
  '23514', 'ck_b2b_pay_recon_item_severity');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG temuan biaya pada cek status', 'rs_api',
  pg_temp.uji_item('status_check', 'paid', 1221000, 'fee_matched', 'info', NULL, NULL),
  '23514', 'ck_b2b_pay_recon_item_finding');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG biaya cocok padahal nominal berbeda (AC4)', 'rs_api',
  pg_temp.uji_item('capture', NULL, NULL, 'fee_matched', 'info', 4000, 4440),
  '23514', 'ck_b2b_pay_recon_item_fee');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG biaya tersedia ditandai belum tersedia', 'rs_api',
  pg_temp.uji_item('capture', NULL, NULL, 'fee_unavailable', 'info', 4000, 4000),
  '23514', 'ck_b2b_pay_recon_item_fee');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG biaya pada cek status', 'rs_api',
  pg_temp.uji_item('status_check', 'pending', NULL, 'gateway_pending', 'info', 4000, NULL),
  '23514', 'ck_b2b_pay_recon_item_fee');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG cek status berhasil tanpa status penyedia', 'rs_api',
  pg_temp.uji_item('status_check', NULL, NULL, 'gateway_pending', 'info', NULL, NULL),
  '23514', 'ck_b2b_pay_recon_item_gateway_status_present');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG status penyedia pada pemeriksaan tangkapan', 'rs_api',
  pg_temp.uji_item('capture', 'paid', NULL, 'fee_unavailable', 'info', 4000, NULL),
  '23514', 'ck_b2b_pay_recon_item_gateway_status_present');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG nominal penyedia nol', 'rs_api',
  pg_temp.uji_item('status_check', 'paid', 0, 'settled_without_notification', 'high', NULL, NULL),
  '23514', 'ck_b2b_pay_recon_item_gateway_amount_idr');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG status penyedia tidak dikenal', 'rs_api',
  pg_temp.uji_item('status_check', 'settled', NULL, 'gateway_pending', 'info', NULL, NULL),
  '23514', 'ck_b2b_pay_recon_item_gateway_status');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG item untuk percobaan yang tidak ada (FK tenant ikut percobaan)', 'rs_api',
  pg_temp.uji_item('status_check', 'pending', NULL, 'gateway_pending', 'info', NULL, NULL),
  '23503', 'fk_b2b_pay_recon_item_attempt');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG item diubah (T, ADR-004)', 'rs_api',
  $q$UPDATE app.b2b_payment_reconciliation_item SET severity = 'info'$q$,
  '42501', 'permission denied for table b2b_payment_reconciliation_item');

-- Penerimaan: sumber konfirmasi berpasangan dengan notifikasi (CHECK sebelum FK).
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG penerimaan dari cek status merujuk notifikasi', 'rs_api',
  $q$INSERT INTO app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id,
         payment_gateway_notification_id, confirmation_source, amount_idr, status_check_confirmed_at, assessment)
     VALUES ('00000000-0000-7000-8000-0000000a2c41', '00000000-0000-7000-8000-0000000a2c31',
             '00000000-0000-7000-8000-0000000a2c32', '00000000-0000-7000-8000-0000000a2c33',
             '00000000-0000-7000-8000-0000000a2c42', 'status_check', 1221000, now(), 'capturable')$q$,
  '23514', 'ck_b2b_pay_receipt_source_notification');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG penerimaan dari notifikasi tanpa notifikasi', 'rs_api',
  $q$INSERT INTO app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id,
         payment_gateway_notification_id, confirmation_source, amount_idr, status_check_confirmed_at, assessment)
     VALUES ('00000000-0000-7000-8000-0000000a2c41', '00000000-0000-7000-8000-0000000a2c31',
             '00000000-0000-7000-8000-0000000a2c32', '00000000-0000-7000-8000-0000000a2c33',
             NULL, 'notification', 1221000, now(), 'capturable')$q$,
  '23514', 'ck_b2b_pay_receipt_source_notification');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG sumber konfirmasi tidak dikenal', 'rs_api',
  $q$INSERT INTO app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id,
         payment_gateway_notification_id, confirmation_source, amount_idr, status_check_confirmed_at, assessment)
     VALUES ('00000000-0000-7000-8000-0000000a2c41', '00000000-0000-7000-8000-0000000a2c31',
             '00000000-0000-7000-8000-0000000a2c32', '00000000-0000-7000-8000-0000000a2c33',
             NULL, 'manual', 1221000, now(), 'capturable')$q$,
  '23514', 'ck_b2b_pay_receipt_confirmation_source');
SELECT pg_temp.uji_tolak('A22 rekonsiliasi NEG penerimaan tanpa sumber konfirmasi (tanpa nilai bawaan)', 'rs_api',
  $q$INSERT INTO app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id,
         payment_gateway_notification_id, amount_idr, status_check_confirmed_at, assessment)
     VALUES ('00000000-0000-7000-8000-0000000a2c41', '00000000-0000-7000-8000-0000000a2c31',
             '00000000-0000-7000-8000-0000000a2c32', '00000000-0000-7000-8000-0000000a2c33',
             '00000000-0000-7000-8000-0000000a2c42', 1221000, now(), 'capturable')$q$,
  '23502', 'confirmation_source');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.b2b_payment_reconciliation_run) OR EXISTS (SELECT 1 FROM app.b2b_payment_reconciliation_item)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a22-rekonsiliasi: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a22-rekonsiliasi: tidak ada data uji tersisa (ROLLBACK)';
END $$;
