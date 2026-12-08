import localFont from "next/font/local";

/**
 * Font judul Back Office: Instrument Sans (arah 4 hijau, keputusan owner 2026-12-08, CR-055), sama dengan web korporat.
 * Berkas woff2 subset `latin` bobot variabel 400-700 dari paket resmi Fontsource `@fontsource-variable/instrument-sans`
 * 5.3.0 (SRC-1000), salinan byte-identik dari `web/korporat/src/app/fonts/InstrumentSans-wght.woff2` (sha256
 * `2ee17598...e3971`), lisensi SIL OFL 1.1 (`fonts/OFL-InstrumentSans.txt`). Disajikan dari origin backoffice lewat
 * `next/font/local` (`/_next/static/media`), sehingga CSP `font-src 'self'` tetap cukup dan tidak ada font jarak jauh.
 * Hanya judul, nama merek, dan angka besar yang memakainya (`--f-heading`); isi tetap tumpukan font sistem.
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
