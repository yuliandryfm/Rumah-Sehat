import { Badge, BrandLogo, BrandWatermark, Icon, type BadgeTone } from "@rs/ui";
import Link from "next/link";
import type { ReactNode } from "react";
import type { KlienPemulihan } from "../lib/pemulihan/klien.ts";
import { MENU, type ItemMenu } from "../lib/navigasi.ts";
import { FormKeluar } from "./FormKeluar.tsx";
import { JejakHalaman, PenyediaJejak } from "./JejakHalaman.tsx";
import { NavSamping } from "./NavSamping.tsx";
import { BannerPemulihan } from "./pemulihan/BannerPemulihan.tsx";

/** Kaki sidebar: hasil peserta tidak pernah tampil di web korporat (ADR-027 konsekuensi, BRD BR-143; teks dari mockup yang disetujui). */
export const CATATAN_PRIVASI = "Hasil pemeriksaan karyawan tidak pernah tampil di member area.";

/** Identitas HR di kepala. Belum ada sumbernya (endpoint profil `[TIDAK DIKETAHUI]`, F1-T108, TD-500): tidak ditampilkan. */
export interface IdentitasHr {
  readonly nama: string;
  /** Email sudah termasking dari server bila ditampilkan. */
  readonly email?: string;
}

/** Kartu perusahaan di navigasi samping. Belum ada sumber yang ringan untuk semua status (TD-500): tidak ditampilkan. */
export interface KartuPerusahaan {
  readonly nama: string;
  readonly status: { readonly label: string; readonly tone: BadgeTone };
}

export interface KerangkaKorporatProps {
  readonly csrfToken: string;
  readonly menu?: readonly ItemMenu[];
  /** Hanya tampil bila diisi; tidak pernah dikarang. */
  readonly identitas?: IdentitasHr;
  readonly perusahaan?: KartuPerusahaan;
  /** Hanya untuk test: klien banner pemulihan akses. */
  readonly klienPemulihan?: KlienPemulihan;
  readonly children: ReactNode;
}

/** Inisial avatar: huruf pertama dua kata pertama nama. */
export function inisial(nama: string): string {
  return nama
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((k) => k.charAt(0).toUpperCase())
    .join("");
}

/**
 * Kerangka member area HR (DG §8; mockup arah desain yang disetujui user 2026-12-07 01:27 UTC, audit desain korporat
 * #1-#4): tautan lewati; kepala 56 px selebar layar dengan blok merek (logo resmi + "Ruang Sehat" / "Member Area HR",
 * tautan ke Beranda; permintaan user 00:28 UTC), jejak halaman, identitas HR bila ada, dan "Keluar" sebagai tombol teks
 * (formulir POST dengan `csrf_token`); navigasi samping 240 px; satu kontainer isi maksimal 1200 px di `<main id="isi">`;
 * dan watermark siluet logo di pojok kanan bawah (permintaan user 01:27 UTC). Banner pemulihan akses (A32-T15 K-02)
 * di atas isi pada semua halaman member area. Identitas HR dan kartu perusahaan hanya tampil bila datanya diberikan.
 */
export function KerangkaKorporat({ csrfToken, menu = MENU, identitas, perusahaan, klienPemulihan, children }: KerangkaKorporatProps) {
  return (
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
          {identitas === undefined ? null : (
            <div className="kp-pengguna">
              <span className="kp-avatar" aria-hidden="true">
                {inisial(identitas.nama)}
              </span>
              <span className="kp-pengguna__teks">
                <span className="kp-pengguna__nama">{identitas.nama}</span>
                {identitas.email === undefined ? null : <span className="kp-pengguna__email">{identitas.email}</span>}
              </span>
              <span className="kp-pemisah" aria-hidden="true" />
            </div>
          )}
          <FormKeluar csrfToken={csrfToken} />
        </header>
        <div className="kp-side">
          {perusahaan === undefined ? null : (
            <div className="kp-perusahaan">
              <p className="kp-perusahaan__nama">{perusahaan.nama}</p>
              <Badge tone={perusahaan.status.tone}>{perusahaan.status.label}</Badge>
            </div>
          )}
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
        <BrandWatermark />
      </div>
    </PenyediaJejak>
  );
}
