import { Markdown, type GambarMarkdown } from "@rs/konten-aman";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

/**
 * Dokumen pratinjau untuk `<iframe sandbox srcdoc>` (US-1802 AC7, AC8; TD-25).
 *
 * Isi dirender dengan renderer Markdown yang SAMA dengan `web/situs` (`@rs/konten-aman`: pengurai CommonMark
 * tanpa ekstensi, daftar izin tautan/gambar, HTML mentah tampil sebagai teks), lalu diubah ke markup statis oleh
 * React (semua teks di-escape). Satu-satunya perbedaan adalah penyaji gambar: gambar yang lolos daftar izin
 * tampil sebagai penanda berteks alternatif, karena berkas gambar konten hanya dilayani endpoint publik untuk
 * konten yang sudah tayang dan tidak tersedia di origin backoffice. Atribut sandbox (tanpa `allow-same-origin`,
 * tanpa `allow-scripts`) menjadi lapis kedua.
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

/**
 * Penanda gambar di pratinjau: hanya teks alternatif (sudah diperiksa daftar izin dan wajib tidak kosong). Elemen
 * sebaris (`span`) karena gambar Markdown selalu berada di dalam paragraf; `p` di dalam `p` tidak sah.
 */
const gambarPratinjau: GambarMarkdown = ({ alt }) => createElement("span", { "data-gambar": "" }, `[Gambar: ${alt}]`);

/** Markup isi pratinjau (tanpa pembungkus dokumen); diekspor untuk test. */
export function isiPratinjau(markdown: string): string {
  return renderToStaticMarkup(createElement(Markdown, { teks: markdown, gambar: gambarPratinjau }));
}

export function dokumenPratinjau(judul: string, markdown: string): string {
  return [
    "<!doctype html>",
    '<html lang="id"><head><meta charset="utf-8">',
    '<meta name="referrer" content="no-referrer">',
    "<title>Pratinjau</title></head><body>",
    `<h1>${escapeHtml(judul)}</h1>`,
    isiPratinjau(markdown),
    "</body></html>",
  ].join("");
}
