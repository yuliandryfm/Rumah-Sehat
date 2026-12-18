// Penanda versi aset tema login Keycloak (infra/keycloak/themes/*/login). Masalah: Keycloak 26.8.2 menyajikan sumber
// daya tema di /resources/<versi>/login/<tema>/<path> dengan Cache-Control max-age 30 hari, dan segmen <versi>
// diturunkan dari versi Keycloak (Version.RESOURCES_VERSION), bukan dari isi tema. Mengubah CSS/JS tema tanpa
// mengganti versi Keycloak menghasilkan URL yang sama, sehingga peramban memakai berkas lama dari cache bersama
// templat baru (kejadian demo 2026-12-09: layar kode WhatsApp korporat rusak).
//
// Cara: setiap rujukan ke berkas di resources/ tema repo membawa query `?v=<10 heksadesimal pertama SHA-256 isi
// berkas>` yang ditulis apa adanya di theme.properties (styles, scripts, rsFotoPanel), templat .ftl, dan url() CSS.
// Keycloak 26.8.2 memakai nilai styles/scripts verbatim sebagai path (ThemeResourcesParser memisah per spasi,
// theme-resources.ftl merender `${pathPrefix}/${resource.path}`), dan handler sumber daya (ThemeResource.getResource)
// hanya membaca path, tidak membaca query, sehingga berkas tetap ditemukan dan CSP tidak berubah. Berkas yang tidak
// berubah mempertahankan URL dan cache-nya; yang berubah mendapat URL baru.
//
// Modul ini memeriksa (test web/scripts/keycloak-versi-aset.test.ts, dijalankan verify) dan memperbarui penanda:
//   node scripts/keycloak-versi-aset.mjs             periksa; keluar 1 bila ada penanda salah atau hilang
//   node scripts/keycloak-versi-aset.mjs --perbarui  tulis ulang penanda yang salah atau hilang (dari web/)
// Aturan:
//   1. Rujukan `css|js|img|fonts/...` yang berkasnya ada di rantai tema repo (tema itu sendiri lalu induknya, sama
//      dengan pencarian sumber daya Keycloak) WAJIB membawa `?v=` sama dengan hash berkas yang tersaji untuk tema
//      yang merendernya. Templat atau properti induk yang dirender untuk beberapa tema turunan harus cocok untuk
//      semuanya; bila tidak mungkin (turunan menimpa berkas dengan isi lain), dilaporkan sebagai konflik.
//   2. Rujukan ke berkas yang tidak ada di repo (bawaan Keycloak: css/styles.css, js/passwordVisibility.js,
//      js/authChecker.js, img/favicon.ico) TIDAK boleh membawa `?v=`: berkas itu ikut segmen versi Keycloak.
//   3. Setelah `${url.resourcesPath}/` di templat hanya boleh ada rujukan literal atau interpolasi yang sumbernya
//      diperiksa aturan 1 (INTERPOLASI_DIIZINKAN); potongan path bersyarat (`img/<#if ...>`) ditolak karena tidak
//      dapat diperiksa.

import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const PANJANG_VERSI = 10;

/**
 * Interpolasi yang boleh langsung mengikuti `${url.resourcesPath}/` di templat. Masing-masing berasal dari nilai yang
 * diperiksa aturan 1: `style`/`script` dari properti styles/scripts, `properties.rsFotoPanel` dari theme.properties,
 * `m[0]` dari daftar literal ikon manfaat di login.ftl korporat.
 */
export const INTERPOLASI_DIIZINKAN = ["${style}", "${script}", "${properties.rsFotoPanel}", "${m[0]}"];

