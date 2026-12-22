import { BrandLogo, Icon } from "@rs/ui";
import Link from "next/link";
import type { ReactNode } from "react";
import { inisialEmail } from "../lib/beranda/ringkas.ts";
import type { ItemNav, KodeAplikasi } from "../lib/navigasi.ts";
import { GerbangAplikasi, NavAplikasi } from "./NavAplikasi.tsx";
import { PenyediaAntrean, type KlienBeranda } from "./PenyediaAntrean.tsx";

export interface ProfilAdmin {
  readonly email: string;
  readonly subPeran: readonly string[];
  /** Aplikasi Back Office yang dipegang (CR-063), urut tampilan. */
  readonly aplikasi: readonly KodeAplikasi[];
}

export interface KerangkaBackofficeProps {
  /**
   * Profil admin dari `GET /backoffice/v1/me` (TD-89(a)). `null` bila profil tidak dapat diambil (gagal-tertutup,
   * KEPUTUSAN-621): tanpa aplikasi, jadi tanpa tab menu.
   */
  readonly profil: ProfilAdmin | null;
  readonly csrfToken: string;
  readonly daftarMenu?: readonly ItemNav[];
  /** Hanya untuk test: klien angka antrean (tab dan Beranda). */
  readonly klienAntrean?: KlienBeranda;
  readonly children: ReactNode;
}

/**
 * Kerangka Back Office arah 4 hijau "Cakrawala" (CR-055; pilihan owner Telegram 2026-12-08 05:50 UTC): tautan lewati;
 * pita atas hijau dengan logo + "Ruang Sehat", pil BACK OFFICE limau, tab menu per sub-peran (tanpa navigasi samping),
 * ikon cari dekoratif (belum ada fitur cari), avatar + email + sub-peran, dan Keluar (formulir POST dengan
 * `csrf_token`); `<main id="isi">`. Watermark logo dipasang sekali di tata letak akar. Angka di tab dari endpoint
 * antrean yang sudah ada (PenyediaAntrean). Menu hanya tampilan; otorisasi tetap di API Rust (ADR-012).
 *
 * CR-063: tab menu per aplikasi Back Office yang dibuka (dari URL) dengan pemilih aplikasi di pita; logo ke "Pilih
 * aplikasi" (`/`). Isi halaman milik aplikasi yang tidak dipegang diganti pemberitahuan (GerbangAplikasi).
 */
export function KerangkaBackoffice({ profil, csrfToken, daftarMenu, klienAntrean, children }: KerangkaBackofficeProps) {
  const subPeran = profil?.subPeran ?? [];
  const aplikasi = profil?.aplikasi ?? [];
  const menuUji = daftarMenu === undefined ? {} : { daftarMenu };
  return (
    <PenyediaAntrean
      csrfToken={csrfToken}
      subPeran={subPeran}
      aplikasi={aplikasi}
      email={profil?.email ?? null}
      {...(klienAntrean === undefined ? {} : { klien: klienAntrean })}
    >
      <div className="bo-app">
        <a className="bo-skip" href="#isi">
          Lewati ke isi
        </a>
        <header className="bo-pita">
          <div className="bo-navrow">
            <Link href="/" prefetch={false} className="bo-merek" aria-label="Ruang Sehat Back Office, ke pilihan aplikasi">
              <span className="bo-merek__logo">
                <BrandLogo />
              </span>
              <span className="bo-merek__nama">Ruang Sehat</span>
            </Link>
            <span className="bo-label" aria-hidden="true">
              Back Office
            </span>
            {/* Navigasi mengisi sisa lebar baris (TD-658): lebarnya menjadi ruang ukur tab sebelum pindah ke "Lainnya". */}
            <NavAplikasi subPeran={subPeran} aplikasi={aplikasi} {...menuUji} />
            {/* Dekoratif: fitur cari atau lompat belum ada (bukan cakupan CR-055 paket 1). */}
            <span className="bo-ikon-tombol" aria-hidden="true">
              <Icon name="search" size={16} />
            </span>
            {profil === null ? null : (
              // US-103 AC6 (F1-T79): avatar + email membuka Keamanan akun (ubah password) untuk setiap admin.
              <Link
                href="/keamanan-akun"
                prefetch={false}
                className="bo-pengguna"
                aria-label={`Keamanan akun: ${profil.email}, ${profil.subPeran.join(", ")}`}
                title={`Keamanan akun: ${profil.email}, ${profil.subPeran.join(", ")}`}
              >
                <span className="bo-avatar" aria-hidden="true">
                  {inisialEmail(profil.email)}
                </span>
                <span className="bo-siapa">
                  <b>{profil.email}</b>
                  <span>{profil.subPeran.join(", ")}</span>
                </span>
              </Link>
            )}
            <form method="post" action="/auth/logout" className="bo-keluar-form">
              <input type="hidden" name="csrf_token" value={csrfToken} />
              <button type="submit" className="bo-keluar" aria-label="Keluar" title="Keluar">
                <Icon name="logout" size={18} />
              </button>
            </form>
          </div>
        </header>
        <main id="isi" tabIndex={-1} className="bo-main">
          <GerbangAplikasi aplikasi={profil === null ? null : aplikasi} {...menuUji}>
            {children}
          </GerbangAplikasi>
        </main>
      </div>
    </PenyediaAntrean>
  );
}
