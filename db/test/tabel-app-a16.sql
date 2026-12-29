-- db/test/tabel-app-a16.sql: test tabel A16 layanan pelanggan (complaint_ticket, _status_event, _state, _message,
-- _forward, _attachment; US-1103/US-1104) di database ruang_sehat. Didahului db/test/lib.sql; dijalankan superuser setelah
-- migrasi. Aturan kelas generik (T-06/T-07/T-08) di db/test/kelas-app.sql bagian A, T-01/T-20 generik di
-- db/test/katalog.sql. Berkas ini memeriksa struktur khusus (komentar kelas, hak persis, trigger penolak) dan
-- perilaku dengan role sungguhan (positif dan negatif). Satu transaksi yang di-ROLLBACK. Data sintetis.
-- Dasar: docs/04-data-dictionary.md §0.3, §0.6 A, A16.1-A16.6; docs/05-physical-schema.md §4.5-§4.7, §8, §12;
-- ADR-004, ADR-008, ADR-013; KEPUTUSAN-53 (pesan pasien tidak pernah terlihat rekanan).

-- 1. Struktur.
SELECT pg_temp.uji_nol('A16 komentar kelas: T (tiket, pesan, penerusan), R (riwayat), P (proyeksi), modul konten',
  ARRAY(SELECT format('%s: %s', t, coalesce(obj_description(t::regclass, 'pg_class'), '<tidak ada>'))
          FROM (VALUES ('app.complaint_ticket', 'class:T module:konten'),
                       ('app.complaint_ticket_status_event', 'class:R module:konten alias:ct_status_event'),
                       ('app.complaint_ticket_state', 'class:P module:konten alias:ct_state'),
                       ('app.complaint_ticket_message', 'class:T module:konten alias:ct_message'),
                       ('app.complaint_ticket_forward', 'class:T module:konten alias:ct_forward'),
                       ('app.complaint_ticket_attachment', 'class:T module:konten alias:ct_attachment')) v(t, harap)
         WHERE obj_description(t::regclass, 'pg_class') IS DISTINCT FROM harap));
SELECT pg_temp.uji_nol('A16 hak tabel persis: T dan R rs_app S,I; P rs_app S,I,U (tanpa DELETE); tanpa relay, rotasi kunci, PUBLIC',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(a.k, '<kosong>'))
          FROM (VALUES ('app.complaint_ticket', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.complaint_ticket_status_event', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.complaint_ticket_state', 'rs_app:INSERT,rs_app:SELECT,rs_app:UPDATE'),
                       ('app.complaint_ticket_message', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.complaint_ticket_forward', 'rs_app:INSERT,rs_app:SELECT'),
                       ('app.complaint_ticket_attachment', 'rs_app:INSERT,rs_app:SELECT')) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(x.grantee) END || ':' || x.privilege_type,
                                               ',' ORDER BY 1) AS k
                               FROM pg_class c, aclexplode(c.relacl) x
                              WHERE c.oid = v.t::regclass AND x.grantee <> c.relowner) a ON true
         WHERE a.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A16 hak per kolom pekerja privasi persis: tiket (id, created_at, patient_id, data_key_id), pesan (id, created_at, complaint_ticket_id, data_key_id), riwayat (id, note_data_key_id), lampiran (id, created_at, complaint_ticket_message_id, file_id); tanpa UPDATE per kolom',
  ARRAY(SELECT format('%s %s %s: %s', att.attrelid::regclass, x.privilege_type, pg_get_userbyid(x.grantee),
                      string_agg(att.attname::text, ',' ORDER BY att.attname))
          FROM pg_attribute att, aclexplode(att.attacl) x
         WHERE att.attrelid = ANY (ARRAY['app.complaint_ticket', 'app.complaint_ticket_status_event', 'app.complaint_ticket_state',
                                         'app.complaint_ticket_message', 'app.complaint_ticket_forward',
                                         'app.complaint_ticket_attachment']::regclass[]::oid[])
           AND att.attnum > 0 AND NOT att.attisdropped
         GROUP BY att.attrelid, x.privilege_type, x.grantee
        HAVING NOT (x.privilege_type = 'SELECT' AND pg_get_userbyid(x.grantee) = 'rs_privacy_worker'
                    AND ((att.attrelid = 'app.complaint_ticket'::regclass
                          AND string_agg(att.attname::text, ',' ORDER BY att.attname) = 'created_at,data_key_id,id,patient_id')
                      OR (att.attrelid = 'app.complaint_ticket_message'::regclass
                          AND string_agg(att.attname::text, ',' ORDER BY att.attname) = 'complaint_ticket_id,created_at,data_key_id,id')
                      OR (att.attrelid = 'app.complaint_ticket_status_event'::regclass
                          AND string_agg(att.attname::text, ',' ORDER BY att.attname) = 'id,note_data_key_id')
                      OR (att.attrelid = 'app.complaint_ticket_attachment'::regclass
                          AND string_agg(att.attname::text, ',' ORDER BY att.attname) = 'complaint_ticket_message_id,created_at,file_id,id')))));
