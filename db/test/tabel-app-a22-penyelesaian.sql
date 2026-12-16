-- db/test/tabel-app-a22-penyelesaian.sql: test tabel CR-057 Paket 5B (US-1925) di database ruang_sehat:
-- b2b_manual_settlement_note, b2b_manual_settlement_note_decision, corporate_order_manual_closure,
-- corporate_order_manual_closure_decision (T) dan status pesanan closed_manually (migrasi 20261217300000, DD A22).
-- Didahului db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-08) di
-- db/test/kelas-app.sql, T-01/T-20 di db/test/katalog.sql. Berkas ini memeriksa struktur khusus dan perilaku dengan role
-- sungguhan: empat mata di database (AC2, AC7), pembalik catatan (AC4), pengajuan hanya dari status terkini dan satu
-- pengajuan menunggu (AC8), status closed_manually hanya lewat keputusan yang cocok dan terminal (AC8). Satu transaksi
-- yang di-ROLLBACK. Data sintetis.
-- Dasar: ADR-004, ADR-008, ADR-013, ADR-018, ADR-036 butir 8; docs/05-physical-schema.md §16 (5B); KEPUTUSAN-1639.

-- 1. Struktur khusus.
SELECT pg_temp.uji_nol('A22-5B komentar kelas dan alias',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('b2b_manual_settlement_note', 'class:T module:korporat alias:b2b_manual_note'),
                       ('b2b_manual_settlement_note_decision', 'class:T module:korporat alias:b2b_manual_note_dec'),
                       ('corporate_order_manual_closure', 'class:T module:korporat alias:co_manual_closure'),
                       ('corporate_order_manual_closure_decision', 'class:T module:korporat alias:co_manual_closure_dec')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A22-5B FK komposit empat mata dan wadah DEK persis',
  ARRAY(SELECT x FROM (VALUES
      ('b2b_manual_settlement_note_decision', 'fk_b2b_manual_note_dec_note_entered_by',
       'FOREIGN KEY (b2b_manual_settlement_note_id, entered_by) REFERENCES app.b2b_manual_settlement_note(id, created_by)'),
      ('corporate_order_manual_closure_decision', 'fk_co_manual_closure_dec_closure_requested_by',
       'FOREIGN KEY (corporate_order_manual_closure_id, requested_by) REFERENCES app.corporate_order_manual_closure(id, requested_by)'),
      ('b2b_manual_settlement_note', 'fk_b2b_manual_note_data_key_id_id',
       'FOREIGN KEY (data_key_id, id) REFERENCES app.data_key(id, container_id)'),
      ('corporate_order_manual_closure', 'fk_co_manual_closure_data_key_id_id',
       'FOREIGN KEY (data_key_id, id) REFERENCES app.data_key(id, container_id)'),
      ('corporate_order_manual_closure', 'fk_co_manual_closure_order_version_status',
       'FOREIGN KEY (corporate_order_id, from_version, from_status) REFERENCES app.corporate_order_status_event(corporate_order_id, version, to_status)'),
      ('corporate_order_manual_closure_decision', 'ck_co_manual_closure_decision_four_eyes', 'CHECK ((decided_by <> requested_by))'),
      ('b2b_manual_settlement_note_decision', 'ck_b2b_manual_note_dec_four_eyes', 'CHECK ((created_by <> entered_by))')
      ) v(t, n, def),
    LATERAL (SELECT format('%s.%s: %s', v.t, v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
               FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = to_regclass('app.' || v.t)) z
   WHERE x IS DISTINCT FROM format('%s.%s: %s', v.t, v.n, v.def)));
SELECT pg_temp.uji_nol('A22-5B trigger persis (penolak T, penjaga pembalik, pengajuan, status closed_manually)',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(s.x, '<kosong>'))
          FROM (VALUES
            ('b2b_manual_settlement_note', 'tg_b2b_manual_note_reject_truncate,tg_b2b_manual_note_reject_ud,tg_b2b_manual_note_reversal_guard'),
            ('b2b_manual_settlement_note_decision', 'tg_b2b_manual_note_dec_reject_truncate,tg_b2b_manual_note_dec_reject_ud'),
            ('corporate_order_manual_closure', 'tg_co_manual_closure_guard,tg_co_manual_closure_reject_truncate,tg_co_manual_closure_reject_ud'),
            ('corporate_order_manual_closure_decision', 'tg_co_manual_closure_dec_reject_truncate,tg_co_manual_closure_dec_reject_ud')) v(t, harap)
          LEFT JOIN LATERAL (
            SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS x FROM pg_trigger
             WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) s ON true
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A22-5B hak per kolom pekerja privasi hanya id dan data_key_id',
  ARRAY(SELECT k FROM (
          SELECT string_agg(att.attrelid::regclass || '.' || att.attname || ':' || pg_get_userbyid(x.grantee) || ':' || x.privilege_type,
                            ',' ORDER BY att.attrelid::regclass::text, att.attname) AS k
            FROM pg_attribute att, aclexplode(att.attacl) x
           WHERE att.attrelid IN ('app.b2b_manual_settlement_note'::regclass, 'app.corporate_order_manual_closure'::regclass,
                                  'app.b2b_manual_settlement_note_decision'::regclass,
                                  'app.corporate_order_manual_closure_decision'::regclass)
             AND att.attnum > 0 AND att.attacl IS NOT NULL) s
         WHERE k IS DISTINCT FROM
           'app.b2b_manual_settlement_note.data_key_id:rs_privacy_worker:SELECT,app.b2b_manual_settlement_note.id:rs_privacy_worker:SELECT,'
           || 'app.corporate_order_manual_closure.data_key_id:rs_privacy_worker:SELECT,app.corporate_order_manual_closure.id:rs_privacy_worker:SELECT'));

