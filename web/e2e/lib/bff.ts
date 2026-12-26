// Panggilan BFF dan pembacaan amplop respons dari halaman (KHUSUS E2E), dipakai bersama korporat-cr021.spec.ts dan
// korporat-pemulihan.spec.ts. Panggilan memakai cookie sesi dan token CSRF sesi halaman, seperti klien aplikasi; token
// OIDC tidak pernah sampai ke peramban.

import type { Page } from "@playwright/test";

/** Panggilan BFF dari halaman (cookie sesi + token CSRF sesi), seperti klien aplikasi. */
export async function bff(page: Page, metode: "GET" | "POST" | "PUT" | "DELETE", jalur: string, body?: unknown): Promise<{ status: number; teks: string }> {
  return page.evaluate(
    async ({ metode, jalur, body }) => {
      const sesi = (await (await fetch("/auth/session", { credentials: "same-origin" })).json()) as {
        data?: { csrf_token?: string };
        csrf_token?: string;
      };
      const csrf = sesi.data?.csrf_token ?? sesi.csrf_token ?? "";
      const r = await fetch(`/bff${jalur}`, {
        method: metode,
        credentials: "same-origin",
        headers: { "x-csrf-token": csrf, ...(body === undefined ? {} : { "content-type": "application/json" }) },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      return { status: r.status, teks: await r.text() };
    },
    { metode, jalur, body },
  );
}

/** Status `GET /auth/session` BFF dari halaman (200 = sesi berlaku, 401 = tanpa sesi). */
export async function statusSesi(page: Page): Promise<number> {
  return page.evaluate(async () => (await fetch("/auth/session", { credentials: "same-origin" })).status);
}

/** Badan jawaban tanpa ID korelasi (satu-satunya bagian yang boleh berbeda antara dua jawaban "identik"). */
export function tanpaKorelasi(teks: string): string {
  return teks.replace(/"correlation_id":"[^"]*"/g, "");
}

/** Kode respons `metadata.rc` dari amplop (docs/05-response-codes.md). */
export function rc(teks: string): string | undefined {
  try {
    return (JSON.parse(teks) as { metadata?: { rc?: string } }).metadata?.rc;
  } catch {
    return undefined;
  }
}