SELECT pg_temp.uji_nol('A16 trigger penolak UPDATE/DELETE dan TRUNCATE pada T dan R; proyeksi tanpa trigger',
  ARRAY(SELECT format('%s: %s', v.t, coalesce(g.k, '<kosong>'))
          FROM (VALUES ('app.complaint_ticket', 'tg_complaint_ticket_reject_truncate,tg_complaint_ticket_reject_ud'),
                       ('app.complaint_ticket_status_event', 'tg_ct_status_event_reject_truncate,tg_ct_status_event_reject_ud'),
                       ('app.complaint_ticket_message', 'tg_ct_message_reject_truncate,tg_ct_message_reject_ud'),
                       ('app.complaint_ticket_forward', 'tg_ct_forward_reject_truncate,tg_ct_forward_reject_ud'),
                       ('app.complaint_ticket_attachment', 'tg_ct_attachment_reject_truncate,tg_ct_attachment_reject_ud'),
                       ('app.complaint_ticket_state', NULL)) v(t, harap)
          LEFT JOIN LATERAL (SELECT string_agg(tgname::text, ',' ORDER BY tgname) AS k FROM pg_trigger
                              WHERE tgrelid = v.t::regclass AND NOT tgisinternal) g ON true
         WHERE g.k IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A16.3 index proyeksi persis: pk, antrean satu status, antrean bawaan parsial (belum Selesai), urutan (updated_at, id)',
  ARRAY(SELECT pg_temp.uji_indeks('app.complaint_ticket_state', ARRAY[
    'CREATE UNIQUE INDEX pk_complaint_ticket_state ON app.complaint_ticket_state USING btree (complaint_ticket_id)',
    'CREATE INDEX ix_ct_state_status_updated_at_id ON app.complaint_ticket_state USING btree (status, updated_at, complaint_ticket_id)',
    'CREATE INDEX ix_ct_state_open_updated_at_id ON app.complaint_ticket_state USING btree (updated_at, complaint_ticket_id) WHERE (status <> ''closed''::text)'])));
SELECT pg_temp.uji_nol('A16 kolom persis: tiket tanpa data pribadi selain FK pasien (dan pesanan terkait opsional, TD-94); pesan memuat body_enc dan visible_to_partner',
  ARRAY(SELECT format('%s kolom %s', v.t, x) FROM (VALUES
          ('app.complaint_ticket',
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,ticket_number:text:nn,patient_id:uuid:nn,category:text:nn,data_key_id:uuid:nn,patient_order_id:uuid:n'),
          ('app.complaint_ticket_message',
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,complaint_ticket_id:uuid:nn,author_type:text:nn,author_account_id:uuid:nn,body_enc:bytea:nn,visible_to_partner:boolean:nn,data_key_id:uuid:nn'),
          ('app.complaint_ticket_forward',
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,complaint_ticket_id:uuid:nn,partner_id:uuid:nn'),
          ('app.complaint_ticket_attachment',
           'id:uuid:nn,created_at:timestamp with time zone:nn,created_by:uuid:n,complaint_ticket_message_id:uuid:nn,file_id:uuid:nn')) v(t, harap),
        LATERAL (SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod) || ':' || CASE WHEN attnotnull THEN 'nn' ELSE 'n' END,
                                   ',' ORDER BY attnum) AS x
                   FROM pg_attribute WHERE attrelid = v.t::regclass AND attnum > 0 AND NOT attisdropped) s
         WHERE s.x IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A16.1 pesanan terkait persis: FK komposit (patient_order_id, patient_id) ke sasaran UQ (id, patient_id) patient_order, FK satu kolom lama tidak ada (TD-1042, KU-03)',
  ARRAY(SELECT format('%s: %s', v.c, coalesce(k.d, '<tidak ada>'))
          FROM (VALUES ('app.complaint_ticket', 'fk_complaint_ticket_patient_order_id_patient_id',
                        'FOREIGN KEY (patient_order_id, patient_id) REFERENCES app.patient_order(id, patient_id)'),
                       ('app.complaint_ticket', 'fk_complaint_ticket_patient_order_id', NULL),
                       ('app.patient_order', 'uq_patient_order_id_patient_id', 'UNIQUE (id, patient_id)')) v(t, c, harap)
          LEFT JOIN LATERAL (SELECT pg_get_constraintdef(oid) AS d FROM pg_constraint
                              WHERE conrelid = v.t::regclass AND conname = v.c) k ON true
         WHERE k.d IS DISTINCT FROM v.harap));
SELECT pg_temp.uji_nol('A16.5 index lampiran persis: pk, UQ berkas, pelayan FK pesan (DD A16.5)',
  ARRAY(SELECT pg_temp.uji_indeks('app.complaint_ticket_attachment', ARRAY[
    'CREATE UNIQUE INDEX pk_complaint_ticket_attachment ON app.complaint_ticket_attachment USING btree (id)',
    'CREATE UNIQUE INDEX uq_ct_attachment_file_id ON app.complaint_ticket_attachment USING btree (file_id)',
    'CREATE INDEX ix_ct_attachment_complaint_ticket_message_id ON app.complaint_ticket_attachment USING btree (complaint_ticket_message_id)'])));

-- 2. Perilaku dengan role sungguhan. Semua di-ROLLBACK.
BEGIN;
SET LOCAL ROLE rs_migration;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a1601', 'patient', 'pasien', 'sub-a16-pasien', 'a16-pasien@contoh.invalid', 'active', now());
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name)
  VALUES ('00000000-0000-7000-8000-0000000a1602', 'rs_admin', 'admin', 'sub-a16-admin', 'a16-admin@contoh.invalid', 'active', now(), 'Admin Sintetis');
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a1611', '00000000-0000-7000-8000-0000000a1601', 'normal');
-- Pasien kedua dan satu pesanan per pasien (TD-1042: pesanan terkait tiket wajib milik pasien tiket).
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a1603', 'patient', 'pasien', 'sub-a16-pasien-2', 'a16-pasien-2@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status)
  VALUES ('00000000-0000-7000-8000-0000000a1612', '00000000-0000-7000-8000-0000000a1603', 'normal');
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex)
  VALUES ('00000000-0000-7000-8000-0000000a1613', '00000000-0000-7000-8000-0000000a1611', true, 'Pasien Keluhan Sintetis', DATE '1990-01-01', 'female'),
         ('00000000-0000-7000-8000-0000000a1614', '00000000-0000-7000-8000-0000000a1612', true, 'Pasien Keluhan Lain Sintetis', DATE '1991-02-02', 'male');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
  VALUES ('00000000-0000-7000-8000-0000000a16e1', 'PT Klinik Keluhan Sintetis', 'Klinik Keluhan', 'clinic', 'Jl. Uji 16', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id)
  VALUES ('00000000-0000-7000-8000-0000000a1691', '00000000-0000-7000-8000-0000000a1601', 'RS-270301-A16P01', 'clinic_registration',
          '00000000-0000-7000-8000-0000000a1611', '00000000-0000-7000-8000-0000000a1613', '00000000-0000-7000-8000-0000000a16e1', gen_random_uuid()),
         ('00000000-0000-7000-8000-0000000a1692', '00000000-0000-7000-8000-0000000a1603', 'RS-270301-A16P02', 'clinic_registration',
          '00000000-0000-7000-8000-0000000a1612', '00000000-0000-7000-8000-0000000a1614', '00000000-0000-7000-8000-0000000a16e1', gen_random_uuid());
INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref)
  VALUES ('00000000-0000-7000-8000-0000000a1621', 'complaint_ticket', '00000000-0000-7000-8000-0000000a1631', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
         ('00000000-0000-7000-8000-0000000a1622', 'complaint_ticket', '00000000-0000-7000-8000-0000000a1632', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1'),
         ('00000000-0000-7000-8000-0000000a1623', 'complaint_ticket', '00000000-0000-7000-8000-0000000a1633', '\x0102', 'openbao-transit:transit:rs-dek-kek:v1');
-- Dua berkas foto keluhan tervalidasi (A19.6; ditulis modul platform di produksi).
INSERT INTO app.stored_file (id, created_by, bucket, object_key, category, owner_account_id, container_type, container_id,
                             mime_type, size_bytes, sha256, validated_at)
  VALUES ('00000000-0000-7000-8000-0000000a1671', '00000000-0000-7000-8000-0000000a1601', 'claim_evidence',
          'files/00000000-0000-7000-8000-0000000a1671', 'complaint_photo', '00000000-0000-7000-8000-0000000a1601',
          'complaint_ticket', '00000000-0000-7000-8000-0000000a1631', 'image/jpeg', 1024, decode(repeat('ab', 32), 'hex'), now()),
         ('00000000-0000-7000-8000-0000000a1672', '00000000-0000-7000-8000-0000000a1601', 'claim_evidence',
          'files/00000000-0000-7000-8000-0000000a1672', 'complaint_photo', '00000000-0000-7000-8000-0000000a1601',
          'complaint_ticket', '00000000-0000-7000-8000-0000000a1631', 'image/png', 2048, decode(repeat('cd', 32), 'hex'), now());
RESET ROLE;

SELECT pg_temp.uji_boleh('A16 rs_api membuat tiket, riwayat versi 1, proyeksi, pesan pasien, dan penerusan', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, created_by, ticket_number, patient_id, category, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1631', '00000000-0000-7000-8000-0000000a1601', 'TK-270301-2HQ8WN',
               '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1621');
     INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1641', '00000000-0000-7000-8000-0000000a1631', 1, NULL, 'new', 'patient',
               '00000000-0000-7000-8000-0000000a1601', '00000000-0000-7000-8000-0000000a16c1');
     INSERT INTO app.complaint_ticket_state (complaint_ticket_id, status, version)
       VALUES ('00000000-0000-7000-8000-0000000a1631', 'new', 1);
     INSERT INTO app.complaint_ticket_message (id, created_by, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1651', '00000000-0000-7000-8000-0000000a1601', '00000000-0000-7000-8000-0000000a1631',
               'patient', '00000000-0000-7000-8000-0000000a1601', decode(repeat('01', 30), 'hex'), false, '00000000-0000-7000-8000-0000000a1621');
     INSERT INTO app.complaint_ticket_forward (id, created_by, complaint_ticket_id, partner_id)
       VALUES ('00000000-0000-7000-8000-0000000a1661', '00000000-0000-7000-8000-0000000a1602', '00000000-0000-7000-8000-0000000a1631',
               '00000000-0000-7000-8000-0000000a16f1')$q$);

