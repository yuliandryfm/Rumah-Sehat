-- db/test/tabel-app-a14-refund.sql: test tabel A14 refund pasien dan kewajiban rekanan (refund, refund_status_event,
-- refund_state, refund_execution_attempt, partner_obligation, partner_obligation_status_event,
-- partner_obligation_state; US-805, US-806, US-808) di database ruang_sehat. Didahului db/test/lib.sql; dijalankan
-- superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql bagian A, T-01/T-20
-- generik di db/test/katalog.sql. Berkas ini memeriksa struktur khusus (komentar kelas, hak persis, trigger, index) dan
-- perilaku dengan role sungguhan (positif dan negatif, SQLSTATE dan pesan). Satu transaksi yang di-ROLLBACK. Data
-- sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A14.1-A14.4, A14.11-A14.13; docs/05-physical-schema.md §4, §11, §12;
-- PRD §3.5 (RF-01, AB-32, AB-34, AB-35, AB-36), US-806, US-808; ADR-004, ADR-015 butir 6; KEPUTUSAN-67, KEPUTUSAN-95.
-- Pengerasan migrasi 20261225400000 (TD-1610..TD-1613): putaran eksekusi `round_version`, tanpa
-- `partner_obligation.journal_entry_id`, batas harga rekanan dan entri pembalik kewajiban, pola `evidence_reference`,
-- `actor_type` `payment_gateway`. Migrasi 20261225800000 (TD-1942): rujukan bukti transfer manual Keuangan di
-- `refund_status_event.evidence_reference` dan penjaganya. Migrasi 20261227300000 (TD-131): UQ sasaran FK komposit
-- rujukan jurnal dan perilaku FK `journal_entry` -> refund/tangkapan/kewajiban milik pesanan atau refund yang sama.
-- Migrasi 20261228910000 (TD-2740, keputusan owner P1/P2 2026-12-28): pengajuan dan keputusan pembalikan kewajiban
-- Selesai (empat mata, pengaju Keuangan, pemutus Super Admin), pembalik Selesai hanya dengan pengajuan disetujui, satu
-- kewajiban pengganti per kewajiban yang dibalik, UQ parsial terbitan pertama.
-- Migrasi 20261228410000 (TD-1800): alur koreksi kewajiban rekanan (pembalik hanya atas kewajiban Terbuka, tanpa
-- riwayat status; tanpa penerbitan ulang sesudah dibalik).
-- Migrasi 20261230100000 (US-307 AC1/AC3): cabang RF-04 `fn_refund_guard` (hanya pesanan konsultasi "Tenaga kesehatan
-- tidak hadir", kelompok penanggung `partner_cause`).
-- Migrasi 20261231410000 (US-807 bagian 2): refund.claim_id (FK komposit ke klaim pesanan dan kasus yang sama, CHECK
-- kasus klaim = claim_id terisi, RF-07 penyebab platform, UQp satu refund per klaim, penjaga klaim Disetujui). Perilaku
-- claim_id diuji di tests/payment_refund_claim.rs (butuh klaim dan DEK wadah klaim).
-- Migrasi 20270102420000 (US-806, TD-1605): RF-12/RF-13/RF-14 kelompok penanggung `platform_cause` (CHECK) dan nominal
-- seluruh dana diterima (cabang baru `fn_refund_guard`); satu refund per pesanan tidak berlaku untuk ketiganya (AB-36).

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
            ('refund', 'tg_refund_claim_guard,tg_refund_guard,tg_refund_reject_truncate,tg_refund_reject_ud'),
            ('refund_status_event', 'tg_refund_status_event_chain,tg_refund_status_event_reject_truncate,tg_refund_status_event_reject_ud'),
            ('refund_state', 'tg_refund_state_forward_only'),
            ('refund_execution_attempt', 'tg_refund_execution_attempt_guard,tg_refund_execution_attempt_reject_truncate,tg_refund_execution_attempt_reject_ud'),
            ('partner_obligation', 'tg_partner_obligation_guard,tg_partner_obligation_reject_truncate,tg_partner_obligation_reject_ud'),
            ('partner_obligation_status_event', 'tg_partner_obligation_status_event_chain,tg_partner_obligation_status_event_reject_truncate,tg_partner_obligation_status_event_reject_ud'),
            ('partner_obligation_state', 'tg_partner_obligation_state_forward_only'),
            ('partner_obligation_reversal_request', 'tg_po_rev_req_guard,tg_po_rev_req_reject_truncate,tg_po_rev_req_reject_ud'),
            ('partner_obligation_reversal_decision', 'tg_po_rev_dec_guard,tg_po_rev_dec_reject_truncate,tg_po_rev_dec_reject_ud')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = to_regclass('app.' || v.t) AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A14 fungsi penjaga: plpgsql, SECURITY INVOKER, search_path tetap, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT f FROM unnest(ARRAY['app.fn_refund_guard()', 'app.fn_refund_status_chain()',
                                   'app.fn_refund_execution_attempt_guard()', 'app.fn_partner_obligation_guard()',
                                   'app.fn_partner_obligation_status_chain()', 'app.fn_po_rev_req_guard()',
                                   'app.fn_po_rev_dec_guard()', 'app.fn_refund_claim_guard()']) f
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
      ('app.refund', 'ck_refund_claim_id', 'CHECK (((refund_case = ANY (ARRAY[''rf_06''::text, ''rf_07''::text, ''rf_10''::text, ''rf_16''::text, ''rf_17''::text])) = (claim_id IS NOT NULL)))'),
      ('app.refund', 'ck_refund_rf_07_platform_cause', 'CHECK (((refund_case <> ''rf_07''::text) OR (liability_group = ''platform_cause''::text)))'),
      ('app.refund', 'ck_refund_unconfirmed_receipt_platform_cause', 'CHECK (((refund_case <> ALL (ARRAY[''rf_12''::text, ''rf_13''::text, ''rf_14''::text])) OR (liability_group = ''platform_cause''::text)))'),
      ('app.refund', 'fk_refund_claim_id_patient_order_id_refund_case', 'FOREIGN KEY (claim_id, patient_order_id, refund_case) REFERENCES app.claim(id, patient_order_id, claim_case)'),
      ('app.refund_status_event', 'ck_refund_status_event_version_initial', 'CHECK (((version <> 1) OR (to_status = ''processing''::text)))'),
      ('app.refund_execution_attempt', 'ck_refund_execution_attempt_dispatch_blank', 'CHECK (((phase = ''result''::text) OR ((outcome = ''unknown''::text) AND (gateway_refund_ref IS NULL) AND (error_code IS NULL))))'),
      ('app.partner_obligation', 'ck_partner_obligation_amount_idr', 'CHECK (((amount_idr >= 1) AND (amount_idr <= ''999999999999''::bigint)))'),
      ('app.partner_obligation', 'ck_partner_obligation_not_self_reversal', 'CHECK ((reverses_partner_obligation_id IS DISTINCT FROM id))'),
      ('app.partner_obligation', 'ck_partner_obligation_reversal_request_on_reversal', 'CHECK (((partner_obligation_reversal_request_id IS NULL) OR (reverses_partner_obligation_id IS NOT NULL)))'),
      ('app.partner_obligation', 'ck_partner_obligation_reissue_not_reversal', 'CHECK (((reissues_partner_obligation_id IS NULL) OR (reverses_partner_obligation_id IS NULL)))'),
      ('app.partner_obligation', 'ck_partner_obligation_not_self_reissue', 'CHECK ((reissues_partner_obligation_id IS DISTINCT FROM id))'),
      ('app.partner_obligation_reversal_request', 'ck_po_rev_req_from_status', 'CHECK ((from_status = ''settled''::text))'),
      ('app.partner_obligation_reversal_request', 'ck_po_rev_req_from_version', 'CHECK ((from_version >= 2))'),
      ('app.partner_obligation_reversal_decision', 'ck_po_rev_dec_decision', 'CHECK ((decision = ANY (ARRAY[''approved''::text, ''rejected''::text])))'),
      ('app.partner_obligation_reversal_decision', 'ck_po_rev_dec_four_eyes', 'CHECK ((decided_by <> requested_by))'),
      ('app.refund_execution_attempt', 'ck_refund_execution_attempt_round_version', 'CHECK ((round_version >= 1))'),
      ('app.refund_status_event', 'ck_refund_status_event_actor_type', 'CHECK ((actor_type = ANY (ARRAY[''patient''::text, ''rs_admin''::text, ''payment_gateway''::text, ''system''::text])))'),
      ('app.partner_obligation_status_event', 'ck_partner_obligation_status_event_evidence', 'CHECK (((to_status <> ''settled''::text) OR (evidence_reference IS NOT NULL)))'),
      ('app.partner_obligation_status_event', 'ck_partner_obligation_status_event_evidence_reference', 'CHECK (((evidence_reference IS NULL) OR (evidence_reference ~ ''^[!-~]{1,128}$''::text)))'),
      ('app.refund_status_event', 'ck_refund_status_event_evidence_reference', 'CHECK (((evidence_reference IS NULL) OR (evidence_reference ~ ''^[!-~]{1,128}$''::text)))'),
      ('app.refund_status_event', 'ck_refund_status_event_manual_transfer_evidence', 'CHECK (((NOT (reason_code IS DISTINCT FROM ''finance_manual_transfer''::text)) = (evidence_reference IS NOT NULL)))'),
      ('app.refund_status_event', 'ck_refund_status_event_manual_transfer_shape', 'CHECK (((reason_code IS DISTINCT FROM ''finance_manual_transfer''::text) OR ((actor_type = ''rs_admin''::text) AND (from_status = ''needs_review''::text) AND (to_status = ''succeeded''::text))))')) v(t, n, def),
        LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                   FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = v.t::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
