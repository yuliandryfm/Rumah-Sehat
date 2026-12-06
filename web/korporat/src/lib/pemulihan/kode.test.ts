import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

// trace: rancangan A32-T15 K-04, review keamanan S-07 (HTML LS §12.2.2: sessionStorage disalin ke konteks
// auksilier, SRC-1770)
describe("kode pemulihan akses member area (S-07, K-04)", () => {
  const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const berkas = ["lib/pemulihan", "komponen/pemulihan", "app/(terautentikasi)/kelola-hr/pemulihan-akses"].flatMap((d) =>
    readdirSync(join(akar, d))
      .filter((n) => /\.tsx?$/.test(n) && !n.includes(".test."))
      .map((n) => join(akar, d, n)),
  );

  test("negatif: tanpa jendela lain (window.open, _blank), tanpa membaca query atau fragmen, tanpa localStorage", () => {
    expect(berkas.length).toBeGreaterThanOrEqual(9);
    for (const b of berkas) {
      const teks = readFileSync(b, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
      expect(teks, b).not.toMatch(/window\.open|_blank|useSearchParams|searchParams|location\.search|location\.hash|localStorage|console\./);
    }
  });

  // trace: review kode A32-T15 P7 K-2, review keamanan P7 N-1, KEPUTUSAN-1083
  test("negatif: layout terautentikasi memasang PeringatanSesi (hapus niat saat sesi berakhir), bukan SessionTimeoutWarning polos", () => {
    const teks = readFileSync(join(akar, "app/(terautentikasi)/layout.tsx"), "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
    expect(teks).toMatch(/import \{ PeringatanSesi \} from "\.\.\/\.\.\/komponen\/PeringatanSesi\.tsx";/);
    expect(teks).toMatch(/<PeringatanSesi\s*\/>/);
    expect(teks).not.toContain("SessionTimeoutWarning");
  });

  test("negatif: sessionStorage hanya disentuh modul niat", () => {
    for (const b of berkas) {
      const teks = readFileSync(b, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
      if (b.endsWith("niat.ts")) expect(teks).toContain("sessionStorage");
      else expect(teks, b).not.toContain("sessionStorage");
    }
  });
});
