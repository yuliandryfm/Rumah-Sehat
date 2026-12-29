-- db/test/tabel-app-a8-pengisian-pb01.sql: test migrasi pengisian (backfill) 20261228620000 (TD-1608) terhadap "data
-- sebelum migrasi" dengan pola TD-2806 (pg_temp.uji_pengisian, docs/coding-standards.md §7.6). Didahului
-- db/test/lib.sql; dijalankan superuser setelah semua migrasi. Satu transaksi yang di-ROLLBACK. Data sintetis.
--
-- Blok yang diuji adalah pernyataan berkas migrasi itu sendiri (di antara penanda pengisian-pb01), diteruskan
-- scripts/db-migrations-check.sh sebagai variabel psql:
-- blok-migrasi: pengisian_pb01 db/migrations/app/20261228620000_ordering_registration_pb01_snapshot.sql pengisian-pb01
--
-- Keadaan sebelum migrasi dibangun dengan fixture baru (harga terkunci tanpa salinan PB-01), bukan dengan menghapus
-- baris tabel T: database test kosong saat migrasi diterapkan, jadi pengisian waktu itu tidak menyentuh apa pun.
-- Aturan yang dibuktikan (AB-17, US-812 AC2, ADR-004): salinan = baris PB-01 lingkup jenis pesanan yang berlaku pada
-- created_at harga terkunci (bukan nilai sekarang, bukan nilai mendatang, bukan baris terhapus lunak); hanya pesanan
-- clinic_registration/lab_registration; tanpa nilai berlaku = tanpa salinan; salinan yang sudah ada tidak digandakan
-- atau diubah; bentuk baris (created_at = created_at harga terkunci, created_by NULL, ID UUIDv7); idempoten.

BEGIN;
-- Fixture (superuser, session_replication_role = replica: FK ke katalog harga dan trigger no-backdate
-- business_parameter tidak relevan bagi pengisian; CHECK tetap berlaku).
-- Pesanan: K1, K2, K4, K7 pendaftaran klinik; B3, B5 pendaftaran lab; S6 konsultasi.
-- PB-01 riwayat: klinik 6 jam (2020-01-01), klinik 48 jam (2021-01-01, terhapus lunak), lab 12 jam (2020-06-01),
-- konsultasi 2 jam (2020-01-01), lab 36 jam mulai 10 hari lagi (mendatang). Nilai bawaan migrasi 20261210810000
-- (24 jam, berlaku sejak migrasi diterapkan) juga ada.
SET LOCAL session_replication_role = replica;
INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a8b01', 'patient', 'pasien', 'sub-a8b-pengisian', 'a8b-pengisian@contoh.invalid', 'active', now());
INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) VALUES
  ('00000000-0000-7000-8000-0000000a8b02', '00000000-0000-7000-8000-0000000a8b01', 'normal', now());
INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) VALUES
  ('00000000-0000-7000-8000-0000000a8b03', '00000000-0000-7000-8000-0000000a8b02', true, 'Pasien Pengisian Sintetis', DATE '1990-01-01', 'female');
INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at) VALUES
  ('00000000-0000-7000-8000-0000000a8b11', 'PT Klinik Pengisian Sintetis', 'Klinik Pengisian', 'clinic', 'Jl. Uji 8', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now());
INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id)
SELECT o.id, '00000000-0000-7000-8000-0000000a8b01', o.nomor, o.jenis, '00000000-0000-7000-8000-0000000a8b02',
       '00000000-0000-7000-8000-0000000a8b03', '00000000-0000-7000-8000-0000000a8b11', gen_random_uuid()
  FROM (VALUES ('00000000-0000-7000-8000-0000000a8b21'::uuid, 'RS-200601-A8B001', 'clinic_registration'),
               ('00000000-0000-7000-8000-0000000a8b22'::uuid, 'RS-210601-A8B002', 'clinic_registration'),
               ('00000000-0000-7000-8000-0000000a8b23'::uuid, 'RS-200701-A8B003', 'lab_registration'),
               ('00000000-0000-7000-8000-0000000a8b24'::uuid, 'RS-190101-A8B004', 'clinic_registration'),
               ('00000000-0000-7000-8000-0000000a8b25'::uuid, 'RS-261228-A8B005', 'lab_registration'),
               ('00000000-0000-7000-8000-0000000a8b26'::uuid, 'RS-200601-A8B006', 'consultation'),
               ('00000000-0000-7000-8000-0000000a8b27'::uuid, 'RS-200601-A8B007', 'clinic_registration')) AS o(id, nomor, jenis);
INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from, deleted_at, delete_reason) VALUES
  ('00000000-0000-7000-8000-0000000a8b31', 'pb_01', 'clinic_registration', 6, 'hour', TIMESTAMPTZ '2020-01-01 00:00+07', NULL, NULL),
  ('00000000-0000-7000-8000-0000000a8b32', 'pb_01', 'clinic_registration', 48, 'hour', TIMESTAMPTZ '2021-01-01 00:00+07', TIMESTAMPTZ '2021-02-01 00:00+07', 'Uji batal'),
  ('00000000-0000-7000-8000-0000000a8b33', 'pb_01', 'lab_registration', 12, 'hour', TIMESTAMPTZ '2020-06-01 00:00+07', NULL, NULL),
  ('00000000-0000-7000-8000-0000000a8b34', 'pb_01', 'consultation', 2, 'hour', TIMESTAMPTZ '2020-01-01 00:00+07', NULL, NULL),
  ('00000000-0000-7000-8000-0000000a8b35', 'pb_01', 'lab_registration', 36, 'hour', now() + interval '10 days', NULL, NULL);
-- Harga terkunci L1-L7 untuk pesanan K1..K7 (L6 konsultasi bersumber tarif konsultasi, sisanya harga rekanan).
INSERT INTO app.order_price_lock (id, created_at, created_by, patient_order_id, partner_service_price_id, consultation_rate_id,
       default_margin_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr,
       service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, transaction_fee_idr,
       expected_partner_share_idr, total_idr)
SELECT l.id, l.dikunci, '00000000-0000-7000-8000-0000000a8b01', l.pesanan,
       CASE WHEN l.konsultasi THEN NULL ELSE '00000000-0000-7000-8000-0000000a8b61'::uuid END,
       CASE WHEN l.konsultasi THEN '00000000-0000-7000-8000-0000000a8b62'::uuid END,
       '00000000-0000-7000-8000-0000000a8b63', 'percent', 0, 100000, 0, 100000, 0,
       '00000000-0000-7000-8000-0000000a8b64', 'VIRTUAL_ACCOUNT_A8B', 0, 100000, 100000
  FROM (VALUES ('00000000-0000-7000-8000-0000000a8b41'::uuid, '00000000-0000-7000-8000-0000000a8b21'::uuid, TIMESTAMPTZ '2020-06-01 10:00+07', false),
               ('00000000-0000-7000-8000-0000000a8b42'::uuid, '00000000-0000-7000-8000-0000000a8b22'::uuid, TIMESTAMPTZ '2021-06-01 10:00+07', false),
               ('00000000-0000-7000-8000-0000000a8b43'::uuid, '00000000-0000-7000-8000-0000000a8b23'::uuid, TIMESTAMPTZ '2020-07-01 10:00+07', false),
               ('00000000-0000-7000-8000-0000000a8b44'::uuid, '00000000-0000-7000-8000-0000000a8b24'::uuid, TIMESTAMPTZ '2019-01-01 10:00+07', false),
               ('00000000-0000-7000-8000-0000000a8b45'::uuid, '00000000-0000-7000-8000-0000000a8b25'::uuid, now(), false),
               ('00000000-0000-7000-8000-0000000a8b46'::uuid, '00000000-0000-7000-8000-0000000a8b26'::uuid, TIMESTAMPTZ '2020-06-01 10:00+07', true),
               ('00000000-0000-7000-8000-0000000a8b47'::uuid, '00000000-0000-7000-8000-0000000a8b27'::uuid, TIMESTAMPTZ '2020-06-01 10:00+07', false))
       AS l(id, pesanan, dikunci, konsultasi);
SET LOCAL session_replication_role = origin;
-- L7 sudah membawa salinan dari jalur pembayaran (sengaja nilai bawaan 24 jam, beda dari yang akan dipilih pengisian).
INSERT INTO app.order_parameter_snapshot (id, created_at, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit)
SELECT '00000000-0000-7000-8000-0000000a8b51', TIMESTAMPTZ '2020-06-01 10:00+07', '00000000-0000-7000-8000-0000000a8b47',
       b.id, b.param_code, b.scope_key, b.value_number, b.unit
  FROM app.business_parameter b WHERE b.id = '01a26051-d051-717b-8490-d51b673efb81';

