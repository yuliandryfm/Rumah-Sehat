"use client";

import { usePathname } from "next/navigation";
import type { ReactNode } from "react";
import { TEKS_BAWAAN, type TeksSitus } from "../konten/teks-situs.ts";

/**
 * Variasi teks pita unduh per halaman, mengikuti desain Stitch. Teksnya dari CMS (CR-043, slot `download_band_*`)
 * dan diterima sebagai properti dari server; tanpa properti dipakai teks bawaan (`TEKS_BAWAAN`, teks mockup yang
 * disetujui user, KEPUTUSAN-494). Rendering sebagai teks React biasa.
 */

/** Klien hanya untuk membaca jalur; tautan toko (anak) tetap dirender server. */
export function VarianBand({ children, teks = TEKS_BAWAAN.band }: { children: ReactNode; teks?: TeksSitus["band"] }) {
  const isi = teks.halaman[usePathname()] ?? teks.bawaan;
  return (
    <section className="situs-band" aria-labelledby="band-unduh-judul">
      <div className="situs-wadah">
        <div className="situs-band__kartu">
          <div className="situs-band__teks">
            <h2 id="band-unduh-judul">{isi.judul}</h2>
            <p>{isi.isi}</p>
          </div>
          {children}
        </div>
      </div>
    </section>
  );
}
