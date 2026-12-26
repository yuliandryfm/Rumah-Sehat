// Pemeriksa tata letak tabel Back Office di ponsel 390 px dan desktop 1440 px (KHUSUS E2E, TD-1700, TD-1762). Dipisah dari
// backoffice-detail-ponsel.spec.ts supaya spec lain (riwayat keluhan, temuan rekonsiliasi) memakai pemeriksaan yang sama.
// Cuplikan tinjauan visual hanya bila direktori lokal diberikan (mis. E2E_CUPLIKAN_TD1700).

import { expect, test, type Locator, type Page } from "@playwright/test";
import { jeda } from "./alur.ts";

export const PONSEL = { width: 390, height: 844 } as const;
export const DESKTOP = { width: 1440, height: 900 } as const;

export interface Harapan {
  readonly nama: string;
  /** Judul kolom sekunder: tampil di desktop, tersembunyi di ponsel. */
  readonly sembunyi: readonly string[];
  /** Judul kolom yang tampil di desktop (kolom kunci). */
  readonly kunci: readonly string[];
}

export function buatPemeriksa(dir: string) {
  async function foto(p: Page, nama: string): Promise<void> {
    if (dir === "") return;
    await p.addStyleTag({ content: ':root{--f-sans:"Liberation Sans",Arial,sans-serif !important}' });
    await p.evaluate(() => document.fonts.ready);
    await jeda(300);
    // Viewport setinggi halaman (pola lib/mutasi.ts `tangkap`): kaki alokasi `position: sticky` tidak menutupi tabel.
    const awal = p.viewportSize();
    const tinggi = await p.evaluate(() => document.documentElement.scrollHeight);
    if (awal !== null) await p.setViewportSize({ width: awal.width, height: Math.max(awal.height, tinggi) });
    await p.screenshot({ path: `${dir}/${nama}.png` });
    if (awal !== null) await p.setViewportSize(awal);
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
  return { foto, periksaDesktop, periksaPonsel, periksaIsianPonsel };
}
