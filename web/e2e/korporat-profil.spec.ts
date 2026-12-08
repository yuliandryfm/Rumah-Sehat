// CR-054 paket 1: uji ujung ke ujung halaman Profil perusahaan web korporat (hanya baca) di peramban sungguhan, dari sisi
// HR: perusahaan Menunggu verifikasi lalu Aktif, NPWP tersamar, isolasi antar perusahaan lewat BFF.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-profil.spec.ts` (stack sekali pakai yang sama dengan
// korporat-grup.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Semua data sintetis
// (domain `uji.invalid`, NIB/NPWP acak). Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_PROFIL diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  dataPerusahaan,
  daftarPerusahaan,
  jeda,
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { bff } from "./lib/bff.ts";
import { buatAdmin, passwordAcak } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let verifikator: Page;
let halamanA: Page;
let halamanB: Page;
let dataA: DataPerusahaan;
let dataB: DataPerusahaan;

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman penuh di dua lebar untuk tinjauan visual (pola korporat-cuplikan.spec.ts). */
async function foto(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_PROFIL"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

/** Perusahaan terdaftar dengan HR yang sudah masuk dan ketiga dokumen terunggah (Menunggu verifikasi). */
async function perusahaanMenunggu(browser: Browser, d: DataPerusahaan): Promise<Page> {
  const hr = akunBaru(d.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, d);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  return p;
}

async function setujui(d: DataPerusahaan): Promise<void> {
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${d.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const v = await buatAdmin("verifikator-profil", ["verifier"]);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  dataA = dataPerusahaan("P");
  dataB = dataPerusahaan("Q");
  halamanA = await perusahaanMenunggu(browser, dataA);
  halamanB = await perusahaanMenunggu(browser, dataB);
  await setujui(dataB);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

const ekor = (npwp: string): string => npwp.slice(-4);

test("PR-1: menu Profil perusahaan terbuka saat Menunggu verifikasi; NPWP tersamar dan arahan ke Status verifikasi", async () => {
  await halamanA.goto(`${E2E.korporat()}/`);
  const menu = halamanA.getByRole("navigation", { name: "Menu" });
  await menu.getByRole("link", { name: "Profil perusahaan" }).click();
  await halamanA.waitForURL(/\/profil-perusahaan$/);
  await expect(menu.getByRole("link", { name: "Profil perusahaan" })).toHaveAttribute("aria-current", "page");
  const data = halamanA.getByRole("region", { name: "Data perusahaan" });
  await expect(data.getByText(dataA.namaBadan)).toBeVisible();
  await expect(data.getByText(dataA.nib)).toBeVisible();
  await expect(data.getByText(`•••• ${ekor(dataA.npwp)}`)).toBeVisible();
  await expect(halamanA.getByText("Perusahaan Anda belum aktif")).toBeVisible();
  const status = halamanA.getByRole("region", { name: "Status perusahaan" });
  await expect(status.getByText("Menunggu verifikasi")).toBeVisible();
  await expect(status.getByText("Belum aktif")).toBeVisible();
  await expect(halamanA.getByText("3 dari 3 dokumen tersimpan.")).toBeVisible();
  // NPWP penuh tidak pernah ada di halaman maupun di respons API.
  expect(await halamanA.content()).not.toContain(dataA.npwp);
  const r = await bff(halamanA, "GET", "/v1/corporate/company-profile");
  expect(r.status, r.teks).toBe(200);
  expect(r.teks).not.toContain(dataA.npwp);
  await foto(halamanA, "31-profil-menunggu");
});

test("PR-2: setelah disetujui: status Aktif, Aktif sejak terisi, tautan Kelola Tim HR; tanpa tombol ubah atau unduh", async () => {
  await setujui(dataA);
  await halamanA.goto(`${E2E.korporat()}/profil-perusahaan`);
  const status = halamanA.getByRole("region", { name: "Status perusahaan" });
  await expect(status.getByText("Aktif", { exact: true })).toBeVisible();
  await expect(status.getByText(/WIB$/).first()).toBeVisible();
  await expect(halamanA.getByText("Perusahaan Anda belum aktif")).toHaveCount(0);
  const tim = halamanA.getByRole("region", { name: "Tim HR" });
  await expect(tim.getByRole("link", { name: "Kelola Tim HR" })).toHaveAttribute("href", "/kelola-hr");
  await expect(halamanA.getByRole("main").getByRole("button")).toHaveCount(0);
  await expect(halamanA.getByRole("main").getByText(/Unduh|Ubah data/)).toHaveCount(0);
  await foto(halamanA, "30-profil-aktif");
});

test("PR-3: isolasi: setiap HR hanya melihat perusahaannya; ID perusahaan lain di query diabaikan", async () => {
  const a = await bff(halamanA, "GET", "/v1/corporate/company-profile");
  const b = await bff(halamanB, "GET", "/v1/corporate/company-profile");
  expect(a.status).toBe(200);
  expect(b.status).toBe(200);
  for (const bocor of [dataB.namaBadan, dataB.nib, dataB.alamat]) expect(a.teks).not.toContain(bocor);
  for (const bocor of [dataA.namaBadan, dataA.nib, dataA.alamat]) expect(b.teks).not.toContain(bocor);
  const disuntik = await bff(halamanA, "GET", "/v1/corporate/company-profile?corporate_client_id=0190a5d0-0000-7000-8000-000000000001");
  expect(disuntik.status).toBe(200);
  const data = (teks: string): unknown => (JSON.parse(teks) as { data?: unknown }).data;
  expect(data(disuntik.teks)).toEqual(data(a.teks));
  await halamanB.goto(`${E2E.korporat()}/profil-perusahaan`);
  await expect(halamanB.getByRole("region", { name: "Data perusahaan" }).getByText(dataB.namaBadan)).toBeVisible();
  expect(await halamanB.content()).not.toContain(dataA.namaBadan);
});
