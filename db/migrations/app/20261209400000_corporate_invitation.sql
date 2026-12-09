-- db/migrations/app/20261209400000_corporate_invitation.sql
-- US-1908 "Undangan peserta dan penautan akun pasien" (ADR-028 butir 2, KEPUTUSAN-255, KEPUTUSAN-267; DD A20 baris
-- corporate_invitation / corporate_invitation_response). Lima tabel modul korporat:
--   corporate_invitation (T)                  satu undangan = satu peserta beku satu pesanan (snapshot US-1906 AC2,
--                                             KEPUTUSAN-1415), dengan batas berlaku (PB-24, dari konfigurasi);
--   corporate_invitation_token (T)            hanya hash SHA-256 token tautan; dibuat pekerja email saat mengirim, token
--                                             mentah hanya di memori dan email (ADR-028 butir 2);
--   corporate_invitation_status_event (R)     riwayat status undangan (STD-R);
--   corporate_invitation_state (P)            proyeksi status + kunci "satu undangan hidup dan satu penautan per peserta
--                                             pesanan" (US-1908 AC1b: undangan aktif <= jumlah snapshot);
--   corporate_invitation_response (T)         jawaban peserta (diterima/ditolak), sekali per undangan; penautan merujuk
--                                             care_recipient akun pasien yang menerima (ADR-028 butir 2).
--
-- Modul kritis T1 (file migrasi skema dan hak role; isolasi tenant; data peserta; ADR-004, ADR-008, ADR-028):
-- review DBA. Sumber: DD A20, §0.4 STD-T/STD-R/STD-P; docs/05-physical-schema.md §4.1, §4.7, §11.2, §11.3; pola
-- migrasi 20261206200000_corporate_order.sql (rantai versi riwayat dan proyeksi maju saja, KEPUTUSAN-1031/1032) dan
-- 20261204300000_corporate_access_recovery.sql (hash token SHA-256 32 byte). Maju saja (ADR-019).
--
-- Ketentuan:
-- - Isolasi tenant di lapisan aplikasi (CorporateScope), TANPA RLS (ADR-012 butir 5, ADR-028 butir 1).
--   corporate_client_id ada di setiap tabel dan diikat FK komposit ke snapshot peserta pesanan, sehingga undangan,
--   token, status, dan jawaban tidak pernah dapat menunjuk pesanan atau peserta perusahaan lain.
-- - id tanpa nilai bawaan (ADR-002). created_at undangan dan token diisi aplikasi dari Clock (KEPUTUSAN-131) karena
--   batas berlaku dan batas laju kirim ulang dihitung terhadap jam yang sama; riwayat status dan jawaban memakai
--   DEFAULT now() (jam database). FK tanpa CASCADE; FK aktor tidak diindeks (§4.1 butir 3-4).
-- - Hak: T dan R rs_app S, I + trigger penolak UPDATE/DELETE/TRUNCATE (ADR-004); P rs_app S, I, U tanpa DELETE
--   (ADR-008) dengan trigger maju saja. Tanpa data pribadi teks (email dibaca dari snapshot saat kirim/menerima, tidak
--   disalin), jadi tanpa hak pekerja privasi; jawaban hanya merujuk akun dan penerima layanan lewat ID.
-- - Status undangan: queued (menunggu dikirim), sent (terkirim), send_failed (gagal kirim), accepted (diterima),
--   declined (ditolak), cancelled (dibatalkan: digantikan kirim ulang atau pesanan tidak lagi memenuhi syarat).
--   "Kedaluwarsa" diturunkan saat dibaca dari expires_at (tanpa job). Tabel transisi di kode
--   (corporate/invitation/domain.rs) gagal-tertutup; database menegakkan versi 1 = queued dan status final.
-- - Alias (§1.2): corp_inv, corp_inv_token, corp_inv_status_event, corp_inv_state, corp_inv_response.
-- - Kunci (§11.3): ALTER TABLE corporate_order_participant menambah UQ (corporate_order_id, corporate_participant_id,
--   corporate_client_id) dan mengambil ACCESS EXCLUSIVE sesaat untuk membangun index di bawah lock_timeout 5 detik;
--   tabel masih kecil (snapshot pesanan CR-051 P4).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261209400000) THEN
    RAISE EXCEPTION 'migration order: version 20261209400000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

