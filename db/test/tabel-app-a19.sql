-- db/test/tabel-app-a19.sql: test tabel A19 platform (F1-T17) di database ruang_sehat: audit_outbox,
-- job, upload_slot, stored_file, data_key, data_key_retention_anchor (CR-014). Didahului
-- db/test/lib.sql; dijalankan superuser setelah migrasi. Aturan kelas generik (T-06/T-07/T-08) di
-- db/test/kelas-app.sql bagian A; DDL umum §4.1 di db/test/tabel-app-a1.sql. Berkas ini memeriksa
-- struktur khusus (komentar kelas, index, parameter penyimpanan, fungsi dan trigger app.*) dan
-- perilaku dengan role sungguhan (positif dan negatif). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.6 A, §0.7, A19.1, A19.4-A19.7, A19.10; docs/05-physical-schema.md
-- §4.8, §4.10, §4.12, §9.1, §9.3, §12 (T-06, T-08, T-09); ADR-009, ADR-013 §5, KEPUTUSAN-66, -155.
-- F1-T68 (US-1504, TC-US-1504-5): matriks ubah/hapus audit_outbox x semua role non-superuser dari katalog.

-- 1. Struktur.
SELECT pg_temp.uji_nol('A19 komentar kelas: audit_outbox OH, job O, upload_slot O, stored_file M, data_key MK, data_key_retention_anchor T',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(to_regclass('app.' || t), 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('audit_outbox', 'class:OH module:platform'), ('job', 'class:O module:platform'),
                       ('upload_slot', 'class:O module:platform'), ('stored_file', 'class:M module:platform'),
                       ('data_key', 'class:MK module:platform'),
                       ('data_key_retention_anchor', 'class:T module:platform alias:dk_ret_anchor')) v(t, k)
         WHERE obj_description(to_regclass('app.' || t), 'pg_class') IS DISTINCT FROM k));
SELECT pg_temp.uji_nol('A19 tanpa kolom anonymize (DD A19 tidak menandai "Anonimkan")',
  ARRAY(SELECT format('%s.%s', attrelid::regclass, attname) FROM pg_attribute
         WHERE attrelid IN ('app.audit_outbox'::regclass, 'app.job'::regclass, 'app.upload_slot'::regclass,
                            'app.stored_file'::regclass, 'app.data_key'::regclass, 'app.data_key_retention_anchor'::regclass)
           AND attnum > 0 AND col_description(attrelid, attnum) IS NOT NULL));
SELECT pg_temp.uji_nol('A19.1 audit_outbox: index persis pk, ix (created_at, id) §9.3',
  ARRAY(SELECT pg_temp.uji_indeks('app.audit_outbox', ARRAY[
    'CREATE UNIQUE INDEX pk_audit_outbox ON app.audit_outbox USING btree (id)',
    'CREATE INDEX ix_audit_outbox_created_at_id ON app.audit_outbox USING btree (created_at, id)'])));
SELECT pg_temp.uji_nol('A19.4 job: index persis pk, ix run_at queued, ix status/finished_at selesai, uqp dedupe_key aktif, ix locked_until running',
  ARRAY(SELECT pg_temp.uji_indeks('app.job', ARRAY[
    'CREATE UNIQUE INDEX pk_job ON app.job USING btree (id)',
    'CREATE INDEX ix_job_run_at_queued ON app.job USING btree (run_at) WHERE (status = ''queued''::text)',
    'CREATE INDEX ix_job_status_finished_at ON app.job USING btree (status, finished_at) WHERE (status = ANY (ARRAY[''succeeded''::text, ''failed''::text, ''cancelled''::text]))',
    'CREATE UNIQUE INDEX uqp_job_dedupe_key ON app.job USING btree (dedupe_key) WHERE (status = ANY (ARRAY[''queued''::text, ''running''::text]))',
    'CREATE INDEX ix_job_locked_until_running ON app.job USING btree (locked_until) WHERE (status = ''running''::text)'])));
SELECT pg_temp.uji_nol('A19.5 upload_slot: index persis pk, uq object_key, ix expires_at §9.3, uq sanitized_object_key (TD-17), ix kuota per akun (F1-T102)',
  ARRAY(SELECT pg_temp.uji_indeks('app.upload_slot', ARRAY[
    'CREATE UNIQUE INDEX pk_upload_slot ON app.upload_slot USING btree (id)',
    'CREATE UNIQUE INDEX uq_upload_slot_object_key ON app.upload_slot USING btree (object_key)',
    'CREATE INDEX ix_upload_slot_expires_at ON app.upload_slot USING btree (expires_at)',
    'CREATE UNIQUE INDEX uq_upload_slot_sanitized_object_key ON app.upload_slot USING btree (sanitized_object_key)',
    'CREATE INDEX ix_upload_slot_owner_account_id_bucket_created_at ON app.upload_slot USING btree (owner_account_id, bucket, created_at)'])));
SELECT pg_temp.uji_nol('A19.5 upload_slot TD-17: consumed_at timestamptz NULL dan sanitized_object_key text NULL, tanpa nilai bawaan',
  ARRAY(SELECT format('%s: %s null=%s default=%s', v.k, coalesce(format_type(a.atttypid, a.atttypmod), '<tidak ada>'),
                      NOT coalesce(a.attnotnull, true), a.atthasdef)
          FROM (VALUES ('consumed_at', 'timestamp with time zone'), ('sanitized_object_key', 'text')) v(k, t)
          LEFT JOIN pg_attribute a ON a.attrelid = 'app.upload_slot'::regclass AND a.attname = v.k AND NOT a.attisdropped
         WHERE a.attname IS NULL OR format_type(a.atttypid, a.atttypmod) <> v.t OR a.attnotnull OR a.atthasdef));
SELECT pg_temp.uji_nol('A19.6 stored_file: index persis pk, uq object_key, ix (container_type, container_id)',
  ARRAY(SELECT pg_temp.uji_indeks('app.stored_file', ARRAY[
    'CREATE UNIQUE INDEX pk_stored_file ON app.stored_file USING btree (id)',
    'CREATE UNIQUE INDEX uq_stored_file_object_key ON app.stored_file USING btree (object_key)',
    'CREATE INDEX ix_stored_file_container_type_container_id ON app.stored_file USING btree (container_type, container_id)'])));
SELECT pg_temp.uji_nol('A19.7 data_key: index persis pk, uq (container_type, container_id), uq (id, container_id), ix retensi belum dimusnahkan',
  ARRAY(SELECT pg_temp.uji_indeks('app.data_key', ARRAY[
    'CREATE UNIQUE INDEX pk_data_key ON app.data_key USING btree (id)',
    'CREATE UNIQUE INDEX uq_data_key_container_type_container_id ON app.data_key USING btree (container_type, container_id)',
    'CREATE UNIQUE INDEX uq_data_key_id_container_id ON app.data_key USING btree (id, container_id)',
    'CREATE INDEX ix_data_key_retention_category_retention_anchor_at ON app.data_key USING btree (retention_category, retention_anchor_at) WHERE (shredded_at IS NULL)'])));
SELECT pg_temp.uji_nol('A19.10 data_key_retention_anchor: index persis pk data_key_id, ix (kategori, acuan)',
  ARRAY(SELECT pg_temp.uji_indeks('app.data_key_retention_anchor', ARRAY[
    'CREATE UNIQUE INDEX pk_data_key_retention_anchor ON app.data_key_retention_anchor USING btree (data_key_id)',
    'CREATE INDEX ix_data_key_retention_anchor_category_anchor ON app.data_key_retention_anchor USING btree (retention_category, retention_anchor_at)'])));