SELECT pg_temp.uji_nol('A14 index persis refund (DD A14.1: UQ penerimaan, UQp pesanan kecuali RF-12/13/14, ix pesanan)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.refund'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_refund ON app.refund USING btree (id)',
          'CREATE UNIQUE INDEX uq_refund_payment_receipt_id ON app.refund USING btree (payment_receipt_id)',
          'CREATE UNIQUE INDEX uq_refund_id_liability_group ON app.refund USING btree (id, liability_group)',
          'CREATE UNIQUE INDEX uq_refund_id_patient_order_id ON app.refund USING btree (id, patient_order_id)',
          'CREATE UNIQUE INDEX uqp_refund_patient_order_id ON app.refund USING btree (patient_order_id) WHERE (refund_case <> ALL (ARRAY[''rf_12''::text, ''rf_13''::text, ''rf_14''::text]))',
          'CREATE UNIQUE INDEX uqp_refund_claim_id ON app.refund USING btree (claim_id) WHERE (claim_id IS NOT NULL)',
          'CREATE INDEX ix_refund_patient_order_id ON app.refund USING btree (patient_order_id)',
          'CREATE INDEX ix_refund_created_by ON app.refund USING btree (created_by) WHERE (created_by IS NOT NULL)'])));
SELECT pg_temp.uji_nol('A14 index persis catatan eksekusi (TD-1610: satu dispatch dan satu result per putaran round_version)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.refund_execution_attempt'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_refund_execution_attempt ON app.refund_execution_attempt USING btree (id)',
          'CREATE UNIQUE INDEX uq_refund_execution_attempt_refund_id_attempt_no ON app.refund_execution_attempt USING btree (refund_id, attempt_no)',
          'CREATE UNIQUE INDEX uqp_refund_execution_attempt_dispatch_round ON app.refund_execution_attempt USING btree (refund_id, round_version) WHERE (phase = ''dispatch''::text)',
          'CREATE UNIQUE INDEX uqp_refund_execution_attempt_result_round ON app.refund_execution_attempt USING btree (refund_id, round_version) WHERE (phase = ''result''::text)'])));
SELECT pg_temp.uji_nol('A14 index persis kewajiban rekanan (TD-1612 satu pembalik per kewajiban; TD-2780 butir 2 UQ terbitan pertama, satu pengganti, satu pembalik per pengajuan; review DBA N1 ix refund dan rekanan; TD-1611 tanpa jurnal)',
  ARRAY(SELECT * FROM pg_temp.uji_indeks('app.partner_obligation'::regclass, ARRAY[
          'CREATE UNIQUE INDEX pk_partner_obligation ON app.partner_obligation USING btree (id)',
          'CREATE UNIQUE INDEX uq_partner_obligation_id_refund_id ON app.partner_obligation USING btree (id, refund_id)',
          'CREATE UNIQUE INDEX uqp_partner_obligation_refund_id_partner_id ON app.partner_obligation USING btree (refund_id, partner_id) WHERE ((reverses_partner_obligation_id IS NULL) AND (reissues_partner_obligation_id IS NULL))',
          'CREATE UNIQUE INDEX uqp_partner_obligation_reverses_partner_obligation_id ON app.partner_obligation USING btree (reverses_partner_obligation_id) WHERE (reverses_partner_obligation_id IS NOT NULL)',
          'CREATE UNIQUE INDEX uqp_partner_obligation_reissues_partner_obligation_id ON app.partner_obligation USING btree (reissues_partner_obligation_id) WHERE (reissues_partner_obligation_id IS NOT NULL)',
          'CREATE UNIQUE INDEX uqp_partner_obligation_reversal_request_id ON app.partner_obligation USING btree (partner_obligation_reversal_request_id) WHERE (partner_obligation_reversal_request_id IS NOT NULL)',
          'CREATE INDEX ix_partner_obligation_refund_id_partner_id ON app.partner_obligation USING btree (refund_id, partner_id)',
          'CREATE INDEX ix_partner_obligation_partner_id_created_at ON app.partner_obligation USING btree (partner_id, created_at)',
          'CREATE INDEX ix_partner_obligation_created_by ON app.partner_obligation USING btree (created_by) WHERE (created_by IS NOT NULL)'])));
SELECT pg_temp.uji_nol('A14 FK putaran dan pembalik ada; partner_obligation.journal_entry_id tidak ada (TD-1610, TD-1611, TD-1612)',
  ARRAY(SELECT x FROM (VALUES
      ('fk_refund_execution_attempt_round: ' || coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'fk_refund_execution_attempt_round' AND conrelid = 'app.refund_execution_attempt'::regclass), '<tidak ada>'),
       'fk_refund_execution_attempt_round: FOREIGN KEY (refund_id, round_version) REFERENCES app.refund_status_event(refund_id, version)'),
      ('fk_partner_obligation_reverses_partner_obligation_id: ' || coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'fk_partner_obligation_reverses_partner_obligation_id' AND conrelid = 'app.partner_obligation'::regclass), '<tidak ada>'),
       'fk_partner_obligation_reverses_partner_obligation_id: FOREIGN KEY (reverses_partner_obligation_id) REFERENCES app.partner_obligation(id)'),
      ('journal_entry_id: ' || CASE WHEN EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = 'app.partner_obligation'::regclass AND attname = 'journal_entry_id' AND NOT attisdropped) THEN 'ada' ELSE 'tidak ada' END,
       'journal_entry_id: tidak ada'),
      ('round_version NOT NULL: ' || coalesce((SELECT attnotnull::text FROM pg_attribute WHERE attrelid = 'app.refund_execution_attempt'::regclass AND attname = 'round_version' AND NOT attisdropped), '<tidak ada>'),
       'round_version NOT NULL: true')) v(x, harap)
   WHERE x IS DISTINCT FROM harap));