SELECT pg_temp.uji_tolak('A16 NEG nomor tiket bukan format TK-YYMMDD-XXXXXX (alfabet tanpa I, L, O, U)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-2HQ8WI', '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1622')$q$,
  '23514', 'ck_complaint_ticket_ticket_number');
SELECT pg_temp.uji_tolak('A16 NEG nomor tiket ganda', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-2HQ8WN', '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1622')$q$,
  '23505', 'uq_complaint_ticket_ticket_number');
SELECT pg_temp.uji_tolak('A16 NEG kategori di luar daftar (US-1103 AC1)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-3HQ8WN', '00000000-0000-7000-8000-0000000a1611', 'refund', '00000000-0000-7000-8000-0000000a1622')$q$,
  '23514', 'ck_complaint_ticket_category');
SELECT pg_temp.uji_tolak('A16 NEG tiket dengan DEK wadah lain (FK komposit data_key_id, id)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-3HQ8WN', '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1623')$q$,
  '23503', 'fk_complaint_ticket_data_key_id_id');
SELECT pg_temp.uji_tolak('A16 NEG tiket untuk pasien yang tidak ada', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-3HQ8WN', '00000000-0000-7000-8000-0000000affff', 'service', '00000000-0000-7000-8000-0000000a1622')$q$,
  '23503', 'fk_complaint_ticket_patient_id');