SELECT pg_temp.uji_nol('A19 parameter autovacuum tabel O sering berubah (job, audit_outbox; KEPUTUSAN-109, SRC-430)',
  ARRAY(SELECT format('%s reloptions %s', c.relname, c.reloptions) FROM pg_class c
         WHERE c.oid IN ('app.job'::regclass, 'app.audit_outbox'::regclass)
           AND c.reloptions IS DISTINCT FROM ARRAY['autovacuum_vacuum_scale_factor=0.02', 'autovacuum_analyze_scale_factor=0.02']));
SELECT pg_temp.uji_nol('A19 FK data_key_retention_anchor -> data_key dan -> account (§4.12)',
  ARRAY(SELECT x FROM (VALUES ('fk_data_key_retention_anchor_data_key_id', 'FOREIGN KEY (data_key_id) REFERENCES app.data_key(id)'),
                              ('fk_data_key_retention_anchor_created_by', 'FOREIGN KEY (created_by) REFERENCES app.account(id)')) v(n, def),
          LATERAL (SELECT format('%s: %s', v.n, coalesce(pg_get_constraintdef(k.oid), '<tidak ada>')) AS x
                     FROM (SELECT 1) d LEFT JOIN pg_constraint k ON k.conname = v.n AND k.conrelid = 'app.data_key_retention_anchor'::regclass) z
         WHERE x IS DISTINCT FROM format('%s: %s', v.n, v.def)));
-- Fungsi trigger app.* dan trigger tambahan (di luar util.*, sehingga tidak tercakup T-08 generik).
SELECT pg_temp.uji_nol('A19.10 fungsi app.fn_data_key_retention_anchor_single_source: plpgsql, SECURITY INVOKER, search_path persis, milik rs_migration, EXECUTE hanya pemilik',
  ARRAY(SELECT 'fungsi tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_proc p
     WHERE p.oid = to_regprocedure('app.fn_data_key_retention_anchor_single_source()')
       AND p.prorettype = 'trigger'::regtype AND NOT p.prosecdef
       AND p.prolang = (SELECT oid FROM pg_language WHERE lanname = 'plpgsql')
       AND p.proconfig = ARRAY['search_path=pg_catalog, pg_temp']
       AND p.proowner = 'rs_migration'::regrole AND p.proacl IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM aclexplode(p.proacl) a WHERE a.grantee <> p.proowner))));
SELECT pg_temp.uji_nol('A19.10 trigger tg_data_key_retention_anchor_single_source: BEFORE INSERT FOR EACH ROW, aktif, tanpa argumen',
  ARRAY(SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (
    SELECT 1 FROM pg_trigger g
     WHERE g.tgrelid = 'app.data_key_retention_anchor'::regclass AND g.tgname = 'tg_data_key_retention_anchor_single_source'
       AND g.tgfoid = to_regprocedure('app.fn_data_key_retention_anchor_single_source()')
       AND g.tgtype = (1 | 2 | 4) AND g.tgenabled = 'O' AND g.tgnargs = 0)));
