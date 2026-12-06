import type { ReactNode } from "react";
import type { KlienPemulihan } from "../lib/pemulihan/klien.ts";
import { MENU, type ItemMenu } from "../lib/navigasi.ts";
import { FormKeluar } from "./FormKeluar.tsx";
import { NavSamping } from "./NavSamping.tsx";
import { BannerPemulihan } from "./pemulihan/BannerPemulihan.tsx";

export interface KerangkaKorporatProps {
  readonly csrfToken: string;
  readonly menu?: readonly ItemMenu[];
  /** Hanya untuk test: klien banner pemulihan akses. */
  readonly klienPemulihan?: KlienPemulihan;
  readonly children: ReactNode;
}

/**
 * Tata letak member area HR (wireframe K01 layar 9): tautan lewati, bilah atas dengan "Keluar", navigasi
 * samping, `<main id="isi">`. Identitas HR dan nama perusahaan belum ditampilkan: endpoint profil di API
 * Rust belum ada `[TIDAK DIKETAHUI]` (F1-T108). Keluar = formulir POST dengan field `csrf_token`.
 * Banner pemulihan akses (A32-T15 K-02, wireframe K02-3) di atas isi `<main>` pada semua halaman member area.
 */
export function KerangkaKorporat({ csrfToken, menu = MENU, klienPemulihan, children }: KerangkaKorporatProps) {
  return (
    <div className="kp-app">
      <a className="kp-skip" href="#isi">
        Lewati ke isi
      </a>
      <header className="kp-top">
        <span className="kp-logo">Ruang Sehat &middot; Member area</span>
        <span className="kp-grow" />
        <FormKeluar csrfToken={csrfToken} />
      </header>
      <NavSamping menu={menu} />
      <main id="isi" tabIndex={-1} className="kp-main">
        <BannerPemulihan csrfToken={csrfToken} {...(klienPemulihan === undefined ? {} : { klien: klienPemulihan })} />
        {children}
      </main>
    </div>
  );
}
