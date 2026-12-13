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
  pngSintetis,
  dataPerusahaan,
  daftarPerusahaan,
  jeda,
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { RC } from "../packages/api-client/src/amplop.ts";
import { bff } from "./lib/bff.ts";
import { emailUntuk, tautanAksi } from "./lib/email.ts";
import { buatAdmin, emailAcak, passwordAcak } from "./lib/fixture.ts";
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
  // Konteks tanpa bypassCSP menolak gaya sisipan (CSP nonce); cuplikan tetap diambil dengan fon bawaan halaman.
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' }).catch(() => undefined);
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
  // bypassCSP: unggah dokumen perusahaan dari Back Office ke object storage uji http (TD-190; AD-1).
  verifikator = await konteksBaru(browser, true);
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

test("PR-1b: katalog layanan tertutup saat Menunggu verifikasi: layar akses dengan tautan Status verifikasi, API 403 tanpa data katalog (US-1905 AC4, US-1901 AC6)", async () => {
  await halamanA.goto(`${E2E.korporat()}/katalog`);
  await expect(halamanA.getByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toBeVisible();
  await expect(halamanA.getByText("Perusahaan Anda belum aktif")).toBeVisible();
  await expect(halamanA.getByRole("link", { name: "Lihat status verifikasi dan dokumen perusahaan" })).toHaveAttribute("href", "/verifikasi");
  await expect(halamanA.getByRole("heading", { level: 1, name: "Katalog layanan" })).toHaveCount(0);
  await expect(halamanA.getByRole("article")).toHaveCount(0);
  const r = await bff(halamanA, "GET", "/v1/corporate/catalog");
  expect(r.status, r.teks).toBe(403);
  expect(r.teks).not.toContain("unit_price_idr");
  expect(r.teks).not.toContain("catalog_item_id");
  // Perusahaan B (Aktif) membuka katalog yang sama tanpa layar akses.
  await halamanB.goto(`${E2E.korporat()}/katalog`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Katalog layanan" })).toBeVisible();
  expect((await bff(halamanB, "GET", "/v1/corporate/catalog")).status).toBe(200);
});

test("PR-2: setelah disetujui: status Aktif, Aktif sejak terisi, tautan Kelola Tim HR; HR pendaftar (Super Admin) hanya punya tombol ubah kontak dan ajukan perubahan data legal, tanpa unduh", async () => {
  await setujui(dataA);
  await halamanA.goto(`${E2E.korporat()}/profil-perusahaan`);
  const status = halamanA.getByRole("region", { name: "Status perusahaan" });
  await expect(status.getByText("Aktif", { exact: true })).toBeVisible();
  await expect(status.getByText(/WIB$/).first()).toBeVisible();
  await expect(halamanA.getByText("Perusahaan Anda belum aktif")).toHaveCount(0);
  const tim = halamanA.getByRole("region", { name: "Tim HR" });
  await expect(tim.getByRole("link", { name: "Kelola Tim HR" })).toHaveAttribute("href", "/kelola-hr");
  // CR-054 P2: pendaftar = Super Admin HR pertama (KEPUTUSAN-1586); tombolnya hanya ubah kontak kantor (Bagian A) dan
  // ajukan perubahan nama/NIB/NPWP ke Verifikator (Bagian B, 5f91745; diuji penuh di korporat-data-legal.spec.ts).
  await expect(halamanA.getByRole("main").getByRole("button")).toHaveCount(2);
  await expect(halamanA.getByRole("button", { name: "Ubah kontak kantor" })).toBeVisible();
  await expect(halamanA.getByRole("button", { name: "Ajukan perubahan nama, NIB, atau NPWP" })).toBeVisible();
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

// CR-054 paket 2 (Super Admin HR, adendum ADR-028 2026-12-08): pendaftar perusahaan B Super Admin; ubah telepon kantor
// langsung; Tim HR menampilkan peran dan aksi pengelolaan; HR biasa yang diundang hanya melihat.
test("SA-1: Super Admin mengubah telepon kantor; tampilan dan API memuat nilai baru; HR perusahaan lain tidak terpengaruh", async () => {
  await halamanB.goto(`${E2E.korporat()}/profil-perusahaan`);
  await halamanB.getByRole("button", { name: "Ubah kontak kantor" }).click();
  const form = halamanB.getByRole("form", { name: "Ubah kontak kantor" });
  await expect(form.getByLabel("Alamat kantor")).toHaveValue(dataB.alamat);
  const baru = `021${String(Date.now()).slice(-7)}`;
  await form.getByLabel("Telepon kantor").fill(baru);
  await foto(halamanB, "41-profil-ubah-kontak");
  await form.getByRole("button", { name: "Simpan" }).click();
  await expect(halamanB.getByText("Kontak kantor diperbarui")).toBeVisible();
  await expect(halamanB.getByRole("region", { name: "Data perusahaan" }).getByText(baru)).toBeVisible();
  await foto(halamanB, "42-profil-kontak-diperbarui");
  const r = await bff(halamanB, "GET", "/v1/corporate/company-profile");
  expect(r.teks).toContain(baru);
  const a = await bff(halamanA, "GET", "/v1/corporate/company-profile");
  expect(a.teks).not.toContain(baru);
});

test("SA-2: Tim HR Super Admin: peran tampil, tombol Undang dengan opsi 'Jadikan Super Admin HR'", async () => {
  await halamanB.goto(`${E2E.korporat()}/kelola-hr`);
  const tabel = halamanB.getByRole("table");
  const diri = tabel.getByRole("row", { name: new RegExp(dataB.emailHr) });
  await expect(diri).toContainText("Super Admin HR");
  // Super Admin satu-satunya: tombol Mundur tidak ditawarkan (tanpa jalan buntu), alasannya tampil sebagai teks.
  await expect(diri.getByRole("button", { name: "Mundur dari Super Admin HR" })).toHaveCount(0);
  await expect(diri).toContainText("Super Admin satu-satunya");
  await foto(halamanB, "40-tim-hr-super-admin");
  await halamanB.getByRole("button", { name: "Undang rekan HR" }).click();
  await expect(halamanB.getByRole("checkbox", { name: "Jadikan Super Admin HR" })).not.toBeChecked();
  await foto(halamanB, "43-tim-hr-undang");
  await halamanB.getByRole("button", { name: "Batal" }).click();
  // Super Admin aktif satu-satunya tidak dapat mundur: 409 3134 tanpa efek.
  const daftar = await bff(halamanB, "GET", "/v1/corporate/members");
  const anggota = (JSON.parse(daftar.teks) as { data: { items: { corporate_member_id: string; is_self: boolean }[] } }).data.items;
  const id = anggota.find((x) => x.is_self)?.corporate_member_id ?? "";
  const mundur = await bff(halamanB, "PUT", `/v1/corporate/members/${id}/role`, { role: "hr" });
  expect(mundur.status, mundur.teks).toBe(409);
  expect(mundur.teks).toContain(RC.superAdminHrTerakhir);
});

test("SA-3: HR biasa yang diundang hanya melihat Tim HR dan profil; API menolak 403", async ({ browser }) => {
  const biasa = akunBaru(`hr-biasa-${String(Date.now())}@uji.invalid`, passwordAcak());
  await halamanB.goto(`${E2E.korporat()}/kelola-hr`);
  await halamanB.getByRole("button", { name: "Undang rekan HR" }).click();
  await halamanB.getByLabel("Email HR yang diundang").fill(biasa.email);
  await halamanB.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(halamanB.locator(".rs-alert__title", { hasText: "Undangan diproses" })).toBeVisible();
  const p = await konteksBaru(browser);
  await aktivasiDariEmail(p, biasa, emailTerpakai);
  await masukPertama(p, E2E.korporat(), biasa);
  await p.goto(`${E2E.korporat()}/kelola-hr`);
  await expect(p.getByText("Tim HR dikelola Super Admin HR")).toBeVisible();
  await expect(p.getByRole("button", { name: "Undang rekan HR" })).toHaveCount(0);
  await expect(p.getByRole("table").getByRole("button")).toHaveCount(0);
  await foto(p, "44-tim-hr-biasa");
  await p.goto(`${E2E.korporat()}/profil-perusahaan`);
  await expect(p.getByRole("region", { name: "Data perusahaan" }).getByText(dataB.namaBadan)).toBeVisible();
  await expect(p.getByRole("button", { name: "Ubah kontak kantor" })).toHaveCount(0);
  await foto(p, "45-profil-hr-biasa");
  const tolak = await bff(p, "POST", "/v1/corporate/member-invitations", { email: "x@uji.invalid" });
  expect(tolak.status, tolak.teks).toBe(403);
});

// US-1903 sisi web korporat (penuntasan 2026-12-09; lampiran dokumen TD-633): perusahaan yang dibuatkan Verifikator di
// Backoffice beserta dokumen NIB, NPWP, dan bukti kewenangan langsung Aktif, HR pertama (Super Admin HR) mengaktifkan
// akun dari email undangan lalu masuk tanpa antrean verifikasi dan melihat ketiga dokumen di profil perusahaan.
test("AD-1: Verifikator membuat perusahaan beserta tiga dokumen; HR pertama aktivasi dari email dan masuk ke perusahaan Aktif (katalog terbuka, profil memuat tiga dokumen); tautan aktivasi yang sama tidak membuka aktivasi lagi; NIB yang sama ditolak per isian (US-1903 AC1, AC2, AC4)", async ({ browser }) => {
  const d = dataPerusahaan("R");
  const hr = akunBaru(d.emailHr, passwordAcak());
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: "Buat perusahaan" }).click();
  const form = verifikator.getByRole("form", { name: "Buat perusahaan" });
  const isi = async (nib: string, email: string): Promise<void> => {
    await form.getByLabel("Nama badan usaha").fill(d.namaBadan);
    await form.getByLabel("NIB", { exact: true }).fill(nib);
    await form.getByLabel("NPWP", { exact: true }).fill(d.npwp);
    await form.getByLabel("Alamat kantor").fill(d.alamat);
    await form.getByLabel("Telepon kantor").fill(d.telepon);
    await form.getByLabel("Email HR pertama").fill(email);
    await form.getByLabel("Dokumen NIB").setInputFiles({ name: "nib.png", mimeType: "image/png", buffer: pngSintetis(171) });
    await form.getByLabel("Dokumen NPWP").setInputFiles({ name: "npwp.png", mimeType: "image/png", buffer: pngSintetis(172) });
    await form.getByLabel("Bukti kewenangan HR pertama").setInputFiles({ name: "surat-kuasa.png", mimeType: "image/png", buffer: pngSintetis(173) });
    await form.getByRole("button", { name: "Buat perusahaan" }).click();
  };
  await isi(d.nib, d.emailHr);
  await expect(
    verifikator.getByText("Perusahaan dibuat dan berstatus Aktif. Undangan aktivasi untuk HR pertama sedang diproses."),
  ).toBeVisible();
  // Tidak masuk antrean verifikasi (langsung Aktif).
  await expect(verifikator.getByRole("button", { name: `Buka pengajuan ${d.namaBadan}` })).toHaveCount(0);

  const p = await konteksBaru(browser);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await expect(p.getByText("Perusahaan Anda sudah terverifikasi", { exact: true })).toBeVisible();
  await p.goto(`${E2E.korporat()}/katalog`);
  await expect(p.getByRole("heading", { level: 1, name: "Katalog layanan" })).toBeVisible();
  await expect(p.getByRole("heading", { level: 1, name: "Menu ini belum dapat dipakai" })).toHaveCount(0);
  await p.goto(`${E2E.korporat()}/profil-perusahaan`);
  await expect(p.getByRole("region", { name: "Data perusahaan" }).getByText(d.namaBadan)).toBeVisible();
  await expect(p.getByRole("region", { name: "Status perusahaan" }).getByText("Aktif", { exact: true })).toBeVisible();
  // AC1: ketiga dokumen yang dilampirkan Verifikator tersimpan untuk perusahaan ini.
  await expect(p.getByText("3 dari 3 dokumen tersimpan.")).toBeVisible();
  await expect(p.getByRole("list", { name: "Dokumen verifikasi perusahaan" }).getByText("Tidak tersimpan")).toHaveCount(0);
  // HR pertama perusahaan buatan Verifikator adalah Super Admin HR: dapat mengundang rekan.
  await p.goto(`${E2E.korporat()}/kelola-hr`);
  await expect(p.getByRole("button", { name: "Undang rekan HR" })).toBeVisible();
  await foto(p, "46-tim-hr-dibuat-verifikator");

  // AC2 (negatif): tautan aktivasi yang sudah dipakai tidak membuka langkah aktivasi apa pun di peramban lain. Kotak
  // masuk HR dapat memuat email lain; setiap email bertautan aksi diperiksa (tidak ada yang boleh membuka aktivasi lagi).
  const undangan = emailUntuk(d.emailHr).filter((e) => e.teks.includes("/login-actions/action-token?"));
  expect(undangan.length).toBeGreaterThan(0);
  const lain = await konteksBaru(browser);
  for (const email of undangan) {
    await lain.goto(tautanAksi(email));
    await lain.waitForLoadState("load");
    await jeda();
    for (const formulir of ["#kc-passwd-update-form", "#kc-rs-wa-enroll-form", "#kc-recovery-codes-settings-form"]) {
      await expect(lain.locator(formulir)).toHaveCount(0);
    }
    expect(new URL(lain.url()).origin).not.toBe(new URL(E2E.korporat()).origin);
  }

  // AC4 (negatif): NIB yang sama ditolak per isian dengan pesan generik, tanpa perusahaan kedua.
  await verifikator.getByRole("button", { name: "Buat perusahaan" }).click();
  await isi(d.nib, emailAcak("hr-r2"));
  await expect(form.getByText("NIB sudah terdaftar. Hubungi Layanan Pelanggan bila perusahaan ini belum pernah didaftarkan.")).toBeVisible();
  await expect(verifikator.getByText("Perusahaan dibuat dan berstatus Aktif.", { exact: false })).toHaveCount(0);
});
