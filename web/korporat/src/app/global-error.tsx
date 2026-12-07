"use client";

import "@rs/ui/tokens.css";
import "@rs/ui/ui.css";
import "./korporat.css";
import { BrandWatermark } from "@rs/ui";
import { kodeReferensi } from "../lib/korelasi.ts";

/**
 * Galat pada tata letak akar (mengganti seluruh dokumen, jadi tata letak akar tidak ikut): memuat gaya dan watermark
 * sendiri supaya watermark tetap ada di setiap halaman (permintaan owner 2026-12-07). Minimal: tanpa pesan galat,
 * dengan kode referensi.
 */
export default function GalatGlobal({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  const kode = kodeReferensi(error);
  return (
    <html lang="id">
      <body>
        <main className="kp-status">
          <h1>Terjadi kesalahan</h1>
          <p>Halaman belum dapat ditampilkan. Silakan coba lagi beberapa saat lagi.</p>
          {kode === null ? null : <p className="kp-ref">Kode referensi: {kode}</p>}
          <button type="button" className="rs-btn rs-btn--primary" onClick={reset}>
            Coba lagi
          </button>
        </main>
        <BrandWatermark />
      </body>
    </html>
  );
}
