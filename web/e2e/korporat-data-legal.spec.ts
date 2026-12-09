// CR-054 paket 2 Bagian B (jawaban pemilik Q3 KEPUTUSAN-1599, Q4 KEPUTUSAN-1600): uji ujung ke ujung pengajuan
// perubahan nama badan usaha/NIB/NPWP oleh Super Admin HR di web korporat dan keputusan Verifikator di Back Office
// (tolak lalu setujui), serta penetapan Super Admin HR oleh Verifikator dengan bukti kewenangan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-data-legal.spec.ts` (stack sekali pakai yang sama dengan
// korporat-profil.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Semua data
// sintetis (domain `uji.invalid`, NIB/NPWP acak). Cuplikan desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_P2B diisi
// (subdirektori `korporat/` dan `backoffice/`).

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  angka,
  dataPerusahaan,
  daftarPerusahaan,
  jeda,
  masuk,
  masukPertama,
  pngSintetis,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { bff } from "./lib/bff.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let verifikator: Page;
let hr: Page;
let data: DataPerusahaan;
let namaBaru: string;
let npwpBaru: string;

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman penuh di dua lebar (pola korporat-profil.spec.ts). */
async function foto(p: Page, app: "korporat" | "backoffice", nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN_P2B"];
  if (dir === undefined || dir === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${app}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1440, height: 900 });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const v = await buatAdmin("verifikator-legal", ["verifier"]);
  verifikator = await konteksBaru(browser, true);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  data = dataPerusahaan("L");
  const akun = akunBaru(data.emailHr, passwordAcak());
  hr = await konteksBaru(browser, true);
  await hr.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(hr, data);
  await aktivasiDariEmail(hr, akun, emailTerpakai);
  await masukPertama(hr, E2E.korporat(), akun);
  await hr.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(hr, label, 70 + i * 35);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  namaBaru = `PT Uji Sintetis Baru ${angka(4)}`;
  npwpBaru = angka(16);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

async function ajukan(nama: string, npwp: string, nilaiBerkas: number): Promise<void> {
  await hr.goto(`${E2E.korporat()}/profil-perusahaan`);
  await hr.getByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" }).click();
  const form = hr.getByRole("form", { name: "Ajukan perubahan data perusahaan" });
  await expect(form.getByLabel("Nama badan usaha")).toHaveValue(data.namaBadan);
  await form.getByLabel("Nama badan usaha").fill(nama);
  await form.getByLabel("NPWP baru (opsional)").fill(npwp);
  await form.getByLabel("Dokumen NPWP").setInputFiles({ name: "npwp-baru.png", mimeType: "image/png", buffer: pngSintetis(nilaiBerkas) });
  if (nilaiBerkas === 120) await foto(hr, "korporat", "50-ajukan-perubahan-form");
  await form.getByRole("button", { name: "Kirim pengajuan" }).click();
  await expect(hr.getByText("Pengajuan terkirim")).toBeVisible({ timeout: 30_000 });
}