SELECT pg_temp.uji_tolak('A16 NEG pesanan terkait yang tidak ada (FK patient_order, TD-94)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id, patient_order_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-3HQ8WN', '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1622',
               '00000000-0000-7000-8000-0000000affff')$q$,
  '23503', 'fk_complaint_ticket_patient_order_id_patient_id');
SELECT pg_temp.uji_tolak('A16 NEG pesanan terkait milik pasien lain (FK komposit patient_order_id, patient_id; TD-1042, KU-03)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id, patient_order_id)
       VALUES ('00000000-0000-7000-8000-0000000a1632', 'TK-270301-3HQ8WN', '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1622',
               '00000000-0000-7000-8000-0000000a1692')$q$,
  '23503', 'fk_complaint_ticket_patient_order_id_patient_id');
SELECT pg_temp.uji_tolak('A16 NEG riwayat versi 2 tanpa status asal', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1642', '00000000-0000-7000-8000-0000000a1631', 2, NULL, 'closed', 'rs_admin', '00000000-0000-7000-8000-0000000a16c1')$q$,
  '23514', 'ck_ct_status_event_from_status');
SELECT pg_temp.uji_tolak('A16 NEG riwayat dengan status di luar daftar (tidak ada status Dibuka kembali, KEPUTUSAN-54)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1642', '00000000-0000-7000-8000-0000000a1631', 2, 'new', 'reopened', 'rs_admin', '00000000-0000-7000-8000-0000000a16c1')$q$,
  '23514', 'ck_ct_status_event_to_status');
SELECT pg_temp.uji_tolak('A16 NEG riwayat versi ganda (transisi pertama menang, AB-36)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1642', '00000000-0000-7000-8000-0000000a1631', 1, NULL, 'new', 'patient', '00000000-0000-7000-8000-0000000a16c1')$q$,
  '23505', 'uq_ct_status_event_complaint_ticket_id_version');
SELECT pg_temp.uji_tolak('A16 NEG versi 1 bukan Baru', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1642', '00000000-0000-7000-8000-0000000a1632', 1, NULL, 'closed', 'rs_admin', '00000000-0000-7000-8000-0000000a16c1')$q$,
  '23514', 'ck_ct_status_event_version_new');
SELECT pg_temp.uji_tolak('A16 NEG kembali ke Baru pada versi lanjut', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES ('00000000-0000-7000-8000-0000000a1642', '00000000-0000-7000-8000-0000000a1631', 2, 'closed', 'new', 'rs_admin', '00000000-0000-7000-8000-0000000a16c1')$q$,
  '23514', 'ck_ct_status_event_version_new');
SELECT pg_temp.uji_tolak('A16 NEG proyeksi menyimpang dari riwayat (FK komposit versi dan status)', 'rs_api',
  $q$UPDATE app.complaint_ticket_state SET status = 'closed' WHERE complaint_ticket_id = '00000000-0000-7000-8000-0000000a1631'$q$,
  '23503', 'fk_ct_state_complaint_ticket_id_version_status');
SELECT pg_temp.uji_tolak('A16 NEG pesan pasien ditandai untuk rekanan (KEPUTUSAN-53)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_message (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1652', '00000000-0000-7000-8000-0000000a1631', 'patient', '00000000-0000-7000-8000-0000000a1601',
               decode(repeat('01', 30), 'hex'), true, '00000000-0000-7000-8000-0000000a1621')$q$,
  '23514', 'ck_ct_message_patient_not_partner_visible');
SELECT pg_temp.uji_boleh('A16 catatan Layanan Pelanggan untuk rekanan boleh ditandai terlihat rekanan', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_message (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1653', '00000000-0000-7000-8000-0000000a1631', 'rs_admin', '00000000-0000-7000-8000-0000000a1602',
               decode(repeat('01', 30), 'hex'), true, '00000000-0000-7000-8000-0000000a1621')$q$);
SELECT pg_temp.uji_tolak('A16 NEG pengirim di luar daftar', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_message (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1654', '00000000-0000-7000-8000-0000000a1631', 'partner_admin', '00000000-0000-7000-8000-0000000a1602',
               decode(repeat('01', 30), 'hex'), false, '00000000-0000-7000-8000-0000000a1621')$q$,
  '23514', 'ck_ct_message_author_type');
