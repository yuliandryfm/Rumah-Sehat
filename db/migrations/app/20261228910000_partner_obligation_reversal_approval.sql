-- db/migrations/app/20261228910000_partner_obligation_reversal_approval.sql
-- TD-1800 sisa, TD-2740, TD-2780 butir 2 dan 3: pembalikan kewajiban rekanan yang sudah Selesai lewat persetujuan dua
-- orang dan penerbitan kewajiban pengganti satu kali (keputusan owner [USER] Telegram 2026-12-28, P1 dan P2, menggantikan
-- bagian "ditolak sampai diputuskan" KEPUTUSAN-3862). Modul pembayaran. DD A14.11-A14.13; ADR-004 (koreksi lewat baris
-- baru), ADR-015 butir 6.
--
-- Isi (urutan berkas; tabel panas `partner_obligation` dikunci lebih dulu, review DBA N2):
-- 1. `partner_obligation`:
--    - `partner_obligation_reversal_request_id uuid NULL`: baris pembalik atas kewajiban Selesai wajib merujuk pengajuan
--      yang disetujui untuk kewajiban itu (FK komposit (pengajuan, kewajiban asal) -> pengajuan (id,
--      partner_obligation_id), dipasang di butir 4; CHECK hanya pada baris pembalik; penjaga
--      `ck_partner_obligation_reversal_approved`). Kewajiban Terbuka tetap dapat dibalik langsung tanpa pengajuan.
--    - `reissues_partner_obligation_id uuid NULL`: kewajiban pengganti merujuk kewajiban terbitan pertama yang sudah
--      dibalik, refund, rekanan, dan kelompok penanggung sama (`ck_partner_obligation_reissue_reversed`); paling banyak
--      satu pengganti per kewajiban yang dibalik (UQ parsial baru `uqp_partner_obligation_reissues_partner_obligation_id`)
--      dan penerbitan ulang tepat SATU kali per refund dan rekanan: pengganti tidak dapat diganti lagi
--      (`ck_partner_obligation_reissue_once`; keputusan owner 2026-12-28 "satu kali", review DBA N4). Pengganti punya
--      riwayat status sendiri, dapat dilunasi atau dibalik (Terbuka: Keuangan; Selesai: pengajuan + persetujuan).
--    - UQ parsial `uqp_partner_obligation_refund_id_partner_id` (TD-2780 butir 2) diganti: hanya untuk kewajiban terbitan
--      pertama (`reverses_partner_obligation_id IS NULL AND reissues_partner_obligation_id IS NULL`). Bersama penjaga dan
--      UQ pengganti, paling banyak satu kewajiban hidup per refund dan rekanan. Index biasa baru
--      `ix_partner_obligation_refund_id_partner_id` melayani pencarian penjaga atas semua baris refund dan rekanan (N1).
-- 2. `fn_partner_obligation_guard` ditulis ulang (CREATE OR REPLACE, KEPUTUSAN-158): cabang pembalik kini menerima
--    kewajiban Selesai bila merujuk pengajuan yang disetujui; cabang pengganti baru (sekali); penerbitan tanpa rujukan
--    pengganti sesudah dibalik tetap ditolak `ck_partner_obligation_reissue_after_reversal`.
--    `fn_partner_obligation_status_chain` tidak berubah (kewajiban yang sudah dibalik tetap tidak dapat berubah status).
-- 3. `partner_obligation_reversal_request` (T, alias po_rev_req): pengajuan pembalikan kewajiban Selesai oleh Keuangan
--    beserta alasan. Alasan teks bebas (dapat memuat nama orang) disegel di aplikasi dengan DEK wadah `status_note` satu
--    pengajuan (`container_id` = ID pengajuan; pola permintaan verifikasi identitas, DD §0.7 "entitas tanpa wadah
--    sendiri"); FK komposit wadah (DD §0.2). Pengajuan menyimpan versi status Selesai (FK komposit ke riwayat status,
--    sehingga hanya kewajiban asal yang benar-benar Selesai yang dapat diajukan). Penjaga `fn_po_rev_req_guard` mengunci
--    proyeksi kewajiban (`partner_obligation_state FOR UPDATE`, urutan kunci sama dengan pelunasan dan pembalik) lalu
--    menuntut: status terkini Selesai pada versi yang disimpan, belum dibalik, tidak ada pengajuan lain yang menunggu,
--    belum ada pengajuan yang disetujui (`ck_po_rev_req_none_approved`, N3), dan pengaju punya sub-peran Keuangan aktif.
--    `partner_obligation_reversal_decision` (T, alias po_rev_dec): keputusan orang kedua. Satu keputusan per pengajuan
--    (UQ, keputusan pertama menang); pemutus bukan pengaju (FK komposit (pengajuan, pengaju) + CHECK, pola US-1925
--    `corporate_order_manual_closure_decision`); penjaga `fn_po_rev_dec_guard` menuntut pemutus punya sub-peran Super
--    Admin aktif dan, untuk `approved`, mengunci proyeksi kewajiban lewat pengajuannya lalu menuntut kewajiban masih
--    Selesai dan belum dibalik (`ck_po_rev_dec_obligation_settled`, N3). Status pengajuan diturunkan dari keputusannya
--    (tanpa UPDATE; ADR-004).
-- 4. FK komposit `fk_partner_obligation_reversal_request` (butir 1) sesudah tabel pengajuan ada.
--
-- Kunci (§11.3; pola 20261227300000): berkas berjalan dalam satu transaksi sqlx; SETIAP kunci di bawah ditahan sampai
-- COMMIT, bukan sesaat.
-- - ALTER TABLE partner_obligation ADD COLUMN (NULL, tanpa nilai bawaan) + CHECK + FK ke dirinya sendiri: ACCESS
--   EXCLUSIVE, diambil pertama (tabel paling panas di berkas ini), tanpa penulisan ulang; pemeriksaan baris lama sepele
--   karena kedua kolom baru NULL di semua baris (FK MATCH SIMPLE tidak memeriksa NULL).
-- - DROP INDEX + CREATE UNIQUE INDEX + CREATE INDEX (bukan CONCURRENTLY) atas partner_obligation: ACCESS EXCLUSIVE sudah
--   dipegang; tidak ada jendela tanpa UQ karena DROP dan CREATE di transaksi yang sama.
-- - CREATE OR REPLACE FUNCTION: tanpa kunci tabel; trigger, pemilik, SECURITY INVOKER, dan REVOKE PUBLIC tetap.
-- - CREATE TABLE baru dengan REFERENCES: SHARE ROW EXCLUSIVE pada tabel rujukan (`account`, `data_key`,
--   `partner_obligation_status_event`) sampai COMMIT; selama itu INSERT/UPDATE/DELETE ke tabel tersebut (termasuk
--   `account` dan `data_key` yang panas) menunggu. Diambil sesudah kunci partner_obligation sehingga jendelanya hanya
--   sisa berkas (pembuatan tabel kosong, tanpa pemindaian).
-- - ADD CONSTRAINT FK butir 4: SHARE ROW EXCLUSIVE pada tabel pengajuan baru (kosong).
-- Risiko yang diterima pra-go-live (review DBA N2): tabel kewajiban rekanan masih kecil dan lalu lintas tulis `account`/
-- `data_key` rendah. Sesudah go-live pola penggantinya: CREATE UNIQUE INDEX CONCURRENTLY di berkas tersendiri lalu DROP
-- INDEX CONCURRENTLY yang lama, dan tabel baru ber-FK ke tabel panas dibuat di berkas terpisah pada jam sepi.
-- lock_timeout 5 detik membatalkan migrasi daripada menahan antrean tulis.
--
-- Hak: kedua tabel T rs_app S, I dengan trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95); pekerja privasi hanya
-- SELECT (id, data_key_id) pengajuan (shred lewat DEK). Kolom baru partner_obligation mengikuti hak tabel (S, I).
--
-- Batas waktu persetujuan dan pemberitahuan ke rekanan `[TIDAK DIKETAHUI]` (pertanyaan owner); bawaan aman: pengajuan
-- menunggu tanpa batas waktu dan tidak ada pemberitahuan otomatis. Jurnal pembalik menunggu posting jurnal (TD-2660).
--
-- Modul kritis T1 (pembayaran dan kewajiban rekanan ADR-015, file migrasi ADR-008, enkripsi ADR-013): review DBA dan
-- keamanan. Maju saja (ADR-019).
-- Sumber: DD §0.2, §0.7, A14.11-A14.13; docs/05-physical-schema.md §11.2, §11.3; ADR-004; ADR-015 butir 6; TD-1800;
-- TD-2740; TD-2780; KEPUTUSAN-3860, KEPUTUSAN-3861, KEPUTUSAN-3862 (sebagian diganti keputusan owner P1, P2).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261228910000) THEN
    RAISE EXCEPTION 'migration order: version 20261228910000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 1. partner_obligation: kolom rujukan pengajuan (FK-nya di butir 4, sesudah tabel pengajuan ada) dan rujukan pengganti.
