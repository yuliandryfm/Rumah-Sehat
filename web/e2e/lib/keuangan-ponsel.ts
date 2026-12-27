// Fixture SQL sintetis untuk E2E layar Keuangan Back Office di ponsel 390 px dengan data nyata (KHUSUS E2E, TD-1701,
// TD-2000): kasus penyelesaian (penerimaan dana yang tidak melunasi invoice otomatis) dan putaran rekonsiliasi
// TERJADWAL (job harian). Keduanya tidak terjangkau lewat layar: penerimaan dana butuh payment gateway, dan job harian
// tidak dijalankan di stack E2E (`worker` tanpa pembayaran korporat, scripts/e2e-korporat.sh). Barisnya ditulis lewat
// superuser database uji dengan bentuk yang sama dengan yang ditulis aplikasi:
// - penerimaan dari cek status (`confirmation_source = 'status_check'`, tanpa notifikasi) bernilai beda dari tagihan
//   (`amount_mismatch`, gateway_payment_domain.rs `assess`) masuk antrean "Kasus belum dicatat";
// - putaran terjadwal mengikuti reconciliation.rs `run(TriggerKind::Scheduled, RunBy::System)`: `created_by` NULL,
//   tanggal bisnis = kemarin WIB, periode tengah malam WIB kemarin sampai tengah malam WIB hari ini
//   (reconciliation_domain.rs `period`).
// Semua nilai sintetis; tanpa referensi DOKU sungguhan.

import { randomBytes } from "node:crypto";
import { sql, uuidv7 } from "./fixture.ts";
import { E2E } from "./lingkungan.ts";
import type { InvoiceLama } from "./tagihan.ts";

/** Alfabet referensi `KP-` (KEPUTUSAN-107, KEPUTUSAN-1320: 32 karakter, tanpa I, L, O, U). */
const ALFABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

function akhiran6(): string {
  return [...randomBytes(6)].map((b) => ALFABET[b % 32] ?? "0").join("");
}

export interface KasusUji {
  /** ID percobaan pembayaran VA sintetis yang menerima dana. */
  readonly idPercobaan: string;
  /** Nominal dana yang diterima (berbeda dari total tagihan + biaya VA). */
  readonly diterima: number;
}

/**
 * Percobaan pembayaran VA (provider simulasi) atas `inv` milik perusahaan ber-HR `emailHr`, lalu penerimaan dana dari
 * cek status sebesar `kurang` rupiah di bawah tagihan (penilaian `amount_mismatch`). `kodeVa` dan `biayaVa` dari
 * `pasangTarifBayar` (lib/bayar.ts), dipasang sekali oleh pemanggil.
 */