-- Sasaran FK komposit undangan -> peserta beku pesanan dengan tenant yang sama.
ALTER TABLE app.corporate_order_participant
  ADD CONSTRAINT uq_co_participant_order_participant_client
    UNIQUE (corporate_order_id, corporate_participant_id, corporate_client_id);

-- 1. corporate_invitation (T): satu undangan untuk satu peserta beku satu pesanan. Pengiriman awal oleh sistem
-- (created_by NULL); kirim ulang oleh HR (created_by = akun HR) membuat baris baru dan membatalkan undangan hidup
-- sebelumnya di transaksi yang sama.
CREATE TABLE app.corporate_invitation (
  id                       uuid        NOT NULL,
  created_at               timestamptz NOT NULL DEFAULT now(),
  created_by               uuid        NULL,
  corporate_client_id      uuid        NOT NULL,
  corporate_order_id       uuid        NOT NULL,
  corporate_participant_id uuid        NOT NULL,
  expires_at               timestamptz NOT NULL,
  CONSTRAINT pk_corporate_invitation PRIMARY KEY (id),
  CONSTRAINT fk_corp_inv_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_corp_inv_order_participant_client
    FOREIGN KEY (corporate_order_id, corporate_participant_id, corporate_client_id)
    REFERENCES app.corporate_order_participant (corporate_order_id, corporate_participant_id, corporate_client_id),
  -- Sasaran FK komposit token, jawaban (tenant sama), dan proyeksi (pesanan/peserta sama).
  CONSTRAINT uq_corp_inv_id_corporate_client_id UNIQUE (id, corporate_client_id),
  CONSTRAINT uq_corp_inv_id_client_order_participant
    UNIQUE (id, corporate_client_id, corporate_order_id, corporate_participant_id),
  CONSTRAINT ck_corp_inv_expires_at CHECK (expires_at > created_at)
);
-- Undangan terbaru per peserta pesanan (status HR, kirim ulang); juga melayani FK komposit ke snapshot.
CREATE INDEX ix_corp_inv_order_participant_created_at
  ON app.corporate_invitation (corporate_order_id, corporate_participant_id, created_at DESC, id DESC);
-- Batas laju kirim ulang per perusahaan per hari (US-1908 AC1b): hanya baris kiriman HR.
CREATE INDEX ix_corp_inv_client_created_at_resend
  ON app.corporate_invitation (corporate_client_id, created_at) WHERE created_by IS NOT NULL;
COMMENT ON TABLE app.corporate_invitation IS 'class:T module:korporat alias:corp_inv';

REVOKE ALL ON app.corporate_invitation FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_invitation TO rs_app;

CREATE TRIGGER tg_corporate_invitation_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_invitation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_invitation_reject_truncate
  BEFORE TRUNCATE ON app.corporate_invitation
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 2. corporate_invitation_token (T): hash SHA-256 (32 byte) token tautan undangan. Satu undangan dapat punya lebih dari
-- satu token bila pengiriman dicoba ulang (setiap percobaan membuat token baru; token yang tidak pernah terkirim tidak
-- diketahui siapa pun). Sekali pakai ditegakkan jawaban (UQ corporate_invitation_id) dan status final, bukan di sini.
CREATE TABLE app.corporate_invitation_token (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  corporate_invitation_id uuid        NOT NULL,
  corporate_client_id     uuid        NOT NULL,
  token_hash              bytea       NOT NULL,
  CONSTRAINT pk_corporate_invitation_token PRIMARY KEY (id),
  CONSTRAINT fk_corp_inv_token_invitation_client
    FOREIGN KEY (corporate_invitation_id, corporate_client_id)
    REFERENCES app.corporate_invitation (id, corporate_client_id),
  CONSTRAINT uq_corp_inv_token_token_hash UNIQUE (token_hash),
  CONSTRAINT ck_corp_inv_token_token_hash CHECK (octet_length(token_hash) = 32)
);
CREATE INDEX ix_corp_inv_token_invitation_client ON app.corporate_invitation_token (corporate_invitation_id, corporate_client_id);
COMMENT ON TABLE app.corporate_invitation_token IS 'class:T module:korporat alias:corp_inv_token';