-- Kunci ACCESS EXCLUSIVE tabel panas ini diambil lebih dulu, sebelum kunci SHARE ROW EXCLUSIVE atas account/data_key.
ALTER TABLE app.partner_obligation
  ADD COLUMN partner_obligation_reversal_request_id uuid NULL,
  ADD COLUMN reissues_partner_obligation_id uuid NULL,
  ADD CONSTRAINT fk_partner_obligation_reissues_partner_obligation_id
    FOREIGN KEY (reissues_partner_obligation_id) REFERENCES app.partner_obligation (id),
  ADD CONSTRAINT ck_partner_obligation_reversal_request_on_reversal CHECK (
    partner_obligation_reversal_request_id IS NULL OR reverses_partner_obligation_id IS NOT NULL),
  ADD CONSTRAINT ck_partner_obligation_reissue_not_reversal CHECK (
    reissues_partner_obligation_id IS NULL OR reverses_partner_obligation_id IS NULL),
  ADD CONSTRAINT ck_partner_obligation_not_self_reissue CHECK (reissues_partner_obligation_id IS DISTINCT FROM id);

-- TD-2780 butir 2: UQ terbitan pertama per rekanan per refund; satu pengganti per kewajiban yang dibalik; satu pembalik
-- per pengajuan (juga pelayan FK).
DROP INDEX app.uqp_partner_obligation_refund_id_partner_id;
CREATE UNIQUE INDEX uqp_partner_obligation_refund_id_partner_id
  ON app.partner_obligation (refund_id, partner_id)
  WHERE reverses_partner_obligation_id IS NULL AND reissues_partner_obligation_id IS NULL;
