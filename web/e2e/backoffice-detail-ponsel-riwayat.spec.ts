// TD-1762 (lanjutan TD-1700): E2E 390 px untuk dua tabel detail Back Office yang tidak terjangkau
// backoffice-detail-ponsel.spec.ts karena datanya butuh login pasien atau percobaan pembayaran: riwayat status tiket
// keluhan dan temuan rekonsiliasi pembayaran korporat. Data dibuat lewat fixture SQL sintetis
// (lib/riwayat-rekonsiliasi.ts). Pemeriksaan tata letak memakai lib/tabel-ponsel.ts (pemeriksa yang sama dengan DP-1..DP-9).
//
//   RP-1  riwayat status tiket: Waktu dan status tujuan tetap, Dari dan Oleh berlabel di bawah status tujuan di 390 px;
//         semua judul kolom tampil di 1440.
//   RP-2  temuan rekonsiliasi: Tingkat dan invoice tetap; temuan, status, nominal, dan biaya berlabel; lencana Tingkat
//         tetap di dalam layar; kedua tabel (cek status, biaya gateway) tanpa gulir samping.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-detail-ponsel-riwayat.spec.ts` (stack sekali pakai).
// Cuplikan tinjauan visual hanya bila E2E_CUPLIKAN_TD1700=<direktori lokal> diisi (1440 dan 390 px).

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { perusahaanAktifSql } from "./lib/mutasi.ts";
import { apiPasien, pasienAktif } from "./lib/pasien.ts";
import { buatPutaranRekonsiliasiSql, tambahRiwayatTiketSql, type PutaranUji } from "./lib/riwayat-rekonsiliasi.ts";
import { buatPemeriksa, DESKTOP } from "./lib/tabel-ponsel.ts";
import { invoiceLewatJatuhTempo } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const DIR = process.env["E2E_CUPLIKAN_TD1700"] ?? "";
const { periksaDesktop, periksaPonsel } = buatPemeriksa(DIR);
const konteks: BrowserContext[] = [];
let layanan: Page;
let keuangan: Page;
let idTiket = "";
let putaran: PutaranUji;

async function sebagai(browser: Browser, awalan: string, peran: Parameters<typeof buatAdmin>[1]): Promise<Page> {
  const admin = await buatAdmin(awalan, peran);
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: DESKTOP });
  konteks.push(k);
  const p = await k.newPage();
  await masuk(p, E2E.backoffice(), admin.akun);
  return p;
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  pasangTarifPpn(1_100);
  const paket = buatPaket({ awalan: "RiwayatPonsel", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  const perusahaan = perusahaanAktifSql("Cendana");
  const inv = invoiceLewatJatuhTempo(perusahaan.nib, perusahaan.emailHr, paket.namaLayanan, 12, 0);
  // Admin dibuat lebih dulu: putaran manual wajib berpelaku (created_by = akun admin).
  layanan = await sebagai(browser, "layanan-riwayat", ["customer_service"]);
  keuangan = await sebagai(browser, "keuangan-riwayat", ["finance"]);
  const kPasien = await browser.newContext({ locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: DESKTOP });
  konteks.push(kPasien);
  const pPasien = await kPasien.newPage();
  const pasien = await pasienAktif(pPasien, "pasien-riwayat", "Rina Pasien Sintetis");
  const r = await apiPasien("POST", "/patient/v1/complaints", pasien.token.access, { category: "payment", body: "Pembayaran terpotong dua kali (uji riwayat ponsel)." });
  expect(r.status, r.teks).toBe(201);
  idTiket = (JSON.parse(r.teks) as { data: { ticket_id: string } }).data.ticket_id;
  tambahRiwayatTiketSql(idTiket);
  putaran = buatPutaranRekonsiliasiSql(inv, perusahaan.emailHr);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("RP-1: riwayat status tiket keluhan: waktu dan status tujuan tetap; Dari dan Oleh berlabel di 390 px", async () => {
  await layanan.goto(`${E2E.backoffice()}/keluhan/${idTiket}`);
  const tabel = layanan.getByRole("table", { name: "Riwayat status tiket" });
  await expect(tabel.locator("tbody tr")).toHaveCount(3);
  const h = { nama: "riwayat-keluhan", sembunyi: ["Dari", "Oleh"], kunci: ["Waktu (WIB)", "Ke"] };
  await periksaDesktop(layanan, tabel, h);
  await periksaPonsel(layanan, tabel, h);
  const ringkas = (await tabel.locator("tbody tr").nth(1).locator(".rs-ringkas-ponsel").textContent()) ?? "";
  expect(ringkas).toContain("DariBaru");
  expect(ringkas).toContain("Oleh");
  // Negatif: tiket baru tanpa status asal ditandai strip, bukan butir kosong.
  expect((await tabel.locator("tbody tr").first().locator(".rs-ringkas-ponsel").textContent()) ?? "").toContain("Dari-");
  await layanan.setViewportSize(DESKTOP);
});

test("RP-2: temuan rekonsiliasi: tingkat dan invoice tetap; temuan, status, nominal, dan biaya berlabel di 390 px", async () => {
  await keuangan.goto(`${E2E.backoffice()}/rekonsiliasi-pembayaran/${putaran.id}`);
  const cek = keuangan.getByRole("table", { name: "Cek status percobaan pembayaran" });
  await expect(cek.getByText(putaran.nomorInvoice)).toBeVisible();
  const hc = { nama: "temuan-cek-status", sembunyi: ["Temuan", "Status di aplikasi", "Status payment gateway", "Nominal"], kunci: ["Tingkat", "Invoice dan perusahaan"] };
  await periksaDesktop(keuangan, cek, hc);
  await periksaPonsel(keuangan, cek, hc);
  await expect(cek.locator(".rs-ringkas-ponsel").first()).toContainText("Dana tanpa notifikasi");
  const biaya = keuangan.getByRole("table", { name: "Biaya payment gateway per pelunasan" });
  const hb = { nama: "temuan-biaya", sembunyi: ["Temuan", "Tarif terkunci", "Biaya aktual", "Selisih"], kunci: ["Tingkat", "Invoice dan perusahaan"] };
  await keuangan.setViewportSize(DESKTOP);
  await periksaDesktop(keuangan, biaya, hb);
  await periksaPonsel(keuangan, biaya, hb);
  await expect(biaya.locator(".rs-ringkas-ponsel").first()).toContainText("Selisih");
  // Lencana Tingkat tetap tampil di kolom sendiri di 390 px (temuan tinggi terlihat sekilas) dan tidak keluar layar.
  const lencana = await cek.locator("tbody tr .rs-sel-tingkat .rs-badge").first().boundingBox();
  expect(lencana).not.toBeNull();
  expect((lencana?.x ?? 999) + (lencana?.width ?? 0)).toBeLessThanOrEqual(390.5);
  await keuangan.setViewportSize(DESKTOP);
});
