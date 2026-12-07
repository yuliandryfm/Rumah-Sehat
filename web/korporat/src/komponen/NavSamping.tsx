"use client";

import { Icon } from "@rs/ui";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { LABEL_SEGERA_HADIR, type ItemMenu } from "../lib/navigasi.ts";

const cocok = (jalur: string, rute: string): boolean =>
  rute === "/" ? jalur === "/" : jalur === rute || jalur.startsWith(`${rute}/`);

/**
 * Navigasi. Klien hanya untuk menandai halaman aktif (`aria-current`); tautan tetap biasa. Ikon 20 px dekoratif di
 * depan label (audit desain korporat #3). Item tanpa halaman tampil abu-abu dengan lencana "segera hadir", bukan
 * tautan (CR-039); teksnya tetap "(segera hadir)" untuk pembaca layar (tanda kurung tersembunyi secara visual). Tanpa
 * `aria-disabled`: atribut itu tidak bermakna pada `span` generik (axe `aria-allowed-attr`); maknanya dibawa teks.
 */
export function NavSamping({ menu }: { menu: readonly ItemMenu[] }) {
  const jalur = usePathname();
  const aktif = (i: ItemMenu) => [i.href, ...(i.cakup ?? [])].some((r) => r !== undefined && cocok(jalur, r));
  return (
    <nav className="kp-nav" aria-label="Menu">
      {menu.map((i) =>
        i.href === undefined ? (
          <span key={i.label} className="kp-nonaktif">
            <Icon name={i.ikon} />
            {i.label}{" "}
            <span className="kp-segera">
              <span className="rs-sr-only">(</span>
              {LABEL_SEGERA_HADIR}
              <span className="rs-sr-only">)</span>
            </span>
          </span>
        ) : (
          <Link key={i.label} href={i.href} prefetch={false} aria-current={aktif(i) ? "page" : undefined}>
            <Icon name={i.ikon} />
            {i.label}
          </Link>
        ),
      )}
    </nav>
  );
}
