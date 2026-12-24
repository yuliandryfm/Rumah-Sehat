// TD-1700: tabel detail dan tabel isian Back Office di ponsel 390 px (lanjutan TD-1501, pola `@rs/ui/tabel-ringkas.css`,
// KEPUTUSAN-2220/KEPUTUSAN-2621; aturan ponsel di web/backoffice/src/app/tabel-detail-ponsel.css).
//
// DP-1..DP-9: untuk setiap tabel yang terjangkau data sintetis: di 390 px halaman dan wadah tabel tidak bergulir ke
// samping, kolom sekunder tersembunyi dan isinya tampil berlabel di bawah sel utama, setiap sel yang tampil berada di dalam
// layar, dan isian (nominal alokasi, pilihan kehadiran) tetap dapat dipakai dengan label tampak; di 1440 semua judul
// kolom tampil, ringkasan dan label ponsel tersembunyi (desktop tidak berubah).
// Tidak dijangkau di sini (data butuh pasien atau percobaan pembayaran payment gateway): riwayat status keluhan dan
// temuan rekonsiliasi; keduanya diuji kontrak markupnya di vitest (keluhan-ponsel.test.tsx, rekonsiliasi-ponsel.test.tsx).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-detail-ponsel.spec.ts` (stack sekali pakai). Data
// sintetis (fixture lib/mutasi.ts, lib/tagihan.ts, lib/katalog.ts, lib/peserta-pesanan.ts). Cuplikan tinjauan visual
// hanya bila E2E_CUPLIKAN_TD1700=<direktori lokal> diisi (1440 dan 390 px per tabel).

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin, sql, uuidv7 } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn, type PaketUji } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { perusahaanAktifSql, type PerusahaanUji } from "./lib/mutasi.ts";
import { buatGrupPeserta, pesananBerisiPeserta } from "./lib/peserta-pesanan.ts";
import { invoiceLewatJatuhTempo, type InvoiceLama } from "./lib/tagihan.ts";

test.describe.configure({ mode: "serial" });

const DIR = process.env["E2E_CUPLIKAN_TD1700"] ?? "";
const PONSEL = { width: 390, height: 844 } as const;
const DESKTOP = { width: 1440, height: 900 } as const;
const konteks: BrowserContext[] = [];
let keuangan: Page;
let keuangan2: Page;
let verifikator: Page;
let layanan: Page;
let a: PerusahaanUji;
let paket: PaketUji;
let inv: InvoiceLama;
let idMutasi = "";

async function halamanBaru(browser: Browser): Promise<Page> {
  // bypassCSP: unggah bukti transfer dan dokumen rekening ke object storage uji http (TD-190) dan gaya font cuplikan.
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: DESKTOP });
  konteks.push(k);
  return k.newPage();
}

async function sebagai(browser: Browser, awalan: string, peran: Parameters<typeof buatAdmin>[1]): Promise<Page> {
  const admin = await buatAdmin(awalan, peran);
  const p = await halamanBaru(browser);
  await masuk(p, E2E.backoffice(), admin.akun);
  return p;
}

async function foto(p: Page, nama: string): Promise<void> {
  if (DIR === "") return;
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  await jeda(300);
  // Viewport setinggi halaman (pola lib/mutasi.ts `tangkap`): kaki alokasi `position: sticky` tidak menutupi tabel.
  const awal = p.viewportSize();
  const tinggi = await p.evaluate(() => document.documentElement.scrollHeight);
  if (awal !== null) await p.setViewportSize({ width: awal.width, height: Math.max(awal.height, tinggi) });
  await p.screenshot({ path: `${DIR}/${nama}.png` });
  if (awal !== null) await p.setViewportSize(awal);
}

interface Harapan {
  readonly nama: string;
  /** Judul kolom sekunder: tampil di desktop, tersembunyi di ponsel. */
  readonly sembunyi: readonly string[];
  /** Judul kolom yang tampil di desktop (kolom kunci). */
  readonly kunci: readonly string[];
}

/** Desktop 1440: semua judul kolom tampil, ringkasan dan label isian ponsel tersembunyi. */
async function periksaDesktop(p: Page, tabel: Locator, h: Harapan): Promise<void> {
  await p.setViewportSize(DESKTOP);
  await expect(tabel.locator("tbody tr").first()).toBeVisible();
  for (const j of [...h.sembunyi, ...h.kunci]) await expect(tabel.getByRole("columnheader", { name: j, exact: true })).toBeVisible();
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toBeHidden();
  for (const l of await tabel.locator(".bo-label-ponsel").all()) await expect(l).toBeHidden();
  await foto(p, `${h.nama}-desktop`);
}

