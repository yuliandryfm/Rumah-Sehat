"use client";

import { Icon } from "@rs/ui";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { jejakHalaman } from "../lib/navigasi.ts";

/** Jejak halaman (breadcrumb) di kepala: tautan ke induk, butir terakhir `aria-current="page"`. Jalur tak dikenal: tidak tampil. */
export function JejakHalaman() {
  const butir = jejakHalaman(usePathname());
  if (butir.length === 0) return null;
  return (
    <nav className="kp-jejak" aria-label="Lokasi halaman">
      <ol>
        {butir.map((b, i) => (
          <li key={b.label}>
            {i > 0 ? <Icon name="chevron_right" size={16} className="kp-jejak__pemisah" /> : null}
            {b.href === undefined || i === butir.length - 1 ? (
              <span aria-current="page">{b.label}</span>
            ) : (
              <Link href={b.href} prefetch={false}>
                {b.label}
              </Link>
            )}
          </li>
        ))}
      </ol>
    </nav>
  );
}