SELECT pg_temp.uji_nol('A14 pengajuan dan keputusan pembalikan (TD-2740): kelas T modul pembayaran, hak persis, FK empat mata dan riwayat',
  ARRAY(SELECT x FROM (VALUES
      (format('komentar pengajuan: %s', coalesce(obj_description('app.partner_obligation_reversal_request'::regclass, 'pg_class'), '<tidak ada>')),
       'komentar pengajuan: class:T module:pembayaran alias:po_rev_req'),
      (format('komentar keputusan: %s', coalesce(obj_description('app.partner_obligation_reversal_decision'::regclass, 'pg_class'), '<tidak ada>')),
       'komentar keputusan: class:T module:pembayaran alias:po_rev_dec'),
      (format('hak pengajuan: %s', (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY x.privilege_type)
                                FROM pg_class c, aclexplode(c.relacl) x
                               WHERE c.oid = 'app.partner_obligation_reversal_request'::regclass AND x.grantee <> c.relowner)),
       'hak pengajuan: rs_app:INSERT,rs_app:SELECT'),
      (format('hak keputusan: %s', (SELECT string_agg(pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY x.privilege_type)
                                FROM pg_class c, aclexplode(c.relacl) x
                               WHERE c.oid = 'app.partner_obligation_reversal_decision'::regclass AND x.grantee <> c.relowner)),
       'hak keputusan: rs_app:INSERT,rs_app:SELECT'),
      (format('hak kolom pengajuan: %s', (SELECT string_agg(a.attname || ':' || pg_get_userbyid(x.grantee) || ':' || x.privilege_type, ',' ORDER BY a.attnum)
                                     FROM pg_attribute a, aclexplode(a.attacl) x
                                    WHERE a.attrelid = 'app.partner_obligation_reversal_request'::regclass AND a.attnum > 0)),
       'hak kolom pengajuan: id:rs_privacy_worker:SELECT,data_key_id:rs_privacy_worker:SELECT'),
      (format('fk pembalik-pengajuan: %s', coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'fk_partner_obligation_reversal_request' AND conrelid = 'app.partner_obligation'::regclass), '<tidak ada>')),
       'fk pembalik-pengajuan: FOREIGN KEY (partner_obligation_reversal_request_id, reverses_partner_obligation_id) REFERENCES app.partner_obligation_reversal_request(id, partner_obligation_id)'),
      (format('fk keputusan-pengaju: %s', coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'fk_po_rev_dec_request_requested_by' AND conrelid = 'app.partner_obligation_reversal_decision'::regclass), '<tidak ada>')),
       'fk keputusan-pengaju: FOREIGN KEY (partner_obligation_reversal_request_id, requested_by) REFERENCES app.partner_obligation_reversal_request(id, requested_by)'),
      (format('fk pengajuan-riwayat: %s', coalesce((SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'fk_po_rev_req_obligation_version_status' AND conrelid = 'app.partner_obligation_reversal_request'::regclass), '<tidak ada>')),
       'fk pengajuan-riwayat: FOREIGN KEY (partner_obligation_id, from_version, from_status) REFERENCES app.partner_obligation_status_event(partner_obligation_id, version, to_status)')) v(x, harap)
   WHERE x IS DISTINCT FROM harap));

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

-- RF-04 (migrasi 20261230100000, US-307 AC1/AC3): hanya pesanan konsultasi berstatus "Tenaga kesehatan tidak hadir",
-- kelompok penanggung `partner_cause`.
SELECT pg_temp.uji_tolak('A14 NEG RF-04 untuk pesanan pendaftaran klinik (B, Terkonfirmasi) ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14b1', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1424', '00000000-0000-7000-8000-0000000a1423', 'rf_04', 'partner_cause', 114000)$q$,
  '23514', '^ck_refund_rf_04_health_worker_no_show:');
-- Pesanan konsultasi C sintetis terbayar (Terkonfirmasi) milik klinik A14: tenaga kesehatan, tarif, slot, sesi + DEK,
-- harga terkunci, percobaan, penerimaan captured, tangkapan dana (114.000 = 110.000 + biaya 4.000). Fixture dipasang
-- superuser dalam mode replica (pola tabel-app-a9-konsultasi-2.sql) supaya rantai pemesanan tidak perlu diulang; aturan
-- yang diuji (trigger fn_refund_guard) berjalan normal sesudahnya dengan role aplikasi.
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a1481', 'health_worker', 'nakes', 'uji-a14-nakes', 'uji-a14-nakes@example.com', 'active', now());
INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status, approved_at) VALUES
  ('00000000-0000-7000-8000-0000000a1482', '00000000-0000-7000-8000-0000000a1481', '00000000-0000-7000-8000-0000000a1403', 'Dokter Uji A14', 'doctor', 'approved', now());
INSERT INTO app.consultation_rate (id, health_worker_id, consultation_mode, fee_idr, duration_minutes, effective_from) VALUES
  ('00000000-0000-7000-8000-0000000a1483', '00000000-0000-7000-8000-0000000a1482', 'chat', 100000, 30, now() - interval '1 day');
INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) VALUES
  ('00000000-0000-7000-8000-0000000a1484', '00000000-0000-7000-8000-0000000a1482', 'chat', TIMESTAMPTZ '2030-03-01 09:00+07', TIMESTAMPTZ '2030-03-01 09:30+07');
INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) VALUES
  ('00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a1401', 'RS-261225-A14CCC', 'consultation', '00000000-0000-7000-8000-0000000a1402', '00000000-0000-7000-8000-0000000a140a', '00000000-0000-7000-8000-0000000a1403', '00000000-0000-7000-8000-0000000a1486');
INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, reason_code, correlation_id) VALUES
  ('00000000-0000-7000-8000-0000000a1487', '00000000-0000-7000-8000-0000000a1485', 'consultation', 1, NULL, 'awaiting_payment', 'patient', '00000000-0000-7000-8000-0000000a1401', NULL, '00000000-0000-7000-8000-0000000a1488'),
  ('00000000-0000-7000-8000-0000000a1489', '00000000-0000-7000-8000-0000000a1485', 'consultation', 2, 'awaiting_payment', 'confirmed', 'system', NULL, 'payment_captured', '00000000-0000-7000-8000-0000000a148a');
INSERT INTO app.order_state (patient_order_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a1485', 'confirmed', 2);
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
  ('00000000-0000-7000-8000-0000000a148b', 'consultation_chat', '00000000-0000-7000-8000-0000000a148d', '\x0102', 'uji-kek:v1'),
  ('00000000-0000-7000-8000-0000000a148c', 'consultation_clinical', '00000000-0000-7000-8000-0000000a148d', '\x0102', 'uji-kek:v1');
INSERT INTO app.consultation_session (id, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, chat_data_key_id, clinical_data_key_id) VALUES
  ('00000000-0000-7000-8000-0000000a148d', '00000000-0000-7000-8000-0000000a1485', 'consultation', '00000000-0000-7000-8000-0000000a1482', '00000000-0000-7000-8000-0000000a1484', 'chat', TIMESTAMPTZ '2030-03-01 09:00+07', TIMESTAMPTZ '2030-03-01 09:30+07', 30, '00000000-0000-7000-8000-0000000a148b', '00000000-0000-7000-8000-0000000a148c');
INSERT INTO app.order_price_lock (id, created_by, patient_order_id, consultation_rate_id, margin_rule_id, margin_type, margin_percent_bp,
    service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code,
    transaction_fee_idr, expected_partner_share_idr, total_idr) VALUES
  ('00000000-0000-7000-8000-0000000a148e', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a1483', '00000000-0000-7000-8000-0000000a1407', 'percent', 1000, 100000, 10000, 110000, 0, '00000000-0000-7000-8000-0000000a1408', 'VIRTUAL_ACCOUNT_A14', 4000, 100000, 114000);
INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) VALUES
  ('00000000-0000-7000-8000-0000000a148f', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a148e', '00000000-0000-7000-8000-0000000a14b2', 'doku_simulation', 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-A14CCC', 'VIRTUAL_ACCOUNT_A14', 114000, 1, now() + interval '1 second');
INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, received_at, outcome) VALUES
  ('00000000-0000-7000-8000-0000000a14b3', '00000000-0000-7000-8000-0000000a148f', '00000000-0000-7000-8000-0000000a1485', 114000, now(), 'captured');
INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr) VALUES
  ('00000000-0000-7000-8000-0000000a14b4', '00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a14b3', '00000000-0000-7000-8000-0000000a148f', 114000);
SET LOCAL session_replication_role = origin;
SELECT pg_temp.uji_tolak('A14 NEG RF-04 untuk pesanan konsultasi yang masih Terkonfirmasi ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14b5', '00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a14b3', '00000000-0000-7000-8000-0000000a148f', 'rf_04', 'partner_cause', 114000)$q$,
  '23514', '^ck_refund_rf_04_health_worker_no_show:');
SELECT pg_temp.uji_boleh('A14 pesanan konsultasi C menjadi Tenaga kesehatan tidak hadir (sistem, rf_04)', 'rs_api',
  $q$INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, reason_code, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a14b6', '00000000-0000-7000-8000-0000000a1485', 'consultation', 3, 'confirmed', 'health_worker_no_show', 'system', 'rf_04', '00000000-0000-7000-8000-0000000a14b7');
     UPDATE app.order_state SET status = 'health_worker_no_show', version = 3 WHERE patient_order_id = '00000000-0000-7000-8000-0000000a1485'$q$);
SELECT pg_temp.uji_tolak('A14 NEG RF-04 dengan kelompok penanggung selain partner_cause ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14b5', '00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a14b3', '00000000-0000-7000-8000-0000000a148f', 'rf_04', 'platform_cause', 114000)$q$,
  '23514', '^ck_refund_rf_04_partner_cause:');
SELECT pg_temp.uji_boleh('A14 RF-04 seluruh pembayaran 114.000 partner_cause dan kewajiban klinik 104.000 (seluruh pembayaran - margin) boleh', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14b5', '00000000-0000-7000-8000-0000000a1485', '00000000-0000-7000-8000-0000000a14b3', '00000000-0000-7000-8000-0000000a148f', 'rf_04', 'partner_cause', 114000);
     INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14b8', '00000000-0000-7000-8000-0000000a14b5', '00000000-0000-7000-8000-0000000a1403', 'partner_cause', 104000)$q$);

-- RF-12 (migrasi 20270102420000, US-806 AC1/AC2): pembayaran ganda 115.000 atas pesanan B yang sudah tertangkap,
-- lewat percobaan lain. Fixture dipasang superuser dalam mode replica (pola fixture C) supaya penilaian dana tidak perlu
-- diulang; aturan yang diuji berjalan normal dengan role aplikasi.
SET LOCAL session_replication_role = replica;
INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, margin_rule_id, margin_type, margin_percent_bp,
    service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code,
    transaction_fee_idr, expected_partner_share_idr, total_idr) VALUES
  ('00000000-0000-7000-8000-0000000a14a5', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1406', '00000000-0000-7000-8000-0000000a1407', 'percent', 1000, 100000, 10000, 110000, 0, '00000000-0000-7000-8000-0000000a1408', 'VIRTUAL_ACCOUNT_A14', 4000, 100000, 114000);
INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) VALUES
  ('00000000-0000-7000-8000-0000000a14a1', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a14a5', '00000000-0000-7000-8000-0000000a14a2', 'doku_simulation', 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-A14DPX', 'VIRTUAL_ACCOUNT_A14', 114000, 1, now() + interval '1 second');
INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, received_at, outcome) VALUES
  ('00000000-0000-7000-8000-0000000a14a3', '00000000-0000-7000-8000-0000000a14a1', '00000000-0000-7000-8000-0000000a1421', 115000, now(), 'duplicate');
SET LOCAL session_replication_role = origin;
SELECT pg_temp.uji_tolak('A14 NEG RF-12 sebagian (114.000 dari 115.000 diterima) ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14a4', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a14a3', '00000000-0000-7000-8000-0000000a14a1', 'rf_12', 'platform_cause', 114000)$q$,
  '23514', '^ck_refund_unconfirmed_receipt_full_amount:');
SELECT pg_temp.uji_tolak('A14 NEG RF-12 dengan kelompok penanggung selain platform_cause ditolak', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14a4', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a14a3', '00000000-0000-7000-8000-0000000a14a1', 'rf_12', 'partner_cause', 115000)$q$,
  '23514', 'ck_refund_unconfirmed_receipt_platform_cause');
SELECT pg_temp.uji_tolak('A14 NEG RF-14 atas penerimaan duplicate ditolak (kasus mengikuti hasil penilaian dana)', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14a4', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a14a3', '00000000-0000-7000-8000-0000000a14a1', 'rf_14', 'platform_cause', 115000)$q$,
  '23514', '^ck_refund_receipt_outcome:');
SELECT pg_temp.uji_boleh('A14 RF-12 seluruh 115.000 platform_cause boleh', 'rs_api',
  $q$INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a14a4', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a14a3', '00000000-0000-7000-8000-0000000a14a1', 'rf_12', 'platform_cause', 115000)$q$);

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
SELECT pg_temp.uji_tolak('A14 NEG kewajiban pembatalan pasien melebihi harga rekanan terkunci (100.001 > 100.000) ditolak (TD-1612)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1442', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100001)$q$,
  '23514', '^ck_partner_obligation_partner_price:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban asal kedua untuk rekanan dan refund yang sama ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1442', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 1)$q$,
  '23505', 'uqp_partner_obligation_refund_id_partner_id');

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
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 2, 'dispatch', 'unknown', 1)$q$,
  '23514', '^ck_refund_execution_attempt_sequence:');
SELECT pg_temp.uji_tolak('A14 NEG result sebelum putaran dikirim ditolak (TD-1610)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 1, 'result', 'unknown', 1)$q$,
  '23514', '^ck_refund_execution_attempt_result_round:');
SELECT pg_temp.uji_tolak('A14 NEG dispatch untuk putaran selain versi proyeksi ditolak (TD-1610)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 1, 'dispatch', 'unknown', 2)$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
SELECT pg_temp.uji_tolak('A14 NEG catatan tanpa round_version ditolak (TD-1610)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 1, 'dispatch', 'unknown')$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
SELECT pg_temp.uji_boleh('A14 dispatch pertama pada putaran processing diterima', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1461', '00000000-0000-7000-8000-0000000a1431', 1, 'dispatch', 'unknown', 1)$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG dispatch kedua pada putaran yang sama ditolak (tidak dikirim ganda)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1462', '00000000-0000-7000-8000-0000000a1431', 2, 'dispatch', 'unknown', 1)$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
SELECT pg_temp.uji_tolak('A14 NEG catatan result memuat kode galat tak sah ditolak', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, error_code, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1463', '00000000-0000-7000-8000-0000000a1431', 2, 'result', 'failed', 'Galat Besar', 1)$q$,
  '23514', 'ck_refund_execution_attempt_error_code');
SELECT pg_temp.uji_boleh('A14 catatan result diterima', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, gateway_refund_ref, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1463', '00000000-0000-7000-8000-0000000a1431', 2, 'result', 'accepted', 'SIMRF-uji', 1)$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG result kedua pada putaran yang sama ditolak (UQ parsial, TD-1610)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1466', '00000000-0000-7000-8000-0000000a1431', 3, 'result', 'unknown', 1)$q$,
  '23505', 'uqp_refund_execution_attempt_result_round');

-- Refund menjadi "Perlu dicek" (PB-19): tidak ada dispatch baru sampai status penyedia diketahui (AB-35).
SELECT pg_temp.uji_boleh('A14 refund Diproses -> Perlu dicek (riwayat v2, proyeksi v2)', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1454', '00000000-0000-7000-8000-0000000a1431', 2, 'processing', 'needs_review', 'pb_19_elapsed', 'system', '00000000-0000-7000-8000-0000000a14d9');
     UPDATE app.refund_state SET status = 'needs_review', version = 2, updated_at = now() WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$);
SELECT pg_temp.uji_tolak('A14 NEG dispatch saat Perlu dicek ditolak (AB-35)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1464', '00000000-0000-7000-8000-0000000a1431', 3, 'dispatch', 'unknown', 2)$q$,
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
     UPDATE app.refund_state SET status = 'processing', version = 4, updated_at = now() WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$);