CREATE UNIQUE INDEX uqp_partner_obligation_reissues_partner_obligation_id
  ON app.partner_obligation (reissues_partner_obligation_id) WHERE reissues_partner_obligation_id IS NOT NULL;
CREATE UNIQUE INDEX uqp_partner_obligation_reversal_request_id
  ON app.partner_obligation (partner_obligation_reversal_request_id)
  WHERE partner_obligation_reversal_request_id IS NOT NULL;
-- Pelayan pencarian penjaga `ck_partner_obligation_reissue_after_reversal` atas semua baris refund dan rekanan (UQ
-- parsial di atas tidak dapat dipakai karena predikatnya; review DBA N1).
CREATE INDEX ix_partner_obligation_refund_id_partner_id ON app.partner_obligation (refund_id, partner_id);

-- 2. Penjaga kewajiban rekanan (butir 2 kepala berkas). Badan plpgsql baru diresolusi saat dijalankan, sehingga rujukan ke
-- tabel pengajuan/keputusan (dibuat di butir 3) aman.
CREATE OR REPLACE FUNCTION app.fn_partner_obligation_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_partner_total bigint;
  v_locked uuid;
BEGIN
  IF NEW.reverses_partner_obligation_id IS NOT NULL THEN
    IF NOT EXISTS (
         SELECT 1 FROM app.partner_obligation o
          WHERE o.id = NEW.reverses_partner_obligation_id AND o.reverses_partner_obligation_id IS NULL
            AND o.refund_id = NEW.refund_id AND o.partner_id = NEW.partner_id
            AND o.liability_group = NEW.liability_group AND o.amount_idr = NEW.amount_idr) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reversal_matches',
        MESSAGE = 'ck_partner_obligation_reversal_matches: a reversal copies an original obligation that is not itself a reversal';
    END IF;
    -- Kunci proyeksi kewajiban asal dulu; pemeriksaan sesudahnya melihat pelunasan atau keputusan yang baru di-commit.
    SELECT s.partner_obligation_id INTO v_locked
      FROM app.partner_obligation_state s
     WHERE s.partner_obligation_id = NEW.reverses_partner_obligation_id
       FOR UPDATE;
    IF v_locked IS NULL THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reversal_open',
        MESSAGE = 'ck_partner_obligation_reversal_open: only an obligation with a status can be reversed';
    END IF;
    IF EXISTS (SELECT 1 FROM app.partner_obligation_status_event e
                WHERE e.partner_obligation_id = NEW.reverses_partner_obligation_id AND e.to_status <> 'open')
       AND (NEW.partner_obligation_reversal_request_id IS NULL
            OR NOT EXISTS (SELECT 1 FROM app.partner_obligation_reversal_decision d
                            WHERE d.partner_obligation_reversal_request_id = NEW.partner_obligation_reversal_request_id
                              AND d.decision = 'approved')) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reversal_approved',
        MESSAGE = 'ck_partner_obligation_reversal_approved: a settled obligation is reversed only with an approved reversal request';
    END IF;
    RETURN NEW;
  END IF;
  IF NEW.reissues_partner_obligation_id IS NOT NULL THEN
    -- Pengganti hanya atas kewajiban asal yang sudah dibalik, refund, rekanan, dan kelompok penanggung sama. Pengganti
    -- bersamaan berurutan di kunci proyeksi kewajiban yang dibalik; UQ parsial tetap penjaga konkurensi.
    PERFORM 1 FROM app.partner_obligation_state s
      WHERE s.partner_obligation_id = NEW.reissues_partner_obligation_id FOR UPDATE;
    IF NOT EXISTS (
         SELECT 1 FROM app.partner_obligation o
          WHERE o.id = NEW.reissues_partner_obligation_id AND o.reverses_partner_obligation_id IS NULL
            AND o.refund_id = NEW.refund_id AND o.partner_id = NEW.partner_id
            AND o.liability_group = NEW.liability_group
            AND EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = o.id)) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reissue_reversed',
        MESSAGE = 'ck_partner_obligation_reissue_reversed: a replacement references a reversed original obligation of the same refund and partner';
    END IF;
    -- Penerbitan ulang tepat satu kali per refund dan rekanan (keputusan owner 2026-12-28, review DBA N4): yang diganti
    -- harus kewajiban terbitan pertama. Pengganti yang dibalik tidak dapat diganti lagi.
    IF EXISTS (SELECT 1 FROM app.partner_obligation o
                WHERE o.id = NEW.reissues_partner_obligation_id AND o.reissues_partner_obligation_id IS NOT NULL) THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reissue_once',
        MESSAGE = 'ck_partner_obligation_reissue_once: only a first-issue obligation can be replaced; a replacement is never replaced again';
    END IF;
  ELSIF EXISTS (
       SELECT 1 FROM app.partner_obligation o
        WHERE o.refund_id = NEW.refund_id AND o.partner_id = NEW.partner_id AND o.reverses_partner_obligation_id IS NULL
          AND EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = o.id)) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_reissue_after_reversal',
      MESSAGE = 'ck_partner_obligation_reissue_after_reversal: after a reversal a new obligation must reference the reversed one as its replacement';
  END IF;
  IF NOT EXISTS (
       SELECT 1 FROM app.refund r JOIN app.patient_order o ON o.id = r.patient_order_id
        WHERE r.id = NEW.refund_id AND o.partner_id = NEW.partner_id AND NEW.amount_idr <= r.amount_idr) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_matches_refund',
      MESSAGE = 'ck_partner_obligation_matches_refund: the obligation belongs to the order partner and cannot exceed the refund';
  END IF;
  IF NEW.liability_group = 'patient_cancellation' THEN
    SELECT l.service_partner_total_idr INTO v_partner_total
      FROM app.refund r
      JOIN app.payment_attempt a ON a.id = r.payment_attempt_id
      JOIN app.order_price_lock l ON l.id = a.order_price_lock_id
     WHERE r.id = NEW.refund_id;
    IF v_partner_total IS NULL OR NEW.amount_idr > v_partner_total THEN
      RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_partner_obligation_partner_price',
        MESSAGE = 'ck_partner_obligation_partner_price: a patient cancellation obligation cannot exceed the locked partner price';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