-- Pemeriksa hasil pengisian (temuan kosong = sesuai harapan). Harapan ditulis tangan, bukan dihitung ulang dengan
-- kueri yang sama dengan migrasi: L1 dan L2 -> klinik 6 jam (L2 tidak memakai baris 2021 yang terhapus lunak), L3 ->
-- lab 12 jam, L5 -> nilai bawaan lab 24 jam (bukan nilai mendatang), L7 -> salinan semula; L4 (sebelum ada PB-01)
-- dan L6 (konsultasi) tanpa salinan.
CREATE FUNCTION pg_temp.periksa_pb01(p_l7 uuid) RETURNS SETOF text
LANGUAGE sql AS $f$
  WITH harap(lock_id, param_id) AS (
         VALUES ('00000000-0000-7000-8000-0000000a8b41'::uuid, '00000000-0000-7000-8000-0000000a8b31'::uuid),
                ('00000000-0000-7000-8000-0000000a8b42', '00000000-0000-7000-8000-0000000a8b31'),
                ('00000000-0000-7000-8000-0000000a8b43', '00000000-0000-7000-8000-0000000a8b33'),
                ('00000000-0000-7000-8000-0000000a8b45', '01a26051-d052-75cb-829b-34d95e8b482e'),
                ('00000000-0000-7000-8000-0000000a8b47', p_l7)),
       nyata AS (
         SELECT s.*, l.created_at AS dikunci
           FROM app.order_parameter_snapshot s JOIN app.order_price_lock l ON l.id = s.order_price_lock_id
          WHERE l.created_by = '00000000-0000-7000-8000-0000000a8b01')
  SELECT format('salinan kurang: harga %s parameter %s', h.lock_id, h.param_id)
    FROM harap h WHERE NOT EXISTS (SELECT 1 FROM nyata n WHERE n.order_price_lock_id = h.lock_id AND n.business_parameter_id = h.param_id)
  UNION ALL
  SELECT format('salinan lebih: harga %s parameter %s nilai %s', n.order_price_lock_id, n.business_parameter_id, n.value_number)
    FROM nyata n WHERE NOT EXISTS (SELECT 1 FROM harap h WHERE h.lock_id = n.order_price_lock_id AND h.param_id = n.business_parameter_id)
  UNION ALL
  SELECT format('bentuk salinan harga %s: created_at %s (harga dikunci %s), created_by %s, versi UUID %s, param %s',
                n.order_price_lock_id, n.created_at, n.dikunci, n.created_by, uuid_extract_version(n.id), n.param_code)
    FROM nyata n
   WHERE n.id <> '00000000-0000-7000-8000-0000000a8b51'
     AND (n.created_at <> n.dikunci OR n.created_by IS NOT NULL OR uuid_extract_version(n.id) IS DISTINCT FROM 7 OR n.param_code <> 'pb_01')
$f$;

-- 1. Pengisian dari keadaan sebelum migrasi: 4 salinan baru (L1, L2, L3, L5), putaran kedua 0 baris, L7 tetap.
SELECT pg_temp.uji_nol('A8 TD-1608 TD-2806: pengisian PB-01 menyalin nilai yang berlaku saat harga dikunci, sekali, idempoten',
  ARRAY(SELECT pg_temp.uji_pengisian(:'pengisian_pb01', 'rs_migration',
                                     $q$SELECT pg_temp.periksa_pb01('01a26051-d051-717b-8490-d51b673efb81')$q$, 4)));

-- 2. Demonstrasi langkah "sebelum": keadaan lama dibangun ulang dengan menyingkirkan salinan L7 (tabel T berpenolak,
-- jadi replica tidak terhindarkan untuk langkah ini saja). L7 lalu ikut diisi dengan nilai klinik 6 jam (2020).
SELECT pg_temp.uji_nol('A8 TD-2806: langkah sebelum membangun ulang keadaan lama, pengisian mengisi L7 dari riwayat',
  ARRAY(SELECT pg_temp.uji_pengisian(:'pengisian_pb01', 'rs_migration',
                                     $q$SELECT pg_temp.periksa_pb01('00000000-0000-7000-8000-0000000a8b31')$q$, 5,
                                     $q$SET LOCAL session_replication_role = replica;
                                        DELETE FROM app.order_parameter_snapshot WHERE id = '00000000-0000-7000-8000-0000000a8b51';
                                        SET LOCAL session_replication_role = origin$q$)));