SELECT pg_temp.uji_nol('A19 trigger non-util di skema app hanya yang terdaftar dokumen (§4.11)',
  ARRAY(SELECT format('%s.%s -> %s', g.tgrelid::regclass, g.tgname, g.tgfoid::regproc)
          FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = 'app' AND NOT g.tgisinternal AND g.tgfoid::regproc::text NOT LIKE 'util.%'
           AND (c.relname, g.tgname) NOT IN (('data_key_retention_anchor', 'tg_data_key_retention_anchor_single_source'),
                                             ('consent_text_version', 'tg_consent_text_version_published_lock'),   -- F1-T19, §4.2 (3c)
                                             ('consent_item', 'tg_consent_item_published_lock'),                   -- F1-T19, §4.2 (3d)
                                             ('partner_service_offer', 'tg_partner_service_offer_immutable_ids'),  -- C8, KEPUTUSAN-571
                                             ('service_type', 'tg_service_type_immutable_code'),                   -- C8, KEPUTUSAN-571
                                             ('consent_record', 'tg_consent_record_server_time'),                -- F1-T19, jam server
                                             ('patient', 'tg_patient_profile_confirmed_once'),                -- F1-T50, konfirmasi satu arah (KEPUTUSAN-525)
                                             ('payment_gateway_notification', 'tg_payment_gateway_notification_server_time'), -- US-802, jam server (KEPUTUSAN-672, 699)
                                             ('journal_account', 'tg_journal_account_immutable_identity'),    -- US-803, KEPUTUSAN-701
                                             ('journal_entry', 'tg_journal_entry_balanced'),                  -- US-803, DD A13.3 lapis 2 (KEPUTUSAN-700)
                                             ('journal_line', 'tg_journal_line_balanced'),                    -- US-803, DD A13.3 lapis 2 (KEPUTUSAN-700)
                                             ('journal_entry', 'tg_journal_entry_server_time'),               -- US-803, jam server (KEPUTUSAN-708, 786)
                                             ('journal_line', 'tg_journal_line_server_time'),                 -- US-803, jam server (KEPUTUSAN-708, 786)
                                             ('corporate_access_recovery_approval', 'tg_car_approval_server_time'),  -- A32-T13, jam server (KEPUTUSAN-931)
                                             ('corporate_access_recovery_request_state', 'tg_car_state_execute_waiting'),  -- A32-T13b, lantai masa tunggu (KEPUTUSAN-942)
                                             ('corporate_access_recovery_peer_response', 'tg_car_peer_response_witness_tenure'),  -- A32-T13b, masa keanggotaan saksi (KEPUTUSAN-951)
                                             ('corporate_access_recovery_request', 'tg_car_request_created_at_not_future'),  -- A32-T13b, waktu permintaan (KEPUTUSAN-963)
                                             ('corporate_member', 'tg_corporate_member_identity_immutable'),  -- A32-T13b, kolom identitas keanggotaan (KEPUTUSAN-962)
                                             ('corporate_member', 'tg_corporate_member_server_time'),  -- A32-T13b, jam server recorded_at (KEPUTUSAN-966)
                                             ('corporate_access_recovery_request', 'tg_car_request_server_time'),  -- A32-T13b, jam server recorded_at (KEPUTUSAN-966)
                                             ('corporate_access_recovery_flag_state', 'tg_car_flag_state_server_time'),  -- A32-T13b, jam server penyalaan flag (KEPUTUSAN-968)
                                             ('corporate_access_recovery_execution', 'tg_car_execution_server_time'),  -- A32-T14, jam server tautan eksekusi (KEPUTUSAN-985, -1024)
                                             ('idp_wa_reset_admission', 'tg_idp_reset_admission_server_time'),  -- A32-T14 B5b, jam server tiket penerimaan batas harian (KEPUTUSAN-1191)
                                             ('email_change_request', 'tg_email_change_request_server_time'),  -- F1-T57, jam server acuan masa berlaku tautan dan jendela bukti LOGIN (DD A1.10)
                                             ('email_change_confirmation', 'tg_email_change_confirmation_server_time'),  -- F1-T57, jam server penukaran tautan (DD A1.12)
                                             ('idp_session_request', 'tg_idp_session_request_server_time'),  -- US-110, jam server acuan masa tampil daftar sesi dan bukti kepemilikan (DD A1.14)
                                             ('patient_factor_reset_request', 'tg_patient_factor_reset_request_server_time'),  -- US-207 AC5, jam server acuan masa berlaku tautan 60 menit (DD A1.16)
                                             ('patient_factor_reset_confirmation', 'tg_patient_factor_reset_confirmation_server_time'),  -- US-207 AC5, jam server penukaran tautan dan umur konteks worker (DD A1.18)
                                             ('idp_provisioning_intent_status_event', 'tg_idp_intent_event_terminal_final'),  -- A32-T14, status niat terminal final dan rantai versi (KEPUTUSAN-1024, -1031)
                                             ('idp_provisioning_intent_state', 'tg_idp_intent_state_forward_only'),  -- A32-T14, proyeksi niat maju saja (KEPUTUSAN-1032)
                                             ('corporate_order_status_event', 'tg_co_status_event_version_chain'),  -- CR-047 Paket 2, rantai versi riwayat pesanan (KEPUTUSAN-1163)
                                             ('corporate_order_state', 'tg_co_state_forward_only'),  -- CR-047 Paket 2, proyeksi pesanan maju saja (KEPUTUSAN-1163)
                                             ('order_status_event', 'tg_order_status_event_version_chain'),  -- US-402, rantai versi riwayat pesanan pasien (pola KEPUTUSAN-1031)
                                             ('order_state', 'tg_order_state_forward_only'),  -- US-402, proyeksi pesanan pasien maju saja (pola KEPUTUSAN-1032)
                                             ('b2b_invoice', 'tg_b2b_invoice_from_price_lock'),  -- CR-047 Paket 5a, nominal dari harga terkunci dan pengganti atas invoice Dibatalkan (KEPUTUSAN-1325)
                                             ('b2b_invoice_status_event', 'tg_b2b_inv_status_event_version_chain'),  -- CR-047 Paket 5a, rantai versi, Dibatalkan final (KEPUTUSAN-1325)
                                             ('b2b_invoice_state', 'tg_b2b_inv_state_forward_only'),  -- CR-047 Paket 5a, proyeksi invoice maju saja (KEPUTUSAN-1325)
                                             ('b2b_invoice_state', 'tg_b2b_inv_state_payment_guard'),  -- US-1910, Lunas hanya bila alokasi Berlaku = total, batal tanpa alokasi hidup (KEPUTUSAN-1547)
                                             ('bank_statement_entry_status_event', 'tg_bank_stmt_status_event_chain'),  -- US-1910, rantai versi dan empat mata mutasi (KEPUTUSAN-1540, -1545)
                                             ('b2b_payment_allocation_status_event', 'tg_b2b_pay_alloc_status_event_chain'),  -- US-1910, rantai versi dan empat mata alokasi (KEPUTUSAN-1540, -1545)
                                             ('bank_statement_entry_state', 'tg_bank_stmt_state_forward_only'),  -- US-1910, proyeksi mutasi maju saja
                                             ('b2b_payment_allocation_state', 'tg_b2b_pay_alloc_state_forward_only'),  -- US-1910, proyeksi alokasi maju saja
                                             ('b2b_payment_allocation_state', 'tg_b2b_pay_alloc_state_limits'),  -- US-1910, batas sisa mutasi/invoice (AC1a, Q2 = b KEPUTUSAN-1547)
                                             ('bank_statement_entry_state', 'tg_bank_stmt_state_no_live_allocations'),  -- US-1910, pembalik mutasi tanpa alokasi hidup
                                             ('corporate_participant', 'tg_corporate_participant_identity_immutable'),  -- CR-051 P1, identitas dan tenant peserta tetap, hapus lunak tidak dibalik (KEPUTUSAN-1426)
                                             ('corporate_participant_group', 'tg_corporate_participant_group_identity_immutable'),  -- CR-051 P3, identitas dan tenant grup tetap, hapus lunak tidak dibalik
                                             ('corporate_participant_group_member', 'tg_corporate_participant_group_member_identity_immutable'),  -- CR-051 P3, grup, peserta, dan tenant keanggotaan tetap, hapus lunak tidak dibalik
                                             ('participant_import_batch', 'tg_participant_import_batch_server_time'),  -- CR-051 P5, jam server konfirmasi impor (acuan retensi)
                                             ('b2b_payment_attempt', 'tg_b2b_pay_attempt_invoice_guard'),  -- CR-057 P3A, percobaan hanya atas invoice Terbit, nominal = total, sebelum jatuh tempo (physical schema §16 3A)
                                             ('b2b_payment_attempt_status_event', 'tg_b2b_pay_attempt_status_event_chain'),  -- CR-057 P3A, rantai versi riwayat percobaan
                                             ('b2b_payment_attempt_state', 'tg_b2b_pay_attempt_state_forward_only'),  -- CR-057 P3A, proyeksi percobaan maju saja
                                             ('b2b_fund_split_instruction_line', 'tg_b2b_split_line_account_guard'),  -- CR-057 P3A, split hanya ke rekening settlement Aktif (ADR-036 butir 2)
                                             ('b2b_payment_capture', 'tg_b2b_pay_capture_guard'),  -- CR-057 P3B, tangkapan hanya dari penerimaan capturable bernominal invoice
                                             ('corporate_order_schedule', 'tg_co_schedule_requires_paid'),  -- US-1911 AC2, jadwal hanya untuk pesanan Terjadwal berinvoice Lunas (AB-83)
                                             ('corporate_order_schedule_change', 'tg_co_schedule_change_guard'),  -- KEPUTUSAN-1791, perubahan jadwal hanya untuk pesanan Terjadwal berinvoice Lunas, revisi berurutan dari jadwal berlaku
                                             ('b2b_invoice_tax_invoice_ref', 'tg_b2b_tax_inv_ref_guard'),  -- US-1926 AC4-AC5, nomor faktur hanya atas invoice Lunas, satu nomor berlaku, pembalik hanya atas baris asal
                                             ('b2b_manual_settlement_note', 'tg_b2b_manual_note_reversal_guard'),  -- US-1925 AC4, pembalik hanya atas catatan asal disetujui, satu pembalik hidup
                                             ('corporate_order_manual_closure', 'tg_co_manual_closure_guard'),  -- US-1925 AC5, AC8, pengajuan dari status terkini, satu menunggu per pesanan
                                             ('corporate_order_status_event', 'tg_co_status_event_closed_manually'),  -- US-1925 AC8, Ditutup manual hanya lewat keputusan cocok, terminal (KEPUTUSAN-1639)
                                             ('corporate_order_attendance', 'tg_co_attendance_guard'),  -- US-1912/US-1917 AC4, kehadiran hanya untuk pesanan Terjadwal/Selesai sejak hari layanan, catatan rekanan hanya oleh rekanan pelaksana (KEPUTUSAN-1788)
                                             ('lab_result', 'tg_lab_result_corporate_guard'),  -- US-1915 AC1, hasil lab peserta pesanan korporat hanya dari rekanan pelaksana pesanan (ADR-014 butir 3)
                                             ('corporate_result_summary', 'tg_co_result_summary_guard'),  -- US-1914, ringkasan hanya untuk pesanan Terjadwal/Selesai sejak hari layanan (KEPUTUSAN-1789)
                                             ('corporate_invitation_status_event', 'tg_corp_inv_status_event_version_chain'),  -- US-1908, rantai versi riwayat undangan peserta
                                             ('corporate_invitation_state', 'tg_corp_inv_state_forward_only'),  -- US-1908, proyeksi undangan maju saja
                                             ('corporate_share_consent_record', 'tg_corporate_share_consent_record_server_time'),  -- US-1913, jam server bukti persetujuan berbagi (urutan keputusan)
                                             ('partner_bank_account', 'tg_partner_bank_account_guard'),  -- CR-057 P1A, kolom rekening tetap dan transisi status hanya lewat keputusan Verifikator (ADR-036 butir 12)
                                             ('corporate_order_tax_lock', 'tg_co_tax_lock_matches_price_lock'),  -- CR-057 P1B, kunci pajak = pengaturan berlaku saat harga dikunci (US-1926 AC2)
                                             ('corporate_order_price_lock', 'tg_co_price_lock_requires_tax_lock'),  -- CR-057 P1B, harga terkunci wajib punya kunci pajak (tertunda)
                                             ('b2b_invoice_issuer', 'tg_b2b_inv_issuer_guard'),  -- CR-057 P4A, penerbit hanya untuk invoice tanpa rekening, klinik harga terkunci, NPWP profil terkunci (US-1909 AC1)
                                             ('b2b_invoice', 'tg_b2b_invoice_requires_issuer'),  -- CR-057 P4A, invoice tanpa rekening wajib punya penerbit (tertunda, US-1909 AC7)
                                             ('order_price_lock', 'tg_order_price_lock_fee_guard'),  -- US-802 slice 2, tarif terkunci = tarif pasien metode yang sama (AB-12)
                                             ('payment_attempt', 'tg_payment_attempt_order_guard'),  -- US-802 slice 2, percobaan hanya atas pesanan Menunggu pembayaran, instruksi dalam PB-07
                                             ('payment_attempt_status_event', 'tg_payment_attempt_status_event_chain'),  -- US-802 slice 2, rantai versi riwayat percobaan pasien
                                             ('payment_attempt_state', 'tg_payment_attempt_state_forward_only'),  -- US-802 slice 2, proyeksi percobaan pasien maju saja
                                             ('payment_capture', 'tg_payment_capture_guard'),  -- US-802 slice 2, capture hanya dari penerimaan captured bernominal percobaan
                                             ('order_state', 'tg_order_state_paid_guard'),  -- US-802 slice 2, Terkonfirmasi dari Menunggu pembayaran hanya dengan capture (AC2)
                                             ('consultation_slot', 'tg_consultation_slot_booking_guard'),  -- US-304 (ADR-038 butir 3.7), slot dipesan hanya oleh pesanan Terkonfirmasi berjam sama, beku selama dipesan/ditahan
                                             ('consultation_session', 'tg_consultation_session_container_guard'),  -- US-304 (KEPUTUSAN-2291), jenis wadah kedua DEK sesi
                                             ('order_price_quote', 'tg_order_price_quote_source_guard'),  -- US-304 (ADR-038 butir 4), sumber harga sesuai jenis pesanan
                                             ('order_price_lock', 'tg_order_price_lock_source_guard'),  -- US-304 (ADR-038 butir 4), sumber harga sesuai jenis pesanan
                                             ('order_parameter_snapshot', 'tg_order_parameter_snapshot_pb01_scope'),  -- TD-2805, salinan PB-01 berlingkup jenis pesanan harga terkunci (DD A8.8, AB-17)
                                             ('refund', 'tg_refund_guard'),  -- US-806, refund hanya atas dana yang sah dikembalikan (nominal, kasus, RF-01 atas pesanan dibatalkan pasien)
                                             ('refund_status_event', 'tg_refund_status_event_chain'),  -- US-808, rantai versi dan tabel transisi riwayat refund (AB-32, AB-35)
                                             ('refund_state', 'tg_refund_state_forward_only'),  -- US-808, proyeksi refund maju saja
                                             ('refund_execution_attempt', 'tg_refund_execution_attempt_guard'),  -- US-808, catatan eksekusi berurutan, satu dispatch per putaran Diproses, tidak saat Perlu dicek (AB-35)
                                             ('partner_obligation', 'tg_partner_obligation_guard'),  -- US-806 AC1, kewajiban rekanan pesanan dan tidak melebihi refund (AB-34)
                                             ('refund', 'tg_refund_claim_guard'),  -- US-807 AC3, refund atas klaim hanya untuk klaim Disetujui (DD A14.1)
                                             ('claim_status_event', 'tg_claim_status_event_chain'),  -- US-807 AC3-AC4, rantai versi dan transisi riwayat klaim (AB-36, DD A14.7)
                                             ('claim_escalation', 'tg_claim_escalation_guard'),  -- US-807 AC5, eskalasi hanya klaim Diajukan lewat PB-05 (AB-33, DD A14.10)
                                             ('claim_evidence', 'tg_claim_evidence_guard'),  -- US-807 AC1 TD-2892, foto bukti berwadah klaim milik pengaju selama Diajukan (ADR-018, DD A14.9)
                                             ('partner_obligation_status_event', 'tg_partner_obligation_status_event_chain'),  -- US-808 AC5, rantai versi Terbuka -> Selesai
                                             ('partner_obligation_state', 'tg_partner_obligation_state_forward_only'),  -- US-808, proyeksi kewajiban maju saja
                                             ('partner_obligation_reversal_request', 'tg_po_rev_req_guard'),  -- TD-2740, pengajuan pembalikan Selesai di kunci proyeksi, satu menunggu, pengaju Keuangan
                                             ('partner_obligation_reversal_decision', 'tg_po_rev_dec_guard'),  -- TD-2740, keputusan pembalikan hanya oleh Super Admin aktif (owner P1)
                                             ('tax_rate', 'tg_tax_rate_update_cancel_only'))));  -- US-812 AC4, tarif PPN mendatang hanya dibatalkan satu arah beraktor (TD-123 K-2)

