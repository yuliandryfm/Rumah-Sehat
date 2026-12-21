// Dasbor Beranda perusahaan Aktif (KEPUTUSAN-1439; isi ringkasan "A" 2026-12-07; TD-574) di peramban sungguhan: angka
// berasal dari data perusahaan sendiri dan mengikuti perubahan data (bukan hanya cuplikan C-5 korporat-cuplikan.spec.ts).
// BD-1 perusahaan baru (nol, keadaan kosong), BD-2 peserta + dua invoice (satu lewat jatuh tempo) + dua pesanan, BD-3
// tautan peringatan ke invoice, BD-4 pembatalan pesanan mengubah angka Beranda, BD-5 isolasi HR perusahaan lain (layar
// dan BFF), BD-6 galat ringkasan lalu "Coba lagi".
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-beranda.spec.ts` (stack sekali pakai yang sama dengan
// korporat-tagihan.spec.ts; KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi
// keadaan, mode serial. Data sintetis: perusahaan lewat alur daftar + verifikasi, paket/tarif/peserta/invoice lewat
// fixture SQL superuser (lib/katalog.ts, lib/peserta-pesanan.ts, lib/tagihan.ts; pola KEPUTUSAN-970/974/976).
// "Jadwal terdekat" tidak diuji di sini: pesanan Terjadwal mensyaratkan tangkapan pembayaran gateway (AB-83) yang belum
// ada fixture E2E-nya (TD-737); perilakunya diuji di apps/rs-backend/tests/corporate_order_schedule.rs dan dasbor.test.tsx.
// Cuplikan tinjauan visual desktop 1440 dan ponsel 390 hanya bila E2E_CUPLIKAN_BERANDA=<direktori lokal> diisi.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, jeda, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { bff, tanpaKorelasi } from "./lib/bff.ts";
import { buatAdmin, passwordAcak, sql } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, rupiah, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { buatGrupPeserta } from "./lib/peserta-pesanan.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const DIR = process.env["E2E_CUPLIKAN_BERANDA"] ?? "";
const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let halamanA: Page;
let halamanB: Page;
let paketLama: PaketUji;
let paketBaru: PaketUji;
let lewat: InvoiceLama;
let baru: InvoiceLama;
const TAHUN = new Intl.DateTimeFormat("en-GB", { year: "numeric", timeZone: "Asia/Jakarta" }).format(new Date());

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Cuplikan halaman penuh di dua lebar; tidak berjalan tanpa E2E_CUPLIKAN_BERANDA. */
async function foto(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${DIR}/${nama}-${l.label}.png`, fullPage: true });
  }
  await p.setViewportSize({ width: 1280, height: 720 });
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<{ data: DataPerusahaan; halaman: Page }> {
  const data = dataPerusahaan(huruf);
  const hr = akunBaru(data.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  return { data, halaman: p };
}

/** Ubin ringkasan berlabel persis `label` (elemen daftar; "Pesanan" tidak ikut "Nilai pesanan 2026"). */
function ubin(p: Page, label: string) {
  const persis = new RegExp(`^${label.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`);
  return p.locator("li.kp-ubin").filter({ has: p.locator(".kp-ubin__label", { hasText: persis }) });
}

async function bukaBeranda(p: Page): Promise<void> {
  await p.goto(`${E2E.korporat()}/`);
  await expect(p.getByRole("heading", { level: 2, name: "Ringkasan" })).toBeVisible();
  await expect(ubin(p, "Peserta")).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_000);
  paketLama = buatPaket({ awalan: "Beranda Lama", hargaRekanan: 10_010, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  paketBaru = buatPaket({ awalan: "Beranda Baru", hargaRekanan: 20_020, marginBp: 1_000, min: 1, maks: 50, onsite: false });
  const verifikator = await buatAdmin("verifikator-beranda", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "D");
  perusahaanA = a.data;
  halamanA = a.halaman;
  const b = await perusahaanAktif(browser, vp, "E");
  halamanB = b.halaman;
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("BD-1: perusahaan Aktif baru: angka nol, tidak ada yang menunggu pembayaran, daftar kosong mengajak ke katalog (KEPUTUSAN-1439)", async () => {
  await bukaBeranda(halamanA);
  await expect(halamanA.getByRole("heading", { level: 1 })).toContainText(/^Selamat (pagi|siang|sore|malam), HR$/);
  await expect(halamanA.locator(".kp-dasbor__kicker")).toContainText(perusahaanA.namaBadan);
  await expect(halamanA.getByText("Tidak ada invoice atau pesanan yang menunggu pembayaran.")).toBeVisible();
  await expect(ubin(halamanA, "Peserta")).toContainText("0karyawan");
  await expect(ubin(halamanA, "Peserta")).toContainText("dalam 0 grup");
  await expect(ubin(halamanA, "Pesanan")).toContainText("Belum ada pesanan");
  await expect(ubin(halamanA, `Nilai pesanan ${TAHUN}`)).toContainText("Rp0");
  await expect(ubin(halamanA, "Tim HR")).toContainText("1HR aktif");
  await expect(halamanA.getByRole("heading", { level: 2, name: "Jadwal terdekat" })).toHaveCount(0);
  await expect(halamanA.getByRole("heading", { level: 3, name: "Belum ada pesanan" })).toBeVisible();
  await expect(halamanA.getByRole("link", { name: "Lihat katalog" })).toHaveAttribute("href", "/katalog");
  await expect(halamanA.getByRole("heading", { level: 3, name: "Tidak ada invoice yang perlu dibayar" })).toBeVisible();
  await expect(halamanA.locator("main").getByRole("alert")).toHaveCount(0);
  await expect(halamanA.locator("main").getByRole("status").filter({ hasText: "lewat jatuh tempo" })).toHaveCount(0);
  await foto(halamanA, "bd-1-kosong");
});

test("BD-2: peserta, dua invoice belum dibayar (satu lewat jatuh tempo), dan dua pesanan tampil dengan angka dari server", async () => {
  buatGrupPeserta(perusahaanA.nib, perusahaanA.emailHr, "Beranda E2E", 5);
  // Terbit 30 hari lalu: jatuh tempo 16 hari lalu (Lewat jatuh tempo); terbit hari ini: jatuh tempo 14 hari lagi.
  lewat = invoiceLewatJatuhTempo(perusahaanA.nib, perusahaanA.emailHr, paketLama.namaLayanan, 3, 30);
  baru = invoiceLewatJatuhTempo(perusahaanA.nib, perusahaanA.emailHr, paketBaru.namaLayanan, 2, 0);
  const total = lewat.total + baru.total;

  await bukaBeranda(halamanA);
  // Perlu tindakan.
  const belumDibayar = ubin(halamanA, "Invoice belum dibayar");
  await expect(belumDibayar).toContainText(rupiah(total));
  await expect(belumDibayar).toContainText("2 invoice · jatuh tempo terdekat");
  await expect(ubin(halamanA, "Menunggu pembayaran")).toContainText("2pesanan");
  // Ringkasan.
  await expect(ubin(halamanA, "Peserta")).toContainText("5karyawan");
  await expect(ubin(halamanA, "Peserta")).toContainText("dalam 1 grup");
  await expect(ubin(halamanA, "Pesanan")).toContainText("2 menunggu pembayaran");
  await expect(ubin(halamanA, `Nilai pesanan ${TAHUN}`)).toContainText(rupiah(total));
  await expect(ubin(halamanA, "Tim HR")).toContainText("1HR aktif");
  // Invoice perlu dibayar: lewat jatuh tempo lebih dulu (jatuh tempo terdekat), total sama dengan ubin.
  const kartuInvoice = halamanA.getByRole("region", { name: "Invoice perlu dibayar" });
  const butir = kartuInvoice.locator("li.kp-invoice-butir");
  await expect(butir).toHaveCount(2);
  await expect(butir.nth(0)).toContainText(lewat.nomor);
  await expect(butir.nth(0)).toContainText("Lewat jatuh tempo");
  await expect(butir.nth(0)).toContainText(paketLama.namaLayanan);
  await expect(butir.nth(1)).toContainText(baru.nomor);
  await expect(butir.nth(1)).toContainText(paketBaru.namaLayanan);
  await expect(kartuInvoice.locator(".kp-invoice-total")).toContainText(rupiah(total));
  // Pesanan terbaru: dua pesanan Menunggu pembayaran, kolom Pelaksanaan "Menunggu jadwal" (KEPUTUSAN-1808), nomor
  // pesanan PK (TD-573).
  const tabel = halamanA.getByRole("table", { name: "Pesanan terbaru perusahaan Anda" });
  for (const [p, inv] of [[paketLama, lewat], [paketBaru, baru]] as const) {
    const baris = tabel.getByRole("row").filter({ hasText: p.namaLayanan });
    await expect(baris.locator("td").first()).toHaveText(inv.nomorPesanan);
    await expect(baris).toContainText(p.namaRekanan);
    await expect(baris).toContainText("Menunggu jadwal");
    await expect(baris).toContainText("Menunggu pembayaran");
  }
  await expect(halamanA.getByRole("heading", { level: 2, name: "Jadwal terdekat" })).toHaveCount(0);
  await foto(halamanA, "bd-2-data");
});

test("BD-3: peringatan satu invoice lewat jatuh tempo menaut ke invoice itu dan mengarahkan ke pembayaran di halaman invoice (CR-057)", async () => {
  await bukaBeranda(halamanA);
  // Peringatan (bukan galat) diumumkan sebagai status (Alert warning = role status).
  const peringatan = halamanA.locator("main").getByRole("status").filter({ hasText: "1 invoice lewat jatuh tempo" });
  await expect(peringatan).toContainText(`${lewat.nomor} untuk ${paketLama.namaLayanan} jatuh tempo`);
  await expect(peringatan).toContainText("Pilih metode pembayaran di halaman invoice");
  await expect(peringatan).not.toContainText("transfer");
  await peringatan.getByRole("link", { name: "Lihat invoice" }).click();
  await halamanA.waitForURL(new RegExp(`/tagihan/${lewat.nomor}$`));
  await expect(halamanA.getByRole("heading", { level: 1, name: `Invoice ${lewat.nomor}` })).toBeVisible();
  await expect(halamanA.locator(".kp-baris-status")).toContainText("Lewat jatuh tempo");
});

test("BD-4: pesanan yang dibatalkan HR keluar dari invoice belum dibayar dan nilai pesanan tahun ini (US-1920, KEPUTUSAN-1439)", async () => {
  await bukaBeranda(halamanA);
  await halamanA.getByRole("table", { name: "Pesanan terbaru perusahaan Anda" }).getByRole("link", { name: paketBaru.namaLayanan }).click();
  await halamanA.waitForURL(/\/pesanan\/[0-9a-f-]{36}$/);
  await halamanA.getByRole("button", { name: "Batalkan pesanan" }).click();
  await halamanA.getByRole("alertdialog", { name: "Batalkan pesanan ini?" }).getByRole("button", { name: "Batalkan pesanan" }).click();
  await expect(halamanA.getByText("Pesanan dibatalkan", { exact: true })).toBeVisible();

  await bukaBeranda(halamanA);
  await expect(ubin(halamanA, "Invoice belum dibayar")).toContainText(rupiah(lewat.total));
  await expect(ubin(halamanA, "Invoice belum dibayar")).toContainText("1 invoice · jatuh tempo terdekat");
  await expect(ubin(halamanA, "Menunggu pembayaran")).toContainText("1pesanan");
  await expect(ubin(halamanA, "Pesanan")).toContainText("1 menunggu pembayaran · 1 dibatalkan");
  await expect(ubin(halamanA, `Nilai pesanan ${TAHUN}`)).toContainText(rupiah(lewat.total));
  const kartuInvoice = halamanA.getByRole("region", { name: "Invoice perlu dibayar" });
  await expect(kartuInvoice.locator("li.kp-invoice-butir")).toHaveCount(1);
  await expect(kartuInvoice).not.toContainText(baru.nomor);
  const baris = halamanA.getByRole("table", { name: "Pesanan terbaru perusahaan Anda" }).getByRole("row").filter({ hasText: paketBaru.namaLayanan });
  await expect(baris).toContainText("Dibatalkan");
  await expect(baris).toContainText("Tidak dilaksanakan");
  await foto(halamanA, "bd-4-dibatalkan");
});

test("BD-5: HR perusahaan lain melihat angkanya sendiri saja, di layar maupun lewat BFF (ADR-028 butir 1, KU-03)", async () => {
  await bukaBeranda(halamanB);
  await expect(halamanB.getByText("Tidak ada invoice atau pesanan yang menunggu pembayaran.")).toBeVisible();
  await expect(ubin(halamanB, "Peserta")).toContainText("0karyawan");
  await expect(ubin(halamanB, `Nilai pesanan ${TAHUN}`)).toContainText("Rp0");
  const isi = await halamanB.locator("main").innerText();
  for (const bocor of [lewat.nomor, baru.nomor, lewat.nomorPesanan, baru.nomorPesanan, paketLama.namaLayanan, paketBaru.namaLayanan, perusahaanA.namaBadan]) {
    expect(isi).not.toContain(bocor);
  }
  // Daftar pesanan lewat BFF juga tanpa nomor pesanan perusahaan A (TD-573).
  const daftar = await bff(halamanB, "GET", "/v1/corporate/orders");
  expect(daftar.status).toBe(200);
  for (const bocor of [lewat.nomorPesanan, baru.nomorPesanan]) expect(daftar.teks).not.toContain(bocor);
  const r = await bff(halamanB, "GET", "/v1/corporate/home-summary");
  expect(r.status).toBe(200);
  expect(r.teks).toContain('"count":0');
  for (const bocor of [lewat.nomor, baru.nomor, perusahaanA.namaBadan]) expect(r.teks).not.toContain(bocor);
  // ID perusahaan A di query diabaikan: jawaban tetap milik perusahaan sesi (sama persis dengan tanpa parameter).
  const idA = sql(E2E.dbSuperuser(), "SELECT id FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", { nib: perusahaanA.nib });
  expect(idA).toMatch(/^[0-9a-f-]{36}$/);
  const disisipi = await bff(halamanB, "GET", `/v1/corporate/home-summary?corporate_client_id=${idA}`);
  expect(disisipi.status).toBe(200);
  expect(tanpaKorelasi(disisipi.teks)).toBe(tanpaKorelasi(r.teks));
});

test("BD-6: ringkasan gagal dimuat → pesan tanpa angka dengan 'Coba lagi'; coba lagi menampilkan angka lagi (TD-500)", async () => {
  await halamanA.route("**/bff/v1/corporate/home-summary", (r) => r.fulfill({ status: 503, contentType: "application/json", body: "{}" }));
  await halamanA.goto(`${E2E.korporat()}/`);
  const galat = halamanA.locator("main").getByRole("alert").filter({ hasText: "Ringkasan belum bisa dimuat" });
  await expect(galat).toBeVisible();
  await expect(ubin(halamanA, "Invoice belum dibayar")).toHaveCount(0);
  await expect(halamanA.getByRole("heading", { level: 2, name: "Invoice perlu dibayar" })).toHaveCount(0);
  await halamanA.unroute("**/bff/v1/corporate/home-summary");
  await galat.getByRole("button", { name: "Coba lagi" }).click();
  await expect(ubin(halamanA, "Invoice belum dibayar")).toContainText(rupiah(lewat.total));
  await expect(halamanA.locator("main").getByRole("alert").filter({ hasText: "Ringkasan belum bisa dimuat" })).toHaveCount(0);
});
