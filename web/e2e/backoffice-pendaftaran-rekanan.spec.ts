// US-205 AC1: uji ujung ke ujung pendaftaran rekanan di Back Office pada peramban sungguhan. Verifikator mendaftarkan
// klinik sekaligus outlet dengan dokumen izin usaha (unggah lewat URL bertanda tangan, ADR-018); rekanan tersimpan
// Menunggu verifikasi dengan tiga syarat tampil belum terpenuhi; galat isian tampil di isiannya; pendaftaran dihapus
// lunak dengan alasan dan hilang dari daftar; peran lain tidak melihat menu dan ditolak. Data sintetis.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-pendaftaran-rekanan.spec.ts` (stack sekali pakai),
// bukan oleh vitest atau scripts/verify.sh. Mode serial. Tangkapan layar desain hanya bila `E2E_TANGKAPAN=<direktori>`.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { tangkap } from "./lib/mutasi.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
const AKHIRAN = String(Date.now()).slice(-6);
const NAMA_TAMPIL = `Klinik Sehat Uji ${AKHIRAN}`;
const NAMA_BADAN = `PT Klinik Sehat Uji ${AKHIRAN}`;
let verifikator: Page;
let layanan: Page;
let rekanan = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(300_000);
  const [v, cs] = [await buatAdmin("verifikator-onboarding", ["verifier"]), await buatAdmin("layanan-onboarding", ["customer_service"])];
  verifikator = await konteksBaru(browser, true);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  layanan = await konteksBaru(browser);
  await masuk(layanan, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PR-1: Verifikator membuka daftar lewat menu dan formulir; isian kosong ditandai tanpa menyimpan", async () => {
  await verifikator.goto(`${E2E.backoffice()}/`);
  await verifikator.locator(`a[href="/pendaftaran-rekanan"]`).first().click();
  await expect(verifikator.getByRole("heading", { level: 1, name: "Pendaftaran rekanan" })).toBeVisible();
  await verifikator.getByRole("link", { name: /Daftarkan rekanan/ }).click();
  await expect(verifikator.getByRole("heading", { level: 1, name: "Daftarkan rekanan" })).toBeVisible();
  await tangkap(verifikator, "01-form-kosong");
  await verifikator.getByRole("button", { name: "Simpan pendaftaran" }).click();
  await expect(verifikator.getByText("Nama badan usaha wajib diisi")).toBeVisible();
  await expect(verifikator.getByText("Pilih berkas dokumen")).toBeVisible();
  await tangkap(verifikator, "02-form-galat");
});

