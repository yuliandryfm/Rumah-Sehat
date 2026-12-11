// Pemeriksaan keluaran build situs (dijalankan setelah `next build` oleh skrip `build`, sehingga ikut
// langkah web-build di scripts/verify.sh). Menjalankan server standalone sungguhan dan memastikan:
// header keamanan dan CSP bernonce ada di setiap respons (halaman, 404, berkas statis), tidak ada
// Set-Cookie, tidak ada X-Powered-By, dan setiap <script> di HTML membawa nonce atau src berkas sendiri.
// Tanpa dependensi; gagal dengan kode keluar 1.
import { spawn } from "node:child_process";
import { cp, readFile, stat } from "node:fs/promises";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const akarSitus = dirname(dirname(fileURLToPath(import.meta.url)));
const standalone = join(akarSitus, ".next", "standalone", "situs");
const gagal = [];
const periksa = (kondisi, pesan) => {
  if (!kondisi) gagal.push(pesan);
};

async function portBebas() {
  return await new Promise((resolve, reject) => {
    const s = createServer();
    s.once("error", reject);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
  });
}

async function tunggu(url, server) {
  for (let i = 0; i < 100; i++) {
    if (server.exitCode !== null) throw new Error(`server standalone berhenti (kode ${server.exitCode})`);
    try {
      await fetch(url);
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  throw new Error("server standalone tidak siap dalam 10 detik");
}

// Rujukan yang tidak boleh ada di HTML halaman mana pun (CR-042): CDN, Google Fonts, foto googleusercontent, Material Symbols.
const RUJUKAN_EKSTERNAL = /googleapis|gstatic|googleusercontent|cdn\.tailwindcss|material-symbols/i;

const WAJIB = {
  "strict-transport-security": /max-age=\d+/,
  "x-content-type-options": /^nosniff$/,
  "referrer-policy": /./,
  "permissions-policy": /camera=\(\)/,
  "content-security-policy": /frame-ancestors 'none'/,
};

function periksaHeader(nama, res) {
  for (const [kunci, pola] of Object.entries(WAJIB)) {
    const nilai = res.headers.get(kunci);
    periksa(nilai !== null && pola.test(nilai), `${nama}: header ${kunci} tidak ada atau salah (${nilai})`);
  }
  periksa(res.headers.getSetCookie().length === 0, `${nama}: ada Set-Cookie`);
  periksa(res.headers.get("x-powered-by") === null, `${nama}: ada X-Powered-By`);
  const csp = res.headers.get("content-security-policy") ?? "";
  periksa(!/unsafe-inline|unsafe-eval/.test(csp), `${nama}: CSP memuat unsafe-*`);
  periksa(!/https?:\/\//.test(csp), `${nama}: CSP memuat host pihak ketiga`);
}

await stat(join(standalone, "server.js")).catch(() => {
  console.error(`periksa-build: ${standalone}/server.js tidak ada (output standalone gagal)`);
  process.exit(1);
});
// Server standalone tidak menyalin berkas statis sendiri (docs Next.js, output: standalone).
await cp(join(akarSitus, ".next", "static"), join(standalone, ".next", "static"), { recursive: true });
// Foto statis situs (`public/foto`, CR-043 lanjutan): standalone juga tidak menyalin `public/`.
await cp(join(akarSitus, "public"), join(standalone, "public"), { recursive: true });

const port = await portBebas();
const server = spawn(process.execPath, ["server.js"], {
  cwd: standalone,
  env: {
    PATH: process.env["PATH"] ?? "",
    NODE_ENV: "production",
    PORT: String(port),
    HOSTNAME: "127.0.0.1",
    SITUS_KONTEN_SUMBER: "contoh",
  },
  stdio: ["ignore", "ignore", "inherit"],
});
const dasar = `http://127.0.0.1:${port}`;

try {
  await tunggu(`${dasar}/`, server);

  const beranda = await fetch(`${dasar}/`);
  periksa(beranda.status === 200, `/: status ${beranda.status}, seharusnya 200`);
  periksaHeader("/", beranda);
  const html = await beranda.text();
  const nonce = /'nonce-([^']+)'/.exec(beranda.headers.get("content-security-policy") ?? "")?.[1];
  periksa(nonce !== undefined, "/: CSP tanpa nonce");
  const skrip = [...html.matchAll(/<script\b([^>]*)>/g)].map((m) => m[1] ?? "");
  periksa(skrip.length > 0, "/: tidak ada <script> (runtime Next seharusnya ada)");
  for (const atribut of skrip) {
    periksa(nonce !== undefined && atribut.includes(`nonce="${nonce}"`), `/: <script> tanpa nonce yang cocok: ${atribut.slice(0, 80)}`);
  }
  periksa(!/\son[a-z]+\s*=/i.test(html), "/: ada atribut event handler inline");
  periksa(!/\sstyle\s*=/i.test(html), "/: ada atribut style inline");
  periksa(!RUJUKAN_EKSTERNAL.test(html), "/: ada rujukan ke CDN atau font jarak jauh (CR-042)");
  periksa(html.includes("[TIDAK DIKETAHUI]"), "/: penanda [TIDAK DIKETAHUI] tidak tampil");
  periksa(/<main[^>]*id="isi"/.test(html), "/: landmark <main id=isi> tidak ada");

  // Font merek (CR-042): dua woff2 (Instrument Sans, Alata) di-preload dari origin sendiri, tanpa font jarak jauh.
  // Next mengirim preload font lewat header `Link` (bukan elemen <link> di HTML).
  const fontPreload = [...(beranda.headers.get("link") ?? "").matchAll(/<([^>]+)>;[^,]*rel=preload[^,]*as="font"/g)].map((m) => m[1]);
  periksa(fontPreload.length === 2, `/: preload font harus tepat dua, ada ${fontPreload.length}`);
  for (const fontHref of fontPreload) {
    periksa(fontHref !== undefined && /^\/_next\/static\/media\/[^/]+\.woff2$/.test(fontHref), `/: preload font bukan berkas woff2 lokal: ${fontHref}`);
    if (fontHref === undefined || !fontHref.startsWith("/")) continue;
    const resFont = await fetch(`${dasar}${fontHref}`);
    periksa(resFont.status === 200, `font: status ${resFont.status}`);
    periksaHeader("font", resFont);
    periksa((await resFont.arrayBuffer()).byteLength > 1000, "font: berkas kosong");
  }

  const nonce2 = /'nonce-([^']+)'/.exec((await fetch(`${dasar}/`)).headers.get("content-security-policy") ?? "")?.[1];
  periksa(nonce2 !== undefined && nonce2 !== nonce, "nonce tidak berganti antar permintaan");

  // Sembilan halaman BR-130 (US-1801 AC5): 200, header keamanan, tanpa Set-Cookie (periksaHeader), tanpa
  // atribut event/style inline. Detail artikel dengan ID bukan UUID atau tidak tayang, dan detail layanan dengan ID di luar pola atau tak ada: 404 yang sama.
  // Halaman Promo (CR-058) ikut diperiksa dengan aturan yang sama.
  for (const jalur of ["/tentang-kami", "/layanan", "/layanan/layanan-1", "/untuk-perusahaan", "/rekanan", "/artikel", "/promo", "/kontak", "/unduh", "/kebijakan"]) {
    const res = await fetch(`${dasar}${jalur}`);
    periksa(res.status === 200, `${jalur}: status ${res.status}, seharusnya 200`);
    periksaHeader(jalur, res);
    const isi = await res.text();
    periksa(/<main[^>]*id="isi"/.test(isi), `${jalur}: landmark <main id=isi> tidak ada`);
    periksa(!/\son[a-z]+\s*=/i.test(isi) && !/\sstyle\s*=/i.test(isi), `${jalur}: atribut event atau style inline`);
    periksa(!RUJUKAN_EKSTERNAL.test(isi), `${jalur}: ada rujukan ke CDN atau font jarak jauh (CR-042)`);
  }
  const kebijakan = await (await fetch(`${dasar}/kebijakan`)).text();
  periksa(kebijakan.includes("Draf."), "/kebijakan: penanda draf tidak tampil");
  // Bagian Promo Beranda tidak dirender bila tidak ada promo tayang (klien contoh tanpa promo, CR-058).
  periksa(!html.includes('id="b-promo"'), "/: bagian Promo tampil padahal tidak ada promo tayang");
  for (const jalur of ["/artikel/bukan-uuid", "/artikel/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b", "/promo/bukan-uuid", "/promo/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b", "/layanan/layanan-999", "/layanan/xyz"]) {
    const res = await fetch(`${dasar}${jalur}`);
    periksa(res.status === 404, `${jalur}: status ${res.status}, seharusnya 404`);
    periksaHeader(jalur, res);
  }

  const hilang = await fetch(`${dasar}/halaman-yang-tidak-ada`);
  periksa(hilang.status === 404, `404: status ${hilang.status}`);
  periksaHeader("404", hilang);
  periksa((await hilang.text()).includes("Halaman tidak ditemukan"), "404: teks halaman tidak ditemukan tidak tampil");

  const css = /href="(\/_next\/static\/[^"]+\.css)"/.exec(html)?.[1];
  periksa(css !== undefined, "/: tautan CSS berkas statis tidak ditemukan");
  if (css !== undefined) {
    const res = await fetch(`${dasar}${css}`);
    periksa(res.status === 200, `statis: status ${res.status}`);
    periksaHeader("statis", res);
    const teksCss = await res.text();
    periksa(!/https?:\/\//.test(teksCss), "statis: CSS memuat URL jarak jauh");
    for (const m of teksCss.matchAll(/url\(([^)]*)\)/g)) {
      const u = (m[1] ?? "").replace(/["']/g, "");
      // Berkas CSS ada di /_next/static/chunks/, jadi `../media/` = /_next/static/media/ (origin sendiri).
      periksa(u.startsWith("/_next/static/media/") || u.startsWith("../media/"), `statis: CSS memuat url() di luar origin: ${u}`);
    }
  }
  // Foto statis (CR-043 lanjutan, TD-69): Beranda merujuk foto lokal beralt dan berukuran, CSP `img-src 'self'` tetap,
  // dan berkas foto disajikan dari origin sendiri dengan jenis isi yang benar dan header keamanan.
  periksa(/img-src 'self'(;|$)/.test(beranda.headers.get("content-security-policy") ?? ""), "/: CSP img-src bukan 'self' saja");
  const gambarBeranda = [...html.matchAll(/<img\b([^>]*)>/g)].map((m) => m[1] ?? "");
  const fotoBeranda = gambarBeranda.filter((a) => /src="\/foto\//.test(a));
  periksa(fotoBeranda.length >= 1, "/: tidak ada foto statis (/foto/...) di Beranda");
  for (const a of gambarBeranda) {
    periksa(!/src="(https?:)?\/\//.test(a), `/: <img> bukan dari origin sendiri: ${a.slice(0, 80)}`);
    periksa(/\salt="[^"]+"/.test(a) || /\salt=""/.test(a), `/: <img> tanpa atribut alt: ${a.slice(0, 80)}`);
  }
  for (const a of fotoBeranda) {
    periksa(/\swidth="\d+"/.test(a) && /\sheight="\d+"/.test(a), `/: foto tanpa width/height: ${a.slice(0, 80)}`);
    periksa(/\salt="[^"]{5,}"/.test(a), `/: foto tanpa teks alternatif bermakna: ${a.slice(0, 80)}`);
  }
  const hero = fotoBeranda[0] ?? "";
  periksa(/loading="eager"/.test(hero) && !/loading="lazy"/.test(hero), "/: foto hero harus dimuat segera");
  for (const a of fotoBeranda.slice(1)) periksa(/loading="lazy"/.test(a), `/: foto selain hero harus lazy: ${a.slice(0, 80)}`);
  const srcFoto = /src="(\/foto\/[^"]+)"/.exec(hero)?.[1];
  if (srcFoto !== undefined) {
    const resFoto = await fetch(`${dasar}${srcFoto}`);
    periksa(resFoto.status === 200, `${srcFoto}: status ${resFoto.status}, seharusnya 200`);
    periksa(resFoto.headers.get("content-type") === "image/webp", `${srcFoto}: content-type ${resFoto.headers.get("content-type")}, seharusnya image/webp`);
    periksaHeader(srcFoto, resFoto);
    const byteFoto = (await resFoto.arrayBuffer()).byteLength;
    periksa(byteFoto > 1000 && byteFoto < 300 * 1024, `${srcFoto}: ukuran ${byteFoto} byte di luar batas (1 KB sampai 300 KB)`);
  }
  periksa((await readFile(join(standalone, "server.js"), "utf8")).length > 0, "server.js kosong");
} catch (e) {
  gagal.push(String(e));
} finally {
  server.kill("SIGTERM");
}

if (gagal.length > 0) {
  console.error("periksa-build situs GAGAL:\n- " + gagal.join("\n- "));
  process.exit(1);
}
console.log("periksa-build situs: header keamanan, CSP bernonce, tanpa cookie, 404 dan berkas statis lulus");
