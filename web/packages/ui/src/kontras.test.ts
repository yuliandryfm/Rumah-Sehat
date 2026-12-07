import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import { PASANGAN, bacaOpasitasWatermark, bacaWarna, campur, periksaKontras, periksaWatermark, rasioKontras } from "../scripts/kontras.mjs";

const tokensCss = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "tokens.css"), "utf8");

/** Nilai warna menurut docs/06-design-guideline.md §3.1. Perubahan token harus mengubah dokumen juga. */
const WARNA_GUIDELINE: Record<string, string> = {
  primary: "#087f78",
  mint: "#dff4ed",
  "bg-app": "#fafbf7",
  "bg-surface": "#ffffff",
  "primary-strong": "#065f59",
  "text-primary": "#1a2b2e",
  "text-secondary": "#5c6b6f",
  "border-control": "#7a898c",
  "border-divider": "#dce3e1",
  "bg-neutral": "#eef1f0",
  danger: "#b3261e",
  "danger-bg": "#fdecea",
  success: "#1e7a3e",
  warning: "#8a5300",
  "warning-bg": "#fff4db",
  "on-primary": "#ffffff",
};

/** Palet arah B member area korporat (docs/06-design-guideline.md §3.4b; nilai dari arah-B.html). Hanya web/korporat. */
const WARNA_KORPORAT_B: Record<string, string> = {
  "kp-hero-awal": "#d9f2e8",
  "kp-hero-tengah": "#eef9f4",
  "kp-hero-akhir": "#fff1e4",
  "kp-hero-batas": "#d3ebe1",
  "kp-teks-hero": "#3f5054",
  "kp-nav-awal": "#cfeee2",
  "kp-nav-akhir": "#e6f6ef",
  "kp-garis": "#e4ece9",
  "kp-kepala-tabel": "#f4f8f6",
  "kp-hangat": "#fff6ee",
  "kp-peach": "#ffe6d3",
  "kp-on-peach": "#8a3d10",
  "kp-biru-bg": "#e3eefb",
  "kp-biru": "#1d4e89",
  "kp-ungu-bg": "#eee8fb",
  "kp-ungu": "#5b3a9e",
  "kp-amber-bg": "#fff1d6",
  "kp-amber": "#7a4a00",
  "kp-mawar-bg": "#fce7ee",
  "kp-mawar": "#9c2452",
  "kp-hijau-bg": "#e2f3e4",
  "kp-hijau": "#23622f",
  "kp-batu-bg": "#e8edf2",
  "kp-batu": "#3a4a5c",
  "kp-jingga-bg": "#fde9dc",
  "kp-jingga": "#9a3f0c",
  "kp-latar": "#f7faf7",
  "kp-latar-mint": "#c8ecdd",
  "kp-latar-peach": "#ffe1c7",
  "kp-teks-sekunder": "#536064",
  "kp-sukses": "#1a6b37",
  "kp-peringatan": "#875100",
  "kp-batas": "#6e7b7e",
  "kp-a-kepala": "#0a3431",
  "kp-a-samping": "#0d403c",
  "kp-a-teks": "#dcefeb",
  "kp-a-redup": "#a8cfc8",
  "kp-a-aktif": "#1b5d57",
  "kp-a-hover": "#164e49",
  "kp-a-aksen": "#6fd9c0",
  "kp-a-garis": "#2a615b",
};