SELECT pg_temp.uji_tolak('A14 NEG putaran baru tidak boleh dikirim dengan versi putaran lama (TD-1610)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1465', '00000000-0000-7000-8000-0000000a1431', 3, 'dispatch', 'unknown', 1)$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
SELECT pg_temp.uji_tolak('A14 NEG result untuk putaran baru yang belum dikirim ditolak (TD-1610)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1465', '00000000-0000-7000-8000-0000000a1431', 3, 'result', 'unknown', 4)$q$,
  '23514', '^ck_refund_execution_attempt_result_round:');
-- Jam tidak berperan: catatan dengan created_at lampau atau mendatang tetap dinilai menurut versi putaran (TD-1610).
SELECT pg_temp.uji_boleh('A14 putaran processing baru (versi 4): dispatch berikutnya diterima walau created_at lampau', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version, created_at)
       VALUES ('00000000-0000-7000-8000-0000000a1465', '00000000-0000-7000-8000-0000000a1431', 3, 'dispatch', 'unknown', 4, now() - interval '1 day')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG dispatch kedua putaran versi 4 ditolak walau created_at mendatang', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version, created_at)
       VALUES ('00000000-0000-7000-8000-0000000a1467', '00000000-0000-7000-8000-0000000a1431', 4, 'dispatch', 'unknown', 4, now() + interval '1 day')$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');
-- Pelaku payment_gateway (STD-R, TD-1613): tanpa akun.
SELECT pg_temp.uji_tolak('A14 NEG pelaku payment_gateway dengan akun ditolak', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1458', '00000000-0000-7000-8000-0000000a1431', 5, 'processing', 'succeeded', 'payment_gateway', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14e6')$q$,
  '23514', 'ck_refund_status_event_actor_account');
SELECT pg_temp.uji_boleh('A14 penyedia mengonfirmasi: Diproses -> Berhasil oleh pelaku payment_gateway (riwayat v5, proyeksi v5)', 'rs_api',
  $q$INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1458', '00000000-0000-7000-8000-0000000a1431', 5, 'processing', 'succeeded', 'provider_confirmed', 'payment_gateway', '00000000-0000-7000-8000-0000000a14e6');
     UPDATE app.refund_state SET status = 'succeeded', version = 5, updated_at = now() WHERE refund_id = '00000000-0000-7000-8000-0000000a1431'$q$);
SELECT pg_temp.uji_boleh('A14 hasil putaran versi 4 dicatat sesudah status berubah (result memakai versi putarannya)', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, gateway_refund_ref, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1467', '00000000-0000-7000-8000-0000000a1431', 4, 'result', 'succeeded', 'SIMRF-uji', 4)$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG dispatch sesudah Berhasil ditolak', 'rs_api',
  $q$INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version)
       VALUES ('00000000-0000-7000-8000-0000000a1468', '00000000-0000-7000-8000-0000000a1431', 5, 'dispatch', 'unknown', 5)$q$,
  '23514', '^ck_refund_execution_attempt_dispatch:');

-- Kewajiban rekanan Selesai wajib rujukan bukti (US-808 AC5).
SELECT pg_temp.uji_tolak('A14 NEG kewajiban Selesai tanpa rujukan bukti ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1471', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14dd')$q$,
  '23514', 'ck_partner_obligation_status_event_evidence');
SELECT pg_temp.uji_tolak('A14 NEG rujukan bukti berspasi (teks bebas) ditolak (TD-1613)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1471', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', 'transfer ke rekanan', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14dd')$q$,
  '23514', 'ck_partner_obligation_status_event_evidence_reference');
SELECT pg_temp.uji_tolak('A14 NEG rujukan bukti 129 karakter ditolak (TD-1613)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1471', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', repeat('B', 129), 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14dd')$q$,
  '23514', 'ck_partner_obligation_status_event_evidence_reference');
SELECT pg_temp.uji_tolak('A14 NEG rujukan bukti beraksara non-ASCII ditolak (TD-1613)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1471', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', 'BUKTI-' || chr(233), 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14dd')$q$,
  '23514', 'ck_partner_obligation_status_event_evidence_reference');
SELECT pg_temp.uji_boleh('A14 kewajiban Selesai dengan rujukan bukti oleh Keuangan (riwayat v2, proyeksi v2)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1472', '00000000-0000-7000-8000-0000000a1441', 2, 'open', 'settled', 'BUKTI-TRF-1', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a14de');
     UPDATE app.partner_obligation_state SET status = 'settled', version = 2, updated_at = now() WHERE partner_obligation_id = '00000000-0000-7000-8000-0000000a1441'$q$);
SELECT pg_temp.uji_tolak('A14 NEG kewajiban Selesai tidak kembali Terbuka', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1473', '00000000-0000-7000-8000-0000000a1441', 3, 'settled', 'open', 'system', '00000000-0000-7000-8000-0000000a14df')$q$,
  '23514', 'ck_partner_obligation_status_event_(version_chain|from_status_value)');

-- Entri pembalik kewajiban rekanan (TD-1612, ADR-004): menyalin kewajiban asal, satu per kewajiban, bukan pembalik atas
-- pembalik. Alur koreksi (TD-1800, migrasi 20261228410000): hanya kewajiban Terbuka yang dapat dibalik, pembalik tanpa
-- riwayat status, kewajiban yang sudah dibalik tidak berubah status, dan penerbitan ulang sesudah dibalik ditolak.
SELECT pg_temp.uji_tolak('A14 NEG pembalik dengan nominal berbeda dari kewajiban asal ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1443', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 99999, '00000000-0000-7000-8000-0000000a1441')$q$,
  '23514', '^ck_partner_obligation_reversal_matches:');
SELECT pg_temp.uji_tolak('A14 NEG pembalik untuk rekanan lain ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1443', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a140b', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1441')$q$,
  '23514', '^ck_partner_obligation_reversal_matches:');
SELECT pg_temp.uji_tolak('A14 NEG pembalik atas dirinya sendiri ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1443', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1443')$q$,
  '23514', 'ck_partner_obligation_(reversal_matches|not_self_reversal)');
SELECT pg_temp.uji_tolak('A14 NEG pembalik atas kewajiban Selesai tanpa pengajuan disetujui ditolak (TD-2740)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1443', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1441')$q$,
  '23514', '^ck_partner_obligation_reversal_approved:');

