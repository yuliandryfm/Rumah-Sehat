// TD-658: tab menu Back Office tidak boleh terpotong. Verifikator (8 menu) dan staf ganda Verifikator + Keuangan
// (13 menu) di 1280, 1366, 1440, 1920, 390, dan 320 px: setiap tab yang tampil utuh di dalam navigasi (tanpa teks
// terpotong), dan setiap menu terjangkau, baik di baris maupun di panel "Lainnya". Panel dibuka/ditutup dengan papan
// ketik (Enter, Escape mengembalikan fokus ke tombol) dan target sentuh tab >= 40 px (desktop) / 44 px (ponsel).
//
// Pakai: bash scripts/e2e-korporat.sh backoffice-navigasi-tab.spec.ts
//        E2E_CUPLIKAN=/jalur/absolut bash scripts/e2e-korporat.sh backoffice-navigasi-tab.spec.ts   (cuplikan pita)
//
// Data sintetis saja (akun admin sekali pakai). Asersi lunak (expect.soft) supaya semua lebar dicuplik dan dilaporkan.

import { expect, test, type Page } from "@playwright/test";
import { jeda, masuk } from "./lib/alur.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";

const DIR = process.env["E2E_CUPLIKAN"] ?? "";

const LEBAR = [
  { width: 1280, height: 800, ponsel: false },
  { width: 1366, height: 768, ponsel: false },
  { width: 1440, height: 900, ponsel: false },
  { width: 1920, height: 1080, ponsel: false },
  { width: 390, height: 844, ponsel: true },
  { width: 320, height: 640, ponsel: true },
] as const;

const MENU_VERIFIKATOR = [
  "Beranda",
  "Verifikasi identitas",
  "Verifikasi perusahaan",
  "Daftar perusahaan",
  "Perubahan data perusahaan",
  "Pemulihan akses HR",
  "Pendaftaran rekanan",
  "Verifikasi tenaga kesehatan",
  "Keuangan rekanan",
];
const MENU_VERIFIKATOR_KEUANGAN = [
  "Beranda",
  "Verifikasi identitas",
  "Verifikasi perusahaan",
  "Daftar perusahaan",
  "Perubahan data perusahaan",
  "Pemulihan akses HR",
  "Invoice korporat",
  "Mutasi bank",
  "Penyelesaian kasus",
  "Penutupan pesanan",
  "Persetujuan Keuangan",
  "Rekonsiliasi pembayaran",
  "Pendaftaran rekanan",
  "Verifikasi tenaga kesehatan",
  "Keuangan rekanan",
  "Pengaturan pajak",
  "Biaya pembayaran",
  "Master jenis layanan",
];

/** Nama menu dari nama aksesibel tab ("Verifikasi identitas, 3 menunggu" -> "Verifikasi identitas"). */
const namaMenu = (label: string | null) => (label ?? "").replace(/, [0-9]+\+? menunggu$/, "");

