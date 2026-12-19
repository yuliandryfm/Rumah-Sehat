// US-812 AC1-AC3 (parameter bisnis PB-01-PB-10, PB-15-PB-20; PRD §3.7): uji ujung ke ujung di Back Office pada peramban
// sungguhan. Super Admin melihat nilai awal dari migrasi, menjadwalkan nilai baru, lalu membatalkannya; nilai nol
// ditolak server (data tidak valid) tanpa baris baru; Keuangan tidak melihat menu dan ditolak server. Nilai yang ditulis
// adalah angka sintetis jauh di masa depan, sehingga nilai berlaku tidak berubah.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-parameter-bisnis.spec.ts` (stack sekali pakai), bukan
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
let superAdmin: Page;
let keuangan: Page;

async function konteksBaru(browser: Browser): Promise<Page> {
  const k = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function jumlahAktif(kode: string): string {
  return sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.business_parameter WHERE param_code = :'k' AND deleted_at IS NULL", { k: kode });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const [s, f] = [await buatAdmin("super-parameter", ["super_admin"]), await buatAdmin("keuangan-parameter", ["finance"])];
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), s.akun);
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PB-1: menu tampil untuk Super Admin; halaman memuat parameter per kelompok dengan nilai awal PRD §3.7", async () => {
  await superAdmin.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(superAdmin.locator(`a[href="/parameter-bisnis"]`).first()).toBeVisible();
  await superAdmin.goto(`${E2E.backoffice()}/parameter-bisnis`);
  await expect(superAdmin.getByRole("heading", { level: 1, name: "Parameter bisnis" })).toBeVisible();
  const pembatalan = superAdmin.getByRole("table", { name: "Pembatalan dan pembayaran" });
  await expect(pembatalan.getByRole("row", { name: /Home visit/ })).toContainText("24 jam sebelum jadwal");
  const jadwal = superAdmin.getByRole("table", { name: "Sesi, jadwal, dan antrean" });
  await expect(jadwal.getByRole("row", { name: /Toleransi keterlambatan pasien/ })).toContainText("15 menit");
  await expect(superAdmin.getByRole("table", { name: "Klaim, refund, dan pemeriksaan Keuangan" }).getByRole("row", { name: /PB-05/ })).toContainText("3 hari kerja");
  await expect(superAdmin.getByText("Ada parameter tanpa nilai berlaku")).toHaveCount(0);
  await tangkap(superAdmin, "01-parameter-bisnis-desktop");
});

test("PB-2: Super Admin menjadwalkan nilai baru; nilai berlaku tetap sampai waktunya (AC1, AC2)", async () => {
  const sebelum = Number(jumlahAktif("pb_02"));
  await superAdmin.getByRole("button", { name: "Ubah Toleransi keterlambatan pasien bergabung ke sesi konsultasi" }).click();
  const dialog = superAdmin.getByRole("dialog");
  await expect(dialog).toContainText("Berlaku sekarang: 15 menit");
  await dialog.getByLabel("Nilai baru (menit)").fill("20");
  await dialog.getByLabel("Berlaku mulai (opsional)").fill("2099-01-01T08:00");
  await tangkap(superAdmin, "02-ubah-parameter-desktop");
  await dialog.getByRole("button", { name: "Simpan nilai" }).click();
  await expect(superAdmin.getByText(/Toleransi keterlambatan pasien bergabung ke sesi konsultasi menjadi 20 menit mulai/)).toBeVisible();
  const baris = superAdmin.getByRole("table", { name: "Sesi, jadwal, dan antrean" }).getByRole("row", { name: /Toleransi keterlambatan pasien/ });
  await expect(baris).toContainText("15 menit");
  await expect(baris).toContainText("20 menit mulai");
  expect(Number(jumlahAktif("pb_02"))).toBe(sebelum + 1);
  await tangkap(superAdmin, "03-parameter-terjadwal-desktop");
  await superAdmin.setViewportSize({ width: 390, height: 844 });
  await tangkap(superAdmin, "04-parameter-bisnis-ponsel");
  await superAdmin.setViewportSize({ width: 1280, height: 800 });
});

test("PB-3: nilai nol ditolak server (data tidak valid) tanpa baris baru (AC3)", async () => {
  const sebelum = jumlahAktif("pb_02");
  const r = await bff(superAdmin, "POST", "/backoffice/v1/business-parameters", { param_code: "pb_02", value: 0, effective_from: "2099-02-01T08:00:00+07:00" });
  expect([r.status, rc(r.teks)]).toEqual([422, RC.dataTidakValid]);
  expect(r.teks).toContain("value");
  expect(jumlahAktif("pb_02")).toBe(sebelum);
});

test("PB-4: Super Admin membatalkan perubahan terjadwal dengan alasan", async () => {
  const sebelum = Number(jumlahAktif("pb_02"));
  await superAdmin.getByRole("button", { name: /Batalkan perubahan Toleransi keterlambatan pasien/ }).click();
  const dialog = superAdmin.getByRole("alertdialog");
  await dialog.getByLabel("Alasan (wajib)").fill("Jadwal uji dibatalkan");
  await dialog.getByRole("button", { name: "Batalkan perubahan" }).click();
  await expect(superAdmin.getByText(/dibatalkan\.$/)).toBeVisible();
  const baris = superAdmin.getByRole("table", { name: "Sesi, jadwal, dan antrean" }).getByRole("row", { name: /Toleransi keterlambatan pasien/ });
  await expect(baris).not.toContainText("20 menit mulai");
  expect(Number(jumlahAktif("pb_02"))).toBe(sebelum - 1);
});

test("PB-5: Keuangan tidak melihat menu dan ditolak server (hanya Super Admin)", async () => {
  await keuangan.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(keuangan.locator(`a[href="/parameter-bisnis"]`)).toHaveCount(0);
  await keuangan.goto(`${E2E.backoffice()}/parameter-bisnis`);
  await expect(keuangan.getByText("Menu ini hanya untuk sub-peran Super Admin.")).toBeVisible();
  const r = await bff(keuangan, "GET", "/backoffice/v1/business-parameters");
  expect(r.status).toBe(403);
  const w = await bff(keuangan, "POST", "/backoffice/v1/business-parameters", { param_code: "pb_02", value: 30 });
  expect(w.status).toBe(403);
});