REVOKE ALL ON app.corporate_invitation_token FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_invitation_token TO rs_app;

CREATE TRIGGER tg_corporate_invitation_token_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_invitation_token
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_invitation_token_reject_truncate
  BEFORE TRUNCATE ON app.corporate_invitation_token
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- 3. corporate_invitation_status_event (R): STD-R tanpa catatan teks (kode alasan saja).
CREATE TABLE app.corporate_invitation_status_event (
  id                      uuid        NOT NULL,
  corporate_invitation_id uuid        NOT NULL,
  version                 integer     NOT NULL,
  from_status             text        NULL,
  to_status               text        NOT NULL,
  reason_code             text        NULL,
  actor_type              text        NOT NULL,
  actor_account_id        uuid        NULL,
  correlation_id          uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_invitation_status_event PRIMARY KEY (id),
  CONSTRAINT fk_corp_inv_status_event_invitation_id
    FOREIGN KEY (corporate_invitation_id) REFERENCES app.corporate_invitation (id),
  CONSTRAINT fk_corp_inv_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT uq_corp_inv_status_event_invitation_id_version UNIQUE (corporate_invitation_id, version),       -- AB-36
  CONSTRAINT uq_corp_inv_status_event_invitation_version_status
    UNIQUE (corporate_invitation_id, version, to_status),                                                   -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_corp_inv_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_corp_inv_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_corp_inv_status_event_version_initial CHECK (version <> 1 OR to_status = 'queued'),
  CONSTRAINT ck_corp_inv_status_event_to_status CHECK (to_status IN
    ('queued','sent','send_failed','accepted','declined','cancelled')),
  CONSTRAINT ck_corp_inv_status_event_from_status_value CHECK (from_status IS NULL OR from_status IN
    ('queued','sent','send_failed')),
  CONSTRAINT ck_corp_inv_status_event_reason_code CHECK (reason_code IS NULL OR reason_code ~ '^[a-z][a-z0-9_]{0,63}$'),
  CONSTRAINT ck_corp_inv_status_event_actor_type CHECK (actor_type IN ('system','corporate_admin','patient')),
  CONSTRAINT ck_corp_inv_status_event_actor_account CHECK (
    (actor_type IN ('corporate_admin','patient')) = (actor_account_id IS NOT NULL)),
  -- Jawaban hanya oleh peserta (pasien); pasien tidak melakukan transisi lain.
  CONSTRAINT ck_corp_inv_status_event_patient_answer CHECK (
    (to_status IN ('accepted','declined')) = (actor_type = 'patient'))
);
COMMENT ON TABLE app.corporate_invitation_status_event IS 'class:R module:korporat alias:corp_inv_status_event';

REVOKE ALL ON app.corporate_invitation_status_event FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_invitation_status_event TO rs_app;

CREATE TRIGGER tg_corp_inv_status_event_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_invitation_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corp_inv_status_event_reject_truncate
  BEFORE TRUNCATE ON app.corporate_invitation_status_event
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

-- Rantai versi ketat (pola KEPUTUSAN-1031): versi yang sudah ada diputuskan UQ / ON CONFLICT (AB-36); event pertama
-- versi 1; versi baru = max+1 dengan from_status = to_status versi max. Status final (accepted, declined, cancelled)
-- tidak punya penerus karena from_status hanya boleh queued/sent/send_failed (CHECK di atas).
CREATE FUNCTION app.fn_corp_inv_status_event_version_chain()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
  v_max_version integer;
  v_prev_status text;
