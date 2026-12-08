// Skrip kontras token tanpa dependensi (docs/06-design-guideline.md §3.2 dan §7.4, KEPUTUSAN-176).
// Membaca src/tokens.css, menghitung ulang pasangan K1–K13 dan N1–N4 dengan rumus WCAG 2.2
// (relative luminance, §3.2), B1-B13 (palet arah B member area korporat, DG §3.4b), ditambah W1-W2 (teks dan batas di atas campuran watermark logo member area),
// H1-H10 dan komposit P1-P4 (Back Office arah 4 hijau, CR-055, DG §3.4c), dan
// gagal (kode keluar 1) bila ada yang di bawah syarat.
// K4 (primary sebagai teks di atas mint, 4,24:1) sengaja gagal untuk teks: ia dicatat sebagai
// larangan dan skrip memastikan nilainya memang di bawah 4,5, supaya aturan "teks di atas mint
// memakai primary-strong" tidak diam-diam kehilangan dasarnya bila token berubah.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const SYARAT_TEKS = 4.5;
const SYARAT_NON_TEKS = 3;

/**
 * Pasangan yang diperiksa. `fg` dan `bg` memakai nama token tanpa awalan `--c-`.
 * `jenis`: "teks" (≥ 4,5), "non-teks" (≥ 3), atau "larangan-teks" (harus < 4,5; hanya dicatat).
 */
