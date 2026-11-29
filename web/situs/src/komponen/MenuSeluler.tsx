"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { NAV_UTAMA } from "../navigasi.ts";

/**
 * Menu seluler (CR-045, KEPUTUSAN-511): di bawah 1024 px navigasi baris header disembunyikan (desain
 * Stitch), maka tombol menu membuka daftar tautan yang sama. Dasarnya `<details>/<summary>`: tanpa JS
 * tetap membuka dan menutup dan tautan tetap tautan biasa. Klien hanya menambah label Buka/Tutup menu,
 * `aria-expanded`, Escape (fokus kembali ke tombol), dan menutup saat berpindah halaman. Tanpa skrip sebaris.
 */
export function MenuSeluler({ urlKorporat }: { urlKorporat: string | null }) {
  const jalur = usePathname();
  const idPanel = useId();
  const rincian = useRef<HTMLDetailsElement>(null);
  const tombol = useRef<HTMLElement>(null);
  const [terbuka, setTerbuka] = useState(false);
  const aktif = (href: string) => (href === "/" ? jalur === "/" : jalur === href || jalur.startsWith(`${href}/`));

  // Tutup saat navigasi selesai (jalur berubah).
  useEffect(() => {
    if (rincian.current !== null) rincian.current.open = false;
    setTerbuka(false);
  }, [jalur]);

  const tutup = (kembalikanFokus: boolean) => {
    if (rincian.current !== null) rincian.current.open = false;
    setTerbuka(false);
    if (kembalikanFokus) tombol.current?.focus();
  };
  const tekan = (e: KeyboardEvent<HTMLDetailsElement>) => {
    if (e.key === "Escape" && terbuka) {
      e.preventDefault();
      tutup(true);
    }
  };

  return (
    <details ref={rincian} className="situs-menu" onToggle={(e) => {
        setTerbuka(e.currentTarget.open);
      }} onKeyDown={tekan}>
      <summary ref={tombol} role="button" className="situs-menu__tombol" aria-label={terbuka ? "Tutup menu" : "Buka menu"} aria-expanded={terbuka} aria-controls={idPanel}>
        <svg className="situs-menu__ikon" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true" focusable="false">
          <path className="situs-menu__garis" d="M4 7h16M4 12h16M4 17h16" />
          <path className="situs-menu__silang" d="M6 6l12 12M18 6L6 18" />
        </svg>
      </summary>
      <nav id={idPanel} className="situs-menu__panel" aria-label="Menu seluler">
        <ul>
          {NAV_UTAMA.map((n) => (
            <li key={n.href}>
              <Link href={n.href} prefetch={false} aria-current={aktif(n.href) ? "page" : undefined} onClick={() => {
                  tutup(false);
                }}>
                {n.label}
              </Link>
            </li>
          ))}
          {urlKorporat === null ? null : (
            <li className="situs-menu__masuk">
              <a href={urlKorporat} rel="noopener noreferrer">
                Masuk HR
              </a>
            </li>
          )}
        </ul>
      </nav>
    </details>
  );
}
