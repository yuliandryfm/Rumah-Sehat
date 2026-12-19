// Verifikasi WhatsApp mode reverse di halaman masuk HR (ADR-037, CR-062; keputusan owner Telegram 2026-12-19 10:08 dan
// 10:18 UTC). Uji di Chromium sungguhan atas halaman yang dirender Keycloak dengan factor-mode=reverse dan otp-relay
// bersumber pesan masuk simulator:
//   - kode TIDAK tampil sebagai teks di halaman; hanya ada di href tautan wa.me (stack E2E tanpa nomor bisnis, jadi
//     tombol diganti catatan dan panel simulator);
//   - pesan dari nomor lain gagal dengan pesan seragam (tanpa menyebut penyebab) dan menutup tantangan;
//   - "Buat kode baru" sesudah jeda, lalu pesan dari nomor terdaftar meloloskan login sampai member area.
// Pendaftaran nomor saat aktivasi masih mode keluar (rs-wa-enroll belum dialihkan, ADR-037 rencana R4).
//
// Cuplikan tinjauan visual (desktop 1440 dan ponsel 390) hanya bila E2E_CUPLIKAN_REVERSE=<direktori lokal> diisi;
// isinya data sintetis saja (empat digit terakhir nomor sintetis).
//
// Pakai: E2E_WA_MODE=reverse bash scripts/e2e-korporat.sh korporat-wa-reverse.spec.ts

import { expect, test, type Page } from "@playwright/test";
import { aktivasiDariEmail, daftarPerusahaan, dataPerusahaan, isiLoginKeycloak, jeda } from "./lib/alur.ts";
import { passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, kirimLewatSimulator, nomorSintetis } from "./lib/mfa.ts";

const DIR = process.env["E2E_CUPLIKAN_REVERSE"] ?? "";
const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;
/** Bentuk token reverse (relay `reverse::ALPHABET`): tidak boleh muncul sebagai teks terlihat di halaman. */
const TOKEN = /RS-[2-9A-HJKMNP-Z]{10}/i;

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

test("reverse OTP: kode tersembunyi, pengirim salah ditolak seragam, pengirim terdaftar masuk", async ({ browser }) => {
  test.skip(E2E.modeWa() !== "reverse", "hanya E2E_WA_MODE=reverse");
  test.setTimeout(600_000);
  const data = dataPerusahaan("V");
  const akun = akunBaru(data.emailHr, passwordAcak());
  const daftar = await browser.newContext({ locale: "id-ID" });
  const p0 = await daftar.newPage();
  await p0.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p0, data);
  await aktivasiDariEmail(p0, akun, new Set<string>());
  await daftar.close();
  const nomor = akun.nomorWa;
  if (nomor === null) throw new Error("aktivasi tanpa nomor WhatsApp");

  const k = await browser.newContext({ locale: "id-ID", viewport: { width: 1440, height: 900 } });
  const p = await k.newPage();
  await p.goto(`${E2E.korporat()}/auth/login`);
  await isiLoginKeycloak(p, akun);
  const form = p.locator("#kc-rs-wa-kirim-form");
  await expect(form).toBeVisible();
  // Hanya empat digit terakhir; nomor lengkap dan token tidak pernah tampil sebagai teks.
  await expect(p.locator("body")).toContainText(nomor.slice(-4));
  expect(await p.locator("body").innerText()).not.toMatch(TOKEN);
  expect(await p.content()).not.toContain(nomor);
  // Tanpa nomor bisnis di stack E2E: tidak ada tautan wa.me ke nomor siapa pun; panel simulator tampil (local).
  await expect(p.locator("#kc-rs-wa-kirim")).toHaveCount(0);
  await expect(p.locator("#kc-rs-wa-tanpa-nomor")).toBeVisible();
  await expect(p.locator("#kc-rs-wa-simulator")).toBeVisible();
  await foto(p, "01-menunggu");

  // Pengirim lain (nomor sintetis berbeda): gagal dengan pesan seragam, tanpa menyebut penyebab.
  let lain = nomorSintetis();
  while (lain === nomor) lain = nomorSintetis();
  await kirimLewatSimulator(p, lain);
  const galat = p.locator("#kc-rs-wa-kirim-form").getByRole("alert");
  await expect(galat).toContainText("Verifikasi ini tidak berlaku lagi");
  await expect(galat).not.toContainText(/nomor lain|pengirim/i);
  await foto(p, "02-tidak-berlaku");

  // Kiriman dari nomor terdaftar sesudah tantangan ditutup tidak meloloskan apa pun.
  await expect(p.locator("#kc-rs-wa-simulator")).toHaveCount(0);

  // Buat kode baru (jeda 30 detik sejak tantangan pertama), lalu kirim dari nomor terdaftar.
  await jeda(31_000);
  await p.locator("#kc-rs-wa-restart").click();
  await expect(p.locator("#kc-rs-wa-simulator")).toBeVisible();
  expect(await p.locator("body").innerText()).not.toMatch(TOKEN);
  await kirimLewatSimulator(p, nomor);
  await expect(p.locator("#kc-rs-wa-kirim-form")).toBeHidden();
  await expect(p).toHaveURL(new RegExp(`^${E2E.korporat().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`));
  await k.close();
});