-- Kewajiban Terbuka kedua: pesanan B dibatalkan pasien, refund RF-01 dan kewajiban rekanan 100.000 Terbuka.
SELECT pg_temp.uji_boleh('A14 pesanan B dibatalkan pasien dengan refund RF-01 dan kewajiban rekanan Terbuka', 'rs_api',
  $q$INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a14e7', '00000000-0000-7000-8000-0000000a1421', 'clinic_registration', 3, 'confirmed', 'cancelled_by_patient', 'patient', '00000000-0000-7000-8000-0000000a1401', '00000000-0000-7000-8000-0000000a14e8');
     UPDATE app.order_state SET status = 'cancelled_by_patient', version = 3 WHERE patient_order_id = '00000000-0000-7000-8000-0000000a1421';
     INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1424', '00000000-0000-7000-8000-0000000a1423', 'rf_01', 'patient_cancellation', 110000);
     INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1445', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000);
     INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1474', '00000000-0000-7000-8000-0000000a1445', 1, NULL, 'open', 'system', '00000000-0000-7000-8000-0000000a1475');
     INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a1445', 'open', 1)$q$);
SELECT pg_temp.uji_boleh('A14 pembalik kewajiban Terbuka 100.000 diterima', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1443', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1445')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG pembalik kedua atas kewajiban yang sama ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1444', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1445')$q$,
  '23505', 'uqp_partner_obligation_reverses_partner_obligation_id');
SELECT pg_temp.uji_tolak('A14 NEG pembalik atas pembalik ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1444', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1443')$q$,
  '23514', '^ck_partner_obligation_reversal_matches:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban yang sudah dibalik tidak dapat ditandai Selesai (TD-1800)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1476', '00000000-0000-7000-8000-0000000a1445', 2, 'open', 'settled', 'BUKTI-TRF-2', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1459')$q$,
  '23514', '^ck_partner_obligation_status_event_reversed:');
SELECT pg_temp.uji_tolak('A14 NEG baris pembalik tidak punya riwayat status (TD-1800)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1476', '00000000-0000-7000-8000-0000000a1443', 1, NULL, 'open', 'system', '00000000-0000-7000-8000-0000000a1459')$q$,
  '23514', '^ck_partner_obligation_status_event_reversal_row:');
SELECT pg_temp.uji_tolak('A14 NEG baris pembalik tidak punya proyeksi status (FK ke riwayat, TD-1800)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a1443', 'open', 1)$q$,
  '23503', 'fk_partner_obligation_state_obligation_version_status');
SELECT pg_temp.uji_tolak('A14 NEG penerbitan ulang kewajiban sesudah dibalik ditolak dengan galat jelas (TD-1800)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1446', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000)$q$,
  '23514', '^ck_partner_obligation_reissue_after_reversal:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban kedua atas refund yang belum dibalik tetap ditolak UQ parsial', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1446', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000)$q$,
  '23505', 'uqp_partner_obligation_refund_id_partner_id');

-- Pengajuan, keputusan, dan pembalik kewajiban Selesai (TD-2740, keputusan owner P1): kewajiban 1441 Selesai versi 2.
-- Akun 1409 Keuangan sekaligus Super Admin, 15a1 Super Admin, 15a2 tanpa sub-peran.
SELECT pg_temp.uji_boleh('A14 sub-peran admin dan kunci data pengajuan (pemilik skema)', 'rs_migration',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
       ('00000000-0000-7000-8000-0000000a15a1', 'rs_admin', 'admin', 'uji-a14-super', 'uji-a14-super@example.com', 'active', now(), 'Super Uji A14'),
       ('00000000-0000-7000-8000-0000000a15a2', 'rs_admin', 'admin', 'uji-a14-lain', 'uji-a14-lain@example.com', 'active', now(), 'Lain Uji A14');
     INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES
       ('00000000-0000-7000-8000-0000000a15b1', '00000000-0000-7000-8000-0000000a1409', 'finance'),
       ('00000000-0000-7000-8000-0000000a15b2', '00000000-0000-7000-8000-0000000a1409', 'super_admin'),
       ('00000000-0000-7000-8000-0000000a15b3', '00000000-0000-7000-8000-0000000a15a1', 'super_admin');
     INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
       ('00000000-0000-7000-8000-0000000a15c1', 'status_note', '00000000-0000-7000-8000-0000000a15d1', '\x0102', 'uji-kek:v1'),
       ('00000000-0000-7000-8000-0000000a15c2', 'status_note', '00000000-0000-7000-8000-0000000a15d2', '\x0102', 'uji-kek:v1')$q$);
SELECT pg_temp.uji_tolak('A14 NEG pengajuan oleh akun tanpa sub-peran Keuangan ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a15d1', '00000000-0000-7000-8000-0000000a15a1', '00000000-0000-7000-8000-0000000a1441', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a15c1')$q$,
  '23514', '^ck_po_rev_req_requester_finance:');
SELECT pg_temp.uji_tolak('A14 NEG pengajuan atas kewajiban yang tidak Selesai (Terbuka lalu dibalik) ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a15d1', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1445', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a15c1')$q$,
  '23514', '^ck_po_rev_req_current_settled:');
SELECT pg_temp.uji_tolak('A14 NEG pengajuan dengan versi bukan versi terkini ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a15d1', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1441', 'settled', 3, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a15c1')$q$,
  '23514', '^ck_po_rev_req_current_settled:');
SELECT pg_temp.uji_boleh('A14 pengajuan pembalikan kewajiban Selesai oleh Keuangan diterima', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a15d1', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1441', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a15c1')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG pengajuan kedua selagi yang pertama menunggu ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a15d2', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1441', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a15c2')$q$,
  '23514', '^ck_po_rev_req_one_pending:');
SELECT pg_temp.uji_tolak('A14 NEG pembalik Selesai yang merujuk pengajuan belum diputuskan ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id, partner_obligation_reversal_request_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e1', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1441', '00000000-0000-7000-8000-0000000a15d1')$q$,
  '23514', '^ck_partner_obligation_reversal_approved:');
SELECT pg_temp.uji_tolak('A14 NEG pengganti atas kewajiban yang belum dibalik ditolak (owner P2)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e2', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1441')$q$,
  '23514', '^ck_partner_obligation_reissue_reversed:');
SELECT pg_temp.uji_tolak('A14 NEG keputusan oleh akun tanpa sub-peran Super Admin ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a15f1', '00000000-0000-7000-8000-0000000a15d1', 'approved', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a2')$q$,
  '23514', '^ck_po_rev_dec_decider_super_admin:');
SELECT pg_temp.uji_tolak('A14 NEG keputusan oleh pengaju (Keuangan sekaligus Super Admin) ditolak empat mata', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a15f1', '00000000-0000-7000-8000-0000000a15d1', 'approved', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1409')$q$,
  '23514', 'ck_po_rev_dec_four_eyes');
SELECT pg_temp.uji_tolak('A14 NEG keputusan dengan pengaju palsu ditolak FK komposit', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a15f1', '00000000-0000-7000-8000-0000000a15d1', 'approved', '00000000-0000-7000-8000-0000000a15a2', '00000000-0000-7000-8000-0000000a15a1')$q$,
  '23503', 'fk_po_rev_dec_request_requested_by');
SELECT pg_temp.uji_boleh('A14 Super Admin lain menyetujui lalu pembalik yang merujuk pengajuan diterima', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a15f1', '00000000-0000-7000-8000-0000000a15d1', 'approved', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a1');
     INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id, partner_obligation_reversal_request_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e1', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1441', '00000000-0000-7000-8000-0000000a15d1')$q$);
SELECT pg_temp.uji_tolak('A14 NEG keputusan kedua atas pengajuan yang sama ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a15f2', '00000000-0000-7000-8000-0000000a15d1', 'rejected', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a1')$q$,
  '23505', 'uq_po_rev_dec_request_id');
SELECT pg_temp.uji_tolak('A14 NEG pengajuan atas kewajiban yang sudah dibalik ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a15d2', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1441', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a15c2')$q$,
  '23514', '^ck_po_rev_req_current_settled:');
