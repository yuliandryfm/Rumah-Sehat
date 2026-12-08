"use client";

import "@rs/ui/tokens.css";
import "@rs/ui/ui.css";
import "./backoffice.css";
import { BrandWatermark } from "@rs/ui";
import { LayarStatus } from "../komponen/LayarStatus.tsx";
import { kodeReferensi } from "../lib/korelasi.ts";

/**
 * Galat pada tata letak akar (mengganti seluruh dokumen, jadi tata letak akar tidak ikut): memuat gaya dan watermark
 * sendiri supaya watermark tetap ada di setiap halaman (CR-055). Minimal: tanpa pesan galat, dengan kode referensi.
 */
export default function GalatGlobal({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  const kode = kodeReferensi(error);
  return (
    <html lang="id">
      <body>
        <LayarStatus judul="Terjadi kesalahan" kode={kode}>
          <p>Halaman belum dapat ditampilkan. Silakan coba lagi beberapa saat lagi.</p>
          <button type="button" className="rs-btn rs-btn--primary" onClick={reset}>
            Coba lagi
          </button>
        </LayarStatus>
        <BrandWatermark />
      </body>
    </html>
  );
}