SELECT pg_temp.uji_nol('A8 TD-2806: semua perubahan uji_pengisian dibatalkan (salinan L7 semula kembali, tanpa salinan baru)',
  ARRAY(SELECT format('salinan fixture sesudah uji: %s (diharapkan hanya L7 semula)', string_agg(s.id::text, ','))
          FROM app.order_parameter_snapshot s JOIN app.order_price_lock l ON l.id = s.order_price_lock_id
         WHERE l.created_by = '00000000-0000-7000-8000-0000000a8b01'
        HAVING string_agg(s.id::text, ',') IS DISTINCT FROM '00000000-0000-7000-8000-0000000a8b51'));

-- 3. Test negatif pemeriksa: blok yang dirusak wajib menghasilkan temuan (bukti pemeriksa membedakan).
SELECT pg_temp.uji_harap_temuan('A8 NEG TD-2806: pengisian memakai nilai sekarang, bukan saat harga dikunci',
  ARRAY(SELECT pg_temp.uji_pengisian(pg_temp.uji_ganti(:'pengisian_pb01', 'p.effective_from <= l.created_at', 'p.effective_from <= now()'),
                                     'rs_migration', $q$SELECT pg_temp.periksa_pb01('01a26051-d051-717b-8490-d51b673efb81')$q$, 4)),
  'salinan kurang: harga 00000000-0000-7000-8000-0000000a8b41');
SELECT pg_temp.uji_harap_temuan('A8 NEG TD-2806: pengisian memakai baris PB-01 yang terhapus lunak',
  ARRAY(SELECT pg_temp.uji_pengisian(pg_temp.uji_ganti(:'pengisian_pb01', ' AND p.deleted_at IS NULL', ''),
                                     'rs_migration', $q$SELECT pg_temp.periksa_pb01('01a26051-d051-717b-8490-d51b673efb81')$q$, 4)),
  'salinan lebih: harga 00000000-0000-7000-8000-0000000a8b42 parameter 00000000-0000-7000-8000-0000000a8b32');
SELECT pg_temp.uji_harap_temuan('A8 NEG TD-2806: pengisian tanpa batas jenis pesanan',
  ARRAY(SELECT pg_temp.uji_pengisian(pg_temp.uji_ganti(:'pengisian_pb01', 'o.order_kind IN (''clinic_registration'', ''lab_registration'')', 'true'),
                                     'rs_migration', $q$SELECT pg_temp.periksa_pb01('01a26051-d051-717b-8490-d51b673efb81')$q$, 4)),
  'salinan lebih: harga 00000000-0000-7000-8000-0000000a8b46');
-- Penjaga generik uji_pengisian sendiri: jumlah baris putaran pertama dan idempotensi.
CREATE TEMP TABLE uji_isi_a8 (n integer) ON COMMIT DROP;
SELECT pg_temp.uji_harap_temuan('A8 NEG TD-2806: uji_pengisian menangkap pengisian yang tidak idempoten',
  ARRAY(SELECT pg_temp.uji_pengisian('INSERT INTO pg_temp.uji_isi_a8 VALUES (1)', current_user, 'SELECT NULL::text WHERE false', 1)),
  '^putaran kedua mengenai 1 baris \(tidak idempoten\)$');
SELECT pg_temp.uji_harap_temuan('A8 NEG TD-2806: uji_pengisian menangkap jumlah baris putaran pertama yang salah',
  ARRAY(SELECT pg_temp.uji_pengisian(:'pengisian_pb01', 'rs_migration',
                                     $q$SELECT pg_temp.periksa_pb01('01a26051-d051-717b-8490-d51b673efb81')$q$, 3)),
  '^putaran pertama mengenai 4 baris \(diharapkan 3\)$');
SELECT pg_temp.uji_nol('A8 TD-2806: uji_pengisian membatalkan perubahannya (tabel uji kosong)',
  ARRAY(SELECT format('baris tersisa: %s', count(*)) FROM pg_temp.uji_isi_a8 HAVING count(*) <> 0));
ROLLBACK;
