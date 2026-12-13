// Pemeriksaan keluaran build backoffice (dijalankan setelah `next build` oleh skrip `build`, sehingga ikut
// langkah web-build di scripts/verify.sh). Menjalankan server standalone sungguhan TANPA env BFF_* dan
// memastikan: header keamanan, CSP bernonce, dan X-Correlation-Id ada di setiap respons (halaman, 404, rute
// BFF, berkas statis); tidak ada Set-Cookie dan X-Powered-By; setiap <script> membawa nonce; halaman
// terautentikasi tanpa cookie dialihkan ke login tanpa menyentuh Valkey; rute BFF terpasang dan gagal
// tertutup (503) tanpa konfigurasi. Tanpa dependensi; gagal dengan kode keluar 1.
import { spawn } from "node:child_process";
import { cp, readdir, readFile, stat } from "node:fs/promises";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const akarApp = dirname(dirname(fileURLToPath(import.meta.url)));
const standalone = join(akarApp, ".next", "standalone", "backoffice");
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

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

const WAJIB = {
  "strict-transport-security": /max-age=\d+/,
  "x-content-type-options": /^nosniff$/,
  "referrer-policy": /./,
  "permissions-policy": /camera=\(\)/,
  "content-security-policy": /frame-ancestors 'none'/,
};

