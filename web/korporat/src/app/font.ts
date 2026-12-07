import localFont from "next/font/local";

/**
 * Font judul korporat: Instrument Sans (keputusan owner 2026-12-07, Telegram 15:18 UTC). Berkas woff2 subset `latin`
 * bobot variabel 400-700 dari paket resmi Fontsource `@fontsource-variable/instrument-sans` 5.3.0 (SRC-1000), salinan
 * byte-identik dari `web/situs/src/app/fonts/InstrumentSans-wght.woff2`, lisensi SIL OFL 1.1 (`fonts/OFL-InstrumentSans.txt`).
 * Disajikan dari origin korporat lewat `next/font/local` (`/_next/static/media`), sehingga CSP `font-src 'self'` tetap
 * cukup dan tidak ada font jarak jauh. Hanya judul dan nama merek yang memakainya (`--f-heading`); isi tetap tumpukan
 * font sistem. `display: swap` dengan cadangan tumpukan font sistem.
 */
// Catatan: next/font mensyaratkan nilai literal, sehingga daftar cadangan ditulis ulang di sini.
export const fontJudul = localFont({
  src: "./fonts/InstrumentSans-wght.woff2",
  weight: "400 700",
  style: "normal",
  display: "swap",
  preload: true,
  variable: "--font-judul",
  fallback: ["system-ui", "-apple-system", "Segoe UI", "Roboto", "Helvetica Neue", "Arial", "sans-serif"],
});