-- 2. Perilaku. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
  ('00000000-0000-7000-8000-0000000a5b01', 'corporate_admin', 'korporat', 'sub-a22-5b-hr', 'a22-5b-hr@contoh.invalid', 'active', now(), NULL),
  ('00000000-0000-7000-8000-0000000a5b02', 'rs_admin', 'admin', 'sub-a22-5b-fin1', 'a22-5b-fin1@contoh.invalid', 'active', now(), 'Keuangan Satu'),
  ('00000000-0000-7000-8000-0000000a5b03', 'rs_admin', 'admin', 'sub-a22-5b-fin2', 'a22-5b-fin2@contoh.invalid', 'active', now(), 'Keuangan Dua');
INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) VALUES
  ('00000000-0000-7000-8000-0000000a5b11', 'PT Penutupan Sintetis', '9900000005201', '9900000000005201', 'Jl. Uji Tutup 1', '0210005201', 'active', 'self_registered');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a5b21', 'PT Klinik Tutup Sintetis', 'Klinik Tutup', 'clinic', 'Jl. Uji 5', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.service_type (id, code, name, package_kind) VALUES
  ('00000000-0000-7000-8000-0000000a5b31', 'mcu_tutup_uji', 'MCU tutup uji', 'mass_mcu');
INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES
  ('00000000-0000-7000-8000-0000000a5b41', '00000000-0000-7000-8000-0000000a5b21', '00000000-0000-7000-8000-0000000a5b31');
INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count) VALUES
  ('00000000-0000-7000-8000-0000000a5b51', '00000000-0000-7000-8000-0000000a5b01', '00000000-0000-7000-8000-0000000a5b11',
   '00000000-0000-7000-8000-0000000a5b41', '00000000-0000-7000-8000-0000000a5b21', 'partner_site', 10),
  ('00000000-0000-7000-8000-0000000a5b52', '00000000-0000-7000-8000-0000000a5b01', '00000000-0000-7000-8000-0000000a5b11',
   '00000000-0000-7000-8000-0000000a5b41', '00000000-0000-7000-8000-0000000a5b21', 'partner_site', 10);
INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) VALUES
  ('00000000-0000-7000-8000-0000000a5b61', '00000000-0000-7000-8000-0000000a5b51', 1, NULL, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a5b01', '00000000-0000-7000-8000-0000000a5bc1'),
  ('00000000-0000-7000-8000-0000000a5b62', '00000000-0000-7000-8000-0000000a5b51', 2, 'awaiting_payment', 'paid_awaiting_schedule', 'system', NULL, '00000000-0000-7000-8000-0000000a5bc1'),
  ('00000000-0000-7000-8000-0000000a5b67', '00000000-0000-7000-8000-0000000a5b51', 3, 'paid_awaiting_schedule', 'scheduled', 'rs_admin', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5bc1'),
  ('00000000-0000-7000-8000-0000000a5b63', '00000000-0000-7000-8000-0000000a5b52', 1, NULL, 'awaiting_payment', 'corporate_admin', '00000000-0000-7000-8000-0000000a5b01', '00000000-0000-7000-8000-0000000a5bc1');
INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) VALUES
  ('00000000-0000-7000-8000-0000000a5b51', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a5b11'),
  ('00000000-0000-7000-8000-0000000a5b52', 'awaiting_payment', 1, '00000000-0000-7000-8000-0000000a5b11');
UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2 WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a5b51';
UPDATE app.corporate_order_state SET status = 'scheduled', version = 3 WHERE corporate_order_id = '00000000-0000-7000-8000-0000000a5b51';
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a5b71', 'manual_settlement_note', '00000000-0000-7000-8000-0000000a5b81', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a5b72', 'manual_settlement_note', '00000000-0000-7000-8000-0000000a5b82', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a5b73', 'manual_settlement_note', '00000000-0000-7000-8000-0000000a5b83', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a5b74', 'order_manual_closure', '00000000-0000-7000-8000-0000000a5b91', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a5b75', 'order_manual_closure', '00000000-0000-7000-8000-0000000a5b92', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
  ('00000000-0000-7000-8000-0000000a5b76', 'order_manual_closure', '00000000-0000-7000-8000-0000000a5b93', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES
  ('00000000-0000-7000-8000-0000000a5ba1', 'claim_evidence', 'uji-a22-5b-1', 'bank_transfer_proof', 'application/pdf', 10, decode(repeat('ab', 32), 'hex'), now()),
  ('00000000-0000-7000-8000-0000000a5ba2', 'claim_evidence', 'uji-a22-5b-2', 'bank_transfer_proof', 'application/pdf', 10, decode(repeat('cd', 32), 'hex'), now()),
  ('00000000-0000-7000-8000-0000000a5ba3', 'claim_evidence', 'uji-a22-5b-3', 'bank_transfer_proof', 'application/pdf', 10, decode(repeat('ef', 32), 'hex'), now());
RESET ROLE;

-- Catatan penyelesaian (AC1, AC2, AC4).
SELECT pg_temp.uji_boleh('A22-5B rs_api mencatat penyelesaian kasus tanpa invoice', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b81', '00000000-0000-7000-8000-0000000a5b02', 'split_failed', 1100000, 'partner',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b71', '00000000-0000-7000-8000-0000000a5ba1')$q$, 1);
SELECT pg_temp.uji_tolak('A22-5B NEG ringkasan bukan amplop v1', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b82', '00000000-0000-7000-8000-0000000a5b02', 'split_failed', 1, 'company',
             convert_to('teks terbuka yang cukup panjang sekali', 'UTF8'), '00000000-0000-7000-8000-0000000a5b72', '00000000-0000-7000-8000-0000000a5ba2')$q$,
  '23514', 'ck_b2b_manual_note_summary_enc_format');
SELECT pg_temp.uji_tolak('A22-5B NEG nominal nol', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b82', '00000000-0000-7000-8000-0000000a5b02', 'split_failed', 0, 'company',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b72', '00000000-0000-7000-8000-0000000a5ba2')$q$,
  '23514', 'ck_b2b_manual_note_amount_idr');
SELECT pg_temp.uji_tolak('A22-5B NEG DEK wadah catatan lain (FK komposit wadah)', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b82', '00000000-0000-7000-8000-0000000a5b02', 'split_failed', 1, 'company',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b73', '00000000-0000-7000-8000-0000000a5ba2')$q$,
  '23503', 'fk_b2b_manual_note_data_key_id_id');
SELECT pg_temp.uji_tolak('A22-5B NEG pembalik atas catatan yang belum disetujui', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id, reverses_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b82', '00000000-0000-7000-8000-0000000a5b02', 'split_failed', 1100000, 'partner',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b72', '00000000-0000-7000-8000-0000000a5ba2',
             '00000000-0000-7000-8000-0000000a5b81')$q$,
  '23514', 'ck_b2b_manual_note_reverses_approved');