SELECT pg_temp.uji_tolak('A14 NEG ubah keputusan oleh aplikasi tanpa hak UPDATE', 'rs_api',
  $q$UPDATE app.partner_obligation_reversal_decision SET decision = 'rejected' WHERE id = '00000000-0000-7000-8000-0000000a15f1'$q$, '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A14 NEG hapus pengajuan ditolak trigger penolak (pemilik skema)', 'rs_migration',
  $q$DELETE FROM app.partner_obligation_reversal_request WHERE id = '00000000-0000-7000-8000-0000000a15d1'$q$, '42501', '^immutable_violation:');

-- Kewajiban pengganti (owner P2): kewajiban 1445 (Terbuka, sudah dibalik di atas) diganti satu kali.
SELECT pg_temp.uji_tolak('A14 NEG pengganti yang sekaligus pembalik ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e3', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100000, '00000000-0000-7000-8000-0000000a1445', '00000000-0000-7000-8000-0000000a1445')$q$,
  '23514', 'ck_partner_obligation_reissue_not_reversal');
SELECT pg_temp.uji_tolak('A14 NEG pengganti untuk rekanan lain ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e3', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a140b', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1445')$q$,
  '23514', '^ck_partner_obligation_reissue_reversed:');
SELECT pg_temp.uji_tolak('A14 NEG pengganti melebihi harga rekanan terkunci ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e3', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 100001, '00000000-0000-7000-8000-0000000a1445')$q$,
  '23514', '^ck_partner_obligation_(partner_price|matches_refund):');
SELECT pg_temp.uji_boleh('A14 pengganti 90.000 atas kewajiban yang dibalik diterima, lahir Terbuka', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e3', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1445');
     INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e5', '00000000-0000-7000-8000-0000000a15e3', 1, NULL, 'open', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15e6');
     INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a15e3', 'open', 1)$q$);
SELECT pg_temp.uji_tolak('A14 NEG pengganti kedua atas kewajiban yang sama ditolak UQ parsial', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e4', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 80000, '00000000-0000-7000-8000-0000000a1445')$q$,
  '23505', 'uqp_partner_obligation_reissues_partner_obligation_id');
SELECT pg_temp.uji_tolak('A14 NEG pengganti atas pengganti yang belum dibalik ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a15e4', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 80000, '00000000-0000-7000-8000-0000000a15e3')$q$,
  '23514', '^ck_partner_obligation_reissue_reversed:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban tanpa rujukan pengganti sesudah ada pengganti tetap ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a15e4', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 80000)$q$,
  '23514', '^ck_partner_obligation_reissue_after_reversal:');

-- Review DBA N3, N4, N6: penerbitan ulang tepat satu kali per refund dan rekanan (keputusan owner 2026-12-28), rujukan
-- pengajuan hanya pada baris pembalik milik kewajiban yang sama, pengajuan/keputusan oleh sub-peran yang dihapus lunak,
-- satu pengajuan disetujui per kewajiban, dan persetujuan hanya atas kewajiban Selesai yang belum dibalik.
-- R2 (1701) = pengganti kewajiban Selesai 1441 yang sudah dibalik; akun 17a1 punya sub-peran Keuangan dan Super Admin
-- yang sudah dihapus lunak.
SELECT pg_temp.uji_tolak('A14 NEG rujukan pengajuan pada baris bukan pembalik (pengganti) ditolak (N6)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id, partner_obligation_reversal_request_id)
       VALUES ('00000000-0000-7000-8000-0000000a1701', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1441', '00000000-0000-7000-8000-0000000a15d1')$q$,
  '23514', 'ck_partner_obligation_reversal_request_on_reversal');
SELECT pg_temp.uji_boleh('A14 penerbitan ulang pertama atas kewajiban Selesai yang dibalik diterima lalu dilunasi (N4 positif)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1701', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1441');
     INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1711', '00000000-0000-7000-8000-0000000a1701', 1, NULL, 'open', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1712');
     INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ('00000000-0000-7000-8000-0000000a1701', 'open', 1);
     INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1713', '00000000-0000-7000-8000-0000000a1701', 2, 'open', 'settled', 'BUKTI-TRF-R2', 'rs_admin', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1714');
     UPDATE app.partner_obligation_state SET status = 'settled', version = 2, updated_at = now() WHERE partner_obligation_id = '00000000-0000-7000-8000-0000000a1701'$q$);
SELECT pg_temp.uji_boleh('A14 akun dengan sub-peran Keuangan dan Super Admin terhapus lunak, kunci data pengajuan (pemilik skema)', 'rs_migration',
  $q$INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) VALUES
       ('00000000-0000-7000-8000-0000000a17a1', 'rs_admin', 'admin', 'uji-a14-bekas', 'uji-a14-bekas@example.com', 'active', now(), 'Bekas Uji A14');
     INSERT INTO app.rs_admin_role (id, account_id, sub_role, deleted_at, deleted_by, delete_reason) VALUES
       ('00000000-0000-7000-8000-0000000a17b1', '00000000-0000-7000-8000-0000000a17a1', 'finance', now(), '00000000-0000-7000-8000-0000000a15a1', 'uji dicabut'),
       ('00000000-0000-7000-8000-0000000a17b2', '00000000-0000-7000-8000-0000000a17a1', 'super_admin', now(), '00000000-0000-7000-8000-0000000a15a1', 'uji dicabut');
     INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES
       ('00000000-0000-7000-8000-0000000a17c1', 'status_note', '00000000-0000-7000-8000-0000000a17d1', '\x0102', 'uji-kek:v1'),
       ('00000000-0000-7000-8000-0000000a17c2', 'status_note', '00000000-0000-7000-8000-0000000a17d2', '\x0102', 'uji-kek:v1'),
       ('00000000-0000-7000-8000-0000000a17c3', 'status_note', '00000000-0000-7000-8000-0000000a17d3', '\x0102', 'uji-kek:v1'),
       ('00000000-0000-7000-8000-0000000a17c4', 'status_note', '00000000-0000-7000-8000-0000000a17d4', '\x0102', 'uji-kek:v1')$q$);
SELECT pg_temp.uji_tolak('A14 NEG pengajuan oleh akun yang sub-peran Keuangannya dihapus lunak ditolak (N6)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a17d1', '00000000-0000-7000-8000-0000000a17a1', '00000000-0000-7000-8000-0000000a1701', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a17c1')$q$,
  '23514', '^ck_po_rev_req_requester_finance:');
SELECT pg_temp.uji_boleh('A14 pengajuan pembalikan atas pengganti yang Selesai diterima (N6 positif)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a17d1', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1701', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a17c1')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG keputusan oleh akun yang sub-peran Super Admin-nya dihapus lunak ditolak (N6)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a17f1', '00000000-0000-7000-8000-0000000a17d1', 'approved', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a17a1')$q$,
  '23514', '^ck_po_rev_dec_decider_super_admin:');
SELECT pg_temp.uji_boleh('A14 Super Admin lain menolak pengajuan atas pengganti', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a17f1', '00000000-0000-7000-8000-0000000a17d1', 'rejected', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a1')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG pembalik kewajiban Selesai yang merujuk pengajuan yang ditolak ditolak (N6)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id, partner_obligation_reversal_request_id)
       VALUES ('00000000-0000-7000-8000-0000000a17e1', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1701', '00000000-0000-7000-8000-0000000a17d1')$q$,
  '23514', '^ck_partner_obligation_reversal_approved:');
SELECT pg_temp.uji_boleh('A14 pengajuan kedua atas pengganti disetujui tanpa baris pembalik (keputusan saja)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a17d2', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1701', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a17c2');
     INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a17f2', '00000000-0000-7000-8000-0000000a17d2', 'approved', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a1')$q$);
SELECT pg_temp.uji_tolak('A14 NEG pengajuan baru selagi ada pengajuan disetujui ditolak (N3)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a17d3', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1701', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a17c3')$q$,
  '23514', '^ck_po_rev_req_none_approved:');
