// Cuplikan mockup redesign backoffice (alat desain, bukan test). Dijalankan di image resmi Playwright yang sama dengan
// scripts/e2e-korporat.sh (v1.65.2), tanpa jaringan dan tanpa dependensi baru: playwright-core diambil dari
// web/node_modules yang sudah terpasang. Contoh (dari akar repo):
//
//   docker run --rm --network none --user "$(id -u):$(id -g)" -e HOME=/tmp \
//     -v "$PWD:/w" -v "$(realpath web/node_modules/.pnpm/playwright-core@1.65.2/node_modules/playwright-core):/pw:ro" \
//     -w /w mcr.microsoft.com/playwright@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5 \
//     node docs/design/backoffice-2026-12/cuplikan.mjs
//
// Argumen opsional: nama folder arah (bawaan: semua arah, termasuk arah-4-hijau pilihan pemilik).
// Hasil: arah-N/NN-<layar>-desktop.png (1440 lebar) dan arah-N/NN-<layar>-ponsel.png (390 lebar), halaman penuh.
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PW_CORE ?? "/pw");
const DIR = dirname(fileURLToPath(import.meta.url));
const ARAH = process.argv.length > 2 ? process.argv.slice(2) : ["arah-1", "arah-2", "arah-3", "arah-4", "arah-4-hijau"];
// Putaran 1 (arah 1-2) tanpa Beranda; putaran 2 (arah 3-4, 2026-12-08) menambah Beranda staf.
const LAYAR_LAMA = [
  ["01", "masuk"],
  ["02", "antrean"],
  ["03", "detail"],
  ["04", "mutasi"],
];
const LAYAR_BARU = [
  ["01", "masuk"],
  ["02", "beranda"],
  ["03", "antrean"],
  ["04", "detail"],
  ["05", "mutasi"],
];
const layarUntuk = (arah) => (arah === "arah-1" || arah === "arah-2" ? LAYAR_LAMA : LAYAR_BARU); // arah-4-hijau: LAYAR_BARU
const UKURAN = [
  ["desktop", { width: 1440, height: 900 }],
  ["ponsel", { width: 390, height: 844 }],
];

const browser = await chromium.launch();
for (const arah of ARAH) {
  for (const [nama, viewport] of UKURAN) {
    const page = await browser.newPage({ viewport, deviceScaleFactor: 1 });
    for (const [no, layar] of layarUntuk(arah)) {
      await page.goto(`${pathToFileURL(join(DIR, arah, `${arah}.html`)).href}#${layar}`);
      await page.evaluate(() => document.fonts.ready);
      const berkas = join(DIR, arah, `${no}-${layar}-${nama}.png`);
      await page.screenshot({ path: berkas, fullPage: true });
      console.log(berkas.replace(`${DIR}/`, ""));
    }
    await page.close();
  }
}
await browser.close();
