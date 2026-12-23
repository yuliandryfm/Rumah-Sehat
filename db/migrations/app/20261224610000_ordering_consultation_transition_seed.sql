-- db/migrations/app/20261224610000_ordering_consultation_transition_seed.sql
-- US-304 (ADR-038 butir 2, KEPUTUSAN-2081 usulan ADR): migrasi DATA saja (DML, skema fisik §11.3), idempoten. Baris
-- transisi status pesanan konsultasi online di tabel acuan order_status_transition (DD A8.13), persis PRD §3.6 (transisi
-- bersama + "Konsultasi online") dengan literal UUIDv7 tetap (§2.1 butir 5). Kolom Aktor: Pasien = patient, Sistem =
-- system, tenaga kesehatan = health_worker, admin RS = rs_admin. Pembatalan atas nama tenaga kesehatan tanpa
-- partner_admin: admin klinik tidak dapat membatalkan ([USER] KEPUTUSAN-2028).
--
-- Modul kritis T1 (migrasi, ADR-008): review DBA. Sumber: ADR-038 butir 2; PRD §3.6 [UP-10]; DD A8.13. Maju saja
-- (ADR-019).

-- Penjaga (§11.2) dari templat db/test/templat-penjaga-lanjutan-app.sql.
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
  IF EXISTS (SELECT 1 FROM app._sqlx_migrations WHERE version > 20261224610000) THEN
    RAISE EXCEPTION 'migration order: version 20261224610000 is older than an applied migration (forward-only, ADR-019)';
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';

INSERT INTO app.order_status_transition (id, order_kind, from_status, to_status, allowed_actor_types) VALUES
  ('019b2700-0000-7000-8000-000000000421', 'consultation', NULL,               'awaiting_payment',      ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000422', 'consultation', 'awaiting_payment', 'confirmed',             ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000423', 'consultation', 'awaiting_payment', 'expired',               ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000424', 'consultation', 'awaiting_payment', 'cancelled_by_patient',  ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000425', 'consultation', 'expired',          'confirmed',             ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000426', 'consultation', 'confirmed',        'cancelled_by_patient',  ARRAY['patient']),
  ('019b2700-0000-7000-8000-000000000427', 'consultation', 'confirmed',        'cancelled_by_partner',  ARRAY['health_worker','rs_admin','system']),
  ('019b2700-0000-7000-8000-000000000428', 'consultation', 'confirmed',        'in_progress',           ARRAY['system']),
  ('019b2700-0000-7000-8000-000000000429', 'consultation', 'confirmed',        'health_worker_no_show', ARRAY['system']),
  ('019b2700-0000-7000-8000-00000000042a', 'consultation', 'in_progress',      'health_worker_no_show', ARRAY['system']),
  ('019b2700-0000-7000-8000-00000000042b', 'consultation', 'in_progress',      'patient_no_show',       ARRAY['system']),
  ('019b2700-0000-7000-8000-00000000042c', 'consultation', 'in_progress',      'completed',             ARRAY['system'])
ON CONFLICT ON CONSTRAINT uq_order_status_transition_kind_from_to DO NOTHING;