SELECT pg_temp.uji_tolak('A16 NEG isi pesan bukan amplop terenkripsi v1', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_message (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1655', '00000000-0000-7000-8000-0000000a1631', 'patient', '00000000-0000-7000-8000-0000000a1601',
               'teks polos tanpa amplop sama sekali'::bytea, false, '00000000-0000-7000-8000-0000000a1621')$q$,
  '23514', 'ck_ct_message_body_enc_format');
SELECT pg_temp.uji_tolak('A16 NEG pesan dengan DEK tiket lain (FK komposit data_key_id, complaint_ticket_id)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_message (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id)
       VALUES ('00000000-0000-7000-8000-0000000a1656', '00000000-0000-7000-8000-0000000a1631', 'patient', '00000000-0000-7000-8000-0000000a1601',
               decode(repeat('01', 30), 'hex'), false, '00000000-0000-7000-8000-0000000a1622')$q$,
  '23503', 'fk_ct_message_data_key_id_complaint_ticket_id');
SELECT pg_temp.uji_tolak('A16 NEG penerusan ganda ke rekanan yang sama', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_forward (id, complaint_ticket_id, partner_id)
       VALUES ('00000000-0000-7000-8000-0000000a1662', '00000000-0000-7000-8000-0000000a1631', '00000000-0000-7000-8000-0000000a16f1')$q$,
  '23505', 'uq_ct_forward_complaint_ticket_id_partner_id');
SELECT pg_temp.uji_boleh('A16.5 rs_api melampirkan foto pada pesan pasien (US-1103 AC1)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_attachment (id, created_by, complaint_ticket_message_id, file_id)
       VALUES ('00000000-0000-7000-8000-0000000a1681', '00000000-0000-7000-8000-0000000a1601',
               '00000000-0000-7000-8000-0000000a1651', '00000000-0000-7000-8000-0000000a1671')$q$);
SELECT pg_temp.uji_tolak('A16.5 NEG satu berkas untuk dua lampiran', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_attachment (id, complaint_ticket_message_id, file_id)
       VALUES ('00000000-0000-7000-8000-0000000a1682', '00000000-0000-7000-8000-0000000a1651', '00000000-0000-7000-8000-0000000a1671')$q$,
  '23505', 'uq_ct_attachment_file_id');
SELECT pg_temp.uji_tolak('A16.5 NEG lampiran untuk pesan yang tidak ada', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_attachment (id, complaint_ticket_message_id, file_id)
       VALUES ('00000000-0000-7000-8000-0000000a1682', '00000000-0000-7000-8000-0000000affff', '00000000-0000-7000-8000-0000000a1672')$q$,
  '23503', 'fk_ct_attachment_complaint_ticket_message_id');
SELECT pg_temp.uji_tolak('A16.5 NEG lampiran untuk berkas yang tidak ada', 'rs_api',
  $q$INSERT INTO app.complaint_ticket_attachment (id, complaint_ticket_message_id, file_id)
       VALUES ('00000000-0000-7000-8000-0000000a1682', '00000000-0000-7000-8000-0000000a1651', '00000000-0000-7000-8000-0000000affff')$q$,
  '23503', 'fk_ct_attachment_file_id');
SELECT pg_temp.uji_tolak('A16.5 NEG rs_api UPDATE lampiran (Transaksi, ADR-004)', 'rs_api',
  $q$UPDATE app.complaint_ticket_attachment SET file_id = '00000000-0000-7000-8000-0000000a1672'$q$, '42501',
  'permission denied for table complaint_ticket_attachment');
SELECT pg_temp.uji_tolak('A16.5 NEG pemilik DELETE lampiran ditolak trigger', 'rs_migration',
  $q$DELETE FROM app.complaint_ticket_attachment$q$, '42501',
  '^immutable_violation: DELETE on app\.complaint_ticket_attachment rejected$');
SELECT pg_temp.uji_tolak('A16.5 NEG pemilik TRUNCATE lampiran ditolak trigger', 'rs_migration',
  $q$TRUNCATE app.complaint_ticket_attachment$q$, '42501',
  '^immutable_violation: TRUNCATE on app\.complaint_ticket_attachment rejected$');
SELECT pg_temp.uji_boleh('A16.5 pekerja privasi membaca ID lampiran dan berkasnya', 'rs_privacy_worker_login',
  $q$SELECT id, created_at, complaint_ticket_message_id, file_id FROM app.complaint_ticket_attachment$q$, 1);