test("DL-1: Super Admin mengajukan perubahan; status Menunggu tampil; data lama tetap berlaku; NPWP baru tersamar", async () => {
  await ajukan(namaBaru, npwpBaru, 120);
  await expect(hr.getByText("Pengajuan perubahan data sedang diperiksa")).toBeVisible();
  await expect(hr.getByRole("region", { name: "Data perusahaan" }).getByText(data.namaBadan)).toBeVisible();
  // Selama menunggu: tombol pengajuan tidak ditawarkan; NPWP baru tersamar.
  await expect(hr.getByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" })).toHaveCount(0);
  expect(await hr.content()).not.toContain(npwpBaru);
  await foto(hr, "korporat", "51-pengajuan-menunggu");
  // Pengajuan kedua selama masih terbuka (409 3135) diuji di tests/corporate_legal_change.rs; API profil memuat status.
  const r = await bff(hr, "GET", "/v1/corporate/company-profile");
  expect(r.teks).toContain('"status":"pending"');
  expect(r.teks).not.toContain(npwpBaru);
});

test("DL-2: Verifikator membandingkan data dan menolak; HR melihat alasan; data tidak berubah", async () => {
  await verifikator.goto(`${E2E.backoffice()}/perubahan-data-perusahaan`);
  await expect(verifikator.getByRole("link", { name: "Perubahan data perusahaan" })).toHaveAttribute("aria-current", "page");
  await expect(verifikator.getByRole("row", { name: new RegExp(data.namaBadan) })).toContainText("Nama badan usaha, NPWP");
  await foto(verifikator, "backoffice", "60-antrean-perubahan");
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  const panel = verifikator.getByRole("region", { name: "Detail pengajuan" });
  await expect(panel.getByTestId("baru-legal_name")).toHaveText(namaBaru);
  await expect(panel.getByTestId("lama-npwp")).toHaveText(data.npwp);
  await expect(panel.getByTestId("baru-npwp")).toHaveText(npwpBaru);
  await panel.getByRole("button", { name: "Buka Dokumen NPWP" }).click();
  await expect(panel.locator("img, iframe, object").first()).toBeVisible({ timeout: 30_000 });
  await foto(verifikator, "backoffice", "61-detail-perubahan");
  await panel.getByLabel("Alasan penolakan").selectOption({ index: 1 });
  await panel.getByRole("button", { name: "Tolak" }).click();
  await expect(verifikator.getByText(/Pengajuan ditolak/)).toBeVisible();
  await hr.goto(`${E2E.korporat()}/profil-perusahaan`);
  await expect(hr.getByText("Pengajuan perubahan data ditolak")).toBeVisible();
  await expect(hr.getByRole("region", { name: "Data perusahaan" }).getByText(data.namaBadan)).toBeVisible();
  await foto(hr, "korporat", "52-pengajuan-ditolak");
});

test("DL-3: pengajuan ulang disetujui; data baru berlaku di profil; NPWP lama diganti", async () => {
  await ajukan(namaBaru, npwpBaru, 140);
  await verifikator.goto(`${E2E.backoffice()}/perubahan-data-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail pengajuan" }).getByRole("button", { name: "Setujui perubahan" }).click();
  await expect(verifikator.getByText(/Perubahan disetujui/)).toBeVisible();
  await foto(verifikator, "backoffice", "62-perubahan-disetujui");
  await hr.goto(`${E2E.korporat()}/profil-perusahaan`);
  await expect(hr.getByText("Perubahan data perusahaan disetujui")).toBeVisible();
  await expect(hr.getByRole("region", { name: "Data perusahaan" }).getByText(namaBaru).first()).toBeVisible();
  await expect(hr.getByRole("region", { name: "Data perusahaan" }).getByText(`•••• ${npwpBaru.slice(-4)}`).first()).toBeVisible();
  await foto(hr, "korporat", "53-pengajuan-disetujui");
  expect(sql(E2E.dbSuperuser(), "SELECT legal_name FROM app.corporate_client WHERE nib = :'n' AND deleted_at IS NULL", { n: data.nib })).toBe(namaBaru);
});

test("DL-4: Verifikator menetapkan HR biasa sebagai Super Admin dengan bukti kewenangan; Super Admin lama tetap", async ({ browser }) => {
  const biasa = akunBaru(`hr-legal-${String(Date.now())}@uji.invalid`, passwordAcak());
  await hr.goto(`${E2E.korporat()}/kelola-hr`);
  await hr.getByRole("button", { name: "Undang rekan HR" }).click();
  await hr.getByLabel("Email HR yang diundang").fill(biasa.email);
  await hr.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(hr.locator(".rs-alert__title", { hasText: "Undangan diproses" })).toBeVisible();
  const p = await konteksBaru(browser);
  await aktivasiDariEmail(p, biasa, emailTerpakai);
  await masukPertama(p, E2E.korporat(), biasa);

  await verifikator.goto(`${E2E.backoffice()}/perubahan-data-perusahaan`);
  await verifikator.getByRole("button", { name: "Tetapkan Super Admin HR" }).click();
  const cari = verifikator.getByRole("form", { name: "Cari perusahaan" });
  await cari.getByLabel("NIB perusahaan").fill(data.nib);
  await cari.getByRole("button", { name: "Cari perusahaan" }).click();
  await verifikator.getByRole("button", { name: `Pilih ${namaBaru}` }).click();
  const form = verifikator.getByRole("form", { name: "Tetapkan Super Admin HR" });
  await expect(form.getByText(/masih punya 1 Super Admin HR aktif/)).toBeVisible();
  await form.locator('input[type="radio"]:not([disabled])').first().check();
  await form.getByLabel("Alasan penetapan").selectOption("super_admin_unreachable");
  await form.getByLabel("Bukti kewenangan").setInputFiles({ name: "surat-kuasa.png", mimeType: "image/png", buffer: pngSintetis(160) });
  await foto(verifikator, "backoffice", "63-tetapkan-super-admin");
  await form.getByRole("button", { name: "Tetapkan sebagai Super Admin HR" }).click();
  await expect(verifikator.getByText(/ditetapkan\. Semua HR aktif perusahaan menerima email/)).toBeVisible({ timeout: 30_000 });
  await foto(verifikator, "backoffice", "64-super-admin-ditetapkan");

  const daftar = await bff(p, "GET", "/v1/corporate/members");
  const anggota = (JSON.parse(daftar.teks) as { data: { items: { role: string; is_self: boolean }[] } }).data.items;
  expect(anggota.find((x) => x.is_self)?.role).toBe("super_admin");
  expect(anggota.filter((x) => x.role === "super_admin")).toHaveLength(2);
  await p.goto(`${E2E.korporat()}/profil-perusahaan`);
  await expect(p.getByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" })).toBeVisible();
});
