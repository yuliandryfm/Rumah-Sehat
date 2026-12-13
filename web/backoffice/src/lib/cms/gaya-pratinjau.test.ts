import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import { buatCsp } from "../../keamanan.ts";
import { aturanSitusUntukPratinjau, gayaPratinjauSitus } from "./gaya-pratinjau.ts";
import { HREF_GAYA_PRATINJAU } from "./pratinjau.ts";

const akarWeb = join(dirname(fileURLToPath(import.meta.url)), "../../../..");
const TOKENS = readFileSync(join(akarWeb, "packages/ui/src/tokens.css"), "utf8");
const SITUS = readFileSync(join(akarWeb, "situs/src/app/situs.css"), "utf8");
const BERKAS_PUBLIK = join(akarWeb, "backoffice/public", HREF_GAYA_PRATINJAU.slice(1));

describe("stylesheet pratinjau CMS = gaya situs (TD-662)", () => {
  test("berkas publik sama dengan hasil bangun dari tokens.css + situs.css (perbarui: vitest -u)", async () => {
    await expect(gayaPratinjauSitus(TOKENS, SITUS)).toMatchFileSnapshot(BERKAS_PUBLIK);
  });

  test("memuat aturan isi Markdown situs apa adanya dan kerangka halaman artikel", () => {
    const aturan = aturanSitusUntukPratinjau(SITUS);
    const gabung = aturan.join("\n");
    for (const pemilih of [".situs-md {", ".situs-md h2 {", ".situs-md blockquote {", ".situs-baca {", ".situs-halhero h1", "body {", ":root {"]) {
      expect(gabung, pemilih).toContain(pemilih);
    }
    // Setiap aturan `.situs-md` di situs.css (di luar media query) ikut ke pratinjau.
    const sumber = SITUS.replace(/\/\*[\s\S]*?\*\//g, "")
      .split("\n")
      .filter((b) => b.startsWith(".situs-md"));
    expect(sumber.length).toBeGreaterThan(5);
    for (const b of sumber) expect(gabung, b).toContain(b.trim().replace(/\s+/g, " "));
    // Ukuran judul responsif situs ikut (token :root di media query).
    expect(gabung).toMatch(/@media \(max-width: 1279px\) \{\n {2}:root \{ --situs-hero-size/);
  });

  // Aturan berpemilih gabungan (mis. `.situs-hero h1, .situs-halhero h1`) ikut utuh supaya kaskade sama dengan situs.
  test("negatif: aturan di luar halaman artikel tidak ikut; tanpa url(), @import, @font-face, atau @keyframes", () => {
    const css = gayaPratinjauSitus(TOKENS, SITUS);
    for (const tidak of [".situs-top", ".situs-nav", ".situs-btn {", ".situs-foot", ".situs-galeri", ".situs-slider", "@keyframes", "@font-face", "@import", "url("]) {
      expect(css, tidak).not.toContain(tidak);
    }
  });

  test("negatif: CSS tidak seimbang ditolak (gagal tertutup, bukan stylesheet setengah jadi)", () => {
    expect(() => aturanSitusUntukPratinjau(".situs-md { color: red; ")).toThrow();
    expect(() => aturanSitusUntukPratinjau(".situs-md { color: red; } }")).toThrow();
  });

  test("CSP backoffice tidak dilonggarkan: style-src hanya 'self' + nonce (stylesheet same-origin cukup)", () => {
    const csp = buatCsp("abc");
    expect(csp).toContain("style-src 'self' 'nonce-abc';");
    expect(csp).not.toMatch(/unsafe-|sha256-/);
  });
});
