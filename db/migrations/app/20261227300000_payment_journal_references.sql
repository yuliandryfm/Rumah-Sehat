-- db/migrations/app/20261227300000_payment_journal_references.sql
-- TD-131 / TD-1601 (US-806, US-808; US-803 irisan 5): kolom rujukan kejadian di kepala jurnal A13.2
-- `journal_entry.patient_order_id`, `payment_capture_id`, `refund_id`, `partner_obligation_id` beserta FK dan index DD.
-- Tabel rujukannya sudah ada (patient_order 20261216200000, payment_capture 20261217900000, refund dan
-- partner_obligation 20261225100000). Gerbang keras review DBA N4 (TD-131): sebelum kolom ini ada, tidak boleh ada
-- posting jurnal di lingkungan mana pun selain DB uji efemeral, karena tabel T tidak dapat di-backfill (§11.4). Belum ada
-- pemanggil produksi `ledger-store` (crate hanya dev-dependency rs-backend), jadi tidak ada baris jurnal lama yang
-- kehilangan rujukan; sesudah migrasi ini jurnal untuk kejadian lama tetap dapat diposting sebagai baris baru (INSERT,
-- bukan backfill) dengan rujukannya.
--
-- Isi:
-- 1. Expand §11.3: empat kolom `uuid NULL` tanpa nilai bawaan; baris lama tetap NULL. FK tunggal per kolom (DD A13.2)
--    dengan pola `NOT VALID` lalu `VALIDATE CONSTRAINT`.
-- 2. Index DD A13.2: `ix (patient_order_id)` penuh (laporan dan halaman pesanan), dan index parsial `WHERE ... IS NOT
--    NULL` untuk `refund_id`, `payment_capture_id`, `partner_obligation_id`.
-- 3. USULAN di luar DD (menunggu review DBA, preseden rantai FK komposit `payment_capture` -> `payment_receipt` review DBA
--    S04 dan `uq_refund_id_liability_group`): FK komposit konsistensi supaya jurnal tidak dapat merujuk kejadian milik
--    pesanan atau refund lain:
--    - `(refund_id, patient_order_id)` -> `refund (id, patient_order_id)`;
--    - `(payment_capture_id, patient_order_id)` -> `payment_capture (id, patient_order_id)`;
--    - `(partner_obligation_id, refund_id)` -> `partner_obligation (id, refund_id)`.
--    Sasarannya UQ baru `(id, <kolom>)` di tiga tabel T (index baru, tanpa perubahan isi). MATCH SIMPLE: bila salah satu
--    kolom NULL, FK komposit tidak memeriksa; kolom wajib per `entry_type` ditegakkan pustaka `crates/ledger`
--    (KEPUTUSAN-707 opsi A, gagal-tertutup). CHECK per `entry_type` di database (KEPUTUSAN-707 opsi B) tidak dipasang
--    karena di luar DD dan perlu CR.
-- Hak tidak berubah (rs_app S, I; tanpa hak pekerja privasi: jurnal tanpa data pribadi, `patient_order_id` hanya UUID;
-- tinjauan N7 TD-131 dicatat di laporan task). Trigger penolak dan constraint trigger keseimbangan tidak disentuh.
--
-- Kunci (§11.3): ADD COLUMN mengambil ACCESS EXCLUSIVE sesaat tanpa memindai; ADD FOREIGN KEY NOT VALID mengambil SHARE
-- ROW EXCLUSIVE pada tabel perujuk dan rujukan; VALIDATE mengambil SHARE UPDATE EXCLUSIVE. Berkas berjalan dalam satu
-- transaksi sqlx, jadi setiap kunci ditahan sampai COMMIT. ADD CONSTRAINT UNIQUE mengambil ACCESS EXCLUSIVE pada
-- refund, payment_capture, dan partner_obligation; CREATE INDEX (bukan CONCURRENTLY) mengambil SHARE selama index
-- dibangun. Aman karena tabel masih kecil (pra-go-live). Sesudah go-live pola penggantinya: CREATE UNIQUE INDEX
-- CONCURRENTLY di berkas tersendiri, lalu ADD CONSTRAINT ... UNIQUE USING INDEX. lock_timeout 5 detik membatalkan
-- migrasi daripada menahan antrean tulis.
--
-- Modul kritis T1 (jurnal dan kewajiban rekanan ADR-015, file migrasi ADR-008): review DBA. Maju saja (ADR-019).
-- Sumber: docs/04-data-dictionary.md A13.2, A12.6, A14.1, A14.11 (TD-1611: tautan kewajiban-jurnal hanya lewat
-- journal_entry.partner_obligation_id); docs/05-physical-schema.md §1, §11.2, §11.3, §11.4; ADR-004; ADR-015 butir 4
-- dan 6; TD-131; KEPUTUSAN-707 (usulan); TD-166.

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261227300000) THEN
    RAISE EXCEPTION 'migration order: version 20261227300000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- 3 (sasaran). UQ sasaran FK komposit; tidak mengubah isi tabel T.
