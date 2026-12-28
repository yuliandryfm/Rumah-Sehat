// TD-1500 (sapuan TD-1220): setiap halaman menu Back Office yang terjangkau Super Admin dan Keuangan tidak melebar di
// ponsel 390 px. Untuk setiap halaman: `document.documentElement.scrollWidth <= window.innerWidth` (tidak ada gulir
// mendatar seluruh halaman; tabel lebar boleh menggulir di dalam wadahnya sendiri) dan, bila E2E_CUPLIKAN diisi,
// cuplikan halaman penuh 390 px. Elemen penyebab (kotak yang melewati tepi kanan) ikut dilaporkan di pesan asersi.
//
// Pakai: bash scripts/e2e-korporat.sh backoffice-ponsel-lebar.spec.ts
//        E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh backoffice-ponsel-lebar.spec.ts
//
// Data seluruhnya sintetis: perusahaan, paket, dan invoice lewat fixture E2E yang sudah ada; satu invoice dilunasi lewat
// layar Keuangan (empat mata) dan satu mutasi menunggu persetujuan, supaya tabel dan daftar Keuangan berisi baris.
// Asersi lunak (expect.soft) supaya semua halaman dicuplik dan dilaporkan dalam satu run.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { jeda, masuk, pngSintetis } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { buatPaket, pasangTarifPpn } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { lunasiLewatTransfer, perusahaanAktifSql } from "./lib/mutasi.ts";
import { invoiceLewatJatuhTempo } from "./lib/tagihan.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";
const PONSEL = { width: 390, height: 844 } as const;

test.describe.configure({ mode: "serial" });

/** Beranda aplikasi Back Office (CR-063) yang dipegang fixture admin (bawaan semua aplikasi). */
const BERANDA_APLIKASI = ["/", "/aplikasi/pasien", "/aplikasi/tenaga-kesehatan", "/aplikasi/korporat", "/aplikasi/rekanan", "/aplikasi/situs", "/aplikasi/umum"];
/** Menu Super Admin (web/backoffice/src/lib/navigasi.ts ITEM_NAV) dan halaman akun. */
const MENU_SUPER_ADMIN = [
  "/audit-log",
  "/persetujuan-keuangan",
  "/layanan-master",
  "/rekanan-layanan",
  "/integrasi-rekanan",
  "/akun-pasien",
  "/kelola-admin",
  "/parameter-bisnis",
  "/keamanan-akun",
];
/** Menu Keuangan (ITEM_NAV) beserta subhalaman utama (catat mutasi) dan halaman akun. */
const MENU_KEUANGAN = [
  "/invoice-korporat",
  "/mutasi-bank",
  "/mutasi-bank/catat",
  "/penyelesaian-kasus",
  "/penutupan-pesanan",
  "/persetujuan-keuangan",
  "/rekonsiliasi-pembayaran",
  "/refund-pasien",
  "/refund-tindak-lanjut",
  "/kewajiban-rekanan",
  "/rekanan-keuangan",
  "/pengaturan-pajak",
  "/biaya-pembayaran",
  "/layanan-master",
  "/keamanan-akun",
];

/** Menu Verifikator (ITEM_NAV) yang tidak tercakup Super Admin/Keuangan; TD-611: `/verifikasi-perusahaan` termasuk. */
const MENU_VERIFIKATOR = [
  "/verifikasi",
  "/verifikasi-perusahaan",
  "/perusahaan",
  "/perubahan-data-perusahaan",
  "/pemulihan-akses",
  "/pendaftaran-rekanan",
  "/verifikasi-nakes",
];

const konteks: BrowserContext[] = [];

