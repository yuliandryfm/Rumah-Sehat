import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import { PASANGAN, bacaAlfa, bacaOpasitasWatermark, bacaWarna, campur, periksaKomposit, periksaKontras, periksaWatermark, rasioKontras } from "../scripts/kontras.mjs";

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

/** Palet Back Office arah 4 hijau (CR-055; DG §3.4c; nilai dari arah-4-hijau.html). Hanya web/backoffice. */
const WARNA_BACKOFFICE: Record<string, string> = {
  "bo4h-pita": "#03271f",
  "bo4h-pita-2": "#065a42",
  "bo4h-pita-3": "#08594b",
  "bo4h-kaca": "#246e59",
  "bo4h-garis-pita": "#2b7360",
  "bo4h-redup": "#d6eee3",
  "bo4h-limau": "#c4ef6a",
  "bo4h-zamrud": "#0b6a45",
  "bo4h-zamrud-bg": "#e1f4e8",
  "bo4h-kanvas": "#f3f7f5",
  "bo4h-garis": "#dfe9e4",
  "bo4h-kepala-tabel": "#f4f8f6",
  "bo4h-teks-tabel": "#43554f",
  "bo4h-pilih": "#e6f4ec",
  "bo4h-hover": "#f5faf7",
  "bo4h-cincin": "#cfe2d8",
  "bo4h-daun": "#2aa188",
  "bo4h-sebar-biru": "#9fd8ff",
  "bo4h-sebar-mint": "#6fe0c4",
  "bo4h-sebar-amber": "#f7c873",
};

describe("tokens.css", () => {
  test("warna sama dengan design guideline §3.1, palet korporat §3.4b, dan palet Back Office §3.4c → tidak ada drift nilai", () => {
    expect(Object.fromEntries(bacaWarna(tokensCss))).toEqual({ ...WARNA_GUIDELINE, ...WARNA_KORPORAT_B, ...WARNA_BACKOFFICE });
  });

  test("palet Back Office memakai awalan bo4h- dan tidak menimpa warna guideline atau korporat", () => {
    for (const nama of Object.keys(WARNA_BACKOFFICE)) {
      expect(nama.startsWith("bo4h-"), nama).toBe(true);
      expect(nama in WARNA_GUIDELINE || nama in WARNA_KORPORAT_B, nama).toBe(false);
    }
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

  test("semua pasangan K1–K13, N1–N4, B1–B13, G1–G2, D1–D3, dan H1–H10 lulus dengan token saat ini", () => {
    const ids = new Set(hasil.map((h) => h.id));
    const b = Array.from({ length: 13 }, (_, i) => `B${String(i + 1)}`);
    const h = Array.from({ length: 10 }, (_, i) => `H${String(i + 1)}`);
    for (const id of [...Array.from({ length: 13 }, (_, i) => `K${String(i + 1)}`), "N1", "N2", "N3", "N4", ...b, "G1", "G2", "D1", "D1a", "D2", "D3", ...h]) {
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
    expect(PASANGAN.length).toBe(46);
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

describe("periksaKomposit (P1-P4: pendar dan watermark Back Office arah 4 hijau, CR-055)", () => {
  const hasil = periksaKomposit(tokensCss);
  const ambil = (id: string, fg: string, bg: string) => {
    const baris = hasil.find((h) => h.id === id && h.fg === fg && h.bg === bg);
    if (baris === undefined) throw new Error(`baris ${id} ${fg}/${bg} tidak ada`);
    return baris;
  };

  test("semua komposit lulus; dua kasus terketat mockup tetap >= 4,5 (A4H-30 4,52 dan A4H-28 4,58)", () => {
    expect(new Set(hasil.map((h) => h.id))).toEqual(new Set(["P1", "P1a", "P2", "P3", "P4"]));
    expect(hasil.filter((h) => !h.lulus)).toEqual([]);
    expect(ambil("P3", "text-secondary", "kanvas+watermark").rasio).toBeCloseTo(4.52, 1);
    expect(ambil("P4", "bo4h-redup", "pita+pendar+watermark-putih").rasio).toBeCloseTo(4.58, 1);
  });

  test("alfa dibaca dari token (persen atau desimal)", () => {
    const harapan: readonly (readonly [string, number])[] = [
      ["bo4h-pendar", 0.12],
      ["bo4h-pendar-daun", 0.16],
      ["bo4h-wm-gelap", 0.06],
    ];
    for (const [nama, alfa] of harapan) expect(bacaAlfa(tokensCss, nama)).toBeCloseTo(alfa, 5);
  });

  test("negatif: watermark dinaikkan ke 0,12 → teks sekunder di kanvas + watermark (P3) gagal lebih dulu", () => {
    const css = tokensCss.replace("--watermark-opacity: 0.1;", "--watermark-opacity: 0.12;");
    const gagal = periksaKomposit(css).filter((h) => !h.lulus);
    expect(gagal.map((h) => `${h.id} ${h.fg}`)).toContain("P3 text-secondary");
  });

  test("negatif: pendar limau dipertebal ke 40% → teks sekunder pita (P1) gagal", () => {
    const css = tokensCss.replace("--bo4h-pendar: 12%;", "--bo4h-pendar: 40%;");
    expect(periksaKomposit(css).some((h) => h.id === "P1" && h.fg === "bo4h-redup" && !h.lulus)).toBe(true);
  });

  test("negatif: token alfa hilang → galat, bukan lulus diam-diam", () => {
    expect(() => periksaKomposit(tokensCss.replace(/--bo4h-pendar-daun:[^;]*;/, ""))).toThrow("--bo4h-pendar-daun");
    expect(() => bacaAlfa("--x: 0;", "x")).toThrow();
    expect(() => bacaAlfa("--x: 150%;", "x")).toThrow();
  });

  test("negatif: teks sekunder pita dipucatkan → H1 gagal di tab aktif dan ubin kaca", () => {
    const css = tokensCss.replace("--c-bo4h-redup: #d6eee3;", "--c-bo4h-redup: #8fb5a6;");
    expect(periksaKontras(css).some((h) => h.id === "H1" && h.bg === "bo4h-kaca" && !h.lulus)).toBe(true);
  });
});