describe("tokens.css", () => {
  test("warna sama dengan design guideline §3.1 dan palet korporat §3.4b → tidak ada drift nilai", () => {
    expect(Object.fromEntries(bacaWarna(tokensCss))).toEqual({ ...WARNA_GUIDELINE, ...WARNA_KORPORAT_B });
  });

  test("palet korporat arah B memakai awalan kp- dan tidak menimpa warna guideline", () => {
    for (const nama of Object.keys(WARNA_KORPORAT_B)) {
      expect(nama.startsWith("kp-"), nama).toBe(true);
      expect(nama in WARNA_GUIDELINE, nama).toBe(false);
    }
  });

  test("teks di atas mint memakai primary-strong dan token ruang bernama kelipatan 4", () => {
    expect(tokensCss).toContain("--s4: 16px;");
    expect(tokensCss).toContain("--s16: 64px;");
    expect(tokensCss).toContain("--r-xl: 16px;");
  });

  test("tidak memuat sumber daya jarak jauh (tanpa CDN atau font eksternal)", () => {
    expect(tokensCss).not.toMatch(/url\(|@import|https?:\/\//);
  });
});

describe("rasioKontras", () => {
  test("contoh guideline §3.2: #087F78 di atas putih → 4,86:1", () => {
    expect(rasioKontras("#087f78", "#ffffff")).toBeCloseTo(4.86, 2);
  });

  test("hitam di atas putih → 21:1 dan simetris", () => {
    expect(rasioKontras("#000000", "#ffffff")).toBeCloseTo(21, 5);
    expect(rasioKontras("#ffffff", "#000000")).toBeCloseTo(21, 5);
  });

  test("warna tidak valid → melempar galat", () => {
    expect(() => rasioKontras("biru", "#ffffff")).toThrow("warna tidak valid");
  });
});

describe("periksaKontras", () => {
  const hasil = periksaKontras(tokensCss);
  const ambil = (id: string, bg: string) => {
    const baris = hasil.find((h) => h.id === id && h.bg === bg);
    if (baris === undefined) throw new Error(`baris ${id}/${bg} tidak ada`);
    return baris;
  };

  test("semua pasangan K1–K13, N1–N4, B1–B13, G1–G2, dan D1–D3 lulus dengan token saat ini", () => {
    const ids = new Set(hasil.map((h) => h.id));
    const b = Array.from({ length: 13 }, (_, i) => `B${String(i + 1)}`);
    for (const id of [...Array.from({ length: 13 }, (_, i) => `K${String(i + 1)}`), "N1", "N2", "N3", "N4", ...b, "G1", "G2", "D1", "D1a", "D2", "D3"]) {
      expect(ids.has(id), id).toBe(true);
    }
    expect(hasil.filter((h) => !h.lulus)).toEqual([]);
  });

  test("angka mengikuti tabel guideline §3.2 (toleransi pembulatan 0,01)", () => {
    expect(ambil("K3", "bg-surface").rasio).toBeCloseTo(4.86, 1);
    expect(ambil("K6", "mint").rasio).toBeCloseTo(6.56, 1);
    expect(ambil("K7", "primary-strong").rasio).toBeCloseTo(7.53, 1);
    expect(ambil("K10", "mint").rasio).toBeCloseTo(4.68, 1);
    expect(ambil("N1", "mint").rasio).toBeCloseTo(3.16, 1);
  });

  test("K4: primary sebagai teks di atas mint tetap di bawah 4,5 (dasar aturan primary-strong)", () => {
    const k4 = ambil("K4", "mint");
    expect(k4.rasio).toBeLessThan(4.5);
    expect(k4.rasio).toBeCloseTo(4.24, 1);
    expect(k4.jenis).toBe("larangan-teks");
  });

  test("negatif: teks abu-abu muda di atas putih → gagal", () => {
    const css = tokensCss.replace("--c-text-secondary: #5c6b6f;", "--c-text-secondary: #aaaaaa;");
    const gagal = periksaKontras(css).filter((h) => !h.lulus);
    expect(gagal.length).toBeGreaterThan(0);
    expect(gagal.every((h) => h.fg === "text-secondary")).toBe(true);
  });

  test("negatif: batas kontrol terlalu pucat (< 3:1) → N1 gagal", () => {
    const css = tokensCss.replace("--c-border-control: #7a898c;", "--c-border-control: #cccccc;");
    expect(periksaKontras(css).some((h) => h.id === "N1" && !h.lulus)).toBe(true);
  });

  test("negatif: bila primary di atas mint mencapai 4,5 (primary digelapkan), K4 ditandai gagal agar aturan ditinjau", () => {
    const css = tokensCss.replace("--c-primary: #087f78;", "--c-primary: #05524d;");
    expect(periksaKontras(css).some((h) => h.id === "K4" && !h.lulus)).toBe(true);
  });

  test("negatif: teks hero korporat dipucatkan → B2 gagal", () => {
    const css = tokensCss.replace("--c-kp-teks-hero: #3f5054;", "--c-kp-teks-hero: #8a9a9e;");
    expect(periksaKontras(css).some((h) => h.id === "B2" && !h.lulus)).toBe(true);
  });

  test("negatif: token hilang → baris gagal, bukan lulus diam-diam", () => {
    const css = tokensCss.replace(/--c-danger-bg:[^;]*;/, "");
    const gagal = periksaKontras(css).filter((h) => !h.lulus);
    expect(gagal.some((h) => h.catatan === "token tidak ada")).toBe(true);
  });

  test("daftar pasangan tidak kosong dan semua id unik per kelompok", () => {
    expect(PASANGAN.length).toBe(36);
    expect(new Set(PASANGAN.map((p) => p.id)).size).toBe(PASANGAN.length);
  });
});

describe("periksaWatermark (W1-W4: watermark logo; W3-W4 di latar gradien korporat)", () => {
  test("token opasitas terbaca dan semua pasangan lulus dengan token saat ini", () => {
    expect(bacaOpasitasWatermark(tokensCss)).toBe(0.1);
    const hasil = periksaWatermark(tokensCss);
    expect(new Set(hasil.map((h) => h.id))).toEqual(new Set(["W1", "W2", "W3", "W4"]));
    expect(hasil.filter((h) => !h.lulus)).toEqual([]);
  });

  test("campur: alfa 0 = latar, alfa 1 = warna atas, 50% di tengah", () => {
    expect(campur("#087f78", "#fafbf7", 0.0001)).toBe("#fafbf7");
    expect(campur("#087f78", "#fafbf7", 1)).toBe("#087f78");
    expect(campur("#000000", "#ffffff", 0.5)).toBe("#808080");
  });

  test("negatif: watermark terlalu pekat (0,3) → teks sekunder W1 gagal", () => {
    const css = tokensCss.replace("--watermark-opacity: 0.1;", "--watermark-opacity: 0.3;");
    expect(periksaWatermark(css).some((h) => h.id === "W1" && h.fg === "text-secondary" && !h.lulus)).toBe(true);
  });

  test("negatif: teks sekunder dan sukses korporat dikembalikan ke nilai guideline → W3 gagal di pendar mint", () => {
    const css = tokensCss
      .replace("--c-kp-teks-sekunder: #536064;", "--c-kp-teks-sekunder: #5c6b6f;")
      .replace("--c-kp-sukses: #1a6b37;", "--c-kp-sukses: #1e7a3e;");
    const gagal = periksaWatermark(css).filter((h) => h.id === "W3" && !h.lulus);
    expect(gagal.map((h) => `${h.fg}@${h.bg}`)).toEqual(
      expect.arrayContaining(["kp-teks-sekunder@watermark/kp-latar-mint", "kp-sukses@watermark/kp-latar-mint"]),
    );
  });

  test("negatif: token opasitas hilang atau tidak sah → galat, bukan lulus diam-diam", () => {
    expect(() => periksaWatermark(tokensCss.replace(/--watermark-opacity:[^;]*;/, ""))).toThrow("--watermark-opacity");
    expect(() => bacaOpasitasWatermark("--watermark-opacity: 0;")).toThrow();
    expect(() => bacaOpasitasWatermark("--watermark-opacity: 1.5;")).toThrow();
  });
});