/** Ponsel 390: tanpa gulir samping, kolom sekunder tersembunyi, ringkasan tampil, semua sel yang tampil di dalam layar. */
async function periksaPonsel(p: Page, tabel: Locator, h: Harapan): Promise<void> {
  await p.setViewportSize(PONSEL);
  await expect(tabel.locator("tbody tr").first()).toBeVisible();
  await jeda(200);
  expect(await p.evaluate(() => document.documentElement.scrollWidth), `${h.nama}: halaman melebar`).toBe(390);
  const gulir = await tabel.evaluate((t) => {
    const w = t.closest(".bo-tabel-bungkus, .rs-dt-wrap");
    return w === null ? 0 : w.scrollWidth - w.clientWidth;
  });
  expect(gulir, `${h.nama}: wadah tabel bergulir ${String(gulir)} px`).toBeLessThanOrEqual(0);
  for (const j of h.sembunyi) await expect(tabel.getByRole("columnheader", { name: j, exact: true })).toBeHidden();
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toBeVisible();
  for (const baris of await tabel.locator("tbody tr").all()) {
    const kotak = await baris
      .locator(":scope > th, :scope > td")
      .evaluateAll((els) => els.filter((e) => getComputedStyle(e).display !== "none").map((e) => e.getBoundingClientRect().toJSON() as { x: number; width: number }));
    expect(kotak.length).toBeGreaterThan(0);
    for (const k of kotak) {
      expect(k.x, `${h.nama}: sel keluar tepi kiri`).toBeGreaterThanOrEqual(0);
      expect(k.x + k.width, `${h.nama}: sel keluar tepi kanan`).toBeLessThanOrEqual(390.5);
    }
  }
  const tinggi = (await tabel.locator("tbody tr").first().boundingBox())?.height ?? 0;
  test.info().annotations.push({ type: "baris", description: `${h.nama}: tinggi baris pertama ${String(Math.round(tinggi))} px di 390 px` });
  await foto(p, `${h.nama}-ponsel`);
}

/** Isian di ponsel: label tampak di atasnya, kotak isian di dalam layar dan cukup lebar untuk disentuh. */
async function periksaIsianPonsel(baris: Locator, isian: Locator, label: string): Promise<void> {
  await expect(baris.locator(".bo-label-ponsel", { hasText: label })).toBeVisible();
  const k = await isian.boundingBox();
  expect(k).not.toBeNull();
  expect((k?.x ?? -1) >= 0 && (k?.x ?? 0) + (k?.width ?? 999) <= 390.5).toBe(true);
  expect(k?.height ?? 0).toBeGreaterThanOrEqual(40);
  expect(k?.width ?? 0).toBeGreaterThanOrEqual(200);
}