SELECT pg_temp.uji_tolak('A14 NEG pembalik yang merujuk pengajuan milik kewajiban lain ditolak FK komposit (N6)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id, partner_obligation_reversal_request_id)
       VALUES ('00000000-0000-7000-8000-0000000a17e1', '00000000-0000-7000-8000-0000000a1433', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a15e3', '00000000-0000-7000-8000-0000000a17d2')$q$,
  '23503', 'fk_partner_obligation_reversal_request');
SELECT pg_temp.uji_boleh('A14 pembalik pengganti Selesai yang merujuk pengajuan disetujui diterima', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reverses_partner_obligation_id, partner_obligation_reversal_request_id)
       VALUES ('00000000-0000-7000-8000-0000000a17e1', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 90000, '00000000-0000-7000-8000-0000000a1701', '00000000-0000-7000-8000-0000000a17d2')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG pengganti atas pengganti yang sudah dibalik ditolak: penerbitan ulang hanya sekali (N4)', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, reissues_partner_obligation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1702', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 80000, '00000000-0000-7000-8000-0000000a1701')$q$,
  '23514', '^ck_partner_obligation_reissue_once:');
SELECT pg_temp.uji_tolak('A14 NEG kewajiban tanpa rujukan pengganti sesudah pengganti dibalik tetap ditolak', 'rs_api',
  $q$INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr)
       VALUES ('00000000-0000-7000-8000-0000000a1702', '00000000-0000-7000-8000-0000000a1431', '00000000-0000-7000-8000-0000000a1403', 'patient_cancellation', 80000)$q$,
  '23514', '^ck_partner_obligation_reissue_after_reversal:');
-- Persetujuan atas kewajiban yang sudah dibalik (N3): pengajuan basi dipasang melewati penjaganya (superuser,
-- session_replication_role = replica), lalu keputusan "approved" wajib ditolak penjaga keputusan.
SET LOCAL session_replication_role = replica;
INSERT INTO app.partner_obligation_reversal_request (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id)
  VALUES ('00000000-0000-7000-8000-0000000a17d4', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a1701', 'settled', 2, decode('01' || repeat('00', 28), 'hex'), '00000000-0000-7000-8000-0000000a17c4');
SET LOCAL session_replication_role = origin;
SELECT pg_temp.uji_tolak('A14 NEG persetujuan pengajuan atas kewajiban yang sudah dibalik ditolak (N3)', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a17f4', '00000000-0000-7000-8000-0000000a17d4', 'approved', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a1')$q$,
  '23514', '^ck_po_rev_dec_obligation_settled:');
SELECT pg_temp.uji_boleh('A14 penolakan pengajuan basi atas kewajiban yang sudah dibalik tetap diterima', 'rs_api',
  $q$INSERT INTO app.partner_obligation_reversal_decision (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by)
       VALUES ('00000000-0000-7000-8000-0000000a17f4', '00000000-0000-7000-8000-0000000a17d4', 'rejected', '00000000-0000-7000-8000-0000000a1409', '00000000-0000-7000-8000-0000000a15a1')$q$, 1);

-- Rujukan jurnal (TD-131, migrasi 20261227300000): jurnal hanya dapat merujuk refund, tangkapan, dan kewajiban milik
-- pesanan/refund yang sama (FK komposit, USULAN review DBA). Hanya kepala jurnal; keseimbangan (constraint trigger yang
-- ditunda) tidak diperiksa karena transaksi ini di-ROLLBACK, dan sudah diuji di tabel-app-a13.sql.
SELECT pg_temp.uji_boleh('A14 jurnal merujuk refund RF-01 dan pesanannya sendiri', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, patient_order_id, refund_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1491', 'refund_created', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1431', now(), 'Uji', 110000, 110000, 'uji:a14:j1')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG jurnal refund dengan pesanan lain ditolak (FK komposit)', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, patient_order_id, refund_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1492', 'refund_succeeded', '00000000-0000-7000-8000-0000000a1421', '00000000-0000-7000-8000-0000000a1431', now(), 'Uji', 110000, 110000, 'uji:a14:j2')$q$,
  '23503', 'fk_journal_entry_refund_order');
SELECT pg_temp.uji_boleh('A14 jurnal merujuk tangkapan dan pesanannya sendiri', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, patient_order_id, payment_capture_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1493', 'payment_received', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1415', now(), 'Uji', 114000, 114000, 'uji:a14:j3')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG jurnal tangkapan pesanan B dengan pesanan A ditolak (FK komposit)', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, patient_order_id, payment_capture_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1494', 'payment_received', '00000000-0000-7000-8000-0000000a1411', '00000000-0000-7000-8000-0000000a1425', now(), 'Uji', 114000, 114000, 'uji:a14:j4')$q$,
  '23503', 'fk_journal_entry_capture_order');
SELECT pg_temp.uji_boleh('A14 jurnal merujuk kewajiban rekanan dan refund asalnya', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, partner_obligation_id, refund_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1495', 'partner_obligation_recorded', '00000000-0000-7000-8000-0000000a1441', '00000000-0000-7000-8000-0000000a1431', now(), 'Uji', 100000, 100000, 'uji:a14:j5')$q$, 1);
SELECT pg_temp.uji_tolak('A14 NEG jurnal kewajiban dengan refund lain ditolak', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, partner_obligation_id, refund_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1496', 'partner_obligation_recorded', '00000000-0000-7000-8000-0000000a1441', '00000000-0000-7000-8000-0000000a14ff', now(), 'Uji', 100000, 100000, 'uji:a14:j6')$q$,
  '23503', 'fk_journal_entry_(obligation_refund|refund_id)');
SELECT pg_temp.uji_tolak('A14 NEG jurnal merujuk refund yang tidak ada ditolak', 'rs_api',
  $q$INSERT INTO app.journal_entry (id, entry_type, refund_id, occurred_at, description, total_debit_idr, total_credit_idr, idempotency_key)
       VALUES ('00000000-0000-7000-8000-0000000a1497', 'refund_created', '00000000-0000-7000-8000-0000000a14ff', now(), 'Uji', 1, 1, 'uji:a14:j7')$q$,
  '23503', 'fk_journal_entry_refund_id');
SELECT pg_temp.uji_tolak('A14 NEG rs_api tidak dapat mengisi rujukan jurnal yang sudah ada (UPDATE, ADR-004)', 'rs_api',
  $q$UPDATE app.journal_entry SET refund_id = '00000000-0000-7000-8000-0000000a1431' WHERE id = '00000000-0000-7000-8000-0000000a1493'$q$,
  '42501', 'permission denied');
SELECT pg_temp.uji_tolak('A14 NEG pemilik skema tidak dapat mengisi rujukan jurnal yang sudah ada (trigger penolak, §11.4)', 'rs_migration',
  $q$UPDATE app.journal_entry SET refund_id = '00000000-0000-7000-8000-0000000a1431' WHERE id = '00000000-0000-7000-8000-0000000a1493'$q$,
  '42501', 'immutable_violation: UPDATE on app.journal_entry rejected');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.refund) OR EXISTS (SELECT 1 FROM app.refund_status_event)
     OR EXISTS (SELECT 1 FROM app.refund_state) OR EXISTS (SELECT 1 FROM app.refund_execution_attempt)
     OR EXISTS (SELECT 1 FROM app.partner_obligation) OR EXISTS (SELECT 1 FROM app.partner_obligation_status_event)
     OR EXISTS (SELECT 1 FROM app.partner_obligation_state)
     OR EXISTS (SELECT 1 FROM app.partner_obligation_reversal_request)
     OR EXISTS (SELECT 1 FROM app.partner_obligation_reversal_decision) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a14-refund: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a14-refund: tidak ada data uji tersisa (ROLLBACK)';
END $$;