test("PR-2: klinik sekaligus outlet dengan dua dokumen izin tersimpan Menunggu verifikasi; rekening tidak diisi di sini", async () => {
  const p = verifikator;
  await p.getByLabel("Nama badan usaha").fill(NAMA_BADAN);
  await p.getByLabel("Nama tampil").fill(NAMA_TAMPIL);
  await p.getByRole("radio", { name: "Klinik", exact: true }).check();
  await p.getByRole("checkbox", { name: /sekaligus outlet/ }).check();
  await p.getByLabel("Alamat usaha").fill("Jl. Kesehatan Uji No. 1");
  await p.getByLabel("Provinsi").fill("DKI Jakarta");
  await p.getByLabel("Kota/kabupaten").fill("Jakarta Selatan");
  await p.getByLabel("Kode pos (opsional)").fill("12345");
  await p.getByRole("radio", { name: "WIB" }).check();
  await p.getByRole("radio", { name: "Sistem sendiri" }).check();
  await p.getByLabel("Berkas dokumen").first().setInputFiles({ name: "izin-usaha.png", mimeType: "image/png", buffer: pngSintetis(91) });
  await p.getByLabel("Nomor dokumen (opsional)").first().fill(`NIB-UJI-${AKHIRAN}`);
  await p.getByLabel("Tanggal terbit (opsional)").first().fill("2026-01-02");
  await p.getByLabel("Berlaku sampai (opsional)").first().fill("2031-01-02");
  await p.getByRole("button", { name: "Tambah dokumen" }).click();
  await p.getByLabel("Berkas dokumen").nth(1).setInputFiles({ name: "izin-lain.png", mimeType: "image/png", buffer: pngSintetis(92) });
  await expect(p.getByText("Diisi Keuangan setelah rekanan terdaftar")).toBeVisible();
  await tangkap(p, "03-form-terisi");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "04-form-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
  await p.getByRole("button", { name: "Simpan pendaftaran" }).click();

  await expect(p.getByRole("heading", { level: 1, name: NAMA_TAMPIL })).toBeVisible({ timeout: 30_000 });
  await expect(p.getByText("Rekanan terdaftar")).toBeVisible();
  await expect(p.getByText("Menunggu verifikasi").first()).toBeVisible();
  await expect(p.getByText("Klinik, Outlet")).toBeVisible();
  await expect(p.getByRole("list", { name: "Syarat tampil untuk pasien" })).toContainText("Dokumen disetujui: belum");
  await expect(p.getByRole("button", { name: /Buka dokumen izin usaha/ })).toHaveCount(2);
  rekanan = new URL(p.url()).pathname.split("/").pop() ?? "";
  expect(rekanan).toMatch(/^[0-9a-f-]{36}$/);
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner_license_document WHERE partner_id = :'p' AND review_status = 'pending'", { p: rekanan })).toBe("2");
  expect(sql(E2E.dbSuperuser(), "SELECT lifecycle_status FROM app.partner WHERE id = :'p'", { p: rekanan })).toBe("pending_verification");
  await tangkap(p, "05-detail-baru");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "06-detail-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
});

test("PR-3: daftar menampilkan rekanan baru dengan status dan syarat tampil", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan`);
  await p.getByLabel("Cari nama rekanan atau kota").fill(NAMA_TAMPIL);
  const baris = p.getByRole("table", { name: "Pendaftaran rekanan" }).getByRole("row").filter({ hasText: NAMA_TAMPIL });
  await expect(baris).toContainText("Menunggu verifikasi");
  await expect(baris).toContainText("Klinik + outlet");
  await p.getByLabel("Cari nama rekanan atau kota").fill("");
  await tangkap(p, "07-daftar");
  await p.setViewportSize({ width: 390, height: 844 });
  await tangkap(p, "08-daftar-ponsel");
  await p.setViewportSize({ width: 1280, height: 800 });
});

test("PR-4: hapus pendaftaran wajib alasan, lalu rekanan hilang dari daftar (hapus lunak)", async () => {
  const p = verifikator;
  await p.goto(`${E2E.backoffice()}/pendaftaran-rekanan/${rekanan}`);
  await p.getByRole("button", { name: "Hapus pendaftaran" }).click();
  const dialog = p.getByRole("alertdialog");
  await dialog.getByRole("button", { name: "Hapus pendaftaran" }).click();
  await expect(dialog.getByText("Tulis alasan penghapusan.")).toBeVisible();
  await tangkap(p, "09-dialog-hapus");
  await dialog.getByLabel("Alasan penghapusan").fill("Pendaftaran uji, data rangkap");
  await dialog.getByRole("button", { name: "Hapus pendaftaran" }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Pendaftaran rekanan" })).toBeVisible();
  await p.getByLabel("Cari nama rekanan atau kota").fill(NAMA_TAMPIL);
  await expect(p.getByRole("table")).toHaveCount(0);
  expect(sql(E2E.dbSuperuser(), "SELECT deleted_at IS NOT NULL FROM app.partner WHERE id = :'p'", { p: rekanan })).toBe("t");
});

test("PR-5: Layanan Pelanggan tidak melihat menu dan ditolak", async () => {
  await layanan.goto(`${E2E.backoffice()}/`);
  await expect(layanan.locator(`a[href="/pendaftaran-rekanan"]`)).toHaveCount(0);
  await layanan.goto(`${E2E.backoffice()}/pendaftaran-rekanan`);
  await expect(layanan.getByText("Menu ini hanya untuk Verifikator.")).toBeVisible();
});