const EKSTENSI = "css|js|svg|webp|png|jpg|ico|woff2|ttf";
const POLA_PATH = `(?:css|js|img|fonts)\\/(?:[A-Za-z0-9_-]+\\/)*[A-Za-z0-9_-]+(?:\\.[A-Za-z0-9_-]+)*\\.(?:${EKSTENSI})`;
// Rujukan di .ftl dan theme.properties: path relatif ke resources/, opsional diikuti `?v=...`.
const RE_RUJUKAN = new RegExp(`(?<![A-Za-z0-9_.-])(${POLA_PATH})(?![A-Za-z0-9_])(?:\\?v=([^\\s"'<>)&]*))?`, "g");
// Rujukan di CSS: url("../<path>") relatif terhadap resources/css/.
const RE_URL_CSS = new RegExp(`url\\(\\s*(["']?)\\.\\.\\/(${POLA_PATH})(?:\\?v=([^"')\\s]*))?\\1\\s*\\)`, "g");
const RE_VERSI = new RegExp(`^[0-9a-f]{${PANJANG_VERSI}}$`);

/** Hash penanda versi sebuah berkas. */
export function hashBerkas(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex").slice(0, PANJANG_VERSI);
}

/** Ganti karakter selain baris baru dengan spasi (offset dan nomor baris tetap). */
const kosongkan = (s) => s.replace(/[^\n]/g, " ");