COMMENT ON FUNCTION app.fn_partner_obligation_guard() IS
  'Kewajiban rekanan: rekanan pesanan, tidak melebihi nominal refund dan (pembatalan pasien) harga rekanan terkunci; pembalik menyalin kewajiban asal di bawah kunci proyeksinya, kewajiban Selesai hanya dengan pengajuan yang disetujui; sesudah dibalik hanya satu pengganti yang merujuk kewajiban terbitan pertama yang dibalik, pengganti tidak diganti lagi (AB-34, ADR-004, TD-1800, owner P1/P2 2026-12-28)';

-- 3. partner_obligation_reversal_request (T).
CREATE TABLE app.partner_obligation_reversal_request (
  id                    uuid        NOT NULL,
  created_at            timestamptz NOT NULL DEFAULT now(),
  requested_by          uuid        NOT NULL,
  partner_obligation_id uuid        NOT NULL,
  from_status           text        NOT NULL,
  from_version          integer     NOT NULL,
  reason_enc            bytea       NOT NULL,
  data_key_id           uuid        NOT NULL,
  CONSTRAINT pk_partner_obligation_reversal_request PRIMARY KEY (id),
  CONSTRAINT fk_po_rev_req_requested_by FOREIGN KEY (requested_by) REFERENCES app.account (id),
  -- Status Selesai benar-benar pernah menjadi status kewajiban itu pada versi itu (baris pembalik tanpa riwayat).
  CONSTRAINT fk_po_rev_req_obligation_version_status
    FOREIGN KEY (partner_obligation_id, from_version, from_status)
    REFERENCES app.partner_obligation_status_event (partner_obligation_id, version, to_status),
  -- DEK milik wadah pengajuan ini (DD §0.2 FK komposit wadah); satu DEK satu pengajuan.
  CONSTRAINT fk_po_rev_req_data_key_id_id FOREIGN KEY (data_key_id, id) REFERENCES app.data_key (id, container_id),
  CONSTRAINT uq_po_rev_req_data_key_id UNIQUE (data_key_id),
  -- Sasaran FK komposit keputusan (pemisahan tugas) dan baris pembalik (pengajuan milik kewajiban yang dibalik).
  CONSTRAINT uq_po_rev_req_id_requested_by UNIQUE (id, requested_by),
  CONSTRAINT uq_po_rev_req_id_partner_obligation_id UNIQUE (id, partner_obligation_id),
  CONSTRAINT ck_po_rev_req_from_status CHECK (from_status = 'settled'),
  CONSTRAINT ck_po_rev_req_from_version CHECK (from_version >= 2),
  -- Bentuk seragam T-20 (docs/05-physical-schema.md §12; db/test/lib.sql uji_t20) mewajibkan cabang `IS NULL OR` persis
  -- untuk setiap kolom *_enc; NOT NULL kolom membuat cabang itu tidak pernah terpakai (review DBA N5, dipertahankan).
  CONSTRAINT ck_po_rev_req_reason_enc_format CHECK (
    reason_enc IS NULL OR (octet_length(reason_enc) >= 29 AND get_byte(reason_enc, 0) = 1))
);
-- Pengajuan per kewajiban terbaru dulu (penjaga satu menunggu; pelayan FK komposit riwayat); daftar Back Office.
CREATE INDEX ix_po_rev_req_partner_obligation_id_created_at
  ON app.partner_obligation_reversal_request (partner_obligation_id, created_at DESC);
