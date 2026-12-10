// CR-057 Paket 1C (US-1927 AC1-AC3, ADR-036 butir 5): uji ujung ke ujung tarif biaya layanan pembayaran korporat di Back
// Office pada peramban sungguhan. Keuangan menyimpan tarif virtual account (ditambahkan ke tagihan HR) dan tarif QRIS
// mendatang (dipotong dari bagian klinik); QRIS yang dibebankan ke pembayar ditolak server (data tidak valid) tanpa baris baru; peran
// lain tidak melihat menu dan ditolak. Tarif adalah angka sintetis, bukan tarif DOKU sungguhan (PT-36).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-biaya-pembayaran.spec.ts` (stack sekali pakai), bukan
// oleh vitest atau scripts/verify.sh. Mode serial. Tangkapan layar desain hanya bila `E2E_TANGKAPAN=<direktori>` diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk } from "./lib/alur.ts";
import { RC } from "../packages/api-client/src/amplop.ts";
import { bff, rc } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { tangkap } from "./lib/mutasi.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
/** Kode bank sintetis unik per run (tarif per metode adalah deret bersama). */
const BANK = `UJI${String(Date.now()).slice(-6)}`;
const KODE_VA = `VIRTUAL_ACCOUNT_${BANK}`;
let keuangan: Page;
let verifikator: Page;

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function jumlahTarif(kode: string): string {
  return sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.payment_method_fee WHERE method_code = :'k' AND segment = 'corporate'", { k: kode });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const [f, v] = [await buatAdmin("keuangan-tarif", ["finance"]), await buatAdmin("verifikator-tarif", ["verifier"])];
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BP-1: halaman biaya layanan pembayaran memuat tabel tarif dan formulir; menu tampil untuk Keuangan", async () => {
  await keuangan.goto(`${E2E.backoffice()}/`);
  await expect(keuangan.locator(`a[href="/biaya-pembayaran"]`).first()).toBeVisible();
  await keuangan.goto(`${E2E.backoffice()}/biaya-pembayaran`);
  await expect(keuangan.getByRole("heading", { level: 1, name: "Biaya layanan pembayaran" })).toBeVisible();
  await expect(keuangan.getByRole("heading", { level: 2, name: "Simpan tarif" })).toBeVisible();
  await tangkap(keuangan, "01-biaya-pembayaran-awal");
});

test("BP-2: Keuangan menyimpan tarif virtual account berlaku segera; biaya ditambahkan ke tagihan HR (AC1)", async () => {
  await keuangan.getByLabel("Kode bank di DOKU").fill(BANK);
  await keuangan.getByLabel("Biaya tetap (Rp)").fill("4.000");
  await expect(keuangan.getByText("Rp10.004.000")).toBeVisible();
  await tangkap(keuangan, "02-form-virtual-account");
  await keuangan.getByRole("button", { name: "Simpan tarif" }).click();
  await expect(keuangan.getByText(`Tarif Virtual account ${BANK} tersimpan.`)).toBeVisible();
  const baris = keuangan.getByRole("table", { name: "Tarif biaya layanan pembayaran per metode" }).getByRole("row").filter({ hasText: KODE_VA });
  await expect(baris).toContainText("Rp4.000");
  await expect(baris).toContainText("Ditambahkan ke tagihan HR");
  expect(jumlahTarif(KODE_VA)).toBe("1");
});

test("BP-3: tarif QRIS mendatang dipotong dari bagian klinik; HR tidak dikenai biaya (AC4)", async () => {
  await keuangan.getByRole("radio", { name: "QRIS" }).check();
  await keuangan.getByLabel("Jenis tarif").selectOption("percent");
  await keuangan.getByLabel("Persentase (%)").fill("0,7");
  await expect(keuangan.getByText(/bagian klinik dikurangi/)).toBeVisible();
  await keuangan.getByLabel("Berlaku mulai (opsional)").fill("2099-01-01T08:00");
  await keuangan.getByRole("button", { name: "Simpan tarif" }).click();
  await expect(keuangan.getByText("Tarif QRIS tersimpan.")).toBeVisible();
  const baris = keuangan.getByRole("table", { name: "Tarif biaya layanan pembayaran per metode" }).getByRole("row").filter({ hasText: "QRIS" });
  await expect(baris).toContainText("Dipotong dari bagian klinik");
  await expect(baris).toContainText("0,7% mulai");
  await tangkap(keuangan, "03-tarif-tersimpan");
  await keuangan.setViewportSize({ width: 390, height: 844 });
  await tangkap(keuangan, "04-tarif-ponsel");
  await keuangan.setViewportSize({ width: 1280, height: 800 });
});

test("BP-4: QRIS dibebankan ke pembayar ditolak server (data tidak valid) tanpa baris baru (AC2)", async () => {
  const sebelum = jumlahTarif("QRIS");
  const r = await bff(keuangan, "POST", "/backoffice/v1/corporate-payment-method-fees", {
    method_code: "QRIS",
    display_name: "QRIS",
    fee_type: "percent",
    percent_bp: 70,
    charged_to: "payer",
    effective_from: "2099-02-01T08:00:00+07:00",
  });
  expect([r.status, rc(r.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(r.teks).toContain("charged_to");
  expect(jumlahTarif("QRIS")).toBe(sebelum);
});

test("BP-5: Verifikator tidak melihat menu dan ditolak server (hanya Keuangan)", async () => {
  await verifikator.goto(`${E2E.backoffice()}/`);
  await expect(verifikator.locator(`a[href="/biaya-pembayaran"]`)).toHaveCount(0);
  await verifikator.goto(`${E2E.backoffice()}/biaya-pembayaran`);
  await expect(verifikator.getByText("Menu ini hanya untuk sub-peran Keuangan.")).toBeVisible();
  const r = await bff(verifikator, "GET", "/backoffice/v1/corporate-payment-method-fees");
  expect(r.status).toBe(403);
});