export const PASANGAN = [
  { id: "K1", fg: "text-primary", bg: ["bg-surface", "bg-app", "mint"], jenis: "teks" },
  { id: "K2", fg: "text-secondary", bg: ["bg-surface", "bg-app", "mint", "bg-neutral"], jenis: "teks" },
  { id: "K3", fg: "primary", bg: ["bg-surface", "bg-app"], jenis: "teks" },
  { id: "K4", fg: "primary", bg: ["mint"], jenis: "larangan-teks" },
  { id: "K5", fg: "on-primary", bg: ["primary"], jenis: "teks" },
  { id: "K6", fg: "primary-strong", bg: ["bg-surface", "bg-app", "mint"], jenis: "teks" },
  { id: "K7", fg: "on-primary", bg: ["primary-strong"], jenis: "teks" },
  { id: "K8", fg: "danger", bg: ["bg-surface", "bg-app", "danger-bg"], jenis: "teks" },
  { id: "K9", fg: "on-primary", bg: ["danger"], jenis: "teks" },
  { id: "K10", fg: "success", bg: ["bg-surface", "bg-app", "mint"], jenis: "teks" },
  { id: "K11", fg: "warning", bg: ["bg-surface", "warning-bg"], jenis: "teks" },
  { id: "K12", fg: "text-primary", bg: ["danger-bg", "warning-bg"], jenis: "teks" },
  { id: "K13", fg: "on-primary", bg: ["text-primary"], jenis: "teks" },
  { id: "N1", fg: "border-control", bg: ["bg-surface", "bg-app", "mint"], jenis: "non-teks" },
  { id: "N2", fg: "primary", bg: ["bg-surface", "bg-app"], jenis: "non-teks" },
  { id: "N3", fg: "primary-strong", bg: ["bg-surface", "bg-app", "mint"], jenis: "non-teks" },
  { id: "N4", fg: "primary", bg: ["mint"], jenis: "non-teks" },
  // Arah B "Hangat modern" member area korporat (DG §3.4b; token `--c-kp-*`). Latar hero, navigasi aktif, kepala tabel,
  // dan kartu hangat semuanya opak di atas watermark (isi ber-z-index di atasnya), jadi tidak dicampur watermark.
  { id: "B1", fg: "text-primary", bg: ["kp-hero-awal", "kp-hero-tengah", "kp-hero-akhir", "kp-kepala-tabel", "kp-hangat", "kp-nav-akhir"], jenis: "teks" },
  { id: "B2", fg: "kp-teks-hero", bg: ["kp-hero-awal", "kp-hero-tengah", "kp-hero-akhir"], jenis: "teks" },
  { id: "B3", fg: "primary-strong", bg: ["kp-hero-awal", "kp-hero-tengah", "kp-hero-akhir", "kp-nav-awal", "kp-nav-akhir", "kp-hangat", "kp-peach"], jenis: "teks" },
  { id: "B4", fg: "text-secondary", bg: ["kp-kepala-tabel", "kp-hangat", "kp-nav-akhir"], jenis: "teks" },
  { id: "B5", fg: "kp-on-peach", bg: ["kp-peach"], jenis: "teks" },
  { id: "B6", fg: "kp-biru", bg: ["kp-biru-bg"], jenis: "teks" },
  { id: "B7", fg: "kp-ungu", bg: ["kp-ungu-bg"], jenis: "teks" },
  { id: "B8", fg: "kp-amber", bg: ["kp-amber-bg"], jenis: "teks" },
  { id: "B9", fg: "kp-mawar", bg: ["kp-mawar-bg"], jenis: "teks" },
  { id: "B10", fg: "kp-hijau", bg: ["kp-hijau-bg"], jenis: "teks" },
  { id: "B11", fg: "kp-batu", bg: ["kp-batu-bg"], jenis: "teks" },
  { id: "B12", fg: "kp-jingga", bg: ["kp-jingga-bg"], jenis: "teks" },
  // Cincin fokus dan batas kontrol di atas latar hero dan navigasi aktif (non-teks >= 3).
  { id: "B13", fg: "primary-strong", bg: ["kp-hero-awal", "kp-hero-akhir", "kp-nav-awal"], jenis: "non-teks" },
  // Latar halaman bergradien arah B (keputusan owner 2026-12-07): teks dan kontrol langsung di atas stop terang
  // (dasar), tergelap untuk teks gelap (mint), dan hangat (peach). Teks sekunder, sukses, dan batas kontrol
  // korporat memakai token kp- yang sedikit lebih gelap (lihat W3-W4 untuk halaman yang watermark-nya di latar).
  { id: "G1", fg: ["text-primary", "kp-teks-sekunder", "kp-sukses", "kp-peringatan", "danger", "primary-strong"], bg: ["kp-latar", "kp-latar-mint", "kp-latar-peach"], jenis: "teks" },
  { id: "G2", fg: ["kp-batas", "primary-strong"], bg: ["kp-latar", "kp-latar-mint", "kp-latar-peach"], jenis: "non-teks" },
  // Kepala dan navigasi samping arah A "Korporat tegas" (keputusan owner 2026-12-07 16:59 UTC). D1: teks putih,
  // teks navigasi, dan teks redup di latar kepala, sidebar, hover, dan butir aktif; teks kepala di atas avatar aksen.
  // D2: ikon aktif (aksen) dan bilah aksen butir aktif, garis aksen bawah kepala. D3: cincin fokus putih.
  { id: "D1", fg: ["on-primary", "kp-a-teks", "kp-a-redup"], bg: ["kp-a-kepala", "kp-a-samping", "kp-a-hover", "kp-a-aktif"], jenis: "teks" },
  { id: "D1a", fg: ["kp-a-kepala"], bg: ["kp-a-aksen"], jenis: "teks" },
  { id: "D2", fg: ["kp-a-aksen"], bg: ["kp-a-kepala", "kp-a-samping", "kp-a-aktif"], jenis: "non-teks" },
  { id: "D3", fg: ["on-primary"], bg: ["kp-a-kepala", "kp-a-samping", "kp-a-hover", "kp-a-aktif"], jenis: "non-teks" },
  // Back Office arah 4 hijau "Cakrawala" (CR-055; token `--c-bo4h-*`, pasangan A4H-xx di
  // docs/design/backoffice-2026-12/kontras.mjs). Pita bergradien: teks di setiap stop gradien opak, tab aktif, dan ubin
  // kaca (H1); pendar dan watermark yang semi-transparan diperiksa terpisah sebagai komposit (periksaKomposit, P1-P4).
  { id: "H1", fg: ["on-primary", "bo4h-redup"], bg: ["bo4h-pita", "bo4h-pita-2", "bo4h-pita-3", "bo4h-kaca"], jenis: "teks" },
  // Label BACK OFFICE, angka tab aktif, dan avatar: teks hijau hutan di atas limau.
  { id: "H2", fg: ["bo4h-pita"], bg: ["bo4h-limau"], jenis: "teks" },
  // Garis tab aktif, titik "langsung", ikon ubin kaca: limau di pita (non-teks); cincin fokus putih di pita.
  { id: "H3", fg: ["bo4h-limau", "on-primary"], bg: ["bo4h-pita-3", "bo4h-kaca"], jenis: "non-teks" },
  // Isi di kanvas (celah antar-kartu, Beranda, judul status).
  { id: "H4", fg: ["text-primary", "text-secondary", "primary-strong", "warning", "danger"], bg: ["bo4h-kanvas"], jenis: "teks" },
  { id: "H5", fg: ["bo4h-teks-tabel"], bg: ["bo4h-kepala-tabel"], jenis: "teks" },
  // Baris terpilih dan hover.
  { id: "H6", fg: ["text-primary", "text-secondary", "primary-strong"], bg: ["bo4h-pilih", "bo4h-hover"], jenis: "teks" },
  // Chip KK, ikon kartu antrean, angka segmen aktif.
  { id: "H7", fg: ["bo4h-zamrud"], bg: ["bo4h-zamrud-bg", "bg-surface"], jenis: "teks" },
  { id: "H8", fg: ["on-primary"], bg: ["bo4h-zamrud"], jenis: "teks" },
  // Cincin umur dan batang alokasi di jalurnya; bilah kiri baris terpilih (non-teks).
  { id: "H9", fg: ["bo4h-zamrud", "primary"], bg: ["bo4h-cincin"], jenis: "non-teks" },
  { id: "H10", fg: ["bo4h-zamrud"], bg: ["bo4h-pilih"], jenis: "non-teks" },
];

