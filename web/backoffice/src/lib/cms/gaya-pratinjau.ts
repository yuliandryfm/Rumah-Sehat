/**
 * Stylesheet pratinjau CMS (TD-662): gaya situs yang SAMA untuk isi konten di `<iframe sandbox srcdoc>` backoffice.
 *
 * Dokumen `srcdoc` mewarisi CSP backoffice (`style-src 'self' 'nonce-…'`), jadi `<style>` inline dan atribut `style`
 * diblokir; stylesheet same-origin lewat `<link>` diizinkan `'self'` (diperiksa di Chromium, Firefox, dan WebKit; uji E2E
 * KP-1). CSP backoffice tidak diubah dan tidak ada `'unsafe-inline'`.
 *
 * Isinya bukan salinan tangan: `public/pratinjau-situs.css` dibangun dari dua berkas sumber, yaitu token bersama
 * `web/packages/ui/src/tokens.css` (utuh) dan aturan `web/situs/src/app/situs.css` yang dipakai halaman artikel situs
 * (dasar dokumen, pita judul `situs-halhero`, kolom baca, dan isi Markdown `situs-md`). Test
 * `gaya-pratinjau.test.ts` membandingkan berkas publik dengan hasil fungsi ini (`vitest -u` memperbarui), sehingga
 * perubahan gaya situs yang belum ikut ke pratinjau menggagalkan test.
 */

/** Pemilih dasar dokumen situs (elemen, bukan kelas) yang ikut ke pratinjau. */
const PEMILIH_DASAR = new Set(["*", "*::before", "*::after", ":root", "html", "body", "h1", "h2", "h3", "h4", "h5", "h6", "strong", "b", "p", "a", "a:focus-visible", "summary:focus-visible"]);

/** Awalan kelas yang dipakai markup pratinjau (`lib/cms/pratinjau.ts`), sama dengan `DetailArtikel` situs. */
const AWALAN_KELAS = [".situs-halaman", ".situs-halhero", ".situs-wadah", ".situs-sec", ".situs-baca", ".situs-tumpuk", ".situs-md"];

function pemilihDipakai(prelude: string): boolean {
  return prelude
    .split(",")
    .map((s) => s.trim())
    .some((s) => PEMILIH_DASAR.has(s) || AWALAN_KELAS.some((k) => s === k || s.startsWith(`${k} `) || s.startsWith(`${k}:`) || s.startsWith(`${k}--`) || s.startsWith(`${k}__`) || s.startsWith(`${k} >`)));
}

interface Blok {
  readonly prelude: string;
  readonly isi: string;
}

/** Buang komentar CSS. Situs tidak memakai string berisi `/*` di nilai (diperiksa: tanpa `content: "/*"`). */
function tanpaKomentar(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

/** Pecah CSS (tanpa komentar) menjadi blok tingkat atas `prelude { isi }` berdasarkan kedalaman kurung kurawal. */
function pecahBlok(css: string): Blok[] {
  const hasil: Blok[] = [];
  let kedalaman = 0;
  let awalPrelude = 0;
  let awalIsi = 0;
  for (let i = 0; i < css.length; i++) {
    const c = css[i];
    if (c === "{") {
      if (kedalaman === 0) awalIsi = i + 1;
      kedalaman += 1;
    } else if (c === "}") {
      kedalaman -= 1;
      if (kedalaman < 0) throw new Error("CSS situs tidak seimbang: '}' berlebih");
      if (kedalaman === 0) {
        hasil.push({ prelude: css.slice(awalPrelude, awalIsi - 1).trim(), isi: css.slice(awalIsi, i).trim() });
        awalPrelude = i + 1;
      }
    }
  }
  if (kedalaman !== 0) throw new Error("CSS situs tidak seimbang: '{' tanpa penutup");
  return hasil;
}

function aturan(b: Blok): string {
  return `${b.prelude} { ${b.isi.replace(/\s+/g, " ")} }`;
}

/** Aturan situs yang dipakai pratinjau, urutan sumber dipertahankan (kaskade sama dengan situs). */
export function aturanSitusUntukPratinjau(situsCss: string): string[] {
  const keluar: string[] = [];
  for (const b of pecahBlok(tanpaKomentar(situsCss))) {
    if (b.prelude.startsWith("@media")) {
      const dalam = pecahBlok(b.isi).filter((d) => pemilihDipakai(d.prelude));
      if (dalam.length > 0) keluar.push(`${b.prelude} {\n${dalam.map((d) => `  ${aturan(d)}`).join("\n")}\n}`);
    } else if (b.prelude.startsWith("@")) {
      // Aturan-at lain (@font-face, @keyframes, @import) tidak dibawa: pratinjau tanpa font atau aset tambahan.
      continue;
    } else if (pemilihDipakai(b.prelude)) {
      keluar.push(aturan(b));
    }
  }
  return keluar;
}

export function gayaPratinjauSitus(tokensCss: string, situsCss: string): string {
  return [
    "/*",
    " * BERKAS HASIL BANGUN, jangan disunting tangan (TD-662). Sumber: web/packages/ui/src/tokens.css (utuh) dan aturan",
    " * halaman artikel web/situs/src/app/situs.css; pembangun web/backoffice/src/lib/cms/gaya-pratinjau.ts, diperbarui",
    " * dengan `pnpm vitest run -u backoffice/src/lib/cms/gaya-pratinjau.test.ts` dari web/. Dimuat oleh dokumen pratinjau",
    " * CMS lewat <link> same-origin karena CSP backoffice tanpa 'unsafe-inline' memblokir <style> di iframe srcdoc.",
    " */",
    tanpaKomentar(tokensCss).trim(),
    ...aturanSitusUntukPratinjau(situsCss),
    "",
  ].join("\n");
}