function tanpaKomentar(isi, jenis) {
  if (jenis === "ftl") return isi.replace(/<#--[\s\S]*?-->/g, kosongkan);
  if (jenis === "css") return isi.replace(/\/\*[\s\S]*?\*\//g, kosongkan);
  // properties: baris komentar diawali # atau ! (java.util.Properties).
  return isi.replace(/^[ \t]*[#!][^\n]*$/gm, kosongkan);
}

const nomorBaris = (isi, offset) => isi.slice(0, offset).split("\n").length;

function bacaProperti(path) {
  const hasil = new Map();
  const isi = tanpaKomentar(readFileSync(path, "utf8"), "properties");
  let offset = 0;
  for (const baris of isi.split("\n")) {
    const m = /^\s*([A-Za-z0-9_.-]+)\s*[=:]/.exec(baris);
    if (m && !hasil.has(m[1])) hasil.set(m[1], { awal: offset, akhir: offset + baris.length });
    offset += baris.length + 1;
  }
  return hasil;
}

function daftarTema(themesDir) {
  return readdirSync(themesDir)
    .filter((n) => existsSync(join(themesDir, n, "login", "theme.properties")))
    .sort();
}

function induk(themesDir, tema) {
  const isi = readFileSync(join(themesDir, tema, "login", "theme.properties"), "utf8");
  return /^\s*parent\s*=\s*(\S+)\s*$/m.exec(isi)?.[1];
}

/** Rantai tema repo: tema itu sendiri lalu induk-induknya yang ada di repo (berhenti di tema bawaan Keycloak). */
export function rantai(themesDir, tema) {
  const hasil = [];
  for (let t = tema; t && existsSync(join(themesDir, t, "login", "theme.properties")); t = induk(themesDir, t)) {
    if (hasil.includes(t)) throw new Error(`rantai induk tema berputar: ${[...hasil, t].join(" -> ")}`);
    hasil.push(t);
  }
  return hasil;
}

/** Berkas resources/<rel> yang disajikan Keycloak untuk `tema` (pertama di rantai), atau null. */
function cariSumber(themesDir, chain, rel) {
  for (const t of chain) {
    const p = join(themesDir, t, "login", "resources", ...rel.split("/"));
    if (existsSync(p) && statSync(p).isFile()) return p;
  }
  return null;
}

function berkasDi(dir, akhiran) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { recursive: true })
    .map(String)
    .filter((n) => n.endsWith(akhiran))
    .sort();
}

/** Berkas efektif untuk tema: nama relatif -> path dari tema pertama di rantai yang memilikinya. */
function berkasEfektif(themesDir, chain, sub, akhiran) {
  const hasil = new Map();
  for (const t of chain) {
    for (const n of berkasDi(join(themesDir, t, "login", sub), akhiran)) {
      if (!hasil.has(n)) hasil.set(n, join(themesDir, t, "login", sub, n));
    }
  }
  return hasil;
}

/**
 * Kumpulkan rujukan beserta hash yang diharapkan untuk setiap tema, lalu bandingkan.
 * @returns {{ galat: Array<{berkas: string, baris: number, pesan: string, awal?: number, lama?: string, baru?: string}> }}
 */
export function periksaVersiAset(themesDir, akar = resolve(themesDir, "..", "..", "..")) {
  const rel = (p) => relative(akar, p).split("\\").join("/");
  // kunci "path\0offset" -> { berkas, awal, lama, pathRujukan, versi, harapan: Map<hash, tema[]> }
  const rujukan = new Map();
  const galat = [];
  const isiCache = new Map();
  const baca = (p) => {
    if (!isiCache.has(p)) isiCache.set(p, readFileSync(p, "utf8"));
    return isiCache.get(p);
  };

  const catat = (berkas, awal, lama, pathRujukan, versi, sumber, tema) => {
    const kunci = `${berkas}\0${awal}`;
    let r = rujukan.get(kunci);
    if (!r) {
      r = { berkas, awal, lama, pathRujukan, versi, harapan: new Map() };
      rujukan.set(kunci, r);
    }
    const h = sumber ? hashBerkas(sumber) : null;
    const kunciH = h ?? "";
    if (!r.harapan.has(kunciH)) r.harapan.set(kunciH, []);
    r.harapan.get(kunciH).push(tema);
  };

  const pindai = (berkas, jenis, chain, tema, batas) => {
    const isi = tanpaKomentar(baca(berkas), jenis);
    const re = jenis === "css" ? RE_URL_CSS : RE_RUJUKAN;
    for (const m of isi.matchAll(re)) {
      const awal = m.index;
      if (batas && (awal < batas.awal || awal >= batas.akhir)) continue;
      const pathRujukan = jenis === "css" ? m[2] : m[1];
      const versi = jenis === "css" ? m[3] : m[2];
      if (jenis !== "css" && isi.slice(Math.max(0, awal - 21), awal) === "resourcesCommonPath}/") continue;
      const awalPath = jenis === "css" ? awal + m[0].indexOf(pathRujukan) : awal;
      const lama = pathRujukan + (versi === undefined ? "" : `?v=${versi}`);
      catat(berkas, awalPath, lama, pathRujukan, versi, cariSumber(themesDir, chain, pathRujukan), tema);
    }
  };

  for (const tema of daftarTema(themesDir)) {
    const chain = rantai(themesDir, tema);
    // theme.properties: per kunci, nilai dari tema pertama di rantai yang mendefinisikannya (turunan menimpa induk).
    const sudah = new Set();
    for (const t of chain) {
      const path = join(themesDir, t, "login", "theme.properties");
      for (const [kunci, batas] of bacaProperti(path)) {
        if (sudah.has(kunci)) continue;
        sudah.add(kunci);
        pindai(path, "properties", chain, tema, batas);
      }
    }
    for (const path of berkasEfektif(themesDir, chain, "", ".ftl").values()) pindai(path, "ftl", chain, tema);
    for (const path of berkasEfektif(themesDir, chain, "resources", ".css").values()) pindai(path, "css", chain, tema);
  }

  for (const r of rujukan.values()) {
    const baris = nomorBaris(baca(r.berkas), r.awal);
    const lokasi = { berkas: rel(r.berkas), baris, awal: r.awal, lama: r.lama };
    if (r.harapan.size > 1) {
      const rinci = [...r.harapan].map(([h, t]) => `${h || "(tidak ada di repo)"} untuk ${t.join(", ")}`).join("; ");
      galat.push({ ...lokasi, pesan: `konflik: ${r.pathRujukan} tersaji dengan isi berbeda per tema (${rinci}); beri nama berkas berbeda` });
      continue;
    }
    const [harapan] = r.harapan.keys();
    if (harapan === "") {
      if (r.versi !== undefined) {
        galat.push({
          ...lokasi,
          pesan: `${r.pathRujukan} tidak ada di resources/ tema repo (bawaan Keycloak atau salah ketik): hapus ?v=`,
          baru: r.pathRujukan,
        });
      }
      continue;
    }
    const baru = `${r.pathRujukan}?v=${harapan}`;
    if (r.versi === undefined) {
      galat.push({ ...lokasi, pesan: `${r.pathRujukan} tanpa penanda versi; seharusnya ${baru}`, baru });
    } else if (!RE_VERSI.test(r.versi) || r.versi !== harapan) {
      galat.push({ ...lokasi, pesan: `penanda versi ${r.pathRujukan} tidak sesuai isi berkas: ${r.lama} -> ${baru}`, baru });
    }
  }

  // Aturan 3: potongan setelah ${url.resourcesPath}/ di semua templat repo.
  for (const tema of daftarTema(themesDir)) {
    const dir = join(themesDir, tema, "login");
    for (const n of berkasDi(dir, ".ftl")) {
      const path = join(dir, n);
      const isi = tanpaKomentar(baca(path), "ftl");
      const awalan = "${url.resourcesPath}/";
      for (let i = isi.indexOf(awalan); i !== -1; i = isi.indexOf(awalan, i + 1)) {
        const sisa = isi.slice(i + awalan.length);
        const literal = new RegExp(`^${POLA_PATH}(?![A-Za-z0-9_])`).test(sisa);
        if (literal || INTERPOLASI_DIIZINKAN.some((x) => sisa.startsWith(x))) continue;
        galat.push({
          berkas: rel(path),
          baris: nomorBaris(isi, i),
          pesan: `setelah ${awalan} hanya boleh path literal atau ${INTERPOLASI_DIIZINKAN.join(", ")}: "${sisa.slice(0, 40)}"`,
        });
      }
    }
  }

  galat.sort((a, b) => a.berkas.localeCompare(b.berkas) || a.baris - b.baris);
  return { galat };
}

/**
 * Tulis ulang penanda versi yang salah atau hilang sampai stabil (perubahan font/gambar mengubah CSS yang merujuknya,
 * yang lalu mengubah penanda CSS itu di theme.properties). Galat yang tidak dapat diperbaiki otomatis (konflik,
 * interpolasi terlarang) dilempar.
 */
export function perbaruiVersiAset(themesDir, akar = resolve(themesDir, "..", "..", "..")) {
  const diubah = new Set();
  for (let putaran = 0; putaran < 10; putaran++) {
    const { galat } = periksaVersiAset(themesDir, akar);
    if (galat.length === 0) return [...diubah].sort();
    const manual = galat.filter((g) => g.baru === undefined);
    if (manual.length > 0) throw new Error(manual.map((g) => `${g.berkas}:${g.baris}: ${g.pesan}`).join("\n"));
    const perBerkas = new Map();
    for (const g of galat) {
      if (!perBerkas.has(g.berkas)) perBerkas.set(g.berkas, []);
      perBerkas.get(g.berkas).push(g);
    }
    for (const [berkas, daftar] of perBerkas) {
      const path = join(akar, berkas);
      let isi = readFileSync(path, "utf8");
      for (const g of daftar.sort((a, b) => b.awal - a.awal)) {
        if (isi.slice(g.awal, g.awal + g.lama.length) !== g.lama) throw new Error(`${berkas}:${g.baris}: isi tidak sesuai (${g.lama})`);
        isi = isi.slice(0, g.awal) + g.baru + isi.slice(g.awal + g.lama.length);
      }
      writeFileSync(path, isi);
      diubah.add(berkas);
    }
  }
  throw new Error("penanda versi tidak stabil setelah 10 putaran");
}

const akarRepo = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
export const DIREKTORI_TEMA = join(akarRepo, "infra", "keycloak", "themes");

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.includes("--perbarui")) {
    const diubah = perbaruiVersiAset(DIREKTORI_TEMA, akarRepo);
    console.log(diubah.length ? `penanda versi diperbarui:\n${diubah.join("\n")}` : "penanda versi sudah sesuai");
  } else {
    const { galat } = periksaVersiAset(DIREKTORI_TEMA, akarRepo);
    for (const g of galat) console.error(`${g.berkas}:${g.baris}: ${g.pesan}`);
    if (galat.length) {
      console.error("perbaiki dengan: node web/scripts/keycloak-versi-aset.mjs --perbarui");
      process.exit(1);
    }
    console.log("penanda versi aset tema sesuai");
  }
}
