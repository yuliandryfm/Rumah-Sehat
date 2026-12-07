"use client";

import { Icon } from "@rs/ui";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { createContext, useContext, useEffect, useState, type MouseEvent, type ReactNode } from "react";
import { jejakHalaman, type ButirJejak } from "../lib/navigasi.ts";

/** Butir jejak dari halaman; `aksi` dijalankan sebagai ganti pindah halaman (mis. keluar dari mode ubah). */
export interface ButirJejakHalaman extends ButirJejak {
  readonly aksi?: () => void;
}

type AturJejak = (butir: readonly ButirJejakHalaman[] | null) => void;

const KonteksAtur = createContext<AturJejak | null>(null);
const KonteksNilai = createContext<readonly ButirJejakHalaman[] | null>(null);

/**
 * Penyedia jejak halaman (KEPUTUSAN-1488): halaman yang tahu data yang ditampilkan (mis. nama peserta, mode ubah)
 * dapat mengganti jejak bawaan dari jalur lewat {@link useJejakHalaman}. Tanpa pengganti, jejak dihitung dari jalur.
 * Setter dan nilai dipisah supaya halaman yang mengatur jejak tidak ikut dirender ulang saat jejak berubah.
 */
export function PenyediaJejak({ children }: { readonly children: ReactNode }) {
  const [butir, setButir] = useState<readonly ButirJejakHalaman[] | null>(null);
  return (
    <KonteksAtur.Provider value={setButir}>
      <KonteksNilai.Provider value={butir}>{children}</KonteksNilai.Provider>
    </KonteksAtur.Provider>
  );
}

/**
 * Ganti jejak halaman selama komponen pemanggil terpasang; `null` = pakai jejak dari jalur. `butir` harus stabil
 * (`useMemo`). Di luar {@link PenyediaJejak} (mis. test komponen) tidak berbuat apa-apa.
 */
export function useJejakHalaman(butir: readonly ButirJejakHalaman[] | null): void {
  const atur = useContext(KonteksAtur);
  useEffect(() => {
    if (atur === null) return undefined;
    atur(butir);
    return () => {
      atur(null);
    };
  }, [atur, butir]);
}

/** Jejak halaman (breadcrumb) di kepala: tautan ke induk, butir terakhir `aria-current="page"`. Jalur tak dikenal: tidak tampil. */
export function JejakHalaman() {
  const dariJalur = jejakHalaman(usePathname());
  const khusus = useContext(KonteksNilai);
  const butir: readonly ButirJejakHalaman[] = khusus ?? dariJalur;
  if (butir.length === 0) return null;
  return (
    <nav className="kp-jejak" aria-label="Lokasi halaman">
      <ol>
        {butir.map((b, i) => (
          <li key={`${String(i)}-${b.label}`}>
            {i > 0 ? <Icon name="chevron_right" size={16} className="kp-jejak__pemisah" /> : null}
            {b.href === undefined || i === butir.length - 1 ? (
              <span aria-current="page">{b.label}</span>
            ) : (
              <Link
                href={b.href}
                prefetch={false}
                {...(b.aksi === undefined
                  ? {}
                  : {
                      onClick: (e: MouseEvent<HTMLAnchorElement>) => {
                        e.preventDefault();
                        b.aksi?.();
                      },
                    })}
              >
                {b.label}
              </Link>
            )}
          </li>
        ))}
      </ol>
    </nav>
  );
}
