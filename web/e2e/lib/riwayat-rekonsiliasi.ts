// Fixture SQL sintetis untuk E2E tabel Back Office di ponsel 390 px (KHUSUS E2E, TD-1762): riwayat status tiket keluhan
// dan temuan rekonsiliasi pembayaran korporat. Keduanya tak terjangkau lewat layar tanpa pihak luar (tiket butuh login
// pasien di aplikasi mobile yang berada di repositori terpisah, CR-019, dan riwayat lebih dari satu langkah butuh kerja
// dua staf; temuan butuh percobaan pembayaran dan putaran
// rekonsiliasi), jadi barisnya dibuat lewat superuser database uji (pola lib/tagihan.ts, lib/katalog.ts). Tiket dibuat
// lewat API pasien (kunci data sungguhan); SQL hanya menambah riwayat status. Semua nilai sintetis.

import { randomBytes } from "node:crypto";
import { pasangTarifBayar } from "./bayar.ts";
import { sql, uuidv7 } from "./fixture.ts";
import { E2E } from "./lingkungan.ts";
import type { InvoiceLama } from "./tagihan.ts";

/** Alfabet nomor tiket dan referensi (KEPUTUSAN-107, KEPUTUSAN-1320: 32 karakter, tanpa I, L, O, U). */
const ALFABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

function akhiran6(): string {
  return [...randomBytes(6)].map((b) => ALFABET[b % 32] ?? "0").join("");
}

/**
 * Menambah riwayat status pada tiket keluhan yang sudah dibuat pasien lewat API (versi 1, Baru): Diproses (Layanan
 * Pelanggan) lalu Menunggu pasien (Layanan Pelanggan), dan memajukan proyeksi status. Tiket TIDAK dibuat lewat SQL karena
 * membuka tiket memakai kunci data (DEK) yang dibungkus OpenBao Transit sungguhan; baris sintetis dengan DEK tiruan tidak
 * dapat dibuka. Hanya baris riwayat (R, tanpa teks) dan proyeksi yang ditulis di sini.
 */
