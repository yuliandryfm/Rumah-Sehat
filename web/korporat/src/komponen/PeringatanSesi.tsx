"use client";

import { SessionTimeoutWarning } from "@rs/bff-auth/client";
import { hapusNiat, penyimpananSesi } from "../lib/pemulihan/niat.ts";

/** Pengalihan bawaan `SessionTimeoutWarning` (masuk lagi dengan `return_to` halaman ini), ditulis ulang di sini. */
export function arahkanMasukLagi(): void {
  const kembali = `${window.location.pathname}${window.location.search}`;
  window.location.assign(`/auth/login?return_to=${encodeURIComponent(kembali)}`);
}

/**
 * Dialog batas sesi korporat (KEPUTUSAN-170): sama dengan bawaan `@rs/bff-auth`, ditambah penghapusan niat jawaban
 * rekan pemulihan sebelum pengalihan saat sesi berakhir (review keamanan P7 N-1, KEPUTUSAN-1083). Lewat `onExpired`,
 * jadi perilaku paket bersama untuk aplikasi lain tidak berubah.
 */
export function PeringatanSesi({ arahkan = arahkanMasukLagi }: { arahkan?: () => void }) {
  return (
    <SessionTimeoutWarning
      onExpired={() => {
        hapusNiat(penyimpananSesi());
        arahkan();
      }}
    />
  );
}
