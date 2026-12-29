// CR-057 Paket 1 (US-1923 KEPUTUSAN-1641, US-1926 AC1-AC3): uji ujung ke ujung keuangan rekanan di Back Office pada
// peramban sungguhan. Keuangan memasukkan rekening settlement DOKU klinik dengan dokumen kepemilikan; pemasuk yang juga
// Verifikator tidak dapat memutuskan; Verifikator lain menyetujui (rekening Aktif, hanya 4 digit tampil); ID settlement
// yang sama untuk klinik lain ditolak (3158); penanda perjanjian korporat dan profil pajak klinik berlaku-mulai; halaman
// Pengaturan pajak Ruang Sehat; peran lain ditolak. Nilai pajak sintetis (NPWP dummy), bukan data pajak sungguhan.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-keuangan-rekanan.spec.ts` (stack sekali pakai), bukan
// oleh vitest atau scripts/verify.sh. Mode serial. Tangkapan layar desain hanya bila `E2E_TANGKAPAN=<direktori>` diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk, pngSintetis } from "./lib/alur.ts";
import { bff } from "./lib/bff.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { tangkap } from "./lib/mutasi.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
/** Nomor rekening sintetis; hanya 4 digit terakhirnya yang boleh tampil. */
const NOMOR_REKENING = "0000123456789";
const AKHIR_REKENING = NOMOR_REKENING.slice(-4);
const ID_SETTLEMENT = `SETTLE-E2E-${String(Date.now()).slice(-8)}`;
let keuangan: Page;
let keuanganVerifikator: Page;
let verifikator: Page;
let layanan: Page;
let rekanan = "";
let rekananLain = "";
let namaRekanan = "";

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function idRekanan(nama: string): string {
  return sql(E2E.dbSuperuser(), "SELECT id FROM app.partner WHERE display_name = :'n'", { n: nama });
}