CREATE INDEX ix_po_rev_req_created_at_id ON app.partner_obligation_reversal_request (created_at, id);
CREATE INDEX ix_po_rev_req_requested_by ON app.partner_obligation_reversal_request (requested_by);
COMMENT ON TABLE app.partner_obligation_reversal_request IS 'class:T module:pembayaran alias:po_rev_req';

REVOKE ALL ON app.partner_obligation_reversal_request FROM PUBLIC;
GRANT SELECT, INSERT ON app.partner_obligation_reversal_request TO rs_app;
GRANT SELECT (id, data_key_id) ON app.partner_obligation_reversal_request TO rs_privacy_worker;

CREATE TRIGGER tg_po_rev_req_reject_ud
  BEFORE UPDATE OR DELETE ON app.partner_obligation_reversal_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_po_rev_req_reject_truncate
  BEFORE TRUNCATE ON app.partner_obligation_reversal_request
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- partner_obligation_reversal_decision (T).
CREATE TABLE app.partner_obligation_reversal_decision (
  id                                    uuid        NOT NULL,
  created_at                            timestamptz NOT NULL DEFAULT now(),
  partner_obligation_reversal_request_id uuid       NOT NULL,
  decision                              text        NOT NULL,
  requested_by                          uuid        NOT NULL,
  decided_by                            uuid        NOT NULL,
  CONSTRAINT pk_partner_obligation_reversal_decision PRIMARY KEY (id),
  CONSTRAINT fk_po_rev_dec_decided_by FOREIGN KEY (decided_by) REFERENCES app.account (id),
  -- Pengaju disalin dan diikat ke pengajuan (pemisahan tugas di database).
  CONSTRAINT fk_po_rev_dec_request_requested_by
    FOREIGN KEY (partner_obligation_reversal_request_id, requested_by)
    REFERENCES app.partner_obligation_reversal_request (id, requested_by),
  -- Satu keputusan per pengajuan (keputusan pertama menang, AB-36); juga pelayan FK.
  CONSTRAINT uq_po_rev_dec_request_id UNIQUE (partner_obligation_reversal_request_id),
  CONSTRAINT ck_po_rev_dec_decision CHECK (decision IN ('approved','rejected')),
  CONSTRAINT ck_po_rev_dec_four_eyes CHECK (decided_by <> requested_by)
);
CREATE INDEX ix_po_rev_dec_decided_by ON app.partner_obligation_reversal_decision (decided_by);
COMMENT ON TABLE app.partner_obligation_reversal_decision IS 'class:T module:pembayaran alias:po_rev_dec';