BEGIN
  IF EXISTS (SELECT 1 FROM app.corporate_invitation_status_event e
              WHERE e.corporate_invitation_id = NEW.corporate_invitation_id
                AND e.version = NEW.version) THEN
    RETURN NEW;
  END IF;
  SELECT e.version, e.to_status INTO v_max_version, v_prev_status
    FROM app.corporate_invitation_status_event e
   WHERE e.corporate_invitation_id = NEW.corporate_invitation_id
   ORDER BY e.version DESC
   LIMIT 1;
  IF (v_max_version IS NULL AND NEW.version <> 1)
     OR (v_max_version IS NOT NULL
         AND (NEW.version <> v_max_version + 1 OR NEW.from_status IS DISTINCT FROM v_prev_status)) THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_corp_inv_status_event_version_chain',
      MESSAGE = 'ck_corp_inv_status_event_version_chain: corporate invitation status event does not follow the latest version';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corp_inv_status_event_version_chain() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corp_inv_status_event_version_chain() IS
  'Riwayat status undangan peserta korporat: versi yang sudah ada diputuskan UQ/ON CONFLICT (AB-36); versi baru = max+1 dengan from_status = to_status pendahulu, event pertama versi 1 (US-1908, pola KEPUTUSAN-1031)';
CREATE TRIGGER tg_corp_inv_status_event_version_chain
  BEFORE INSERT ON app.corporate_invitation_status_event
  FOR EACH ROW EXECUTE FUNCTION app.fn_corp_inv_status_event_version_chain();

-- 4. corporate_invitation_state (P): STD-P + kolom tenant, pesanan, dan peserta (disalin dan diikat FK komposit ke
-- undangan) supaya dua kunci parsial berikut dapat ditegakkan database.
CREATE TABLE app.corporate_invitation_state (
  corporate_invitation_id  uuid        NOT NULL,
  status                   text        NOT NULL,
  version                  integer     NOT NULL,
  corporate_client_id      uuid        NOT NULL,
  corporate_order_id       uuid        NOT NULL,
  corporate_participant_id uuid        NOT NULL,
  updated_at               timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_corporate_invitation_state PRIMARY KEY (corporate_invitation_id),
  CONSTRAINT fk_corp_inv_state_invitation_client_order_participant
    FOREIGN KEY (corporate_invitation_id, corporate_client_id, corporate_order_id, corporate_participant_id)
    REFERENCES app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id),
  CONSTRAINT fk_corp_inv_state_invitation_id_version_status
    FOREIGN KEY (corporate_invitation_id, version, status)
    REFERENCES app.corporate_invitation_status_event (corporate_invitation_id, version, to_status),
  CONSTRAINT ck_corp_inv_state_status CHECK (status IN
    ('queued','sent','send_failed','accepted','declined','cancelled')),
  CONSTRAINT ck_corp_inv_state_version CHECK (version >= 1)
);
-- US-1908 AC1b: paling banyak satu undangan hidup (menunggu dikirim atau terkirim) per peserta beku pesanan, sehingga
-- jumlah undangan aktif tidak pernah melebihi jumlah snapshot (KEPUTUSAN-1415).
CREATE UNIQUE INDEX uqp_corp_inv_state_live
  ON app.corporate_invitation_state (corporate_order_id, corporate_participant_id)
  WHERE status IN ('queued','sent');
-- Satu penautan per peserta beku pesanan.
CREATE UNIQUE INDEX uqp_corp_inv_state_accepted
  ON app.corporate_invitation_state (corporate_order_id, corporate_participant_id)
  WHERE status = 'accepted';
-- Status undangan per peserta beku pesanan (tampilan HR, kirim ulang, dan pencarian peserta yang belum diundang).
CREATE INDEX ix_corp_inv_state_order_participant_status
  ON app.corporate_invitation_state (corporate_order_id, corporate_participant_id, status);
COMMENT ON TABLE app.corporate_invitation_state IS 'class:P module:korporat alias:corp_inv_state';

REVOKE ALL ON app.corporate_invitation_state FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.corporate_invitation_state TO rs_app;   -- tanpa DELETE [DOK: ADR-008]