/** Isi form rekening settlement di detail rekanan `id` lalu kirim. */
async function masukkanRekening(p: Page, id: string, nomor: string): Promise<void> {
  await p.goto(`${E2E.backoffice()}/rekanan-keuangan/${id}`);
  await p.getByRole("button", { name: /Masukkan rekening settlement/ }).click();
  await p.getByLabel("Nama bank").fill("Bank Uji Sintetis");
  await p.getByLabel("Nomor rekening").fill(nomor);
  await p.getByLabel("ID settlement DOKU").fill(ID_SETTLEMENT);
  await p.getByLabel("Dokumen kepemilikan rekening").setInputFiles({ name: "buku-rekening.png", mimeType: "image/png", buffer: pngSintetis(57) });
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  pasangTarifPpn(1_100);
  const a = buatPaket({ awalan: "Settle", hargaRekanan: 100_000, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  const b = buatPaket({ awalan: "Settle Lain", hargaRekanan: 100_000, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  namaRekanan = a.namaRekanan;
  rekanan = idRekanan(a.namaRekanan);
  rekananLain = idRekanan(b.namaRekanan);
  const [f, fv, v, cs] = [
    await buatAdmin("keuangan-settle", ["finance"]),
    await buatAdmin("keuangan-verif-settle", ["finance", "verifier"]),
    await buatAdmin("verifikator-settle", ["verifier"]),
    await buatAdmin("layanan-settle", ["customer_service"]),
  ];
  keuangan = await konteksBaru(browser, true);
  await masuk(keuangan, E2E.backoffice(), f.akun);
  keuanganVerifikator = await konteksBaru(browser, true);
  await masuk(keuanganVerifikator, E2E.backoffice(), fv.akun);
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), v.akun);
  layanan = await konteksBaru(browser);
  await masuk(layanan, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("KR-1: daftar keuangan rekanan memuat klinik uji tanpa rekening Aktif; peran lain tidak melihat menu dan ditolak", async () => {
  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan`);
  await keuangan.getByLabel("Cari nama rekanan atau kota").fill(namaRekanan);
  const tabel = keuangan.getByRole("table", { name: "Keuangan rekanan" });
  await expect(tabel.getByRole("row").filter({ hasText: namaRekanan })).toContainText("Belum ada rekening Aktif");
  await tangkap(keuangan, "01-daftar-keuangan-rekanan");
  await layanan.goto(`${E2E.backoffice()}/aplikasi/rekanan`);
  await expect(layanan.locator(`a[href="/rekanan-keuangan"]`)).toHaveCount(0);
  await layanan.goto(`${E2E.backoffice()}/rekanan-keuangan`);
  await expect(layanan.getByText(/hanya untuk sub-peran Keuangan atau Verifikator/)).toBeVisible();
});

test("KR-2: pemasuk yang juga Verifikator memasukkan rekening dan tidak dapat memutuskannya sendiri (KEPUTUSAN-1641)", async () => {
  await masukkanRekening(keuanganVerifikator, rekanan, NOMOR_REKENING);
  await tangkap(keuanganVerifikator, "02-form-rekening");
  await keuanganVerifikator.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await expect(keuanganVerifikator.getByText("Rekening tersimpan dan menunggu persetujuan Verifikator.")).toBeVisible();
  await expect(keuanganVerifikator.getByText("Rekening ini Anda masukkan sendiri")).toBeVisible();
  await expect(keuanganVerifikator.getByRole("button", { name: "Setujui rekening" })).toHaveCount(0);
  // Server tetap menolak bila tombol dilewati (pesan kode pemasuk-memutuskan lolos BFF, bukan "Konflik status").
  const idRekening = sql(E2E.dbSuperuser(), "SELECT id FROM app.partner_bank_account WHERE partner_id = :'p'", { p: rekanan });
  const sendiri = await bff(keuanganVerifikator, "POST", `/backoffice/v1/settlement-accounts/${idRekening}/decision`, {
    decision: "approve",
    gateway_verified_checked: true,
  });
  expect(sendiri.status).toBe(409);
  expect(sendiri.teks).toContain("Anda yang memasukkannya");
  // Nomor rekening lengkap tidak tampil; hanya 4 digit terakhir.
  await expect(keuanganVerifikator.locator("main")).not.toContainText(NOMOR_REKENING);
  await expect(keuanganVerifikator.locator("main")).toContainText(`•••• ${AKHIR_REKENING}`);
  await tangkap(keuanganVerifikator, "03-rekening-menunggu-pemasuk");
});

test("KR-3: Verifikator lain menyetujui setelah mencentang status Verified DOKU; rekening menjadi Aktif", async () => {
  await verifikator.goto(`${E2E.backoffice()}/rekanan-keuangan/${rekanan}`);
  await expect(verifikator.getByRole("button", { name: /Masukkan rekening settlement/ })).toHaveCount(0);
  await verifikator.getByRole("button", { name: "Setujui rekening" }).click();
  await expect(verifikator.getByText("Pastikan status rekening Verified di DOKU sebelum menyetujui.")).toBeVisible();
  await tangkap(verifikator, "04-putuskan-rekening-galat");
  await verifikator.getByRole("checkbox", { name: new RegExp(`status rekening Verified, 4 digit terakhir ${AKHIR_REKENING}`) }).check();
  await verifikator.getByRole("button", { name: "Setujui rekening" }).click();
  await expect(verifikator.getByText("Rekening disetujui dan menjadi rekening Aktif.")).toBeVisible();
  await tangkap(verifikator, "05-rekening-aktif");
  expect(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner_bank_account a WHERE a.partner_id = :'p' AND a.deleted_at IS NULL", { p: rekanan }),
  ).toBe("1");
});

test("KR-4: ID settlement yang sama untuk klinik lain ditolak 3158 dan ditandai di isiannya", async () => {
  await masukkanRekening(keuangan, rekananLain, "0000987654321");
  const respons = keuangan.waitForResponse((r) => r.url().endsWith(`/partners/${rekananLain}/settlement-accounts`));
  await keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  const r = await respons;
  const badan = (await r.json()) as { metadata?: { message?: string } };
  // Kode ID-settlement-dipakai harus lolos BFF (daftar ERROR_CODES), bukan diturunkan menjadi "Konflik status".
  expect([r.status(), badan.metadata?.message]).toEqual([409, "ID settlement ini sudah dipakai rekanan lain. Periksa kembali ID dari dashboard DOKU"]);
  await expect(keuangan.getByText("ID settlement ini sudah dipakai rekening Aktif klinik lain.")).toBeVisible();
  await tangkap(keuangan, "06-id-settlement-dipakai");
});

test("KR-5: penanda perjanjian korporat dan profil pajak klinik (PKP, NPWP hanya 4 digit) tersimpan", async () => {
  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan/${rekanan}`);
  await keuangan.getByRole("button", { name: "Simpan penanda perjanjian" }).click();
  await expect(keuangan.getByText("Perjanjian korporat ditandai berlaku.")).toBeVisible();
  const pkp = keuangan.getByRole("checkbox", { name: "Pengusaha Kena Pajak (PKP)" });
  await pkp.check();
  await keuangan.getByLabel("NPWP", { exact: true }).fill("0000000000001234");
  await keuangan.getByRole("button", { name: "Simpan profil pajak" }).click();
  await expect(keuangan.getByText("Profil pajak tersimpan.")).toBeVisible();
  await expect(keuangan.locator("main")).not.toContainText("0000000000001234");
  // TD-630: sesudah tersimpan dan sesudah muat ulang, formulir terisi dari profil yang berlaku (PKP tercentang, 4 digit
  // NPWP sebagai acuan); NPWP lengkap tidak pernah diisi ulang ke browser.
  for (const muatUlang of [false, true]) {
    if (muatUlang) await keuangan.reload();
    await expect(keuangan.getByText("Terisi dari profil yang berlaku sekarang: PKP · NPWP •••• 1234.")).toBeVisible();
    await expect(keuangan.getByRole("checkbox", { name: "Pengusaha Kena Pajak (PKP)" })).toBeChecked();
    await expect(keuangan.getByLabel("NPWP", { exact: true })).toHaveValue("");
  }
  // Negatif: PKP terisi tanpa NPWP diketik ulang ditolak lokal, tanpa profil baru.
  const profilSebelum = sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner_tax_profile WHERE partner_id = :'p'", { p: rekanan });
  await keuangan.getByRole("button", { name: "Simpan profil pajak" }).click();
  await expect(keuangan.getByText("NPWP wajib 16 angka untuk Pengusaha Kena Pajak.")).toBeVisible();
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.partner_tax_profile WHERE partner_id = :'p'", { p: rekanan })).toBe(profilSebelum);
  await tangkap(keuangan, "07-detail-perjanjian-pajak");
  await keuangan.setViewportSize({ width: 390, height: 844 });
  // TD-630: tabel rekening dibaca di 390 px tanpa gulir samping halaman maupun wadah tabel (pola tabel ringkas TD-1700).
  const rekening = keuangan.getByRole("table", { name: "Rekening settlement" });
  await expect(rekening.locator(".rs-ringkas-ponsel").first()).toBeVisible();
  await expect(rekening.getByRole("columnheader", { name: "ID settlement", exact: true })).toBeHidden();
  expect(await keuangan.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  expect(await rekening.evaluate((t) => {
    const w = t.closest(".bo-tabel-bungkus");
    return w === null ? 0 : w.scrollWidth - w.clientWidth;
  })).toBeLessThanOrEqual(0);
  await tangkap(keuangan, "08-detail-mobile");
  await keuangan.setViewportSize({ width: 1280, height: 800 });
});

test("KR-6: Pengaturan pajak Ruang Sehat menampilkan tarif berlaku dan profil hanya untuk Keuangan", async () => {
  await keuangan.goto(`${E2E.backoffice()}/pengaturan-pajak`);
  await expect(keuangan.getByRole("heading", { level: 2, name: "Tarif PPN", exact: true })).toBeVisible();
  await expect(keuangan.getByText("11%").first()).toBeVisible();
  await expect(keuangan.getByText("Pengaturan pajak belum lengkap")).toHaveCount(0);
  await tangkap(keuangan, "09-pengaturan-pajak");
  await keuangan.setViewportSize({ width: 390, height: 844 });
  await tangkap(keuangan, "10-pengaturan-pajak-mobile");
  await keuangan.setViewportSize({ width: 1280, height: 800 });
  await verifikator.goto(`${E2E.backoffice()}/aplikasi/umum`);
  await expect(verifikator.locator(`a[href="/pengaturan-pajak"]`)).toHaveCount(0);
});