SELECT pg_temp.uji_tolak('A22-5B NEG pencatat memutuskan catatannya sendiri', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note_decision (id, created_by, b2b_manual_settlement_note_id, decision, entered_by)
     VALUES ('00000000-0000-7000-8000-0000000a5bd1', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b81', 'approved', '00000000-0000-7000-8000-0000000a5b02')$q$,
  '23514', 'ck_b2b_manual_note_dec_four_eyes');
SELECT pg_temp.uji_tolak('A22-5B NEG pencatat yang dicatat bukan pencatat catatan (FK komposit)', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note_decision (id, created_by, b2b_manual_settlement_note_id, decision, entered_by)
     VALUES ('00000000-0000-7000-8000-0000000a5bd1', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b81', 'approved', '00000000-0000-7000-8000-0000000a5b03')$q$,
  '23503', 'fk_b2b_manual_note_dec_note_entered_by');
SELECT pg_temp.uji_boleh('A22-5B Keuangan lain menyetujui catatan', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note_decision (id, created_by, b2b_manual_settlement_note_id, decision, entered_by)
     VALUES ('00000000-0000-7000-8000-0000000a5bd1', '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5b81', 'approved', '00000000-0000-7000-8000-0000000a5b02')$q$, 1);
SELECT pg_temp.uji_tolak('A22-5B NEG keputusan kedua atas catatan yang sama', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note_decision (id, created_by, b2b_manual_settlement_note_id, decision, entered_by)
     VALUES ('00000000-0000-7000-8000-0000000a5bd2', '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5b81', 'rejected', '00000000-0000-7000-8000-0000000a5b02')$q$,
  '23505', 'uq_b2b_manual_note_dec_b2b_manual_settlement_note_id');
SELECT pg_temp.uji_tolak('A22-5B NEG pembalik dengan nominal berbeda dari asal', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id, reverses_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b82', '00000000-0000-7000-8000-0000000a5b03', 'split_failed', 1, 'partner',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b72', '00000000-0000-7000-8000-0000000a5ba2',
             '00000000-0000-7000-8000-0000000a5b81')$q$,
  '23514', 'ck_b2b_manual_note_reverses_same_case');
SELECT pg_temp.uji_boleh('A22-5B pembalik merujuk catatan asal yang disetujui (AC4)', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id, reverses_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b82', '00000000-0000-7000-8000-0000000a5b03', 'split_failed', 1100000, 'partner',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b72', '00000000-0000-7000-8000-0000000a5ba2',
             '00000000-0000-7000-8000-0000000a5b81')$q$, 1);
SELECT pg_temp.uji_tolak('A22-5B NEG pembalik kedua selama pembalik pertama menunggu', 'rs_api',
  $q$INSERT INTO app.b2b_manual_settlement_note (id, created_by, case_kind, amount_idr, counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id, reverses_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b83', '00000000-0000-7000-8000-0000000a5b02', 'split_failed', 1100000, 'partner',
             '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b73', '00000000-0000-7000-8000-0000000a5ba3',
             '00000000-0000-7000-8000-0000000a5b81')$q$,
  '23514', 'ck_b2b_manual_note_reverses_once');
SELECT pg_temp.uji_tolak('A22-5B NEG catatan diubah (immutable, ADR-004)', 'rs_api',
  $q$UPDATE app.b2b_manual_settlement_note SET amount_idr = 2 WHERE id = '00000000-0000-7000-8000-0000000a5b81'$q$,
  '42501', 'permission denied');

-- Penutupan manual (AC5–AC8).
SELECT pg_temp.uji_tolak('A22-5B NEG pengajuan atas pesanan Menunggu pembayaran', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure (id, requested_by, corporate_order_id, corporate_client_id, from_status, from_version, reason_enc, data_key_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b91', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b52',
             '00000000-0000-7000-8000-0000000a5b11', 'paid_awaiting_schedule', 1, '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b74')$q$,
  '23514', 'ck_co_manual_closure_current_status');
SELECT pg_temp.uji_tolak('A22-5B NEG pengajuan dari versi status yang bukan terkini', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure (id, requested_by, corporate_order_id, corporate_client_id, from_status, from_version, reason_enc, data_key_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b91', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b51',
             '00000000-0000-7000-8000-0000000a5b11', 'paid_awaiting_schedule', 2, '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b74')$q$,
  '23514', 'ck_co_manual_closure_current_status');
SELECT pg_temp.uji_tolak('A22-5B NEG pengajuan dari status di luar Lunas, menunggu jadwal/Terjadwal (pesanan lain, FK riwayat)', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure (id, requested_by, corporate_order_id, corporate_client_id, from_status, from_version, reason_enc, data_key_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b91', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b52',
             '00000000-0000-7000-8000-0000000a5b11', 'awaiting_payment', 1, '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b74')$q$,
  '23514', 'ck_co_manual_closure_from_status');