REVOKE ALL ON app.partner_obligation_reversal_decision FROM PUBLIC;
GRANT SELECT, INSERT ON app.partner_obligation_reversal_decision TO rs_app;

CREATE TRIGGER tg_po_rev_dec_reject_ud
  BEFORE UPDATE OR DELETE ON app.partner_obligation_reversal_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_po_rev_dec_reject_truncate
  BEFORE TRUNCATE ON app.partner_obligation_reversal_decision
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Penjaga pengajuan: proyeksi kewajiban dikunci, Selesai pada versi terkini, belum dibalik, satu menunggu, belum ada yang
-- disetujui, pengaju Keuangan.
CREATE FUNCTION app.fn_po_rev_req_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_status  text;
  v_version integer;
BEGIN
  SELECT s.status, s.version INTO v_status, v_version
    FROM app.partner_obligation_state s
   WHERE s.partner_obligation_id = NEW.partner_obligation_id
     FOR UPDATE;
  IF v_status IS DISTINCT FROM 'settled' OR v_version IS DISTINCT FROM NEW.from_version
     OR EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = NEW.partner_obligation_id) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_po_rev_req_current_settled',
      MESSAGE = 'ck_po_rev_req_current_settled: a reversal request needs a settled obligation that is not reversed';
  END IF;
  IF EXISTS (SELECT 1 FROM app.partner_obligation_reversal_request r
              WHERE r.partner_obligation_id = NEW.partner_obligation_id
                AND NOT EXISTS (SELECT 1 FROM app.partner_obligation_reversal_decision d
                                 WHERE d.partner_obligation_reversal_request_id = r.id)) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_po_rev_req_one_pending',
      MESSAGE = 'ck_po_rev_req_one_pending: the obligation already has a pending reversal request';
  END IF;
  IF EXISTS (SELECT 1 FROM app.partner_obligation_reversal_request r
               JOIN app.partner_obligation_reversal_decision d ON d.partner_obligation_reversal_request_id = r.id
              WHERE r.partner_obligation_id = NEW.partner_obligation_id AND d.decision = 'approved') THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_po_rev_req_none_approved',
      MESSAGE = 'ck_po_rev_req_none_approved: the obligation already has an approved reversal request';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM app.rs_admin_role g
                  WHERE g.account_id = NEW.requested_by AND g.sub_role = 'finance' AND g.deleted_at IS NULL) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_po_rev_req_requester_finance',
      MESSAGE = 'ck_po_rev_req_requester_finance: only an active Finance admin can request a reversal';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_po_rev_req_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_po_rev_req_guard() IS
  'Pengajuan pembalikan kewajiban rekanan Selesai: di bawah kunci proyeksi, Selesai pada versi terkini, belum dibalik, satu pengajuan menunggu, belum ada yang disetujui, pengaju Keuangan aktif (owner P1 2026-12-28, TD-2740)';