/** Ambil semua `--c-nama: #RRGGBB;` dari teks CSS. Mengembalikan peta nama → "#rrggbb" huruf kecil. */
export function bacaWarna(css) {
  const tanpaKomentar = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const peta = new Map();
  for (const m of tanpaKomentar.matchAll(/--c-([a-z0-9-]+)\s*:\s*(#[0-9a-fA-F]{6})\s*;/g)) {
    const nama = m[1];
    const nilai = m[2];
    if (nama === undefined || nilai === undefined) continue;
    if (peta.has(nama)) throw new Error(`token warna ganda: --c-${nama}`);
    peta.set(nama, nilai.toLowerCase());
  }
  return peta;
}

function linear(kanal8bit) {
  const c = kanal8bit / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

/** Relative luminance WCAG 2.2 untuk "#rrggbb". */
export function luminance(hex) {
  if (!/^#[0-9a-f]{6}$/.test(hex)) throw new Error(`warna tidak valid: ${hex}`);
  const r = linear(Number.parseInt(hex.slice(1, 3), 16));
  const g = linear(Number.parseInt(hex.slice(3, 5), 16));
  const b = linear(Number.parseInt(hex.slice(5, 7), 16));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Rasio kontras (L1 + 0,05) / (L2 + 0,05) dengan L1 yang lebih terang. */
export function rasioKontras(hexA, hexB) {
  const a = luminance(hexA);
  const b = luminance(hexB);
  const [terang, gelap] = a >= b ? [a, b] : [b, a];
  return (terang + 0.05) / (gelap + 0.05);
}

/**
 * Periksa semua pasangan terhadap warna dalam `css`. Mengembalikan baris hasil;
 * token yang hilang menjadi baris gagal (bukan pengecualian) supaya laporan lengkap.
 */
export function periksaKontras(css, pasangan = PASANGAN) {
  const warna = bacaWarna(css);
  const hasil = [];
  for (const p of pasangan) {
    // `fg` boleh satu nama token atau daftar (G1-G2).
    for (const fg of [p.fg].flat()) {
      for (const bg of p.bg) {
        const fgHex = warna.get(fg);
        const bgHex = warna.get(bg);
        const syarat = p.jenis === "non-teks" ? SYARAT_NON_TEKS : SYARAT_TEKS;
        if (fgHex === undefined || bgHex === undefined) {
          hasil.push({ id: p.id, fg, bg, rasio: Number.NaN, syarat, jenis: p.jenis, lulus: false, catatan: "token tidak ada" });
          continue;
        }
        const rasio = rasioKontras(fgHex, bgHex);
        const lulus = p.jenis === "larangan-teks" ? rasio < SYARAT_TEKS : rasio >= syarat;
        hasil.push({ id: p.id, fg, bg, rasio, syarat, jenis: p.jenis, lulus, catatan: "" });
      }
    }
  }
  return hasil;
}

/**
 * Watermark logo member area (permintaan user 2026-12-07): siluet `primary` dengan opasitas `--watermark-opacity` di
 * atas latar halaman. Teks yang langsung berada di atas latar itu harus tetap memenuhi syarat terhadap warna
 * campurannya (alpha compositing sRGB, sama dengan peramban). Panel, kartu, kepala, dan navigasi berlatar opak.
 * W1: teks (>= 4,5); W2: batas kontrol dan cincin fokus (>= 3).
 */
export const PASANGAN_WATERMARK = [
  { id: "W1", fg: ["text-primary", "text-secondary", "primary-strong", "danger", "success"], bg: ["bg-app", "bg-surface"], jenis: "teks" },
  { id: "W2", fg: ["border-control", "primary-strong"], bg: ["bg-app", "bg-surface"], jenis: "non-teks" },
  // Korporat: watermark di latar bergradien arah B pada halaman publik, status, dan ponsel < 768px (keputusan owner
  // 2026-12-07; di desktop member area watermark pindah ke sidebar). Kasus terburuk: watermark menimpa stop mana pun.
  { id: "W3", fg: ["text-primary", "kp-teks-sekunder", "kp-sukses", "kp-peringatan", "danger", "primary-strong"], bg: ["kp-latar", "kp-latar-mint", "kp-latar-peach"], jenis: "teks" },
  { id: "W4", fg: ["kp-batas", "primary-strong"], bg: ["kp-latar", "kp-latar-mint", "kp-latar-peach"], jenis: "non-teks" },
];

/** Ambil `--watermark-opacity: <angka>;` (0 < nilai <= 1). Tidak ada atau tidak sah = galat (bukan dianggap 0). */
export function bacaOpasitasWatermark(css) {
  const tanpaKomentar = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const m = /--watermark-opacity\s*:\s*([0-9]*\.?[0-9]+)\s*;/.exec(tanpaKomentar);
  const nilai = m?.[1] === undefined ? Number.NaN : Number(m[1]);
  if (!(nilai > 0 && nilai <= 1)) throw new Error("token --watermark-opacity tidak ada atau tidak sah");
  return nilai;
}

/** Campuran `atas` dengan opasitas `alfa` di atas `bawah` (keduanya "#rrggbb"), dibulatkan per kanal 8 bit. */
export function campur(atas, bawah, alfa) {
  const kanal = (hex, i) => Number.parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16);
  const hasil = [0, 1, 2].map((i) => Math.round(kanal(atas, i) * alfa + kanal(bawah, i) * (1 - alfa)));
  return `#${hasil.map((c) => c.toString(16).padStart(2, "0")).join("")}`;
}

/** Periksa pasangan teks/non-teks di atas campuran watermark (`primary` x opasitas) dengan latar halaman. */
export function periksaWatermark(css, pasangan = PASANGAN_WATERMARK) {
  const warna = bacaWarna(css);
  const alfa = bacaOpasitasWatermark(css);
  const tanda = warna.get("primary");
  const hasil = [];
  for (const p of pasangan) {
    const syarat = p.jenis === "non-teks" ? SYARAT_NON_TEKS : SYARAT_TEKS;
    for (const bg of p.bg) {
      for (const fg of p.fg) {
        const fgHex = warna.get(fg);
        const bgHex = warna.get(bg);
        const label = `watermark/${bg}`;
        if (fgHex === undefined || bgHex === undefined || tanda === undefined) {
          hasil.push({ id: p.id, fg, bg: label, rasio: Number.NaN, syarat, jenis: p.jenis, lulus: false, catatan: "token tidak ada" });
          continue;
        }
        const rasio = rasioKontras(fgHex, campur(tanda, bgHex, alfa));
        hasil.push({ id: p.id, fg, bg: label, rasio, syarat, jenis: p.jenis, lulus: rasio >= syarat, catatan: "" });
      }
    }
  }
  return hasil;
}

/** Ambil `--nama: <n>;` atau `--nama: <n>%;` sebagai alfa 0 < a <= 1. Tidak ada atau tidak sah = galat. */
export function bacaAlfa(css, nama) {
  const tanpaKomentar = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const m = new RegExp(`--${nama}\\s*:\\s*([0-9]*\\.?[0-9]+)(%?)\\s*;`).exec(tanpaKomentar);
  const nilai = m?.[1] === undefined ? Number.NaN : Number(m[1]) / (m[2] === "%" ? 100 : 1);
  if (!(nilai > 0 && nilai <= 1)) throw new Error(`token --${nama} tidak ada atau tidak sah`);
  return nilai;
}

/**
 * Komposit Back Office arah 4 hijau (CR-055). Pendar radial pita dan watermark adalah lapisan semi-transparan, jadi
 * yang diuji adalah warna campuran terburuk di bawah teks, dihitung dari token (bukan angka salinan tangan), sama
 * dengan A4H-01..03 dan A4H-25..33 mockup:
 * P1 titik paling terang pita (ujung gradien `bo4h-pita-3` + pendar limau `--bo4h-pendar`);
 * P2 ujung gradien + pendar daun logo (`--bo4h-pendar-daun`);
 * P3 kanvas + watermark `primary` x `--watermark-opacity` (layar kerja; kasus terketat teks sekunder, mockup 4,52);
 * P4 halaman masuk: watermark putih x `--bo4h-wm-gelap` di ujung pita, juga digabung pendar (mockup 4,58; paket 2).
 */
export function turunanBackoffice(css) {
  const w = bacaWarna(css);
  const ambil = (n) => {
    const v = w.get(n);
    if (v === undefined) throw new Error(`token --c-${n} tidak ada`);
    return v;
  };
  const pitaMin = campur(ambil("bo4h-limau"), ambil("bo4h-pita-3"), bacaAlfa(css, "bo4h-pendar"));
  const wmGelap = bacaAlfa(css, "bo4h-wm-gelap");
  return new Map([
    ["pita+pendar", pitaMin],
    ["pita+pendar-daun", campur(ambil("bo4h-daun"), ambil("bo4h-pita-3"), bacaAlfa(css, "bo4h-pendar-daun"))],
    ["kanvas+watermark", campur(ambil("primary"), ambil("bo4h-kanvas"), bacaOpasitasWatermark(css))],
    ["pita+watermark-putih", campur(ambil("on-primary"), ambil("bo4h-pita-3"), wmGelap)],
    ["pita+pendar+watermark-putih", campur(ambil("on-primary"), pitaMin, wmGelap)],
  ]);
}

export const PASANGAN_KOMPOSIT = [
  { id: "P1", fg: ["on-primary", "bo4h-redup"], bg: ["pita+pendar"], jenis: "teks" },
  { id: "P1a", fg: ["bo4h-limau"], bg: ["pita+pendar"], jenis: "non-teks" },
  { id: "P2", fg: ["on-primary", "bo4h-redup"], bg: ["pita+pendar-daun"], jenis: "teks" },
  { id: "P3", fg: ["text-primary", "text-secondary", "primary-strong", "warning", "danger"], bg: ["kanvas+watermark"], jenis: "teks" },
  { id: "P4", fg: ["on-primary", "bo4h-redup"], bg: ["pita+watermark-putih", "pita+pendar+watermark-putih"], jenis: "teks" },
];

/** Periksa pasangan di atas komposit Back Office. Token yang hilang = galat (bukan lulus diam-diam). */
export function periksaKomposit(css, pasangan = PASANGAN_KOMPOSIT) {
  const warna = bacaWarna(css);
  const turunan = turunanBackoffice(css);
  const hasil = [];
  for (const p of pasangan) {
    const syarat = p.jenis === "non-teks" ? SYARAT_NON_TEKS : SYARAT_TEKS;
    for (const bg of p.bg) {
      for (const fg of p.fg) {
        const fgHex = warna.get(fg);
        const bgHex = turunan.get(bg);
        if (fgHex === undefined || bgHex === undefined) {
          hasil.push({ id: p.id, fg, bg, rasio: Number.NaN, syarat, jenis: p.jenis, lulus: false, catatan: "token tidak ada" });
          continue;
        }
        const rasio = rasioKontras(fgHex, bgHex);
        hasil.push({ id: p.id, fg, bg, rasio, syarat, jenis: p.jenis, lulus: rasio >= syarat, catatan: "" });
      }
    }
  }
  return hasil;
}

function cetak(hasil) {
  for (const h of hasil) {
    const rasio = Number.isNaN(h.rasio) ? "?" : h.rasio.toFixed(2);
    const syarat = h.jenis === "larangan-teks" ? `<${SYARAT_TEKS} (dilarang untuk teks)` : `>=${h.syarat}`;
    console.log(`${h.lulus ? "LULUS" : "GAGAL"}  ${h.id.padEnd(3)} ${h.fg} / ${h.bg}: ${rasio}:1 (syarat ${syarat}) ${h.catatan}`.trimEnd());
  }
}

function utama() {
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "src", "tokens.css"), "utf8");
  const hasil = [...periksaKontras(css), ...periksaWatermark(css), ...periksaKomposit(css)];
  cetak(hasil);
  const gagal = hasil.filter((h) => !h.lulus).length;
  console.log(`kontras: ${hasil.length - gagal} lulus, ${gagal} gagal dari ${hasil.length} pasangan`);
  process.exit(gagal === 0 && hasil.length > 0 ? 0 : 1);
}

if (process.argv[1] !== undefined && fileURLToPath(import.meta.url) === process.argv[1]) {
  utama();
}