ALTER TABLE app.refund
  ADD CONSTRAINT uq_refund_id_patient_order_id UNIQUE (id, patient_order_id);
ALTER TABLE app.payment_capture
  ADD CONSTRAINT uq_payment_capture_id_patient_order_id UNIQUE (id, patient_order_id);
ALTER TABLE app.partner_obligation
  ADD CONSTRAINT uq_partner_obligation_id_refund_id UNIQUE (id, refund_id);

-- 1. Kolom rujukan (NULL, expand) dan FK tunggal DD A13.2.
ALTER TABLE app.journal_entry
  ADD COLUMN patient_order_id      uuid NULL,
  ADD COLUMN payment_capture_id    uuid NULL,
  ADD COLUMN refund_id             uuid NULL,
  ADD COLUMN partner_obligation_id uuid NULL;

ALTER TABLE app.journal_entry
  ADD CONSTRAINT fk_journal_entry_patient_order_id
    FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id) NOT VALID,
  ADD CONSTRAINT fk_journal_entry_payment_capture_id
    FOREIGN KEY (payment_capture_id) REFERENCES app.payment_capture (id) NOT VALID,
  ADD CONSTRAINT fk_journal_entry_refund_id
    FOREIGN KEY (refund_id) REFERENCES app.refund (id) NOT VALID,
  ADD CONSTRAINT fk_journal_entry_partner_obligation_id
    FOREIGN KEY (partner_obligation_id) REFERENCES app.partner_obligation (id) NOT VALID,
  -- 3. Konsistensi lintas rujukan (USULAN, lihat kepala berkas).
  ADD CONSTRAINT fk_journal_entry_refund_order
    FOREIGN KEY (refund_id, patient_order_id) REFERENCES app.refund (id, patient_order_id) NOT VALID,
  ADD CONSTRAINT fk_journal_entry_capture_order
    FOREIGN KEY (payment_capture_id, patient_order_id) REFERENCES app.payment_capture (id, patient_order_id) NOT VALID,
  ADD CONSTRAINT fk_journal_entry_obligation_refund
    FOREIGN KEY (partner_obligation_id, refund_id) REFERENCES app.partner_obligation (id, refund_id) NOT VALID;

ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_patient_order_id;
ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_payment_capture_id;
ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_refund_id;
ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_partner_obligation_id;
ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_refund_order;
ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_capture_order;
ALTER TABLE app.journal_entry VALIDATE CONSTRAINT fk_journal_entry_obligation_refund;

-- 2. Index DD A13.2.
CREATE INDEX ix_journal_entry_patient_order_id ON app.journal_entry (patient_order_id);
CREATE INDEX ix_journal_entry_refund_id ON app.journal_entry (refund_id) WHERE refund_id IS NOT NULL;
CREATE INDEX ix_journal_entry_payment_capture_id
  ON app.journal_entry (payment_capture_id) WHERE payment_capture_id IS NOT NULL;
CREATE INDEX ix_journal_entry_partner_obligation_id
  ON app.journal_entry (partner_obligation_id) WHERE partner_obligation_id IS NOT NULL;