SELECT pg_temp.uji_tolak('A16.5 NEG relay audit membaca lampiran', 'rs_audit_relay_login',
  $q$SELECT id FROM app.complaint_ticket_attachment$q$, '42501', 'permission denied for table complaint_ticket_attachment');
SELECT pg_temp.uji_tolak('A16 NEG rs_api UPDATE tiket (Transaksi, ADR-004)', 'rs_api',
  $q$UPDATE app.complaint_ticket SET category = 'other'$q$, '42501', 'permission denied for table complaint_ticket');
SELECT pg_temp.uji_tolak('A16 NEG rs_api DELETE proyeksi (tanpa DELETE, ADR-008)', 'rs_api',
  $q$DELETE FROM app.complaint_ticket_state$q$, '42501', 'permission denied for table complaint_ticket_state');
SELECT pg_temp.uji_tolak('A16 NEG pemilik UPDATE pesan ditolak trigger', 'rs_migration',
  $q$UPDATE app.complaint_ticket_message SET visible_to_partner = false$q$, '42501',
  '^immutable_violation: UPDATE on app\.complaint_ticket_message rejected$');
SELECT pg_temp.uji_tolak('A16 NEG pemilik TRUNCATE penerusan ditolak trigger (tabel yang dirujuk FK ditolak lebih awal oleh PostgreSQL)', 'rs_migration',
  $q$TRUNCATE app.complaint_ticket_forward$q$, '42501', '^immutable_violation: TRUNCATE on app\.complaint_ticket_forward rejected$');
SELECT pg_temp.uji_tolak('A16 NEG pemilik TRUNCATE tiket ditolak (dirujuk FK)', 'rs_migration',
  $q$TRUNCATE app.complaint_ticket$q$, '0A000', 'cannot truncate a table referenced in a foreign key constraint');
SELECT pg_temp.uji_boleh('A16 pekerja privasi membaca kolom ID, FK subjek, dan DEK tiket', 'rs_privacy_worker_login',
  $q$SELECT id, created_at, patient_id, data_key_id FROM app.complaint_ticket$q$, 1);
SELECT pg_temp.uji_tolak('A16 NEG pekerja privasi membaca isi pesan terenkripsi', 'rs_privacy_worker_login',
  $q$SELECT body_enc FROM app.complaint_ticket_message$q$, '42501', 'permission denied for table complaint_ticket_message');
SELECT pg_temp.uji_tolak('A16 NEG pekerja privasi membaca nomor tiket', 'rs_privacy_worker_login',
  $q$SELECT ticket_number FROM app.complaint_ticket$q$, '42501', 'permission denied for table complaint_ticket');
SELECT pg_temp.uji_tolak('A16 NEG relay audit membaca pesan', 'rs_audit_relay_login',
  $q$SELECT id FROM app.complaint_ticket_message$q$, '42501', 'permission denied for table complaint_ticket_message');
SELECT pg_temp.uji_boleh('A16 rs_api membuat tiket dengan pesanan terkait milik pasien yang sama (TD-1042; di akhir agar hitungan baris di atas tetap)', 'rs_api',
  $q$INSERT INTO app.complaint_ticket (id, ticket_number, patient_id, category, data_key_id, patient_order_id)
       VALUES ('00000000-0000-7000-8000-0000000a1633', 'TK-270301-4HQ8WN', '00000000-0000-7000-8000-0000000a1611', 'service', '00000000-0000-7000-8000-0000000a1623',
               '00000000-0000-7000-8000-0000000a1691')$q$, 1);
ROLLBACK;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.complaint_ticket) OR EXISTS (SELECT 1 FROM app.complaint_ticket_message)
     OR EXISTS (SELECT 1 FROM app.complaint_ticket_forward) OR EXISTS (SELECT 1 FROM app.complaint_ticket_attachment)
     OR EXISTS (SELECT 1 FROM app.account) THEN
    RAISE EXCEPTION 'GAGAL pembersihan tabel-app-a16: data uji tersisa';
  END IF;
  RAISE NOTICE 'LULUS pembersihan tabel-app-a16: tidak ada data uji tersisa (ROLLBACK)';
END $$;