function buatRekananIntegrasi(nama: string): string {
  const id = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name,
                              time_zone, system_source, lifecycle_status, integration_status, integration_status_changed_at)
       VALUES (:'id', :'legal', :'nama', 'clinic', 'Jl. Uji Sintetis No. 5', 'Sulawesi Selatan', 'Makassar',
               'Asia/Makassar', 'own_system', 'active', 'testing', now() - interval '2 days');
     INSERT INTO app.integration_error_log (id, created_at, partner_id, direction, message_type, error_code, http_status, correlation_id)
       SELECT gen_random_uuid(), now() - (g * interval '10 minutes'), :'id', 'inbound', 'slot_changes', :'kode', 422, gen_random_uuid()
         FROM generate_series(1, 2) AS g;`,
    { id, legal: `PT ${nama}`, nama, kode: RC.dataTidakValid },
  );
  return id;
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  pasangTarifPpn(1_100);
  paket = buatPaket({ awalan: "DetailPonsel", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  a = perusahaanAktifSql("Nirmala");
  inv = invoiceLewatJatuhTempo(a.nib, a.emailHr, paket.namaLayanan, 12, 0);
  keuangan = await sebagai(browser, "keuangan-detail-1", ["finance"]);
  keuangan2 = await sebagai(browser, "keuangan-detail-2", ["finance"]);
  verifikator = await sebagai(browser, "verifikator-detail", ["verifier"]);
  layanan = await sebagai(browser, "layanan-detail", ["customer_service"]);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("DP-1: isian alokasi: centang di kiri, rincian invoice berlabel, nominal berlabel tampak dan dapat diisi di 390 px", async () => {
  test.setTimeout(300_000);
  const referensi = `DP-${randomBytes(4).toString("hex").toUpperCase()}`;
  await keuangan.goto(`${E2E.backoffice()}/mutasi-bank/catat`);
  await keuangan.getByLabel("Referensi bank").fill(referensi);
  await keuangan.getByLabel("Nominal (Rp)").fill(String(inv.total));
  await keuangan.getByLabel("Nama pengirim").fill(a.nama.toUpperCase());
  await keuangan.getByLabel("4 digit terakhir rekening pengirim").fill(String(918).padStart(4, "0"));
  await keuangan.getByLabel("Berita transfer (opsional)").fill(inv.nomor);
  await keuangan.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(95) });
  await keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await keuangan.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);
  idMutasi = /\/mutasi-bank\/([0-9a-f-]{36})/.exec(keuangan.url())?.[1] ?? "";
  await keuangan2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await keuangan2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(referensi) }).click();
  await keuangan2.getByLabel(/Saya sudah mencocokkan rekening tujuan/).check();
  await keuangan2.getByRole("button", { name: "Setujui" }).click();
  await expect(keuangan2.getByText(/Mutasi .* disetujui\./)).toBeVisible();

  await keuangan.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}/alokasi`);
  await expect(keuangan.getByLabel("Memuat invoice")).toHaveCount(0);
  await keuangan.getByLabel(`Pilih ${inv.nomor}`).check();
  const tabel = keuangan.getByRole("table", { name: "Invoice yang dapat dialokasikan" });
  const h = { nama: "isian-alokasi", sembunyi: ["Total", "Sudah dibayar", "Sisa tagihan"], kunci: ["Invoice", "Nominal dialokasikan"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  const baris = tabel.locator("tbody tr").filter({ hasText: inv.nomor });
  const isian = keuangan.getByLabel(`Nominal untuk ${inv.nomor}`);
  // Kotak isian uang (awalan "Rp" + input) adalah kontrolnya: ukuran sentuh diukur di kotak itu.
  await periksaIsianPonsel(baris, baris.locator(".bo-isian-uang"), "Nominal");
  // Centang tetap di kiri sel utama (kolom kisi pertama), tidak bertumpuk di atasnya.
  const centang = await keuangan.getByLabel(`Pilih ${inv.nomor}`).boundingBox();
  const utama = await baris.locator(".rs-sel-utama").boundingBox();
  expect((centang?.x ?? 999) + (centang?.width ?? 0)).toBeLessThanOrEqual(utama?.x ?? 0);
  // Isian tetap berfungsi di ponsel: isi nominal, hasil validasi tampil, simpan.
  await isian.fill(String(inv.total));
  await expect(baris.getByText("Pas. Invoice Lunas setelah disetujui.")).toBeVisible();
  await foto(keuangan, "isian-alokasi-terisi-ponsel");
  await keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await keuangan.waitForURL((u) => u.pathname === `/mutasi-bank/${idMutasi}`);
  await keuangan.setViewportSize(DESKTOP);
  await keuangan2.goto(`${E2E.backoffice()}/persetujuan-keuangan`);
  await keuangan2.getByRole("list", { name: "Menunggu persetujuan" }).getByRole("button", { name: new RegExp(`Alokasi.*${inv.nomor}`) }).first().click();
  await keuangan2.getByRole("checkbox").check();
  await keuangan2.getByRole("button", { name: "Setujui" }).click();
  await expect(keuangan2.getByText(/Lunas; pesanan Lunas, menunggu jadwal\./)).toBeVisible();
});

