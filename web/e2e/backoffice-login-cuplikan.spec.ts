// Cuplikan halaman masuk Back Office (tema Keycloak realm `admin`, CR-055 paket 2, arah 4 hijau) untuk tinjauan visual
// terhadap rancangan docs/design/backoffice-2026-12/arah-4-hijau/01-masuk-*.png. Bukan uji perilaku spesifikasi; hanya
// berjalan bila E2E_CUPLIKAN=<direktori lokal> diisi, selain itu dilewati.
//
// Pakai: E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh backoffice-login-cuplikan.spec.ts
//
// Data sintetis: akun admin sekali pakai dari fixture (email @uji.invalid). Tidak ada password atau kode yang tampil:
// isian password tersamar, kode autentikator yang diketik hanya tiga digit contoh (sama dengan mockup, bukan kode
// sungguhan), kode salah "000000", dan kode QR serta kunci teks pendaftaran TOTP ditutup `mask` saat difoto.

import { expect, test, type Browser, type Locator, type Page } from "@playwright/test";
import { isiLoginKeycloak, jeda } from "./lib/alur.ts";
import { buatAdmin, emailAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, selesaikanMfa } from "./lib/mfa.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

test.describe.configure({ mode: "serial" });
test.skip(DIR === "", "cuplikan tinjauan visual: isi E2E_CUPLIKAN=<direktori>");

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

async function halamanBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  return k.newPage();
}

/**
 * Foto halaman penuh di dua lebar. Di image Playwright `system-ui` jatuh ke font tanpa huruf tebal; khusus cuplikan
 * tumpukan font isi diganti Liberation Sans (sama dengan render mockup). Judul tetap Instrument Sans dari tema.
 */
async function foto(p: Page, nama: string, tutup: Locator[] = []): Promise<void> {
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(400);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true, mask: tutup });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

test("BO-L1: langkah password, galat seragam, Lupa password", async ({ browser }) => {
  const p = await halamanBaru(browser);
  await p.goto(`${E2E.backoffice()}/auth/login`);
  await expect(p.locator("#kc-form-login")).toBeVisible();
  await foto(p, "01-masuk-password");

  await p.locator("#username").fill(emailAcak("staf-contoh"));
  await p.locator("#password").fill("bukan-password-sungguhan");
  await jeda();
  await p.locator("#kc-login").click();
  await expect(p.locator("#kc-login-error")).toBeVisible();
  await foto(p, "02-masuk-galat");

  await p.locator("#kc-forgot-password").click();
  await expect(p.locator("#kc-reset-password-form")).toBeVisible();
  await foto(p, "03-lupa-password");
  await p.context().close();
});

test("BO-L2: pendaftaran TOTP pertama, langkah kode autentikator berkotak, kode salah", async ({ browser }) => {
  test.setTimeout(300_000);
  const v = await buatAdmin("verifikator-contoh", ["verifier"]);

  const p1 = await halamanBaru(browser);
  await p1.goto(`${E2E.backoffice()}/auth/login`);
  await isiLoginKeycloak(p1, v.akun);
  await expect(p1.locator("#kc-totp-settings-form")).toBeVisible();
  await foto(p1, "04-daftar-totp", [p1.locator("#kc-totp-secret-qr-code"), p1.locator("#kc-totp-secret-key")]);
  await selesaikanMfa(p1, v.akun);
  await p1.waitForURL((u) => u.origin === new URL(E2E.backoffice()).origin, { timeout: 30_000 });
  await p1.context().close();

  // Sesi baru: password lalu layar kode autentikator (pola mockup: tiga digit terisi, kotak keempat aktif).
  const p2 = await halamanBaru(browser);
  await p2.goto(`${E2E.backoffice()}/auth/login`);
  await isiLoginKeycloak(p2, akunBaru(v.akun.email, v.akun.password));
  await expect(p2.locator("#kc-otp-login-form .rs-kode--aktif")).toBeVisible();
  const isian = p2.getByRole("textbox", { name: "Kode 6 digit" });
  await expect(isian).toHaveAttribute("name", "otp");
  await isian.click();
  await isian.pressSequentially("481");
  await expect(p2.locator(".rs-kode__sel--aktif")).toHaveCount(1);
  await foto(p2, "05-kode-autentikator");

  await isian.fill("000000");
  await jeda();
  await p2.locator("#kc-login").click();
  await expect(p2.locator("#input-error-otp-code")).toBeVisible();
  await foto(p2, "06-kode-salah");
  await p2.context().close();
});
