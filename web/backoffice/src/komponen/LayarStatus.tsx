import { BrandLogo } from "@rs/ui";
import type { ReactNode } from "react";

/**
 * Bingkai layar status tanpa navigasi (akses ditolak, akun nonaktif, sesi berakhir, galat, 404): pita ringkas Back
 * Office (logo, "Ruang Sehat", pil BACK OFFICE) lalu kartu putih di kanvas, `<main id="isi">` (CR-055, arah 4 hijau).
 */
export function LayarStatus({ judul, children, kode }: { judul: string; children?: ReactNode; kode?: string | null }) {
  return (
    <>
      <header className="bo-status-pita">
        <span className="bo-merek">
          <span className="bo-merek__logo">
            <BrandLogo />
          </span>
          <span className="bo-merek__nama">Ruang Sehat</span>
        </span>
        <span className="bo-label">Back Office</span>
      </header>
      <main id="isi" tabIndex={-1} className="bo-status">
        <h1>{judul}</h1>
        {children}
        {kode === undefined || kode === null ? null : <p className="bo-ref">Kode referensi: {kode}</p>}
      </main>
    </>
  );
}