export function tambahRiwayatTiketSql(idTiket: string): void {
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.complaint_ticket_status_event (id, complaint_ticket_id, version, from_status, to_status, actor_type, correlation_id, created_at)
       VALUES (:'e2', :'tiket', 2, 'new', 'in_progress', 'rs_admin', gen_random_uuid(), (SELECT created_at FROM app.complaint_ticket WHERE id = :'tiket') + interval '1 second'),
              (:'e3', :'tiket', 3, 'in_progress', 'awaiting_patient', 'rs_admin', gen_random_uuid(), (SELECT created_at FROM app.complaint_ticket WHERE id = :'tiket') + interval '2 seconds');
     UPDATE app.complaint_ticket_state SET status = 'awaiting_patient', version = 3, updated_at = (SELECT created_at FROM app.complaint_ticket WHERE id = :'tiket') + interval '2 seconds'
       WHERE complaint_ticket_id = :'tiket';
     COMMIT;`,
    { tiket: idTiket, e2: uuidv7(), e3: uuidv7() },
  );
}

export interface PutaranUji {
  readonly id: string;
  readonly nomorInvoice: string;
}

/**
 * Putaran rekonsiliasi manual berisi dua temuan atas satu percobaan pembayaran VA sintetis (provider simulasi) untuk
 * `inv` (invoice Terbit milik perusahaan dengan HR `emailHr`): cek status "dana tanpa notifikasi" (tinggi) dan
 * pemeriksaan tangkapan "selisih biaya" (peringatan). Tarif korporat VA (biaya tetap Rp2.500, terkunci) dipasang di sini.
 */
export function buatPutaranRekonsiliasiSql(inv: InvoiceLama, emailHr: string): PutaranUji {
  const m = pasangTarifBayar(2_500);
  const putaran = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.b2b_payment_attempt (id, created_by, b2b_invoice_id, corporate_client_id, idempotency_key, gateway_provider,
                                          gateway_order_ref, method_code, payment_method_fee_id, invoice_amount_idr, fee_idr,
                                          amount_idr, qris_mdr_idr, due_minutes, expires_at)
       SELECT :'percobaan', a.id, i.id, i.corporate_client_id, gen_random_uuid(), 'doku_simulation',
              'KP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || :'akhiran', :'kode', f.id,
              i.total_idr, 2500, i.total_idr + 2500, 0, 60, now() + interval '60 minutes'
         FROM app.b2b_invoice i
         JOIN app.account a ON a.email = :'email' AND a.deleted_at IS NULL
         JOIN app.payment_method_fee f ON f.method_code = :'kode' AND f.segment = 'corporate' AND f.deleted_at IS NULL
        WHERE i.id = :'invoice';
     INSERT INTO app.b2b_payment_attempt_status_event (id, b2b_payment_attempt_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES (:'ev1', :'percobaan', 1, NULL, 'created', 'system', gen_random_uuid());
     INSERT INTO app.b2b_payment_attempt_status_event (id, b2b_payment_attempt_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES (:'ev2', :'percobaan', 2, 'created', 'instruction_issued', 'system', gen_random_uuid());
     INSERT INTO app.b2b_payment_attempt_state (b2b_payment_attempt_id, status, version, b2b_invoice_id, corporate_client_id)
       SELECT :'percobaan', 'created', 1, b2b_invoice_id, corporate_client_id FROM app.b2b_payment_attempt WHERE id = :'percobaan';
     -- Proyeksi maju saja: dimulai di versi 1 lalu naik ke versi 2.
     UPDATE app.b2b_payment_attempt_state SET status = 'instruction_issued', version = 2 WHERE b2b_payment_attempt_id = :'percobaan';
     INSERT INTO app.b2b_payment_reconciliation_run (id, created_by, trigger_kind, business_date, period_start, period_end, started_at,
                                                     finished_at, gateway_provider, checked_attempt_count, checked_capture_count,
                                                     warning_count, high_count, truncated)
       SELECT :'putaran', (SELECT id FROM app.account WHERE account_type = 'rs_admin' ORDER BY created_at LIMIT 1), 'manual',
              (now() AT TIME ZONE 'Asia/Jakarta')::date, now() - interval '1 day', now(), now() - interval '2 seconds', now(),
              'doku_simulation', 1, 1, 1, 1, false;
     INSERT INTO app.b2b_payment_reconciliation_item (id, b2b_payment_reconciliation_run_id, b2b_payment_attempt_id, b2b_invoice_id,
                                                      corporate_client_id, check_kind, attempt_status, gateway_status,
                                                      gateway_amount_idr, finding, severity, locked_fee_idr, actual_fee_idr)
       SELECT :'item1'::uuid, :'putaran'::uuid, a.id, a.b2b_invoice_id, a.corporate_client_id, 'status_check', 'instruction_issued', 'paid',
              a.amount_idr, 'settled_without_notification', 'high', NULL, NULL
         FROM app.b2b_payment_attempt a WHERE a.id = :'percobaan'
       UNION ALL
       SELECT :'item2'::uuid, :'putaran'::uuid, a.id, a.b2b_invoice_id, a.corporate_client_id, 'capture', 'captured', NULL, NULL,
              'fee_difference', 'warning', 2500, 2900
         FROM app.b2b_payment_attempt a WHERE a.id = :'percobaan';
     COMMIT;`,
    {
      percobaan: uuidv7(),
      putaran,
      invoice: inv.id,
      email: emailHr,
      kode: m.kodeVa,
      akhiran: akhiran6(),
      ev1: uuidv7(),
      ev2: uuidv7(),
      item1: uuidv7(),
      item2: uuidv7(),
    },
  );
  return { id: putaran, nomorInvoice: inv.nomor };
}