function periksaHeader(nama, res, { korelasi = true } = {}) {
  for (const [kunci, pola] of Object.entries(WAJIB)) {
    const nilai = res.headers.get(kunci);
    periksa(nilai !== null && pola.test(nilai), `${nama}: header ${kunci} tidak ada atau salah (${nilai})`);
  }
  if (korelasi) {
    const id = res.headers.get("x-correlation-id") ?? "";
    periksa(UUID.test(id), `${nama}: X-Correlation-Id bukan UUID (${id})`);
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
await cp(join(akarApp, ".next", "static"), join(standalone, ".next", "static"), { recursive: true });
// Stylesheet pratinjau CMS (`public/pratinjau-situs.css`, TD-662): standalone juga tidak menyalin `public/`.
await cp(join(akarApp, "public"), join(standalone, "public"), { recursive: true });

// TD-662: `react-dom/server` tidak boleh ikut bundle klien (pratinjau CMS memakai createRoot + flushSync). Penanda
// berupa nama ekspor dan pesan galat khas renderer server React yang tetap ada di build produksi yang diminifikasi.
const PENANDA_SERVER = /renderToStaticMarkup|renderToPipeableStream|renderToReadableStream|prerenderToNodeStream/;
async function berkasJs(dir) {
  const hasil = [];
  for (const e of await readdir(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) hasil.push(...(await berkasJs(p)));
    else if (e.name.endsWith(".js")) hasil.push(p);
  }
  return hasil;
}
const chunkKlien = await berkasJs(join(akarApp, ".next", "static"));
periksa(chunkKlien.length > 0, "tidak ada berkas JS klien di .next/static");
for (const f of chunkKlien) {
  periksa(!PENANDA_SERVER.test(await readFile(f, "utf8")), `bundle klien memuat react-dom/server: ${f.slice(akarApp.length + 1)}`);
}

const port = await portBebas();
const server = spawn(process.execPath, ["server.js"], {
  cwd: standalone,
  env: {
    PATH: process.env["PATH"] ?? "",
    NODE_ENV: "production",
    PORT: String(port),
    HOSTNAME: "127.0.0.1",
  },
  stdio: ["ignore", "ignore", "inherit"],
});
const dasar = `http://127.0.0.1:${port}`;

try {
  await tunggu(`${dasar}/halaman-yang-tidak-ada`, server);

  const ditolak = await fetch(`${dasar}/halaman-yang-tidak-ada`);
  periksa(ditolak.status === 404, `/halaman-yang-tidak-ada: status ${ditolak.status}, seharusnya 404 (identik not-found, KU-03)`);
  periksaHeader("/halaman-yang-tidak-ada", ditolak);
  const html = await ditolak.text();
  const nonce = /'nonce-([^']+)'/.exec(ditolak.headers.get("content-security-policy") ?? "")?.[1];
  periksa(nonce !== undefined, "/halaman-yang-tidak-ada: CSP tanpa nonce");
  const skrip = [...html.matchAll(/<script\b([^>]*)>/g)].map((m) => m[1] ?? "");
  periksa(skrip.length > 0, "/halaman-yang-tidak-ada: tidak ada <script> (runtime Next seharusnya ada)");
  for (const atribut of skrip) {
    periksa(nonce !== undefined && atribut.includes(`nonce="${nonce}"`), `<script> tanpa nonce yang cocok: ${atribut.slice(0, 80)}`);
  }
  periksa(!/\son[a-z]+\s*=/i.test(html), "/halaman-yang-tidak-ada: ada atribut event handler inline");
  periksa(!/\sstyle\s*=/i.test(html), "/halaman-yang-tidak-ada: ada atribut style inline");
  periksa(/<main[^>]*id="isi"/.test(html), "/halaman-yang-tidak-ada: landmark <main id=isi> tidak ada");
  periksa(html.includes("Data tidak ditemukan"), "/halaman-yang-tidak-ada: teks tidak tampil");
  const idHeader = ditolak.headers.get("x-correlation-id") ?? "";
  periksa(html.replaceAll("<!-- -->", "").includes(`Kode referensi: ${idHeader}`), "/halaman-yang-tidak-ada: kode referensi tidak sama dengan X-Correlation-Id");

  const dikirim = "0193a5e6-7f00-7abc-8def-0123456789ab";
  const gema = await fetch(`${dasar}/halaman-yang-tidak-ada`, { headers: { "x-correlation-id": dikirim } });
  periksa(gema.headers.get("x-correlation-id") === dikirim, "X-Correlation-Id UUID sah dari klien tidak dipakai ulang");
  const palsu = await fetch(`${dasar}/halaman-yang-tidak-ada`, { headers: { "x-correlation-id": "<script>x</script>" } });
  periksa(UUID.test(palsu.headers.get("x-correlation-id") ?? ""), "X-Correlation-Id tidak sah tidak diganti UUID baru");
  const nonce2 = /'nonce-([^']+)'/.exec(gema.headers.get("content-security-policy") ?? "")?.[1];
  periksa(nonce2 !== undefined && nonce2 !== nonce, "nonce tidak berganti antar permintaan");

  const nonaktif = await fetch(`${dasar}/akun-nonaktif`);
  periksa(nonaktif.status === 200, `/akun-nonaktif: status ${nonaktif.status}`);
  periksaHeader("/akun-nonaktif", nonaktif);
  periksa((await nonaktif.text()).includes("Hubungi admin Ruang Sehat"), "/akun-nonaktif: teks tidak tampil");

  // TD-89(a): tujuan 401 dari /me; halaman publik statis (tanpa sesi, tanpa pengalihan ke login).
  const berakhir = await fetch(`${dasar}/sesi-berakhir`, { redirect: "manual" });
  periksa(berakhir.status === 200, `/sesi-berakhir: status ${berakhir.status}`);
  periksaHeader("/sesi-berakhir", berakhir);
  periksa((await berakhir.text()).includes("Sesi Anda berakhir"), "/sesi-berakhir: teks tidak tampil");

  const gagalMasuk = await fetch(`${dasar}/masuk-gagal?auth_error=expired`);
  periksa(gagalMasuk.status === 200, `/masuk-gagal: status ${gagalMasuk.status}`);
  periksaHeader("/masuk-gagal", gagalMasuk);

  const hilang = await fetch(`${dasar}/halaman-yang-tidak-ada`);
  periksa(hilang.status === 404, `404: status ${hilang.status}`);
  periksaHeader("404", hilang);
  const teks404 = await hilang.text();
  periksa(teks404.includes("Data tidak ditemukan") && teks404.includes("Kode referensi"), "404: pesan dan kode referensi tidak tampil");

  // Halaman terautentikasi tanpa cookie sesi: dialihkan ke login tanpa menyentuh Valkey; tanpa isi halaman.
  const beranda = await fetch(`${dasar}/`, { redirect: "manual" });
  periksa([302, 303, 307].includes(beranda.status), `/ tanpa sesi: status ${beranda.status}, seharusnya pengalihan`);
  periksa(
    /^(https?:\/\/[^/]+)?\/auth\/login$/.test(beranda.headers.get("location") ?? ""),
    `/ tanpa sesi: Location ${beranda.headers.get("location")}`,
  );
  periksaHeader("/ tanpa sesi", beranda);

  // Rute BFF terpasang dan gagal tertutup tanpa konfigurasi (tanpa env BFF_*): 503, no-store, tanpa Set-Cookie.
  for (const [metode, jalur] of [
    ["GET", "/auth/session"],
    ["GET", "/auth/login"],
    ["GET", "/auth/callback"],
    ["POST", "/auth/logout"],
    ["POST", "/auth/session/extend"],
    ["GET", "/bff/v1/admin/apa-saja"],
  ]) {
    const res = await fetch(`${dasar}${jalur}`, { method: metode, redirect: "manual" });
    periksa(res.status === 503, `${metode} ${jalur}: status ${res.status}, seharusnya 503 (gagal tertutup)`);
    periksa(res.headers.get("cache-control") === "no-store", `${metode} ${jalur}: bukan no-store`);
    periksaHeader(`${metode} ${jalur}`, res);
    periksa(!/BFF_|valkey|openbao/i.test(await res.text()), `${metode} ${jalur}: badan membocorkan nama konfigurasi`);
  }
  const salahMetode = await fetch(`${dasar}/auth/logout`, { method: "GET" });
  periksa(salahMetode.status === 405, `GET /auth/logout: status ${salahMetode.status}, seharusnya 405`);

  const css = /href="(\/_next\/static\/[^"]+\.css)"/.exec(html)?.[1];
  periksa(css !== undefined, "/halaman-yang-tidak-ada: tautan CSS berkas statis tidak ditemukan");
  if (css !== undefined) {
    const res = await fetch(`${dasar}${css}`);
    periksa(res.status === 200, `statis: status ${res.status}`);
    periksaHeader("statis", res, { korelasi: false });
    periksa(!/https?:\/\//.test(await res.text()), "statis: CSS memuat URL jarak jauh");
  }
  // TD-662: stylesheet pratinjau CMS dilayani same-origin sebagai CSS (nosniff), tanpa URL jarak jauh, dengan header
  // keamanan yang sama; inilah sumber gaya yang diizinkan `style-src 'self'` di iframe srcdoc pratinjau.
  const gaya = await fetch(`${dasar}/pratinjau-situs.css`);
  periksa(gaya.status === 200, `/pratinjau-situs.css: status ${gaya.status}`);
  periksa((gaya.headers.get("content-type") ?? "").startsWith("text/css"), `/pratinjau-situs.css: content-type ${gaya.headers.get("content-type")}`);
  periksaHeader("/pratinjau-situs.css", gaya);
  const isiGaya = await gaya.text();
  periksa(isiGaya.includes(".situs-md") && !/https?:\/\/|url\(/.test(isiGaya), "/pratinjau-situs.css: isi bukan gaya situs atau memuat URL");
  periksa((await readFile(join(standalone, "server.js"), "utf8")).length > 0, "server.js kosong");
} catch (e) {
  gagal.push(String(e));
} finally {
  server.kill("SIGTERM");
}

if (gagal.length > 0) {
  console.error("periksa-build backoffice GAGAL:\n- " + gagal.join("\n- "));
  process.exit(1);
}
console.log("periksa-build backoffice: header keamanan, CSP bernonce, kode referensi, pengalihan login, rute BFF gagal tertutup, 404, berkas statis, stylesheet pratinjau, dan bundle klien tanpa react-dom/server lulus");
