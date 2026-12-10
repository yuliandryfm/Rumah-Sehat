// Pembacaan audit untuk E2E (KHUSUS E2E): menunggu outbox audit habis direlay ke database audit, lalu membaca event
// lewat login pemeriksa audit (hanya baca). Data sintetis.

import { expect } from "@playwright/test";
import { jeda } from "./alur.ts";
import { sql } from "./fixture.ts";
import { E2E } from "./lingkungan.ts";

/** Menunggu `app.audit_outbox` kosong (relay audit menyalin event ke database audit; AUDIT_RELAY_POLL_MS=200). */
export async function tungguRelayAudit(batasDetik = 120): Promise<void> {
  let sisa = "?";
  for (let i = 0; i < batasDetik && sisa !== "0"; i++) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa !== "0") await jeda(1_000);
  }
  expect(sisa, "outbox audit habis direlay").toBe("0");
}

/** Satu nilai dari database audit (login pemeriksa audit, hanya baca). */
export function sqlAudit(perintah: string, variabel: Record<string, string> = {}): string {
  return sql(E2E.dbAudit(), perintah, variabel);
}
