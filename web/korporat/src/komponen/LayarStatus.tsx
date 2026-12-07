import { BrandLogo } from "@rs/ui";
import type { ReactNode } from "react";

/** Bingkai layar status tanpa bilah navigasi (akses ditolak, akun nonaktif, galat): `<main id="isi">`. */
export function LayarStatus({ judul, children, kode }: { judul: string; children?: ReactNode; kode?: string | null }) {
  return (
    <main id="isi" tabIndex={-1} className="kp-status">
      <BrandLogo className="kp-status__lambang" />
      <h1>{judul}</h1>
      {children}
      {kode === undefined || kode === null ? null : <p className="kp-ref">Kode referensi: {kode}</p>}
    </main>
  );
}
