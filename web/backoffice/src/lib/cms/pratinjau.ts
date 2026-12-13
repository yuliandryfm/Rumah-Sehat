import { Markdown, type GambarMarkdown } from "@rs/konten-aman";
import { createElement } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";

/**
 * Dokumen pratinjau untuk `<iframe sandbox srcdoc>` (US-1802 AC7, AC8; TD-25; TD-662).
 *
 * Isi dirender dengan renderer Markdown yang SAMA dengan `web/situs` (`@rs/konten-aman`: pengurai CommonMark
 * tanpa ekstensi, daftar izin tautan/gambar, HTML mentah tampil sebagai teks) sebagai elemen React, lalu diubah ke
 * markup statis. Satu-satunya perbedaan adalah penyaji gambar: gambar yang lolos daftar izin tampil sebagai penanda
 * berteks alternatif, karena berkas gambar konten hanya dilayani endpoint publik untuk konten yang sudah tayang dan
 * tidak tersedia di origin backoffice. Atribut sandbox (tanpa `allow-same-origin`, tanpa `allow-scripts`) menjadi
 * lapis kedua.
 *
 * TD-662: markup statis dibuat di peramban dengan `createRoot` + `flushSync` di dokumen inert
 * (`document.implementation.createHTMLDocument`, tanpa konteks penjelajahan: tidak ada skrip, gambar, atau permintaan
 * jaringan), lalu dibaca lewat `innerHTML`, pola resmi React pengganti `renderToString` di klien (SRC: react.dev
 * "Removing renderToString from the client code"). `react-dom/server` tidak lagi ikut bundle klien. Serialisasi
 * HTML peramban meng-escape teks (`&`, `<`, `>`) dan nilai atribut (`&`, `"`); hanya tag dan atribut daftar izin
 * renderer yang ada di pohon. Gaya situs dimuat dari stylesheet same-origin `HREF_GAYA_PRATINJAU`
 * (`lib/cms/gaya-pratinjau.ts`): CSP yang diwarisi `srcdoc` mengizinkan `'self'`, sedangkan `<style>` inline tetap
 * diblokir.
 */

export function escapeHtml(teks: string): string {
  return teks
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

/** Sandbox paling ketat: nilai kosong = semua pembatasan (tanpa skrip, tanpa same-origin, tanpa form/popup). */
export const SANDBOX_PRATINJAU = "";

/** Stylesheet gaya situs untuk pratinjau (berkas `public/pratinjau-situs.css`, same-origin backoffice). */
export const HREF_GAYA_PRATINJAU = "/pratinjau-situs.css";

/**
 * Penanda gambar di pratinjau: hanya teks alternatif (sudah diperiksa daftar izin dan wajib tidak kosong). Elemen
 * sebaris (`span`) karena gambar Markdown selalu berada di dalam paragraf; `p` di dalam `p` tidak sah.
 */
const gambarPratinjau: GambarMarkdown = ({ alt }) => createElement("span", { "data-gambar": "" }, `[Gambar: ${alt}]`);

/**
 * Markup isi pratinjau (tanpa pembungkus dokumen). Hanya di peramban (butuh DOM); jangan dipanggil saat React sedang
 * merender atau menjalankan efek (`flushSync` tidak dapat mengosongkan antrean di dalamnya): `PratinjauAman`
 * memanggilnya dari microtask.
 */
export function isiPratinjau(markdown: string): string {
  const inert = document.implementation.createHTMLDocument("");
  const wadah = inert.createElement("div");
  const akar = createRoot(wadah);
  try {
    flushSync(() => {
      akar.render(createElement(Markdown, { teks: markdown, gambar: gambarPratinjau }));
    });
    return wadah.innerHTML;
  } finally {
    akar.unmount();
  }
}

/**
 * Dokumen lengkap untuk `srcdoc`. Kerangka sama dengan halaman artikel situs (`DetailArtikel`): pita judul
 * `situs-halhero` berisi h1, lalu kolom baca `situs-baca` berisi isi `situs-md`. `isiHtml` WAJIB hasil `isiPratinjau`.
 */
export function dokumenPratinjau(judul: string, isiHtml: string): string {
  return [
    "<!doctype html>",
    '<html lang="id"><head><meta charset="utf-8">',
    '<meta name="referrer" content="no-referrer">',
    `<link rel="stylesheet" href="${HREF_GAYA_PRATINJAU}">`,
    "<title>Pratinjau</title></head><body>",
    '<article class="situs-halaman">',
    `<div class="situs-halhero"><div class="situs-wadah situs-halhero__isi"><h1>${escapeHtml(judul)}</h1></div></div>`,
    '<div class="situs-sec situs-sec--rapat"><div class="situs-baca situs-tumpuk">',
    isiHtml,
    "</div></div></article>",
    "</body></html>",
  ].join("");
}