-- 2. Negatif atas pemeriksa struktur, lalu perilaku. Semua di-ROLLBACK.
BEGIN;
DO $$
DECLARE
  c record;
BEGIN
  FOR c IN SELECT * FROM (VALUES
      ('trigger single_source dinonaktifkan', 'ALTER TABLE app.data_key_retention_anchor DISABLE TRIGGER tg_data_key_retention_anchor_single_source',
       $q$SELECT 'trigger tidak sesuai' WHERE NOT EXISTS (SELECT 1 FROM pg_trigger g WHERE g.tgname = 'tg_data_key_retention_anchor_single_source' AND g.tgenabled = 'O')$q$, 'trigger tidak sesuai'),
      ('trigger non-util tak terdaftar', 'CREATE TRIGGER tg_job_uji BEFORE INSERT ON app.job FOR EACH ROW EXECUTE FUNCTION app.fn_data_key_retention_anchor_single_source()',
       $q$SELECT format('%s.%s', g.tgrelid::regclass, g.tgname) FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'app' AND NOT g.tgisinternal AND g.tgfoid::regproc::text NOT LIKE 'util.%' AND (c.relname, g.tgname) NOT IN (('data_key_retention_anchor', 'tg_data_key_retention_anchor_single_source'))$q$, 'app.job.tg_job_uji'),
      ('T-06 SELECT audit_outbox untuk rs_app', 'GRANT SELECT ON app.audit_outbox TO rs_app', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-06 audit_outbox .*lebih rs_app:SELECT'),
      ('T-06 UPDATE data_key_retention_anchor untuk rs_app', 'GRANT UPDATE ON app.data_key_retention_anchor TO rs_app', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-06 data_key_retention_anchor .*lebih rs_app:UPDATE'),
      ('T-06 SELECT kolom container_id data_key untuk rotasi kunci', 'GRANT SELECT (container_id) ON app.data_key TO rs_key_rotation', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-06 data_key: SELECT per kolom rs_key_rotation'),
      ('T-08 trigger one_way data_key hilang', 'DROP TRIGGER tg_data_key_one_way ON app.data_key', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-08 data_key \(kelas MK\)'),
      ('T-08 trigger reject_ud acuan retensi hilang', 'DROP TRIGGER tg_data_key_retention_anchor_reject_ud ON app.data_key_retention_anchor', $q$SELECT pg_temp.uji_kelas_app('app', '{}')$q$, 'T-08 data_key_retention_anchor \(kelas T\)'),
      ('autovacuum job dilepas', 'ALTER TABLE app.job RESET (autovacuum_vacuum_scale_factor)',
       $q$SELECT c.relname::text FROM pg_class c WHERE c.oid = 'app.job'::regclass AND c.reloptions IS DISTINCT FROM ARRAY['autovacuum_vacuum_scale_factor=0.02', 'autovacuum_analyze_scale_factor=0.02']$q$, 'job')
    ) AS t(label, stmt, pemeriksa, pola)
  LOOP
    PERFORM pg_temp.uji_rusak(c.label, c.stmt, c.pemeriksa, c.pola);
  END LOOP;
END $$;

SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-00000000a101', 'patient', 'pasien', 'sub-a19', 'a19@contoh.invalid', 'active', now());
RESET ROLE;

-- audit_outbox (OH): rs_app/pekerja privasi INSERT saja; relay SELECT, DELETE (ADR-009 butir 2-3).
SELECT pg_temp.uji_boleh('A19.1 rs_api INSERT audit_outbox (tanpa RETURNING)', 'rs_api',
  'INSERT INTO app.audit_outbox (id, occurred_at, payload) VALUES (''00000000-0000-7000-8000-00000000d001'', now(), ''{"event":"E-01"}'')', 1);
SELECT pg_temp.uji_boleh('A19.1 pekerja privasi INSERT audit_outbox (E-16)', 'rs_privacy_worker_login',
  'INSERT INTO app.audit_outbox (id, occurred_at, payload) VALUES (''00000000-0000-7000-8000-00000000d002'', now(), ''{"event":"E-16"}'')', 1);
SELECT pg_temp.uji_tolak('A19.1 NEG rs_api SELECT audit_outbox', 'rs_api', 'SELECT * FROM app.audit_outbox', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_tolak('A19.1 NEG rs_api INSERT ... RETURNING audit_outbox (butuh SELECT)', 'rs_api',
  'INSERT INTO app.audit_outbox (id, occurred_at, payload) VALUES (''00000000-0000-7000-8000-00000000d003'', now(), ''{}'') RETURNING id', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_tolak('A19.1 NEG rs_api UPDATE audit_outbox', 'rs_api', 'UPDATE app.audit_outbox SET payload = ''{}''', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_tolak('A19.1 NEG rs_worker DELETE audit_outbox (hanya relay)', 'rs_worker', 'DELETE FROM app.audit_outbox', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_tolak('A19.1 NEG pekerja privasi SELECT audit_outbox', 'rs_privacy_worker_login', 'SELECT * FROM app.audit_outbox', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_tolak('A19.1 NEG relay INSERT audit_outbox', 'rs_audit_relay_login',
  'INSERT INTO app.audit_outbox (id, occurred_at, payload) VALUES (''00000000-0000-7000-8000-00000000d004'', now(), ''{}'')', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_tolak('A19.1 NEG relay UPDATE audit_outbox (tidak dapat mengubah event)', 'rs_audit_relay_login',
  'UPDATE app.audit_outbox SET payload = ''{}''', '42501', 'permission denied for table audit_outbox');
SELECT pg_temp.uji_boleh('A19.1 relay membaca urut (created_at, id) lalu menghapus yang terkirim', 'rs_audit_relay_login',
  'DELETE FROM app.audit_outbox WHERE id IN (SELECT id FROM app.audit_outbox ORDER BY created_at, id LIMIT 10)', 2);
SELECT pg_temp.uji_tolak('A19.1 NEG relay membaca job (di luar haknya)', 'rs_audit_relay_login', 'SELECT * FROM app.job', '42501', 'permission denied for table job');

-- US-1504 (F1-T68): matriks ubah/hapus audit_outbox untuk SEMUA role non-superuser klaster (dibaca dari
-- katalog), termasuk role tanpa hak apa pun (mewakili PUBLIC; dibatalkan ROLLBACK). Event di outbox tidak
-- dapat diubah siapa pun selain pemilik skema: UPDATE, TRUNCATE, dan MERGE ... UPDATE ditolak 42501;
-- DELETE dan MERGE ... DELETE hanya relay (menghapus event terkirim, ADR-009 butir 3). Pemilik skema
-- (rs_migration, anggota dinamis OpenBao saja) dikecualikan: kelas OH tanpa trigger penolak menurut desain
-- (docs/05-physical-schema.md §4.1, tabel trigger "O, OH: Tanpa trigger"; DD §0.3).
CREATE ROLE uji_f1t68_tanpa_hak NOLOGIN;
SELECT pg_temp.uji_boleh('US-1504 rs_api INSERT audit_outbox untuk matriks', 'rs_api',
  'INSERT INTO app.audit_outbox (id, occurred_at, payload) VALUES (''00000000-0000-7000-8000-00000000d068'', now(), ''{"event":"E-10"}'')', 1);
SELECT pg_temp.uji_nol('US-1504 hanya relay yang punya hak ubah/hapus audit_outbox selain pemilik (DELETE saja; tanpa UPDATE/TRUNCATE)',
  ARRAY(SELECT format('%s:%s', r.rolname, p.hak)
          FROM pg_roles r CROSS JOIN unnest(ARRAY['UPDATE', 'DELETE', 'TRUNCATE']) AS p(hak)
         WHERE NOT r.rolsuper AND r.rolname !~ '^pg_'
           AND NOT pg_has_role(r.oid, (SELECT relowner FROM pg_class WHERE oid = 'app.audit_outbox'::regclass), 'USAGE')
           AND has_table_privilege(r.oid, 'app.audit_outbox'::regclass, p.hak)
        EXCEPT SELECT unnest(ARRAY['rs_audit_relay:DELETE', 'rs_audit_relay_login:DELETE'])));
DO $$
DECLARE
  roles text[];
  rn text;
  s record;
  v_state text;
  v_msg text;
  temuan text[];
  n integer;
  pemilik oid := (SELECT relowner FROM pg_class WHERE oid = 'app.audit_outbox'::regclass);
BEGIN
  roles := ARRAY(SELECT rolname::text FROM pg_roles WHERE NOT rolsuper AND rolname !~ '^pg_' AND NOT pg_has_role(oid, pemilik, 'USAGE') ORDER BY 1);
  IF NOT roles @> ARRAY['rs_app', 'rs_api', 'rs_realtime', 'rs_worker', 'rs_audit_relay', 'rs_audit_relay_login', 'rs_privacy_worker',
                        'rs_privacy_worker_login', 'rs_key_rotation', 'rs_ops_monitor', 'rs_metrics', 'keycloak', 'openbao_rs_admin', 'uji_f1t68_tanpa_hak'] THEN
    RAISE EXCEPTION 'GAGAL US-1504 matriks outbox: role yang diharapkan tidak ada di katalog (%)', roles;
  END IF;
  FOR s IN SELECT * FROM (VALUES
      (1, 'UPDATE', 'UPDATE app.audit_outbox SET payload = ''{}''', false),
      (2, 'TRUNCATE', 'TRUNCATE app.audit_outbox', false),
      (3, 'MERGE ... UPDATE', 'MERGE INTO app.audit_outbox AS x USING (SELECT 1) AS s ON true WHEN MATCHED THEN UPDATE SET payload = ''{}''', false),
      (4, 'DELETE', 'DELETE FROM app.audit_outbox', true),
      (5, 'MERGE ... DELETE', 'MERGE INTO app.audit_outbox AS x USING (SELECT 1) AS s ON true WHEN MATCHED THEN DELETE', true)) AS v(k, label, stmt, relay_boleh)
  LOOP
    temuan := '{}';
    n := 0;
    FOREACH rn IN ARRAY roles LOOP
      v_state := NULL;
      v_msg := NULL;
      BEGIN
        EXECUTE format('SET LOCAL ROLE %I', rn);
        EXECUTE s.stmt;
        v_state := 'sukses';
        RAISE EXCEPTION USING ERRCODE = 'P0099', MESSAGE = 'batalkan';
      EXCEPTION WHEN OTHERS THEN
        IF v_state IS NULL THEN
          v_state := SQLSTATE;
          v_msg := SQLERRM;
        END IF;
      END;
      n := n + 1;
      IF s.relay_boleh AND rn IN ('rs_audit_relay', 'rs_audit_relay_login') THEN
        IF v_state IS DISTINCT FROM 'sukses' THEN
          temuan := temuan || format('relay %s %s ditolak: %s %s', rn, s.label, v_state, v_msg);
        END IF;
      ELSIF v_state IS DISTINCT FROM '42501' OR v_msg !~ '^permission denied for (table audit_outbox|schema app)$' THEN
        temuan := temuan || format('%s oleh %s: %s %s', s.label, rn, v_state, coalesce(v_msg, 'BERHASIL'));
      END IF;
    END LOOP;
    PERFORM pg_temp.uji_nol(format('US-1504 (TC-US-1504-5) %s audit_outbox ditolak untuk %s role non-superuser selain pemilik%s (%s percobaan)',
                                   s.label, cardinality(roles), CASE WHEN s.relay_boleh THEN ', kecuali relay' ELSE ', termasuk relay' END, n), temuan);
  END LOOP;
END $$;
SELECT pg_temp.uji_tolak('US-1504 NEG rs_api SET session_replication_role = replica', 'rs_api',
  'SET LOCAL session_replication_role = replica', '42501', 'permission denied to set parameter "session_replication_role"');

-- job (O): pengambilan dengan sewa (§9.1).
SELECT pg_temp.uji_boleh('A19.4 rs_api menjadwalkan job', 'rs_api',
  'INSERT INTO app.job (id, job_type, payload, run_at, status, attempt_count, max_attempts, dedupe_key) VALUES (''00000000-0000-7000-8000-00000000e001'', ''uji'', ''{"id":"x"}'', now() - interval ''1 minute'', ''queued'', 0, 3, ''uji:x'')', 1);
SELECT pg_temp.uji_tolak('A19.4 NEG dedupe_key ganda untuk job queued/running', 'rs_api',
  'INSERT INTO app.job (id, job_type, payload, run_at, status, attempt_count, max_attempts, dedupe_key) VALUES (''00000000-0000-7000-8000-00000000e002'', ''uji'', ''{}'', now(), ''queued'', 0, 3, ''uji:x'')',
  '23505', 'uqp_job_dedupe_key');
SELECT pg_temp.uji_boleh('A19.4 rs_worker mengambil job dengan sewa (FOR UPDATE SKIP LOCKED, §9.1)', 'rs_worker',
  'WITH next AS (SELECT id FROM app.job WHERE status = ''queued'' AND run_at <= now() ORDER BY run_at LIMIT 5 FOR UPDATE SKIP LOCKED) UPDATE app.job j SET status = ''running'', locked_by = ''w1'', locked_until = now() + interval ''5 minutes'', attempt_count = j.attempt_count + 1 FROM next WHERE j.id = next.id', 1);
SELECT pg_temp.uji_boleh('A19.4 penyelesaian dipagari sewa', 'rs_worker',
  'UPDATE app.job SET status = ''succeeded'', finished_at = now() WHERE id = ''00000000-0000-7000-8000-00000000e001'' AND status = ''running'' AND locked_by = ''w1''', 1);
SELECT pg_temp.uji_boleh('A19.4 dedupe_key yang sama boleh lagi setelah job selesai', 'rs_api',
  'INSERT INTO app.job (id, job_type, payload, run_at, status, attempt_count, max_attempts, dedupe_key) VALUES (''00000000-0000-7000-8000-00000000e003'', ''uji'', ''{}'', now(), ''queued'', 0, 3, ''uji:x'')', 1);
SELECT pg_temp.uji_tolak('A19.4 NEG attempt_count negatif', 'rs_worker',
  'UPDATE app.job SET attempt_count = -1 WHERE id = ''00000000-0000-7000-8000-00000000e003''', '23514', 'ck_job_attempt_count');
SELECT pg_temp.uji_tolak('A19.4 NEG max_attempts nol', 'rs_api',
  'INSERT INTO app.job (id, job_type, payload, run_at, status, attempt_count, max_attempts) VALUES (''00000000-0000-7000-8000-00000000e004'', ''uji'', ''{}'', now(), ''queued'', 0, 0)', '23514', 'ck_job_max_attempts');
SELECT pg_temp.uji_tolak('A19.4 NEG status di luar daftar', 'rs_worker',
  'UPDATE app.job SET status = ''done'' WHERE id = ''00000000-0000-7000-8000-00000000e003''', '23514', 'ck_job_status');
SELECT pg_temp.uji_boleh('A19.4 rs_worker menghapus job selesai (pembersihan)', 'rs_worker',
  'DELETE FROM app.job WHERE status IN (''succeeded'', ''failed'', ''cancelled'')', 1);
SELECT pg_temp.uji_tolak('A19.4 NEG pekerja privasi membaca job', 'rs_privacy_worker_login', 'SELECT * FROM app.job', '42501', 'permission denied for table job');
SELECT pg_temp.uji_tolak('A19.4 NEG rs_api TRUNCATE job', 'rs_api', 'TRUNCATE app.job', '42501', 'permission denied for table job');

-- upload_slot (O).
SELECT pg_temp.uji_boleh('A19.5 rs_api membuat slot unggah', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, owner_account_id, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (''00000000-0000-7000-8000-00000000f001'', now() + interval ''15 minutes'', ''00000000-0000-7000-8000-00000000a101'', ''identity_document'', ''00000000-0000-7000-8000-0000000000f1'', ''image/jpeg'', 5242880)', 1);
SELECT pg_temp.uji_tolak('A19.5 NEG object_key ganda', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (''00000000-0000-7000-8000-00000000f002'', now(), ''identity_document'', ''00000000-0000-7000-8000-0000000000f1'', ''image/png'', 1)',
  '23505', 'uq_upload_slot_object_key');
SELECT pg_temp.uji_tolak('A19.5 NEG bucket di luar daftar stored_file.bucket', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (''00000000-0000-7000-8000-00000000f002'', now(), ''publik'', ''k2'', ''image/png'', 1)',
  '23514', 'ck_upload_slot_bucket');
SELECT pg_temp.uji_tolak('A19.5 NEG max_size_bytes nol', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (''00000000-0000-7000-8000-00000000f002'', now(), ''clinical'', ''k2'', ''application/pdf'', 0)',
  '23514', 'ck_upload_slot_max_size_bytes');
SELECT pg_temp.uji_tolak('A19.5 NEG slot tanpa expires_at', 'rs_api',
  'INSERT INTO app.upload_slot (id, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (''00000000-0000-7000-8000-00000000f002'', ''identity_document'', ''k2'', ''image/png'', 1)',
  '23502', 'expires_at');
SELECT pg_temp.uji_tolak('A19.5 NEG pemilik akun yang tidak ada', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, owner_account_id, bucket, object_key, allowed_mime_type, max_size_bytes) VALUES (''00000000-0000-7000-8000-00000000f002'', now(), ''00000000-0000-7000-8000-00000000ffff'', ''identity_document'', ''k2'', ''image/png'', 1)',
  '23503', 'fk_upload_slot_owner_account_id');
-- TD-17: klaim hasil kode ulang dan tombstone.
SELECT pg_temp.uji_boleh('A19.5 TD-17 rs_api mengklaim kunci hasil kode ulang', 'rs_api',
  'UPDATE app.upload_slot SET sanitized_object_key = ''files/00000000-0000-7000-8000-0000000000f9'' WHERE id = ''00000000-0000-7000-8000-00000000f001'' AND sanitized_object_key IS NULL', 1);
SELECT pg_temp.uji_tolak('A19.5 TD-17 NEG kunci hasil kode ulang sama dengan kunci mentah', 'rs_api',
  'UPDATE app.upload_slot SET sanitized_object_key = object_key WHERE id = ''00000000-0000-7000-8000-00000000f001''',
  '23514', 'ck_upload_slot_sanitized_object_key');
SELECT pg_temp.uji_tolak('A19.5 TD-17 NEG kunci hasil kode ulang ganda', 'rs_api',
  'INSERT INTO app.upload_slot (id, expires_at, bucket, object_key, allowed_mime_type, max_size_bytes, sanitized_object_key) VALUES (''00000000-0000-7000-8000-00000000f003'', now(), ''identity_document'', ''k3'', ''image/png'', 1, ''files/00000000-0000-7000-8000-0000000000f9'')',
  '23505', 'uq_upload_slot_sanitized_object_key');
SELECT pg_temp.uji_boleh('A19.5 TD-17 rs_api menandai slot dipakai (tombstone, bukan DELETE)', 'rs_api',
  'UPDATE app.upload_slot SET consumed_at = now() WHERE id = ''00000000-0000-7000-8000-00000000f001'' AND consumed_at IS NULL', 1);
SELECT pg_temp.uji_boleh('A19.5 TD-17 tombstone tidak dapat dipakai dua kali', 'rs_api',
  'UPDATE app.upload_slot SET consumed_at = now() WHERE id = ''00000000-0000-7000-8000-00000000f001'' AND consumed_at IS NULL', 0);
SELECT pg_temp.uji_boleh('A19.5 rs_worker menghapus slot kedaluwarsa', 'rs_worker',
  'DELETE FROM app.upload_slot WHERE expires_at < now() + interval ''1 hour''', 1);
SELECT pg_temp.uji_tolak('A19.5 NEG pekerja privasi membaca upload_slot', 'rs_privacy_worker_login', 'SELECT * FROM app.upload_slot', '42501', 'permission denied for table upload_slot');

-- stored_file (M).
SELECT pg_temp.uji_boleh('A19.6 rs_api mencatat berkas tervalidasi', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, owner_account_id, container_type, container_id, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001001'', ''identity_document'', ''obj-1'', ''ktp_photo'', ''00000000-0000-7000-8000-00000000a101'', ''identity_document'', ''00000000-0000-7000-8000-000000002001'', ''image/jpeg'', 1024, ''\x00'', now())', 1);
SELECT pg_temp.uji_tolak('A19.6 NEG bucket di luar daftar', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''publik'', ''obj-2'', ''x'', ''image/jpeg'', 1, ''\x00'', now())',
  '23514', 'ck_stored_file_bucket');
SELECT pg_temp.uji_tolak('A19.6 NEG mime_type di luar daftar', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''export'', ''obj-2'', ''x'', ''image/gif'', 1, ''\x00'', now())',
  '23514', 'ck_stored_file_mime_type');
SELECT pg_temp.uji_tolak('A19.6 NEG size_bytes nol', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''export'', ''obj-2'', ''x'', ''text/csv'', 0, ''\x00'', now())',
  '23514', 'ck_stored_file_size_bytes');
SELECT pg_temp.uji_tolak('A19.6 NEG container_type di luar wadah DD §0.7', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, container_type, container_id, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''clinical'', ''obj-2'', ''x'', ''rme_visit'', ''00000000-0000-7000-8000-000000002002'', ''application/pdf'', 1, ''\x00'', now())',
  '23514', 'ck_stored_file_container_type');
SELECT pg_temp.uji_tolak('A19.6 NEG container_type tanpa container_id', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, container_type, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''clinical'', ''obj-2'', ''x'', ''lab_result'', ''application/pdf'', 1, ''\x00'', now())',
  '23514', 'ck_stored_file_container');
SELECT pg_temp.uji_tolak('A19.6 NEG container_id tanpa container_type', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, container_id, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''clinical'', ''obj-2'', ''x'', ''00000000-0000-7000-8000-000000002002'', ''application/pdf'', 1, ''\x00'', now())',
  '23514', 'ck_stored_file_container');
SELECT pg_temp.uji_boleh('A19.6 berkas tanpa wadah (container_type dan container_id NULL)', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001003'', ''public_content'', ''obj-3'', ''banner'', ''image/png'', 1, ''\x00'', now())', 1);
SELECT pg_temp.uji_tolak('A19.6 NEG object_key ganda', 'rs_api',
  'INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) VALUES (''00000000-0000-7000-8000-000000001002'', ''export'', ''obj-1'', ''x'', ''text/csv'', 1, ''\x00'', now())',
  '23505', 'uq_stored_file_object_key');
SELECT pg_temp.uji_tolak('A19.6 NEG soft delete tanpa alasan', 'rs_api',
  'UPDATE app.stored_file SET deleted_at = now() WHERE id = ''00000000-0000-7000-8000-000000001001''', '23514', 'ck_stored_file_soft_delete');
SELECT pg_temp.uji_tolak('A19.6 NEG rs_api DELETE stored_file (Master)', 'rs_api', 'DELETE FROM app.stored_file', '42501', 'permission denied for table stored_file');
SELECT pg_temp.uji_boleh('A19.6 pekerja privasi membaca stored_file', 'rs_privacy_worker_login', 'SELECT id FROM app.stored_file', 2);
SELECT pg_temp.uji_tolak('A19.6 NEG pekerja privasi UPDATE stored_file (tanpa kolom anonymize)', 'rs_privacy_worker_login',
  'UPDATE app.stored_file SET purged_at = now()', '42501', 'permission denied for table stored_file');

-- data_key (MK, §4.10).
SELECT pg_temp.uji_boleh('A19.7 rs_api membuat DEK untuk sepuluh wadah DD §0.7', 'rs_api',
  'INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref, retention_category, retention_anchor_at) SELECT (''00000000-0000-7000-8000-0000000030'' || lpad(n::text, 2, ''0''))::uuid, t, (''00000000-0000-7000-8000-0000000040'' || lpad(n::text, 2, ''0''))::uuid, ''\x0102''::bytea, ''openbao-transit:transit:rs-dek-kek:v1'', CASE WHEN n = 2 THEN ''kategori_uji'' END, CASE WHEN n = 3 THEN now() END FROM unnest(ARRAY[''consultation_chat'', ''consultation_clinical'', ''lab_result'', ''identity_document'', ''claim'', ''integration_client'', ''partner_bank_account'', ''complaint_ticket'', ''data_subject_request'', ''status_note'']) WITH ORDINALITY AS u(t, n)', 10);
SELECT pg_temp.uji_tolak('A19.7 NEG container_type wadah RME di DB aplikasi', 'rs_api',
  'INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES (''00000000-0000-7000-8000-000000003099'', ''rme_visit'', ''00000000-0000-7000-8000-000000004099'', ''\x01'', ''k'')',
  '23514', 'ck_data_key_container_type');
SELECT pg_temp.uji_tolak('A19.7 NEG dua DEK untuk wadah yang sama', 'rs_api',
  'INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) VALUES (''00000000-0000-7000-8000-000000003099'', ''claim'', ''00000000-0000-7000-8000-000000004005'', ''\x01'', ''k'')',
  '23505', 'uq_data_key_container_type_container_id');
SELECT pg_temp.uji_tolak('A19.7 NEG DEK baru tanpa wrapped_dek (bukan pemusnahan)', 'rs_api',
  'INSERT INTO app.data_key (id, container_type, container_id, kek_ref) VALUES (''00000000-0000-7000-8000-000000003099'', ''claim'', ''00000000-0000-7000-8000-000000004099'', ''k'')',
  '23514', 'ck_data_key_shredded');
SELECT pg_temp.uji_tolak('A19.7 NEG DEK baru dengan shred_reason tanpa pemusnahan', 'rs_api',
  'INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref, shred_reason) VALUES (''00000000-0000-7000-8000-000000003099'', ''claim'', ''00000000-0000-7000-8000-000000004099'', ''\x01'', ''k'', ''erasure_request'')',
  '23514', 'ck_data_key_shred_reason_shredded_at');
SELECT pg_temp.uji_tolak('A19.7 NEG DEK baru dimusnahkan tanpa shred_reason', 'rs_api',
  'INSERT INTO app.data_key (id, container_type, container_id, kek_ref, shredded_at) VALUES (''00000000-0000-7000-8000-000000003099'', ''claim'', ''00000000-0000-7000-8000-000000004099'', ''k'', now())',
  '23514', 'ck_data_key_shred_reason_shredded_at');
SELECT pg_temp.uji_tolak('A19.7 NEG rs_api UPDATE data_key', 'rs_api', 'UPDATE app.data_key SET kek_ref = ''x''', '42501', 'permission denied for table data_key');
SELECT pg_temp.uji_tolak('A19.7 NEG rs_api DELETE data_key', 'rs_api', 'DELETE FROM app.data_key', '42501', 'permission denied for table data_key');
SELECT pg_temp.uji_tolak('A19.7 NEG pemilik UPDATE data_key ditolak trigger satu arah', 'rs_migration',
  'UPDATE app.data_key SET retention_anchor_at = now() WHERE id = ''00000000-0000-7000-8000-000000003001''', '42501', '^immutable_violation: data_key id=.* column not updatable$');
SELECT pg_temp.uji_tolak('A19.7 NEG pemilik DELETE data_key ditolak trigger', 'rs_migration', 'DELETE FROM app.data_key', '42501', '^immutable_violation: DELETE on app.data_key rejected$');
SELECT pg_temp.uji_tolak('A19.7 NEG pemilik TRUNCATE data_key ditolak trigger', 'rs_migration', 'TRUNCATE app.data_key CASCADE', '42501', '^immutable_violation: TRUNCATE on app\.data_key(_retention_anchor)? rejected$');
SELECT pg_temp.uji_tolak('A19.7 NEG rotasi kunci membaca container_id (di luar kolomnya)', 'rs_key_rotation', 'SELECT container_id FROM app.data_key', '42501', 'permission denied for table data_key');
SELECT pg_temp.uji_boleh('A19.7 rotasi kunci membungkus ulang DEK', 'rs_key_rotation',
  'UPDATE app.data_key SET wrapped_dek = ''\x0506'', kek_ref = ''openbao-transit:transit:rs-dek-kek:v2'' WHERE id = ''00000000-0000-7000-8000-000000003001''', 1);
SELECT pg_temp.uji_tolak('A19.7 NEG pekerja privasi memusnahkan dengan shred_reason di luar daftar', 'rs_privacy_worker_login',
  'UPDATE app.data_key SET wrapped_dek = NULL, shred_reason = ''bosan'' WHERE id = ''00000000-0000-7000-8000-000000003004''', '23514', 'ck_data_key_shred_reason');
SELECT pg_temp.uji_tolak('A19.7 NEG pekerja privasi memusnahkan tanpa shred_reason', 'rs_privacy_worker_login',
  'UPDATE app.data_key SET wrapped_dek = NULL WHERE id = ''00000000-0000-7000-8000-000000003004''', '42501', '^immutable_violation: invalid shred');
SELECT pg_temp.uji_boleh('A19.7 pekerja privasi memusnahkan DEK (shredded_at dari trigger)', 'rs_privacy_worker_login',
  'UPDATE app.data_key SET wrapped_dek = NULL, shred_reason = ''erasure_request'' WHERE id = ''00000000-0000-7000-8000-000000003004''', 1);
SELECT pg_temp.uji_tolak('A19.7 NEG DEK yang dimusnahkan tidak dapat dihidupkan kembali', 'rs_key_rotation',
  'UPDATE app.data_key SET wrapped_dek = ''\x07'' WHERE id = ''00000000-0000-7000-8000-000000003004''', '42501', '^data_key_shredded: id=00000000-0000-7000-8000-000000003004 immutable$');

-- data_key_retention_anchor (T, CR-014): sekali-isi, satu sumber acuan waktu, kategori sama.
SELECT pg_temp.uji_boleh('A19.10 rs_api mengisi acuan retensi DEK yang belum punya acuan', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at, created_by) VALUES (''00000000-0000-7000-8000-000000003001'', ''kategori_a'', now(), ''00000000-0000-7000-8000-00000000a101'')', 1);
SELECT pg_temp.uji_tolak('A19.10 NEG acuan kedua untuk DEK yang sama (PK)', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-000000003001'', ''kategori_a'', now())',
  '23505', 'pk_data_key_retention_anchor');
SELECT pg_temp.uji_boleh('A19.10 acuan kedua ON CONFLICT DO NOTHING tidak menulis apa pun (idempotensi)', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-000000003001'', ''kategori_a'', now()) ON CONFLICT (data_key_id) DO NOTHING', 0);
SELECT pg_temp.uji_tolak('A19.10 NEG acuan untuk DEK yang acuan waktunya sudah ada di data_key', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-000000003003'', ''kategori_b'', now())',
  '42501', '^retention_anchor_already_set: data_key id=00000000-0000-7000-8000-000000003003$');
SELECT pg_temp.uji_tolak('A19.10 NEG kategori berbeda dari data_key.retention_category', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-000000003002'', ''kategori_lain'', now())',
  '42501', '^retention_category_mismatch: data_key id=00000000-0000-7000-8000-000000003002$');
SELECT pg_temp.uji_boleh('A19.10 kategori sama dengan data_key.retention_category diterima', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-000000003002'', ''kategori_uji'', now())', 1);
SELECT pg_temp.uji_tolak('A19.10 NEG DEK yang tidak ada (FK)', 'rs_api',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-00000000ffff'', ''kategori_a'', now())',
  '23503', 'fk_data_key_retention_anchor_data_key_id');