-- Proyeksi maju saja (pola KEPUTUSAN-1032): lahir di versi 1, lalu UPDATE tidak boleh mengganti undangan, perusahaan,
-- pesanan, atau peserta dan wajib menaikkan versi tepat satu.
CREATE FUNCTION app.fn_corp_inv_state_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.version IS DISTINCT FROM 1 THEN
      RAISE EXCEPTION USING
        ERRCODE = 'check_violation',
        CONSTRAINT = 'ck_corp_inv_state_forward_only',
        MESSAGE = 'ck_corp_inv_state_forward_only: corporate invitation projection must start at version 1';
    END IF;
    RETURN NEW;
  END IF;
  IF NEW.corporate_invitation_id IS DISTINCT FROM OLD.corporate_invitation_id
     OR NEW.corporate_client_id IS DISTINCT FROM OLD.corporate_client_id
     OR NEW.corporate_order_id IS DISTINCT FROM OLD.corporate_order_id
     OR NEW.corporate_participant_id IS DISTINCT FROM OLD.corporate_participant_id
     OR NEW.version IS DISTINCT FROM OLD.version + 1 THEN
    RAISE EXCEPTION USING
      ERRCODE = 'check_violation',
      CONSTRAINT = 'ck_corp_inv_state_forward_only',
      MESSAGE = 'ck_corp_inv_state_forward_only: corporate invitation projection may only advance one version for the same invitation';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_corp_inv_state_forward_only() FROM PUBLIC;
COMMENT ON FUNCTION app.fn_corp_inv_state_forward_only() IS
  'Proyeksi status undangan peserta korporat lahir di versi 1 lalu hanya maju satu versi tanpa berpindah undangan, perusahaan, pesanan, atau peserta (US-1908, pola KEPUTUSAN-1032)';
CREATE TRIGGER tg_corp_inv_state_forward_only
  BEFORE INSERT OR UPDATE ON app.corporate_invitation_state
  FOR EACH ROW EXECUTE FUNCTION app.fn_corp_inv_state_forward_only();

-- 5. corporate_invitation_response (T): jawaban peserta yang sudah masuk di realm pasien (ADR-028 butir 2). Sekali per
-- undangan. Diterima = penautan ke penerima layanan pemilik akun (care_recipient_id wajib); ditolak = tanpa penautan.
-- HR tidak pernah membaca tabel ini selain status (US-1908 AC6, AC8).
CREATE TABLE app.corporate_invitation_response (
  id                      uuid        NOT NULL,
  created_at              timestamptz NOT NULL DEFAULT now(),
  corporate_invitation_id uuid        NOT NULL,
  corporate_client_id     uuid        NOT NULL,
  decision                text        NOT NULL,
  account_id              uuid        NOT NULL,
  care_recipient_id       uuid        NULL,
  CONSTRAINT pk_corporate_invitation_response PRIMARY KEY (id),
  CONSTRAINT fk_corp_inv_response_invitation_client
    FOREIGN KEY (corporate_invitation_id, corporate_client_id)
    REFERENCES app.corporate_invitation (id, corporate_client_id),
  CONSTRAINT fk_corp_inv_response_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT fk_corp_inv_response_care_recipient_id FOREIGN KEY (care_recipient_id) REFERENCES app.care_recipient (id),
  CONSTRAINT uq_corp_inv_response_invitation_id UNIQUE (corporate_invitation_id),
  CONSTRAINT ck_corp_inv_response_decision CHECK (decision IN ('accepted','declined')),
  CONSTRAINT ck_corp_inv_response_care_recipient CHECK ((decision = 'accepted') = (care_recipient_id IS NOT NULL))
);
-- Penautan milik penerima layanan (hak subjek data dan rilis jadwal/hasil ke akun tertaut, US-1911/US-1915).
CREATE INDEX ix_corp_inv_response_care_recipient_id
  ON app.corporate_invitation_response (care_recipient_id) WHERE care_recipient_id IS NOT NULL;
CREATE INDEX ix_corp_inv_response_account_id ON app.corporate_invitation_response (account_id);
COMMENT ON TABLE app.corporate_invitation_response IS 'class:T module:korporat alias:corp_inv_response';

REVOKE ALL ON app.corporate_invitation_response FROM PUBLIC;
GRANT SELECT, INSERT ON app.corporate_invitation_response TO rs_app;

CREATE TRIGGER tg_corporate_invitation_response_reject_ud
  BEFORE UPDATE OR DELETE ON app.corporate_invitation_response
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_corporate_invitation_response_reject_truncate
  BEFORE TRUNCATE ON app.corporate_invitation_response
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