async function konteksBaru(browser: Browser): Promise<Page> {
  // bypassCSP: unggah bukti transfer ke object storage uji http (TD-190) dan gaya font cuplikan.
  const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

const nama = (jalur: string) => (jalur === "/" ? "pilih-aplikasi" : jalur.slice(1).replaceAll("/", "-"));

/** Buka `jalur` di 390 px, tunggu isi termuat, periksa lebar dokumen, dan cuplik halaman penuh. */
async function periksa(p: Page, peran: string, jalur: string): Promise<void> {
  await p.setViewportSize(PONSEL);
  await p.goto(`${E2E.backoffice()}${jalur}`);
  await expect(p.getByRole("heading", { level: 1 }).first()).toBeVisible();
  // Isi dimuat dari BFF di klien: tunggu jaringan tenang dan kerangka pemuat (aria-busy) selesai, supaya yang diukur
  // adalah isi sebenarnya. Batas waktu tidak menggagalkan test (pengukuran tetap jalan).
  await p.waitForLoadState("networkidle", { timeout: 15_000 }).catch(() => undefined);
  await expect(p.locator('[aria-busy="true"]')).toHaveCount(0, { timeout: 15_000 }).catch(() => undefined);
  await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
  await p.evaluate(() => document.fonts.ready);
  await jeda(500);
  const ukur = await p.evaluate(() => {
    const lebar = window.innerWidth;
    const pelaku: string[] = [];
    for (const el of document.body.querySelectorAll("*")) {
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.right <= lebar + 0.5) continue;
      // Isi wadah bergulir sendiri (mis. `.rs-dt-wrap`, overflow-x auto) tidak melebarkan halaman: lewati.
      let terpotong = false;
      for (let a = el.parentElement; a !== null && a !== document.body; a = a.parentElement) {
        if (getComputedStyle(a).overflowX !== "visible" && a.getBoundingClientRect().right <= lebar + 0.5) {
          terpotong = true;
          break;
        }
      }
      if (terpotong) continue;
      // Hanya elemen terdalam yang melewati tepi (anaknya tidak melewati), supaya penyebabnya terbaca.
      const anakLewat = [...el.children].some((c) => c.getBoundingClientRect().right > lebar + 0.5);
      if (anakLewat) continue;
      const kelas = typeof el.className === "string" && el.className !== "" ? `.${el.className.trim().split(/\s+/).join(".")}` : "";
      pelaku.push(`${el.tagName.toLowerCase()}${kelas}@${String(Math.round(r.right))}`);
      if (pelaku.length >= 5) break;
    }
    // Tabel yang menggulir mendatar di dalam wadahnya (tidak melebarkan halaman, hanya dicatat untuk tinjauan desain).
    const tabelGulir = [...document.querySelectorAll("table")].filter((t) => {
      const w = t.parentElement;
      return w !== null && w.scrollWidth > w.clientWidth + 1;
    }).length;
    return { scrollWidth: document.documentElement.scrollWidth, innerWidth: lebar, pelaku, tabelGulir };
  });
  if (ukur.tabelGulir > 0) process.stdout.write(`tabel gulir mendatar (tidak melebarkan halaman): ${peran} ${jalur} (${String(ukur.tabelGulir)})\n`);
  if (DIR !== "") await p.screenshot({ path: `${DIR}/ponsel-${peran}-${nama(jalur)}.png`, fullPage: true });
  expect.soft(ukur.scrollWidth, `${peran} ${jalur}: halaman melebar (${ukur.pelaku.join(", ")})`).toBeLessThanOrEqual(ukur.innerWidth);
}

let superAdmin: Page;
let keuangan: Page;
let verifikator: Page;

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  pasangTarifPpn(1_100);
  const paket = buatPaket({ awalan: "Ponsel", hargaRekanan: 300_000, marginBp: 1_000, min: 1, maks: 500, onsite: true });
  const a = perusahaanAktifSql("Cakrawala Nusantara Sejahtera");
  const b = perusahaanAktifSql("Arunika");
  const invA = invoiceLewatJatuhTempo(a.nib, a.emailHr, paket.namaLayanan, 40, 30);
  invoiceLewatJatuhTempo(b.nib, b.emailHr, paket.namaLayanan, 25, 0);
  const [f1, f2, sa, vf] = [
    await buatAdmin("keuangan-ponsel-1", ["finance"]),
    await buatAdmin("keuangan-ponsel-2", ["finance"]),
    await buatAdmin("super-admin-ponsel", ["super_admin"]),
    await buatAdmin("verifikator-ponsel", ["verifier"]),
  ];
  verifikator = await konteksBaru(browser);
  await masuk(verifikator, E2E.backoffice(), vf.akun);
  keuangan = await konteksBaru(browser);
  await masuk(keuangan, E2E.backoffice(), f1.akun);
  const penyetuju = await konteksBaru(browser);
  await masuk(penyetuju, E2E.backoffice(), f2.akun);
  superAdmin = await konteksBaru(browser);
  await masuk(superAdmin, E2E.backoffice(), sa.akun);

  // Satu invoice lunas lewat transfer (mutasi disetujui dan dialokasikan), satu mutasi lagi menunggu persetujuan.
  await lunasiLewatTransfer(keuangan, penyetuju, invA, a.nama);
  await keuangan.goto(`${E2E.backoffice()}/mutasi-bank/catat`);
  await keuangan.getByLabel("Referensi bank").fill(`PNS-E2E-${String(Date.now()).slice(-6)}`);
  await keuangan.getByLabel("Nominal (Rp)").fill("1250000");
  await keuangan.getByLabel("Nama pengirim").fill(b.nama.toUpperCase());
  await keuangan.getByLabel("4 digit terakhir rekening pengirim").fill(String(4_321));
  await keuangan.getByLabel("Berkas bukti transfer").setInputFiles({ name: "bukti-transfer.png", mimeType: "image/png", buffer: pngSintetis(95) });
  await keuangan.getByRole("button", { name: "Simpan dan kirim untuk persetujuan" }).click();
  await keuangan.waitForURL(/\/mutasi-bank\/[0-9a-f-]{36}\?baru=1$/);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PL-1: Super Admin: setiap halaman menu tidak melebar di 390 px (TD-1220)", async () => {
  test.setTimeout(600_000);
  for (const jalur of [...BERANDA_APLIKASI, ...MENU_SUPER_ADMIN]) await periksa(superAdmin, "super-admin", jalur);
});

