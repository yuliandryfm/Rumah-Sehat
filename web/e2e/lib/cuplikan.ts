// Cuplikan layar desktop dan ponsel untuk laporan desain (KHUSUS E2E), hanya bila `E2E_CUPLIKAN=<direktori lokal>` diisi.
// Berbeda dengan backoffice-beranda.spec.ts, font tidak diganti: penggantian lewat gaya inline butuh `bypassCSP`,
// sedangkan spec perilaku memakai CSP production apa adanya. Halaman yang difoto tidak boleh menampilkan rahasia uji
// (password, kode, token).

import type { Page } from "@playwright/test";
import { jeda } from "./alur.ts";

const LEBAR = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "ponsel", width: 390, height: 844 },
] as const;

/** Foto halaman penuh di dua lebar; viewport dikembalikan ke ukuran semula sesudahnya. */
export async function cuplik(p: Page, nama: string): Promise<void> {
  const dir = process.env["E2E_CUPLIKAN"] ?? "";
  if (dir === "") return;
  const awal = p.viewportSize();
  await p.evaluate(() => document.fonts.ready);
  for (const l of LEBAR) {
    await p.setViewportSize({ width: l.width, height: l.height });
    await p.evaluate(() => {
      window.scrollTo(0, 0);
    });
    await jeda(500);
    await p.screenshot({ path: `${dir}/${nama}-${l.label}.png`, fullPage: true });
  }
  if (awal !== null) await p.setViewportSize(awal);
}