SELECT pg_temp.uji_tolak('A19.10 NEG rs_api UPDATE acuan', 'rs_api', 'UPDATE app.data_key_retention_anchor SET retention_anchor_at = now()', '42501', 'permission denied for table data_key_retention_anchor');
SELECT pg_temp.uji_tolak('A19.10 NEG rs_api DELETE acuan', 'rs_api', 'DELETE FROM app.data_key_retention_anchor', '42501', 'permission denied for table data_key_retention_anchor');
SELECT pg_temp.uji_tolak('A19.10 NEG pemilik UPDATE acuan ditolak trigger', 'rs_migration',
  'UPDATE app.data_key_retention_anchor SET retention_anchor_at = now()', '42501', '^immutable_violation: UPDATE on app.data_key_retention_anchor rejected$');
SELECT pg_temp.uji_tolak('A19.10 NEG pemilik DELETE acuan ditolak trigger', 'rs_migration',
  'DELETE FROM app.data_key_retention_anchor', '42501', '^immutable_violation: DELETE on app.data_key_retention_anchor rejected$');
SELECT pg_temp.uji_tolak('A19.10 NEG pemilik TRUNCATE acuan ditolak trigger', 'rs_migration',
  'TRUNCATE app.data_key_retention_anchor', '42501', '^immutable_violation: TRUNCATE on app.data_key_retention_anchor rejected$');
