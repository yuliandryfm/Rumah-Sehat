import { BrandLogo, Icon } from "@rs/ui";
import Link from "next/link";
import type { ReactNode } from "react";
import type { KlienSaya } from "../lib/beranda/klien.ts";
import type { KlienPemulihan } from "../lib/pemulihan/klien.ts";
import { inisial } from "../lib/inisial.ts";
import { MENU, type ItemMenu } from "../lib/navigasi.ts";
import { FormKeluar } from "./FormKeluar.tsx";
import { JejakHalaman, PenyediaJejak } from "./JejakHalaman.tsx";
import { IdentitasKepala, KartuPerusahaanSamping, PenyediaSaya, type IdentitasHr, type KartuPerusahaanData } from "./KonteksSaya.tsx";
import { NavSamping } from "./NavSamping.tsx";
import { BannerPemulihan } from "./pemulihan/BannerPemulihan.tsx";

/** Kaki sidebar: hasil peserta tidak pernah tampil di web korporat (ADR-027 konsekuensi, BRD BR-143; teks dari mockup yang disetujui). */
export const CATATAN_PRIVASI = "Hasil pemeriksaan karyawan tidak pernah tampil di member area.";

/** Identitas HR di kepala (TD-500): bawaan dari `GET /v1/corporate/me` lewat {@link PenyediaSaya}; prop hanya untuk test. */
export type { IdentitasHr };

/** Kartu perusahaan di navigasi samping (TD-500): bawaan dari `GET /v1/corporate/me`; prop hanya untuk test. */
export type KartuPerusahaan = KartuPerusahaanData;

export interface KerangkaKorporatProps {
  readonly csrfToken: string;
  readonly menu?: readonly ItemMenu[];
  /** Menggantikan data kerangka dari server (test); tanpa data, tidak tampil, tidak pernah dikarang. */
  readonly identitas?: IdentitasHr;
  readonly perusahaan?: KartuPerusahaan;
  /** Hanya untuk test: klien data kerangka (`GET /v1/corporate/me`). */
  readonly klienSaya?: KlienSaya;
  /** Hanya untuk test: klien banner pemulihan akses. */
  readonly klienPemulihan?: KlienPemulihan;
  readonly children: ReactNode;
}

export { inisial };

/**
 * Kerangka member area HR (DG §8; mockup arah desain yang disetujui user 2026-12-07 01:27 UTC, audit desain korporat
 * #1-#4; restyle arah B "Hangat modern" 2026-12-07): tautan lewati; kepala 64 px selebar layar dengan blok merek (logo resmi + "Ruang Sehat" / "Member Area HR",
 * tautan ke Beranda; permintaan user 00:28 UTC), jejak halaman, identitas HR bila ada, dan "Keluar" sebagai tombol teks
 * (formulir POST dengan `csrf_token`); navigasi samping 248 px; satu kontainer isi maksimal 1200 px di `<main id="isi">`.
 * Watermark siluet logo TIDAK dipasang di sini: sekali di tata letak akar `app/layout.tsx` (kanan bawah latar setiap halaman). Kepala dan navigasi samping berlatar teal gelap merek (keputusan owner 2026-12-07 16:29 UTC).
 * Banner pemulihan akses (A32-T15 K-02) di atas isi pada semua halaman member area. Identitas HR dan kartu perusahaan dimuat
 * sekali lewat BFF (`GET /v1/corporate/me`, TD-500) dan hanya tampil bila datanya ada.
 */
export function KerangkaKorporat({ csrfToken, menu = MENU, identitas, perusahaan, klienSaya, klienPemulihan, children }: KerangkaKorporatProps) {
  return (
    <PenyediaSaya csrfToken={csrfToken} {...(klienSaya === undefined ? {} : { klien: klienSaya })}>
    <PenyediaJejak>
      <div className="kp-app">
        <a className="kp-skip" href="#isi">
          Lewati ke isi
        </a>
        <header className="kp-top">
          <Link href="/" prefetch={false} className="kp-merek" aria-label="Ruang Sehat Member Area HR, ke Beranda">
            <BrandLogo className="kp-merek__logo" />
            <span className="kp-merek__teks">
              <span className="kp-merek__nama">Ruang Sehat</span>
              <span className="kp-merek__sub">Member Area HR</span>
            </span>
          </Link>
          <JejakHalaman />
          <span className="kp-grow" />
          <IdentitasKepala {...(identitas === undefined ? {} : { identitas })} />
          <FormKeluar csrfToken={csrfToken} />
        </header>
        <div className="kp-side">
          <KartuPerusahaanSamping {...(perusahaan === undefined ? {} : { perusahaan })} />
          <NavSamping menu={menu} />
          {/* Catatan privasi di kaki sidebar (mockup yang disetujui; ADR-027, BR-143). */}
          <p className="kp-side__catatan">
            <Icon name="shield" size={16} />
            <span>{CATATAN_PRIVASI}</span>
          </p>
        </div>
        <main id="isi" tabIndex={-1} className="kp-main">
          <div className="kp-isi">
            <BannerPemulihan csrfToken={csrfToken} {...(klienPemulihan === undefined ? {} : { klien: klienPemulihan })} />
            {children}
          </div>
        </main>
      </div>
    </PenyediaJejak>
    </PenyediaSaya>
  );
}