test("DP-2: alokasi di detail mutasi (panel sempit, varian aksi-bawah): invoice dan status sebaris, tombol Balik alokasi satu baris penuh di 390 px", async () => {
  await keuangan.goto(`${E2E.backoffice()}/mutasi-bank/${idMutasi}`);
  const tabel = keuangan.getByRole("table", { name: "Alokasi mutasi" });
  const h = { nama: "detail-mutasi", sembunyi: ["Nominal"], kunci: ["Invoice", "Status", "Aksi"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  const tombol = tabel.getByRole("button", { name: `Balik alokasi ke ${inv.nomor}` });
  await expect(tombol).toBeVisible();
  const k = await tombol.boundingBox();
  expect((k?.x ?? 0) + (k?.width ?? 999)).toBeLessThanOrEqual(390.5);
  // Tombol di bawah tautan invoice (lapis aksi), bukan kolom sempit di kanan.
  const tautan = await tabel.getByRole("link", { name: inv.nomor }).boundingBox();
  expect((k?.y ?? 0) > (tautan?.y ?? 999)).toBe(true);
  await keuangan.setViewportSize(DESKTOP);
});

test("DP-3: pembayaran di detail invoice: referensi dan status tetap, nominal berlabel", async () => {
  await keuangan.goto(`${E2E.backoffice()}/invoice-korporat/${inv.id}`);
  const tabel = keuangan.getByRole("table", { name: "Pembayaran invoice" });
  const h = { nama: "detail-invoice", sembunyi: ["Nominal"], kunci: ["Mutasi", "Status"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  await expect(tabel.locator(".rs-ringkas-ponsel").first()).toContainText("Nominal");
  await keuangan.setViewportSize(DESKTOP);
});

test("DP-4: riwayat faktur pajak yang dibatalkan: nomor tetap, tanggal dan pembatalan berlabel", async () => {
  await keuangan.goto(`${E2E.backoffice()}/invoice-korporat/${inv.id}`);
  const nomor = `010.000-26.${String(Date.now()).slice(-8)}`;
  await keuangan.getByRole("textbox", { name: "Nomor faktur pajak", exact: true }).fill(nomor);
  await keuangan.getByRole("button", { name: "Simpan nomor faktur" }).click();
  await keuangan.getByRole("button", { name: "Batalkan nomor ini" }).click();
  await keuangan.getByRole("button", { name: "Batalkan nomor", exact: true }).click();
  const tabel = keuangan.getByRole("table", { name: "Riwayat nomor faktur pajak yang dibatalkan" });
  await expect(tabel.getByText(nomor)).toBeVisible();
  const h = { nama: "faktur-dibatalkan", sembunyi: ["Tanggal faktur", "Dibatalkan"], kunci: ["Nomor dibatalkan"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  await keuangan.setViewportSize(DESKTOP);
});

test("DP-5: kehadiran peserta: status tercatat di kanan atas, pilihan kehadiran satu baris penuh berlabel tampak", async () => {
  const grup = buatGrupPeserta(a.nib, a.emailHr, `Hadir ${randomBytes(2).toString("hex")}`, 1);
  const idPeserta = grup.peserta[0] ?? "";
  const pesanan = pesananBerisiPeserta(idPeserta, "scheduled");
  await layanan.goto(`${E2E.backoffice()}/pesanan-korporat/${pesanan}`);
  const tabel = layanan.getByRole("table", { name: "Kehadiran peserta" });
  const h = { nama: "kehadiran", sembunyi: ["Nomor induk karyawan"], kunci: ["Peserta", "Tercatat", "Catat kehadiran"] };
  await periksaDesktop(layanan, tabel, h);
  await periksaPonsel(layanan, tabel, h);
  const baris = tabel.locator("tbody tr").first();
  await periksaIsianPonsel(baris, baris.getByRole("combobox"), "Kehadiran");
  // Lencana Tercatat di baris pertama kisi, kanan; pilihan di bawah sel utama.
  const lencana = await baris.locator(".rs-sel-status .rs-badge").boundingBox();
  const pilih = await baris.getByRole("combobox").boundingBox();
  expect((lencana?.y ?? 999) < (pilih?.y ?? 0)).toBe(true);
  await layanan.setViewportSize(DESKTOP);
});

test("DP-6: pilihan HR saat menetapkan Super Admin HR: radio dan nama tetap, email, peran, dan akun berlabel", async () => {
  await verifikator.goto(`${E2E.backoffice()}/perubahan-data-perusahaan`);
  await verifikator.getByRole("button", { name: "Tetapkan Super Admin HR" }).click();
  const cari = verifikator.getByRole("form", { name: "Cari perusahaan" });
  await cari.getByLabel("NIB perusahaan").fill(a.nib);
  await cari.getByRole("button", { name: "Cari perusahaan" }).click();
  await verifikator.getByRole("button", { name: /^Pilih/ }).first().click();
  const tabel = verifikator.getByRole("table", { name: "HR perusahaan" });
  const h = { nama: "tetapkan-super-admin", sembunyi: ["Email", "Peran", "Akun"], kunci: ["Pilih", "Nama"] };
  await periksaDesktop(verifikator, tabel, h);
  await periksaPonsel(verifikator, tabel, h);
  await verifikator.setViewportSize(DESKTOP);
});

test("DP-7: rekening settlement di detail keuangan rekanan: rekening dan status tetap, ID settlement, dimasukkan, keputusan berlabel", async () => {
  const idRekanan = sql(E2E.dbSuperuser(), "SELECT id FROM app.partner WHERE display_name = :'n'", { n: paket.namaRekanan });
  await keuangan.goto(`${E2E.backoffice()}/rekanan-keuangan/${idRekanan}`);
  await keuangan.getByRole("button", { name: /Masukkan rekening settlement/ }).click();
  await keuangan.getByLabel("Nama bank").fill("Bank Uji Sintetis");
  await keuangan.getByLabel("Nomor rekening").fill(`9${String(Date.now()).slice(-9)}`);
  await keuangan.getByLabel("ID settlement DOKU").fill(`SET-DP-${randomBytes(3).toString("hex").toUpperCase()}`);
  await keuangan.getByLabel("Dokumen kepemilikan rekening").setInputFiles({ name: "buku-rekening.png", mimeType: "image/png", buffer: pngSintetis(58) });
  await keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await expect(keuangan.getByText("Rekening tersimpan dan menunggu persetujuan Verifikator.")).toBeVisible();
  const tabel = keuangan.getByRole("table", { name: "Rekening settlement" });
  const h = { nama: "rekening-settlement", sembunyi: ["ID settlement", "Dimasukkan", "Keputusan"], kunci: ["Rekening", "Status"] };
  await periksaDesktop(keuangan, tabel, h);
  await periksaPonsel(keuangan, tabel, h);
  await keuangan.setViewportSize(DESKTOP);
});

test("DP-8: biaya pembayaran dan perlakuan PPN: metode atau jenis biaya dan yang berlaku sekarang tetap; sisanya berlabel", async () => {
  await keuangan.goto(`${E2E.backoffice()}/biaya-pembayaran`);
  const bank = `DP${String(Date.now()).slice(-6)}`;
  await keuangan.getByLabel("Kode bank di DOKU").fill(bank);
  await keuangan.getByLabel("Biaya tetap (Rp)").fill("2.500");
  await keuangan.getByRole("button", { name: "Simpan tarif" }).click();
  await expect(keuangan.getByText(new RegExp(`Tarif Virtual account ${bank} untuk pasien tersimpan\\.`))).toBeVisible();
  const tarif = keuangan.getByRole("table", { name: "Tarif biaya layanan pembayaran pasien per metode" });
  const ht = { nama: "biaya-pembayaran", sembunyi: ["Ditanggung", "Mendatang"], kunci: ["Metode", "Berlaku sekarang"] };
  await periksaDesktop(keuangan, tarif, ht);
  await periksaPonsel(keuangan, tarif, ht);

  await keuangan.setViewportSize(DESKTOP);
  await keuangan.goto(`${E2E.backoffice()}/pengaturan-pajak`);
  const ppn = keuangan.getByRole("table", { name: "Perlakuan PPN jenis biaya" });
  const hp = { nama: "pengaturan-pajak", sembunyi: ["Mendatang"], kunci: ["Jenis biaya", "Berlaku sekarang"] };
  await periksaDesktop(keuangan, ppn, hp);
  await periksaPonsel(keuangan, ppn, hp);
  await keuangan.setViewportSize(DESKTOP);
});

test("DP-9: galat integrasi terbaru: waktu dan kode galat tetap; arah, HTTP, dan jenis pesan berlabel", async () => {
  const id = buatRekananIntegrasi(`Klinik Galat Ponsel ${randomBytes(2).toString("hex").toUpperCase()}`);
  await verifikator.goto(`${E2E.backoffice()}/integrasi-rekanan/${id}`);
  const tabel = verifikator.getByRole("table", { name: "Galat integrasi terbaru" });
  const h = { nama: "galat-integrasi", sembunyi: ["Arah", "Jenis pesan", "HTTP"], kunci: ["Waktu", "Kode galat"] };
  await periksaDesktop(verifikator, tabel, h);
  await periksaPonsel(verifikator, tabel, h);
  await verifikator.setViewportSize(DESKTOP);
});
