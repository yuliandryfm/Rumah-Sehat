"use client";

import { Icon } from "@rs/ui";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { useEffect, useId, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactNode } from "react";
import { APLIKASI, aplikasiDariJalur, infoAplikasi, menuAplikasi, pathAplikasi, type ItemNav, type KodeAplikasi } from "../lib/navigasi.ts";
import { NavTab } from "./NavTab.tsx";

export interface NavAplikasiProps {
  readonly subPeran: readonly string[];
  /** Aplikasi Back Office yang dipegang admin (CR-063), urut tampilan. */
  readonly aplikasi: readonly KodeAplikasi[];
  readonly daftarMenu?: readonly ItemNav[];
}

/**
 * Pemilih aplikasi di pita (CR-063): menampilkan aplikasi yang sedang dibuka (dari URL) dan, bila admin memegang lebih
 * dari satu aplikasi, membuka panel berisi aplikasi lain dan "Semua aplikasi" (pola disclosure seperti tombol Lainnya:
 * `aria-expanded` + `aria-controls`; Escape, klik di luar, fokus keluar, dan pindah halaman menutup panel).
 */
export function PemilihAplikasi({ aplikasi, aktif }: { aplikasi: readonly KodeAplikasi[]; aktif: KodeAplikasi | null }) {
  const jalur = usePathname();
  const [buka, setBuka] = useState(false);
  const wadahRef = useRef<HTMLDivElement>(null);
  const tombolRef = useRef<HTMLButtonElement>(null);
  const idPanel = useId();

  useEffect(() => {
    setBuka(false);
  }, [jalur]);

  useEffect(() => {
    if (!buka) return;
    const diLuar = (e: PointerEvent) => {
      if (e.target instanceof Node && wadahRef.current?.contains(e.target) !== true) setBuka(false);
    };
    document.addEventListener("pointerdown", diLuar);
    return () => {
      document.removeEventListener("pointerdown", diLuar);
    };
  }, [buka]);

  if (aktif === null) return null;
  const info = infoAplikasi(aktif);
  const isiTombol: ReactNode = (
    <>
      <Icon name={info.ikon} size={16} className="bo-app-pilih__ikon" />
      <span className="bo-app-pilih__nama">{info.nama}</span>
    </>
  );
  if (aplikasi.length <= 1) {
    return (
      <div className="bo-app-pilih">
        <span className="bo-app-pilih__tombol bo-app-pilih__tombol--statis">{isiTombol}</span>
      </div>
    );
  }
  const tutupDenganEscape = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "Escape" || !buka) return;
    e.preventDefault();
    setBuka(false);
    tombolRef.current?.focus();
  };
  const tutupSaatFokusKeluar = (e: FocusEvent<HTMLDivElement>) => {
    if (e.relatedTarget instanceof Node && wadahRef.current?.contains(e.relatedTarget) === true) return;
    if (e.relatedTarget === null) return;
    setBuka(false);
  };
  return (
    <div ref={wadahRef} className="bo-app-pilih" onKeyDown={tutupDenganEscape} onBlur={tutupSaatFokusKeluar}>
      <button
        ref={tombolRef}
        type="button"
        className="bo-app-pilih__tombol"
        aria-expanded={buka}
        aria-controls={idPanel}
        aria-label={`Aplikasi: ${info.nama}. Ganti aplikasi`}
        onClick={() => {
          setBuka((b) => !b);
        }}
      >
        {isiTombol}
        <Icon name="chevron_right" size={16} className="bo-lainnya__panah" />
      </button>
      <ul id={idPanel} className="bo-lainnya__panel bo-app-pilih__panel" hidden={!buka}>
        {APLIKASI.filter((a) => aplikasi.includes(a.kode)).map((a) => (
          <li key={a.kode}>
            <Link href={pathAplikasi(a.kode)} prefetch={false} aria-current={a.kode === aktif ? "true" : undefined}>
              <span className="bo-app-pilih__baris">
                <Icon name={a.ikon} size={16} />
                <span>{a.nama}</span>
              </span>
              {a.kode === aktif ? <Icon name="check" size={16} /> : null}
            </Link>
          </li>
        ))}
        <li className="bo-app-pilih__semua">
          <Link href="/" prefetch={false}>
            <span>Semua aplikasi</span>
            <Icon name="arrow_forward" size={16} />
          </Link>
        </li>
      </ul>
    </div>
  );
}

/**
 * Navigasi berbasis aplikasi (CR-063): aplikasi aktif ditentukan URL (`/aplikasi/<slug>` atau halaman menu aplikasi
 * itu), lalu tab = Beranda aplikasi + menu aplikasi itu yang boleh dilihat sub-peran. Aplikasi yang tidak dipegang atau
 * halaman lintas aplikasi ("Pilih aplikasi") = tanpa tab. Menu hanya tampilan; otorisasi tetap di API Rust (ADR-012).
 */
export function NavAplikasi({ subPeran, aplikasi, daftarMenu }: NavAplikasiProps) {
  const jalur = usePathname();
  const dariJalur = aplikasiDariJalur(jalur, daftarMenu);
  const aktif = dariJalur !== null && aplikasi.includes(dariJalur) ? dariJalur : null;
  const menu = aktif === null ? [] : menuAplikasi(subPeran, aktif, daftarMenu);
  return (
    <>
      <PemilihAplikasi aplikasi={aplikasi} aktif={aktif} />
      <NavTab menu={menu} />
    </>
  );
}

/**
 * Isi halaman hanya untuk aplikasi yang dipegang (CR-063): halaman milik aplikasi yang tidak dipegang menampilkan
 * pemberitahuan dan tautan ke "Pilih aplikasi" (API Rust juga menolak dengan 403). Profil gagal dimuat (`aplikasi`
 * `null`) = gagal tertutup: diperlakukan tanpa aplikasi, halaman milik aplikasi apa pun tidak ditampilkan (API tetap
 * kontrol akses utama).
 */
export function GerbangAplikasi({ aplikasi, daftarMenu, children }: { aplikasi: readonly KodeAplikasi[] | null; daftarMenu?: readonly ItemNav[]; children: ReactNode }) {
  const jalur = usePathname();
  const milik = aplikasiDariJalur(jalur, daftarMenu);
  if (milik === null || aplikasi?.includes(milik) === true) return children;
  return (
    <section className="bo-tanpa-akses" aria-labelledby="judul-tanpa-akses">
      <span className="bo-tanpa-akses__ikon" aria-hidden="true">
        <Icon name="shield" size={24} />
      </span>
      <h1 id="judul-tanpa-akses">Anda belum memiliki akses ke {infoAplikasi(milik).nama}</h1>
      <p>Akses aplikasi Back Office diatur Super Admin di Kelola admin. Hubungi Super Admin bila Anda memerlukan aplikasi ini.</p>
      <Link className="rs-btn rs-btn--primary" href="/" prefetch={false}>
        Ke pilihan aplikasi
      </Link>
    </section>
  );
}
