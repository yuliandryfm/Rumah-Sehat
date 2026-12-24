import "@rs/ui/tokens.css";
import "@rs/ui/ui.css";
import "@rs/ui/tabel-ringkas.css";
import "./backoffice.css";
import "./tabel-ponsel.css";
import "./tabel-detail-ponsel.css";
import { BrandWatermark } from "@rs/ui";
import type { Metadata } from "next";
import { connection } from "next/server";
import type { ReactNode } from "react";
import { fontJudul } from "./font.ts";

export const metadata: Metadata = {
  title: { default: "Backoffice - Ruang Sehat", template: "%s - Backoffice Ruang Sehat" },
  robots: { index: false, follow: false },
};

/**
 * Tata letak akar. Watermark siluet logo dipasang SEKALI di sini, di kanan bawah setiap halaman (permintaan owner,
 * Telegram 2026-12-08 05:50 UTC; cara yang sama dengan web korporat); isi berlapis di atasnya (z-index, backoffice.css).
 * Kelas `fontJudul.variable` menyediakan `--font-judul` (Instrument Sans lokal) untuk `--f-heading`. `connection()`
 * memaksa render dinamis per permintaan: nonce CSP dari `proxy.ts` hanya dapat dipasang saat render di server, dan
 * halaman backoffice tidak boleh di-cache lintas pengguna.
 */
export default async function RootLayout({ children }: { children: ReactNode }) {
  await connection();
  return (
    <html lang="id" className={fontJudul.variable}>
      <body>
        {children}
        <BrandWatermark />
      </body>
    </html>
  );
}