async function periksaLebar(p: Page, nama: string, harapan: readonly string[], l: (typeof LEBAR)[number]): Promise<void> {
  await p.setViewportSize({ width: l.width, height: l.height });
  await p.goto(`${E2E.backoffice()}/`);
  const nav = p.getByRole("navigation", { name: "Menu" });
  await expect(nav).toBeVisible();
  await p.evaluate(() => document.fonts.ready);
  await jeda(600);
  const tag = `${nama} ${String(l.width)}px`;
  if (DIR !== "") await p.screenshot({ path: `${DIR}/td658-${nama}-${String(l.width)}.png`, clip: { x: 0, y: 0, width: l.width, height: l.ponsel ? 220 : 160 } });

  // Setiap tab yang tampil utuh di dalam kotak navigasi dan viewport; teksnya tidak terpotong.
  const kotakNav = await nav.boundingBox();
  const tab = nav.locator(":scope > a");
  const nTab = await tab.count();
  const baris: string[] = [];
  for (let i = 0; i < nTab; i++) {
    const a = tab.nth(i);
    if (!(await a.isVisible())) continue;
    const kotak = await a.boundingBox();
    const label = namaMenu(await a.getAttribute("aria-label"));
    baris.push(label);
    if (kotak === null || kotakNav === null) continue;
    expect.soft(kotak.x, `${tag}: tab "${label}" terpotong kiri`).toBeGreaterThanOrEqual(kotakNav.x - 0.5);
    expect.soft(kotak.x + kotak.width, `${tag}: tab "${label}" terpotong kanan`).toBeLessThanOrEqual(Math.min(kotakNav.x + kotakNav.width, l.width) + 0.5);
    expect.soft(kotak.height, `${tag}: tinggi target "${label}"`).toBeGreaterThanOrEqual(l.ponsel ? 44 : 40);
    const terpotong = await a.evaluate((el) => [...el.querySelectorAll("span")].some((s) => s.offsetWidth > 0 && s.scrollWidth > s.clientWidth + 0.5));
    expect.soft(terpotong, `${tag}: teks tab "${label}" terpotong`).toBe(false);
  }
  // Navigasi tidak meluap (tidak ada tab tersembunyi di gulir mendatar).
  const meluap = await nav.evaluate((el) => el.scrollWidth > el.clientWidth + 1);
  expect.soft(meluap, `${tag}: navigasi meluap (tab tersembunyi di gulir mendatar)`).toBe(false);

  // Sisa menu di panel Lainnya; dibuka dengan papan ketik.
  const lainnya = nav.getByRole("button", { name: /^Lainnya/ });
  const panel: string[] = [];
  if ((await lainnya.count()) > 0) {
    await expect.soft(lainnya).toHaveAttribute("aria-expanded", "false");
    const kotak = await lainnya.boundingBox();
    if (kotak !== null && kotakNav !== null) {
      expect.soft(kotak.x + kotak.width, `${tag}: tombol Lainnya terpotong`).toBeLessThanOrEqual(Math.min(kotakNav.x + kotakNav.width, l.width) + 0.5);
      expect.soft(kotak.height, `${tag}: tinggi tombol Lainnya`).toBeGreaterThanOrEqual(l.ponsel ? 44 : 40);
    }
    await lainnya.focus();
    await p.keyboard.press("Enter");
    await expect.soft(lainnya).toHaveAttribute("aria-expanded", "true");
    const tautanPanel = nav.locator("ul a");
    const n = await tautanPanel.count();
    for (let i = 0; i < n; i++) {
      const a = tautanPanel.nth(i);
      await expect.soft(a).toBeVisible();
      panel.push(namaMenu(await a.getAttribute("aria-label")));
      const k = await a.boundingBox();
      if (k !== null) {
        expect.soft(k.x, `${tag}: tautan panel di luar layar`).toBeGreaterThanOrEqual(0);
        expect.soft(k.x + k.width, `${tag}: tautan panel di luar layar`).toBeLessThanOrEqual(l.width + 0.5);
        expect.soft(k.height, `${tag}: tinggi tautan panel`).toBeGreaterThanOrEqual(l.ponsel ? 44 : 40);
      }
    }
    if (DIR !== "") await p.screenshot({ path: `${DIR}/td658-${nama}-${String(l.width)}-lainnya.png`, clip: { x: 0, y: 0, width: l.width, height: Math.min(l.height, 720) } });
    // Tab dari baris ke tautan pertama panel: urutan fokus mengikuti urutan menu.
    await p.keyboard.press("Tab");
    expect.soft(namaMenu(await p.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? null)), `${tag}: fokus sesudah Lainnya`).toBe(panel[0]);
    await p.keyboard.press("Escape");
    await expect.soft(lainnya).toHaveAttribute("aria-expanded", "false");
    expect.soft(await lainnya.evaluate((el) => el === document.activeElement), `${tag}: Escape mengembalikan fokus ke Lainnya`).toBe(true);
  }
  expect.soft([...baris, ...panel], `${tag}: semua menu terjangkau, urutan menu tetap`).toEqual(harapan);
}

test("NT-1: tab menu Verifikator dan staf ganda tidak terpotong di 1280-1920 px dan ponsel; sisanya di Lainnya (TD-658)", async ({ browser }) => {
  for (const [nama, peran, harapan] of [
    ["verifikator", ["verifier"], MENU_VERIFIKATOR],
    ["verifikator-keuangan", ["verifier", "finance"], MENU_VERIFIKATOR_KEUANGAN],
  ] as const) {
    const admin = await buatAdmin(`nav-${nama}`, peran);
    // bypassCSP hanya untuk tumpukan font cuplikan (pola backoffice-cuplikan.spec.ts); tidak memengaruhi navigasi.
    const k = await browser.newContext({ bypassCSP: true, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
    await k.addInitScript(() => {
      document.addEventListener("DOMContentLoaded", () => {
        const s = document.createElement("style");
        s.textContent = ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}';
        document.head.append(s);
      });
    });
    const p = await k.newPage();
    await masuk(p, E2E.backoffice(), admin.akun);
    for (const l of LEBAR) await periksaLebar(p, nama, harapan, l);
    await k.close();
  }
});
