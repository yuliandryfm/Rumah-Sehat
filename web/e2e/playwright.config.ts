// Konfigurasi Playwright E2E CR-021 (F1-T110, KEPUTUSAN-816/819). Dijalankan oleh scripts/e2e-korporat.sh, yang
// menyiapkan seluruh stack dan peramban (image resmi Playwright, `run-server`) lalu mengisi E2E_PW_WS.
//
// Jejak, video, dan tangkapan layar dimatikan: halaman Keycloak memuat password, kunci TOTP, dan kode pemulihan
// sintetis, dan artefak uji tidak boleh menyimpan rahasia (ADR-005, aturan data sintetis).

import { defineConfig } from "@playwright/test";

const ws = process.env["E2E_PW_WS"];
// Artefak kegagalan (cuplikan aksesibilitas halaman) ke direktori kerja skrip yang dihapus saat keluar, tidak ke repo.
const kerja = process.env["E2E_KERJA"];

export default defineConfig({
  testDir: ".",
  testMatch: /.*\.spec\.ts$/,
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: true,
  timeout: 300_000,
  expect: { timeout: 20_000 },
  reporter: [["list"]],
  outputDir: kerja === undefined || kerja === "" ? "test-results" : `${kerja}/hasil-playwright`,
  use: {
    ...(ws === undefined || ws === "" ? {} : { connectOptions: { wsEndpoint: ws } }),
    trace: "off",
    video: "off",
    screenshot: "off",
    actionTimeout: 20_000,
    navigationTimeout: 45_000,
  },
});