CREATE TRIGGER tg_po_rev_req_guard
  BEFORE INSERT ON app.partner_obligation_reversal_request
  FOR EACH ROW EXECUTE FUNCTION app.fn_po_rev_req_guard();

-- Penjaga keputusan: pemutus Super Admin aktif (pemisahan tugas ditegakkan FK komposit + CHECK); persetujuan hanya atas
-- kewajiban yang masih Selesai dan belum dibalik, diperiksa di bawah kunci proyeksi kewajiban (review DBA N3).
CREATE FUNCTION app.fn_po_rev_dec_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_obligation uuid;
  v_status     text;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM app.rs_admin_role g
                  WHERE g.account_id = NEW.decided_by AND g.sub_role = 'super_admin' AND g.deleted_at IS NULL) THEN
    RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_po_rev_dec_decider_super_admin',
      MESSAGE = 'ck_po_rev_dec_decider_super_admin: only an active Super Admin can decide a reversal request';
  END IF;
  IF NEW.decision = 'approved' THEN
    SELECT r.partner_obligation_id INTO v_obligation
      FROM app.partner_obligation_reversal_request r
     WHERE r.id = NEW.partner_obligation_reversal_request_id;
    -- Pengajuan yang tidak ada ditolak FK komposit sesudah penjaga.
    IF v_obligation IS NOT NULL THEN
      SELECT s.status INTO v_status
        FROM app.partner_obligation_state s
       WHERE s.partner_obligation_id = v_obligation
         FOR UPDATE;
      IF v_status IS DISTINCT FROM 'settled'
         OR EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = v_obligation) THEN
        RAISE EXCEPTION USING ERRCODE = 'check_violation', CONSTRAINT = 'ck_po_rev_dec_obligation_settled',
          MESSAGE = 'ck_po_rev_dec_obligation_settled: a reversal is approved only for a settled obligation that is not reversed';
      END IF;
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_po_rev_dec_guard() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_po_rev_dec_guard() IS
  'Keputusan pengajuan pembalikan kewajiban rekanan hanya oleh Super Admin aktif; persetujuan hanya atas kewajiban Selesai yang belum dibalik, di bawah kunci proyeksi (owner P1 2026-12-28)';
CREATE TRIGGER tg_po_rev_dec_guard
  BEFORE INSERT ON app.partner_obligation_reversal_decision
  FOR EACH ROW EXECUTE FUNCTION app.fn_po_rev_dec_guard();

-- 4. FK komposit baris pembalik -> pengajuan milik kewajiban yang dibalik (tabel pengajuan baru, kosong; ACCESS EXCLUSIVE
-- partner_obligation sudah dipegang sejak butir 1).
ALTER TABLE app.partner_obligation
  ADD CONSTRAINT fk_partner_obligation_reversal_request
    FOREIGN KEY (partner_obligation_reversal_request_id, reverses_partner_obligation_id)
    REFERENCES app.partner_obligation_reversal_request (id, partner_obligation_id);
