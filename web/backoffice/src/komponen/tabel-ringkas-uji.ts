import { expect } from "vitest";

export interface HarapanTabelRingkas {
  /** Judul kolom yang tetap terlihat di ponsel (tanpa `rs-kol-lebar`), berurutan. */
  readonly tetap: readonly string[];
  /** Judul kolom sekunder yang disembunyikan di ponsel (`rs-kol-lebar`), berurutan. */
  readonly sembunyi: readonly string[];
  /** Label `dt` ringkasan ponsel di sel utama baris pertama, berurutan. */
  readonly label: readonly string[];
  /** Varian aksi-bawah (aksi satu baris penuh di bawah baris). */
  readonly aksiBawah?: boolean;
}

/**
 * Kontrak markup pola tabel ringkas ponsel (`@rs/ui/tabel-ringkas.css`, KEPUTUSAN-2220, TD-1501) untuk satu tabel Back
 * Office: kelas pola di tabel, kolom tetap dan kolom sekunder menurut kelas `rs-kol-lebar` di judul, setiap baris
 * menyembunyikan sel sekunder yang sama dengan judulnya, dan tepat satu `dl.rs-ringkas-ponsel` per baris di sel utama.
 * Aturan CSS-nya sendiri dibuktikan E2E (`web/e2e/backoffice-tabel-ponsel.spec.ts`); jsdom tidak memuat CSS.
 */
export function periksaTabelRingkas(tabel: HTMLElement, h: HarapanTabelRingkas): void {
  expect(tabel.classList.contains("rs-tabel-ringkas")).toBe(true);
  expect(tabel.classList.contains("rs-tabel-ringkas--aksi-bawah")).toBe(h.aksiBawah === true);
  const kepala = [...tabel.querySelectorAll("thead th")];
  const teks = (e: Element): string => e.textContent.trim();
  expect(kepala.filter((k) => !k.classList.contains("rs-kol-lebar")).map(teks)).toEqual(h.tetap);
  expect(kepala.filter((k) => k.classList.contains("rs-kol-lebar")).map(teks)).toEqual(h.sembunyi);
  const baris = [...tabel.querySelectorAll("tbody tr")];
  expect(baris.length).toBeGreaterThan(0);
  for (const b of baris) {
    const sel = [...b.children];
    expect(sel).toHaveLength(kepala.length);
    // Sel sekunder sejajar dengan judul sekunder (kolom Aksi tanpa tindakan boleh ikut disembunyikan di varian aksi-bawah).
    sel.forEach((s, i) => {
      const judul = kepala[i];
      if (judul?.classList.contains("rs-kol-lebar")) expect(s.classList.contains("rs-kol-lebar"), `kolom ${teks(judul)}`).toBe(true);
      else if (!s.classList.contains("rs-sel-aksi")) expect(s.classList.contains("rs-kol-lebar"), `kolom ${teks(s)}`).toBe(false);
    });
    expect(b.querySelectorAll(".rs-ringkas-ponsel")).toHaveLength(1);
    expect(b.querySelector(".rs-ringkas-ponsel")?.closest("tr")).toBe(b);
  }
  const ringkas = baris[0]?.querySelector(".rs-ringkas-ponsel");
  expect([...(ringkas?.querySelectorAll(":scope > div > dt") ?? [])].map(teks)).toEqual(h.label);
  // Setiap butir berlabel memuat nilai.
  for (const dd of ringkas?.querySelectorAll(":scope > div > dd") ?? []) expect(teks(dd)).not.toBe("");
}