SELECT pg_temp.uji_boleh('A19.10 pekerja privasi membaca acuan berlaku (coalesce data_key, acuan)', 'rs_privacy_worker_login',
  'SELECT dk.id FROM app.data_key dk LEFT JOIN app.data_key_retention_anchor a ON a.data_key_id = dk.id WHERE coalesce(dk.retention_anchor_at, a.retention_anchor_at) IS NOT NULL', 3);
SELECT pg_temp.uji_tolak('A19.10 NEG pekerja privasi INSERT acuan', 'rs_privacy_worker_login',
  'INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at) VALUES (''00000000-0000-7000-8000-000000003005'', ''k'', now())',
  '42501', 'permission denied for table data_key_retention_anchor');
SELECT pg_temp.uji_tolak('A19.10 NEG rotasi kunci membaca acuan', 'rs_key_rotation', 'SELECT * FROM app.data_key_retention_anchor', '42501', 'permission denied for table data_key_retention_anchor');
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.audit_outbox) OR EXISTS (SELECT 1 FROM app.job) OR EXISTS (SELECT 1 FROM app.upload_slot)
     OR EXISTS (SELECT 1 FROM app.stored_file) OR EXISTS (SELECT 1 FROM app.data_key)
     OR EXISTS (SELECT 1 FROM app.data_key_retention_anchor) OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a19: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a19: tidak ada data uji tersisa (ROLLBACK)';
END $$;
