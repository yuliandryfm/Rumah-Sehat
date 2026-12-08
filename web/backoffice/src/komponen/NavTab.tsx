"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { labelJumlah } from "../lib/beranda/ringkas.ts";
import type { ItemNav } from "../lib/navigasi.ts";
import { useAntrean, type DataAntrean } from "./PenyediaAntrean.tsx";

/** Angka di tab: jumlah persis bila ringkasan tersedia, selain itu batas bawah dari daftar; 0 atau gagal = tanpa angka. */
export function jumlahTab(href: string, d: DataAntrean): string | null {
  const dari = (r: { readonly items: readonly unknown[]; readonly hasMore: boolean; readonly total?: number } | null | undefined) =>
    r === null || r === undefined || (r.items.length === 0 && r.total === undefined) || r.total === 0 ? null : labelJumlah(r);
  switch (href) {
    case "/verifikasi":
      return dari(d.identitas);
    case "/verifikasi-perusahaan":
      return dari(d.perusahaan);
    case "/pemulihan-akses":
      return dari(d.pemulihan);
    case "/persetujuan-keuangan":
      if (d.persetujuanRingkas !== undefined) return d.persetujuanRingkas.total === 0 ? null : String(d.persetujuanRingkas.total);
      return d.persetujuan === null || d.persetujuan === undefined || d.persetujuan.length === 0 ? null : String(d.persetujuan.length);
    default:
      return null;
  }
}

/**
 * Navigasi tab di pita atas (CR-055, arah 4 hijau). Satu `<nav aria-label="Menu">` untuk desktop dan ponsel (di
 * ponsel tab pindah ke baris kedua dan dapat digulir). Halaman aktif ditandai `aria-current="page"`. Nama aksesibel
 * selalu label lengkap ditambah jumlah ("Verifikasi identitas, 12 menunggu"); label pendek hanya tampilan.
 */
export function NavTab({ menu }: { menu: readonly ItemNav[] }) {
  const jalur = usePathname();
  const { data } = useAntrean();
  const aktif = (href: string) => (href === "/" ? jalur === "/" : jalur === href || jalur.startsWith(`${href}/`));
  return (
    <nav className="bo-tabs" aria-label="Menu">
      {menu.map((i) => {
        const n = jumlahTab(i.href, data);
        return (
          <Link
            key={i.href}
            href={i.href}
            prefetch={false}
            aria-current={aktif(i.href) ? "page" : undefined}
            aria-label={n === null ? i.label : `${i.label}, ${n} menunggu`}
          >
            <span className="bo-tab__panjang">{i.label}</span>
            <span className="bo-tab__pendek" aria-hidden="true">
              {i.labelPendek ?? i.label}
            </span>
            {n === null ? null : (
              <span className="bo-n" aria-hidden="true">
                {n}
              </span>
            )}
          </Link>
        );
      })}
    </nav>
  );
}