export function kasusNominalBerbedaSql(inv: InvoiceLama, emailHr: string, kodeVa: string, biayaVa: number, kurang: number): KasusUji {
  const percobaan = uuidv7();
  const diterima = inv.total + biayaVa - kurang;
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.b2b_payment_attempt (id, created_by, b2b_invoice_id, corporate_client_id, idempotency_key, gateway_provider,
                                          gateway_order_ref, method_code, payment_method_fee_id, invoice_amount_idr, fee_idr,
                                          amount_idr, qris_mdr_idr, due_minutes, expires_at)
       SELECT :'percobaan', a.id, i.id, i.corporate_client_id, gen_random_uuid(), 'doku_simulation',
              'KP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || :'akhiran', :'kode', f.id,
              i.total_idr, :'biaya'::bigint, i.total_idr + :'biaya'::bigint, 0, 60, now() + interval '60 minutes'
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
     UPDATE app.b2b_payment_attempt_state SET status = 'instruction_issued', version = 2 WHERE b2b_payment_attempt_id = :'percobaan';
     INSERT INTO app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id, payment_gateway_notification_id,
                                          gateway_transaction_ref, amount_idr, status_check_confirmed_at, assessment, confirmation_source)
       SELECT :'terima', a.id, a.b2b_invoice_id, a.corporate_client_id, NULL, NULL, :'diterima'::bigint, now(), 'amount_mismatch', 'status_check'
         FROM app.b2b_payment_attempt a WHERE a.id = :'percobaan';
     COMMIT;`,
    {
      percobaan,
      invoice: inv.id,
      email: emailHr,
      kode: kodeVa,
      biaya: String(Math.trunc(biayaVa)),
      akhiran: akhiran6(),
      ev1: uuidv7(),
      ev2: uuidv7(),
      terima: uuidv7(),
      diterima: String(Math.trunc(diterima)),
    },
  );
  return { idPercobaan: percobaan, diterima };
}

/** Tanggal bisnis WIB `hariLalu` hari sebelum hari ini (`YYYY-MM-DD`). */
export function tanggalBisnisWib(hariLalu: number): string {
  return sql(E2E.dbSuperuser(), `SELECT ((now() AT TIME ZONE 'Asia/Jakarta')::date - ${String(Math.trunc(hariLalu))})::text`);
}

/**
 * Putaran rekonsiliasi TERJADWAL untuk tanggal bisnis `hariLalu` hari lalu (WIB; job harian memakai 1 = kemarin), tanpa
 * pelaku. Bila `kasus` diisi: satu temuan cek status "dana tanpa notifikasi yang belum dapat dicatat" (tinggi) atas
 * percobaannya; bila tidak: putaran tanpa temuan (hari tanpa pembayaran). Mengembalikan ID putaran.
 */
export function putaranTerjadwalSql(hariLalu: number, kasus?: KasusUji): string {
  const putaran = uuidv7();
  const dicek = kasus === undefined ? 0 : 1;
  sql(
    E2E.dbSuperuser(),
    `BEGIN;
     INSERT INTO app.b2b_payment_reconciliation_run (id, created_by, trigger_kind, business_date, period_start, period_end, started_at,
                                                     finished_at, gateway_provider, checked_attempt_count, checked_capture_count,
                                                     warning_count, high_count, truncated)
       SELECT :'putaran', NULL, 'scheduled', d, d::timestamp AT TIME ZONE 'Asia/Jakarta', (d + 1)::timestamp AT TIME ZONE 'Asia/Jakarta',
              now() - interval '3 seconds', now(), 'doku_simulation', ${String(dicek)}, 0, 0, ${String(dicek)}, false
         FROM (SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date - ${String(Math.trunc(hariLalu))} AS d) t;
     ${
       kasus === undefined
         ? ""
         : `INSERT INTO app.b2b_payment_reconciliation_item (id, b2b_payment_reconciliation_run_id, b2b_payment_attempt_id, b2b_invoice_id,
                                                      corporate_client_id, check_kind, attempt_status, gateway_status,
                                                      gateway_amount_idr, finding, severity, locked_fee_idr, actual_fee_idr)
       SELECT :'item', :'putaran', a.id, a.b2b_invoice_id, a.corporate_client_id, 'status_check', 'instruction_issued', 'paid',
              :'diterima'::bigint, 'receipt_without_notification', 'high', NULL, NULL
         FROM app.b2b_payment_attempt a WHERE a.id = :'percobaan';`
     }
     COMMIT;`,
    {
      putaran,
      item: uuidv7(),
      percobaan: kasus?.idPercobaan ?? "",
      diterima: String(kasus?.diterima ?? 0),
    },
  );
  return putaran;
}

/**
 * Mencoba menulis putaran dengan pelaku/jenis yang melanggar invarian database; mengembalikan `true` bila database
 * MENOLAK. Untuk skenario negatif TD-2000: putaran terjadwal kedua pada tanggal bisnis yang sama
 * (uqp_b2b_pay_recon_run_business_date_scheduled) dan putaran terjadwal berpelaku (ck_b2b_pay_recon_run_actor).
 */
export function putaranDitolak(jenis: "terjadwal_ganda" | "terjadwal_berpelaku", hariLalu: number): boolean {
  const pelaku = jenis === "terjadwal_berpelaku" ? "(SELECT id FROM app.account WHERE account_type = 'rs_admin' ORDER BY created_at LIMIT 1)" : "NULL";
  try {
    sql(
      E2E.dbSuperuser(),
      `INSERT INTO app.b2b_payment_reconciliation_run (id, created_by, trigger_kind, business_date, period_start, period_end, started_at,
                                                       finished_at, gateway_provider, checked_attempt_count, checked_capture_count,
                                                       warning_count, high_count, truncated)
         SELECT :'putaran', ${pelaku}, 'scheduled', d, d::timestamp AT TIME ZONE 'Asia/Jakarta', (d + 1)::timestamp AT TIME ZONE 'Asia/Jakarta',
                now(), now(), 'doku_simulation', 0, 0, 0, 0, false
           FROM (SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date - ${String(Math.trunc(hariLalu))} AS d) t;`,
      { putaran: uuidv7() },
    );
    return false;
  } catch {
    return true;
  }
}
