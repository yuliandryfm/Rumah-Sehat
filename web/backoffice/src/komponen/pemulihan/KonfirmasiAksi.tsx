"use client";

import { Button, type ButtonVariant } from "@rs/ui";
import { useEffect, useId, useRef, type ReactNode } from "react";

export interface KonfirmasiAksiProps {
  readonly judul: string;
  readonly labelAksi: string;
  readonly varian?: ButtonVariant;
  readonly sibuk: boolean;
  /** Menutup panel; pemanggil mengembalikan fokus ke tombol pemicu. */
  readonly onBatal: () => void;
  readonly onKirim: () => void;
  readonly children?: ReactNode;
}

/**
 * Panel konfirmasi sebaris di panel detail (KEPUTUSAN-1101): fokus pindah ke judul saat terbuka, Escape atau "Batal"
 * menutup tanpa memanggil API. Bukan dialog modal; aksi tetap diputuskan API.
 */
export function KonfirmasiAksi({ judul, labelAksi, varian = "destructive", sibuk, onBatal, onKirim, children }: KonfirmasiAksiProps) {
  const id = useId();
  const ref = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    ref.current?.focus();
  }, []);
  return (
    <div
      role="group"
      aria-labelledby={`${id}-judul`}
      className="bo-dialog"
      onKeyDown={(e) => {
        if (e.key === "Escape") onBatal();
      }}
    >
      <h3 id={`${id}-judul`} ref={ref} tabIndex={-1}>
        {judul}
      </h3>
      {children}
      <div className="bo-aksi">
        <Button variant="secondary" onClick={onBatal}>
          Batal
        </Button>
        <Button variant={varian} loading={sibuk} onClick={onKirim}>
          {labelAksi}
        </Button>
      </div>
    </div>
  );
}
