import "@rs/ui/tokens.css";
import "@rs/ui/ui.css";
import "@rs/ui/tabel-ringkas.css";
import "./korporat.css";
import { BrandWatermark } from "@rs/ui";
import type { Metadata } from "next";
import { connection } from "next/server";
import type { ReactNode } from "react";
import { fontJudul } from "./font.ts";

export const metadata: Metadata = {
  title: { default: "Member area - Ruang Sehat", template: "%s - Member area Ruang Sehat" },
  robots: { index: false, follow: false },
};

/**
 * Tata letak akar. Watermark siluet logo dipasang SEKALI di sini, di kanan bawah latar setiap halaman: member area,
 * halaman publik, layar status, 404, galat, dan ponsel (keputusan owner 2026-12-07 16:29 UTC); kerangka member area
 * tidak memasangnya lagi. Isi halaman berlapis di atasnya (z-index, korporat.css). Kelas `fontJudul.variable`
 * menyediakan `--font-judul` (Instrument Sans lokal) untuk `--f-heading` di korporat.css. `connection()` memaksa render
 * dinamis per permintaan: nonce CSP dari `proxy.ts` hanya dapat dipasang saat render di server, dan halaman korporat
 * tidak boleh di-cache lintas pengguna.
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