test("PL-2: Keuangan: setiap halaman menu tidak melebar di 390 px (TD-1220)", async () => {
  test.setTimeout(600_000);
  for (const jalur of [...BERANDA_APLIKASI, ...MENU_KEUANGAN]) await periksa(keuangan, "keuangan", jalur);
});

test("PL-3: Verifikator: setiap halaman menu, juga formulir Buat perusahaan terbuka, tidak melebar di 390 px (TD-611)", async () => {
  test.setTimeout(600_000);
  for (const jalur of MENU_VERIFIKATOR) await periksa(verifikator, "verifikator", jalur);
  // Formulir Buat perusahaan (dokumen, HR pertama) adalah bagian terpanjang halaman verifikasi perusahaan.
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: "Buat perusahaan" }).click();
  await expect(verifikator.getByRole("heading", { name: /Buat perusahaan/ }).first()).toBeVisible();
  await jeda(300);
  if (DIR !== "") await verifikator.screenshot({ path: `${DIR}/ponsel-verifikator-verifikasi-perusahaan-form-buat.png`, fullPage: true });
  const lebar = await verifikator.evaluate(() => ({ s: document.documentElement.scrollWidth, w: window.innerWidth }));
  expect(lebar.s, "formulir Buat perusahaan: halaman melebar").toBeLessThanOrEqual(lebar.w);
});

test("PL-4: tombol Keluar berstatus memuat dan terkunci sesudah diklik, di 390 dan 1440 px (TD-585)", async () => {
  test.setTimeout(120_000);
  for (const ukuran of [{ width: 390, height: 844 }, { width: 1440, height: 900 }]) {
    await verifikator.setViewportSize(ukuran);
    await verifikator.goto(`${E2E.backoffice()}/`);
    const tombol = verifikator.getByRole("button", { name: "Keluar", exact: true });
    await expect(tombol).toBeVisible();
    // Tunggu hidrasi selesai: klik sebelum itu mengirim formulir secara native tanpa status memuat.
    await verifikator.waitForLoadState("networkidle");
    await jeda(500);
    // Pendengar tingkat window (berjalan sesudah penangan React) membatalkan pengiriman sungguhan, supaya sesi uji tidak
    // dicabut dan halaman tetap tampil seperti selama rantai pengalihan keluar berjalan. Yang dihitung: kiriman yang
    // lolos dari penangan React (belum dibatalkan) = POST yang benar-benar akan dikirim peramban.
    await verifikator.evaluate(() => {
      const w = window as unknown as { __kirim: number };
      w.__kirim = 0;
      window.addEventListener("submit", (e) => {
        if (!e.defaultPrevented) w.__kirim += 1;
        e.preventDefault();
      });
    });
    await tombol.click();
    const memuat = verifikator.getByRole("button", { name: "Sedang keluar..." });
    await expect(memuat).toHaveAttribute("aria-busy", "true");
    await expect(memuat).toHaveAttribute("aria-disabled", "true");
    await expect(memuat.locator(".rs-spinner")).toBeVisible();
    if (DIR !== "") await verifikator.screenshot({ path: `${DIR}/keluar-memuat-${String(ukuran.width)}.png`, clip: { x: 0, y: 0, width: ukuran.width, height: 120 } });
    await memuat.click({ force: true });
    await memuat.press("Enter");
    const kirim = await verifikator.evaluate(() => (window as unknown as { __kirim: number }).__kirim);
    expect(kirim, "klik dan Enter berikutnya tidak mengirim POST kedua").toBe(1);
  }
});
