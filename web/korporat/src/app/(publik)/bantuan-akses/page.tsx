import { BrandLogo } from "@rs/ui";
import type { Metadata } from "next";
import { FormBantuanAkses } from "../../../komponen/bantuan-akses/FormBantuanAkses.tsx";

export const metadata: Metadata = { title: "Bantuan akses" };

/**
 * Pengajuan pemulihan akses HR tanpa login (A32-T15 bagian P3; ADR-032 butir 7.3 Pengajuan). Halaman publik: tanpa
 * `wajibSesi`, tanpa cookie, tidak menyentuh Valkey atau OpenBao. Formulir memanggil API publik langsung dari
 * browser lewat rute Caddy `korporat-pemulihan-publik.caddy` (KEPUTUSAN-1000, KEPUTUSAN-1001).
 */
export default function HalamanBantuanAkses() {
  return (
    <div className="kp-publik">
      <a className="kp-skip" href="#isi">
        Lewati ke isi
      </a>
      <header className="kp-top">
        <span className="kp-logo">
          <BrandLogo className="kp-logo__lambang" />
          <span>Ruang Sehat &middot; Bantuan akses</span>
        </span>
      </header>
      <main id="isi" tabIndex={-1} className="kp-main">
        <FormBantuanAkses />
      </main>
    </div>
  );
}