SELECT pg_temp.uji_boleh('A22-5B rs_api mengajukan penutupan pesanan Terjadwal dari versi terkini (AC5)', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure (id, requested_by, corporate_order_id, corporate_client_id, from_status, from_version, reason_enc, data_key_id, b2b_manual_settlement_note_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b91', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b51',
             '00000000-0000-7000-8000-0000000a5b11', 'scheduled', 3, '\x01' || decode(repeat('00', 40), 'hex'),
             '00000000-0000-7000-8000-0000000a5b74', '00000000-0000-7000-8000-0000000a5b81')$q$, 1);
SELECT pg_temp.uji_tolak('A22-5B NEG pengajuan kedua selama pengajuan pertama menunggu', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure (id, requested_by, corporate_order_id, corporate_client_id, from_status, from_version, reason_enc, data_key_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b92', '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5b51',
             '00000000-0000-7000-8000-0000000a5b11', 'scheduled', 3, '\x01' || decode(repeat('00', 40), 'hex'), '00000000-0000-7000-8000-0000000a5b75')$q$,
  '23514', 'ck_co_manual_closure_one_pending');
SELECT pg_temp.uji_tolak('A22-5B NEG status closed_manually tanpa keputusan persetujuan', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b64', '00000000-0000-7000-8000-0000000a5b51', 4, 'scheduled', 'closed_manually', 'rs_admin',
             '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5bc1')$q$,
  '23514', 'ck_co_status_event_closed_manually');
SELECT pg_temp.uji_tolak('A22-5B NEG pengaju memutuskan pengajuannya sendiri', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure_decision (id, corporate_order_manual_closure_id, decision, requested_by, decided_by)
     VALUES ('00000000-0000-7000-8000-0000000a5be1', '00000000-0000-7000-8000-0000000a5b91', 'approved', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b02')$q$,
  '23514', 'ck_co_manual_closure_decision_four_eyes');
SELECT pg_temp.uji_tolak('A22-5B NEG pengaju yang dicatat bukan pengaju (FK komposit)', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure_decision (id, corporate_order_manual_closure_id, decision, requested_by, decided_by)
     VALUES ('00000000-0000-7000-8000-0000000a5be1', '00000000-0000-7000-8000-0000000a5b91', 'approved', '00000000-0000-7000-8000-0000000a5b01', '00000000-0000-7000-8000-0000000a5b03')$q$,
  '23503', 'fk_co_manual_closure_dec_closure_requested_by');
SELECT pg_temp.uji_boleh('A22-5B Keuangan lain menyetujui dan status closed_manually ditulis di transaksi yang sama (AC6)', 'rs_api',
  $q$INSERT INTO app.corporate_order_manual_closure_decision (id, corporate_order_manual_closure_id, decision, requested_by, decided_by)
     VALUES ('00000000-0000-7000-8000-0000000a5be1', '00000000-0000-7000-8000-0000000a5b91', 'approved', '00000000-0000-7000-8000-0000000a5b02', '00000000-0000-7000-8000-0000000a5b03');
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b64', '00000000-0000-7000-8000-0000000a5b51', 4, 'scheduled', 'closed_manually', 'rs_admin',
             '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5bc1')$q$, 1);
SELECT pg_temp.uji_tolak('A22-5B NEG status closed_manually oleh akun selain penyetuju', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b65', '00000000-0000-7000-8000-0000000a5b52', 2, 'awaiting_payment', 'closed_manually', 'rs_admin',
             '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5bc1')$q$,
  '23514', 'ck_co_status_event_closed_manually');
SELECT pg_temp.uji_tolak('A22-5B NEG event status sesudah closed_manually (terminal)', 'rs_api',
  $q$INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
     VALUES ('00000000-0000-7000-8000-0000000a5b66', '00000000-0000-7000-8000-0000000a5b51', 5, 'closed_manually', 'scheduled', 'rs_admin',
             '00000000-0000-7000-8000-0000000a5b03', '00000000-0000-7000-8000-0000000a5bc1')$q$,
  '23514', 'ck_co_status_event_after_closed_manually');
SELECT pg_temp.uji_tolak('A22-5B NEG keputusan diubah (immutable, ADR-004)', 'rs_api',
  $q$UPDATE app.corporate_order_manual_closure_decision SET decision = 'rejected'$q$,
  '42501', 'permission denied');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note) OR EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note_decision)
     OR EXISTS (SELECT 1 FROM app.corporate_order_manual_closure) OR EXISTS (SELECT 1 FROM app.corporate_order_manual_closure_decision)
     OR EXISTS (SELECT 1 FROM app.corporate_order) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a22-penyelesaian: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a22-penyelesaian: tidak ada data uji tersisa (ROLLBACK)';
END $$;
