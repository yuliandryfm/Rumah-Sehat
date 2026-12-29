// TD-322: panel Pemulihan akses HR (backoffice, Layanan Pelanggan) menampilkan tautan "Masuk lagi" pada galat 401 dan
// tidak pada galat 500. Galat dipicu dengan `page.route` pada panggilan klien ke BFF (`/bff/backoffice/v1/
// corporate-access-recovery-requests`, dipanggil dari peramban, jadi dapat dicegat); sesi dan backend lain sungguhan.
// Tautan harus menuju rute login BFF yang sudah ada dengan `return_to` jalur halaman, dan membuka login sungguhan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-pemulihan-masuk-lagi.spec.ts`. Cuplikan desktop
// 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN diisi.

import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { jeda, masuk } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { RC } from "../packages/api-client/src/amplop.ts";

test.describe.configure({ mode: "serial" });

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;
const DIR = process.env["E2E_CUPLIKAN"] ?? "";
const ANTREAN = /\/bff\/backoffice\/v1\/corporate-access-recovery-requests(\?.*)?$/;

let konteks: BrowserContext;
let halaman: Page;

async function foto(nama: string): Promise<void> {
  if (DIR === "") return;
  await halaman.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await halaman.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await halaman.setViewportSize({ width: l.width, height: l.height });
    await halaman.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await halaman.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await halaman.setViewportSize({ width: 1440, height: 900 });
}

/** Antrean dijawab `status` (GET saja; metode lain diteruskan). */
async function jawabAntrean(status: number): Promise<void> {
  await halaman.unroute(ANTREAN);
  await halaman.route(ANTREAN, (r) =>
    r.request().method() === "GET"
      ? r.fulfill({ status, contentType: "application/json", body: JSON.stringify({ error: { code: status === 401 ? RC.belumLogin : RC.galatSistem, message: "x" } }) })
      : r.continue(),
  );
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(240_000);
  const cs = await buatAdmin("cs-masuk-lagi", ["customer_service"]);
  konteks = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  halaman = await konteks.newPage();
  await masuk(halaman, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  await konteks.close().catch(() => undefined);
});

test("ML-1: antrean 401 menampilkan Masuk lagi dengan return_to jalur halaman, dan tautan memulai login BFF yang kembali ke halaman yang sama", async () => {
  test.setTimeout(120_000);
  await jawabAntrean(401);
  await halaman.goto(`${E2E.backoffice()}/pemulihan-akses`);
  const alert = halaman.getByRole("alert").filter({ hasText: "Sesi Anda berakhir. Masuk lagi untuk melanjutkan." });
  await expect(alert).toBeVisible();
  const tautan = alert.getByRole("link", { name: "Masuk lagi" });
  await expect(tautan).toHaveAttribute("href", "/auth/login?return_to=%2Fpemulihan-akses");
  await foto("pemulihan-401-masuk-lagi");
  // Sesi SSO masih aktif, jadi login BFF kembali ke jalur semula; antrean kini dijawab backend sungguhan.
  await halaman.unroute(ANTREAN);
  const permintaanLogin = halaman.waitForRequest((r) => new URL(r.url()).pathname === "/auth/login");
  await tautan.click();
  const login = new URL((await permintaanLogin).url());
  expect(login.searchParams.get("return_to")).toBe("/pemulihan-akses");
  await expect(halaman.getByRole("heading", { level: 1, name: "Pemulihan akses HR" })).toBeVisible({ timeout: 30_000 });
  expect(new URL(halaman.url()).pathname).toBe("/pemulihan-akses");
  await expect(halaman.getByText("Sesi Anda berakhir.")).toHaveCount(0);
});

test("ML-2 (negatif): antrean 500 menampilkan galat tanpa tautan Masuk lagi", async () => {
  test.setTimeout(120_000);
  await jawabAntrean(500);
  await halaman.goto(`${E2E.backoffice()}/pemulihan-akses`);
  await expect(halaman.getByRole("alert").filter({ hasText: "Antrean gagal dimuat" })).toBeVisible();
  await expect(halaman.getByRole("link", { name: "Masuk lagi" })).toHaveCount(0);
  await halaman.unroute(ANTREAN);
});

// TD-2814: pola yang sama di layar lain (Pesanan korporat, Layanan Pelanggan) lewat PesanGalat bersama.
const PESANAN = /\/bff\/backoffice\/v1\/corporate-orders(\?.*)?$/;

/** Daftar pesanan korporat dijawab `status` (GET saja; metode lain diteruskan). */
async function jawabPesanan(status: number): Promise<void> {
  await halaman.unroute(PESANAN);
  await halaman.route(PESANAN, (r) =>
    r.request().method() === "GET"
      ? r.fulfill({ status, contentType: "application/json", body: JSON.stringify({ error: { code: status === 401 ? RC.belumLogin : RC.galatSistem, message: "x" } }) })
      : r.continue(),
  );
}

test("ML-3 (TD-2814): daftar Pesanan korporat 401 menampilkan Masuk lagi dengan return_to jalur halaman", async () => {
  test.setTimeout(120_000);
  await jawabPesanan(401);
  await halaman.goto(`${E2E.backoffice()}/pesanan-korporat`);
  const alert = halaman.getByRole("alert").filter({ hasText: "Daftar pesanan gagal dimuat" });
  await expect(alert).toContainText("Sesi Anda berakhir. Masuk lagi untuk melanjutkan.");
  await expect(alert.getByRole("link", { name: "Masuk lagi" })).toHaveAttribute("href", "/auth/login?return_to=%2Fpesanan-korporat");
  await foto("pesanan-korporat-401-masuk-lagi");
});

test("ML-4 (negatif, TD-2814): daftar Pesanan korporat 500 tanpa tautan Masuk lagi", async () => {
  test.setTimeout(120_000);
  await jawabPesanan(500);
  await halaman.goto(`${E2E.backoffice()}/pesanan-korporat`);
  await expect(halaman.getByRole("alert").filter({ hasText: "Daftar pesanan gagal dimuat" })).toBeVisible();
  await expect(halaman.getByRole("link", { name: "Masuk lagi" })).toHaveCount(0);
  await halaman.unroute(PESANAN);
});
