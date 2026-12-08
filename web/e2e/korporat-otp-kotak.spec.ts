// Isian kode WhatsApp berkotak per karakter di halaman masuk HR (tema Keycloak korporat; permintaan owner Telegram
// 2026-12-08 06:10 UTC). Uji perilaku di Chromium sungguhan atas halaman yang dirender Keycloak: satu label untuk seluruh
// kode, kotak sejumlah panjang kode, ketik per karakter, backspace, panah, tempel kode lengkap, galat kode salah,
// lalu masuk dengan kode benar (nilai yang dikirim tetap satu isian `otp`, kontrak provider rs-wa-otp tidak berubah).
//
// Cuplikan tinjauan visual (desktop 1440 dan ponsel 390; kosong, terisi sebagian, galat) hanya bila
// E2E_CUPLIKAN_OTP=<direktori lokal> diisi. Yang tampil di cuplikan hanya data sintetis: empat digit terakhir nomor
// sintetis dan karakter ketikan contoh yang bukan kode relay; kode tetap relay tidak pernah diketik saat difoto.
//
// Pakai: bash scripts/e2e-korporat.sh korporat-otp-kotak.spec.ts

import { expect, test, type Locator, type Page } from "@playwright/test";
import { aktivasiDariEmail, daftarPerusahaan, dataPerusahaan, isiLoginKeycloak, jeda } from "./lib/alur.ts";
import { passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, isiKodeWa } from "./lib/mfa.ts";

const DIR = process.env["E2E_CUPLIKAN_OTP"] ?? "";
const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

/** Kode salah yang pasti berbeda dari kode relay dan tetap berbentuk sah (6 karakter A-Z0-9). */
function kodeSalah(): string {
  const benar = E2E.kodeWa();
  const awal = benar.startsWith("Z") ? "Y" : "Z";
  return awal + benar.slice(1);
}

async function foto(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await jeda(400);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

const isiKotak = (wadah: Locator): Promise<string[]> => wadah.locator(".rs-kode__sel").evaluateAll((e) => e.map((x) => x.textContent));
const kotakAktif = (wadah: Locator): Promise<number> =>
  wadah.locator(".rs-kode__sel").evaluateAll((e) => e.findIndex((x) => x.classList.contains("rs-kode__sel--aktif")));

test("kode WhatsApp berkotak: ketik, backspace, panah, tempel, galat, lalu masuk", async ({ browser }) => {
  test.setTimeout(600_000);
  const data = dataPerusahaan("O");
  const akun = akunBaru(data.emailHr, passwordAcak());
  const daftar = await browser.newContext({ locale: "id-ID" });
  const p0 = await daftar.newPage();
  await p0.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p0, data);
  // Aktivasi melewati langkah kode rs-wa-enroll yang memakai isian berkotak yang sama (lib/mfa.ts ketikKodeWa).
  await aktivasiDariEmail(p0, akun, new Set<string>());
  await daftar.close();

  const k = await browser.newContext({ locale: "id-ID", viewport: { width: 1440, height: 900 } });
  const p = await k.newPage();
  await p.goto(`${E2E.korporat()}/auth/login`);
  await isiLoginKeycloak(p, akun);
  const form = p.locator("#kc-rs-wa-otp-form");
  await expect(form).toBeVisible();

  const panjang = E2E.kodeWa().length;
  const wadah = form.locator(".rs-kode");
  const isian = form.getByRole("textbox", { name: "Kode dari WhatsApp" });
  // Satu isian berlabel, kotak dekoratif aria-hidden sejumlah panjang kode, skrip aktif.
  await expect(form.locator("input[name=otp]")).toHaveCount(1);
  await expect(isian).toHaveAttribute("autocomplete", "one-time-code");
  await expect(isian).toHaveAttribute("maxlength", String(panjang));
  await expect(wadah).toHaveClass(/rs-kode--aktif/);
  await expect(form.locator(".rs-kode__kotak")).toHaveAttribute("aria-hidden", "true");
  await expect(form.locator(".rs-kode__sel")).toHaveCount(panjang);
  await expect(isian).toBeFocused();
  expect(await kotakAktif(wadah)).toBe(0);
  await foto(p, "01-kosong");

  // Ketik per karakter: huruf kecil menjadi besar, pemisah ditolak, kotak aktif maju.
  await isian.pressSequentially("k7-q");
  await expect(isian).toHaveValue("K7Q");
  expect((await isiKotak(wadah)).slice(0, 4)).toEqual(["K", "7", "Q", ""]);
  expect(await kotakAktif(wadah)).toBe(3);
  await foto(p, "02-sebagian");
  await isian.focus();

  // Backspace kembali ke kotak sebelumnya; panah kiri memilih kotak berisi dan ketikan menimpanya.
  await p.keyboard.press("Backspace");
  await expect(isian).toHaveValue("K7");
  expect(await kotakAktif(wadah)).toBe(2);
  await p.keyboard.press("ArrowLeft");
  expect(await kotakAktif(wadah)).toBe(1);
  await p.keyboard.type("x");
  await expect(isian).toHaveValue("KX");
  await p.keyboard.press("ArrowRight");
  expect(await kotakAktif(wadah)).toBe(2);

  // Tempel kode lengkap (dengan spasi dan tanda hubung dari pesan) menggantikan seluruh isi.
  const salah = kodeSalah();
  await isian.evaluate(
    (el, teks) => {
      const dt = new DataTransfer();
      dt.setData("text/plain", teks);
      el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    },
    ` ${salah.slice(0, 3).toLowerCase()}-${salah.slice(3)} `,
  );
  await expect(isian).toHaveValue(salah);
  expect((await isiKotak(wadah)).join("")).toBe(salah);

  // Kode salah: halaman dirender ulang dengan galat yang terhubung ke isian.
  await jeda();
  await form.locator("#kc-login").click();
  await expect(form.getByRole("alert")).toContainText("Kode tidak sesuai atau sudah tidak berlaku");
  const isianGalat = p.locator("#kc-rs-wa-otp-form").getByRole("textbox", { name: "Kode dari WhatsApp" });
  await expect(isianGalat).toHaveAttribute("aria-invalid", "true");
  await expect(isianGalat).toHaveAttribute("aria-describedby", "kc-rs-wa-feedback");
  await expect(p.locator("#kc-rs-wa-otp-form .rs-kode")).toHaveClass(/rs-kode--galat/);
  await foto(p, "03-galat");

  // Kode benar lewat ketikan per karakter (helper yang sama dengan alur masuk lain): galat dilepas, lalu masuk.
  await isiKodeWa(p);
  await p.waitForURL((u) => u.origin === new URL(E2E.korporat()).origin, { timeout: 30_000 });
  await k.close();
});
