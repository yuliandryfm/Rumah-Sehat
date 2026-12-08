"use client";

import { Button } from "@rs/ui";
import { useEffect, useState } from "react";
import { hapusNiat, penyimpananSesi } from "../lib/pemulihan/niat.ts";

/**
 * Keluar = formulir POST biasa dengan field `csrf_token` (tanpa JavaScript tetap berfungsi). Saat dikirim, niat
 * jawaban rekan pemulihan yang tertunda dihapus dari `sessionStorage` (review keamanan A32-T15 S-07).
 *
 * Status memuat (KU-05): begitu dikirim, tombol langsung menampilkan "Sedang keluar..." dan terkunci, karena halaman
 * lama tetap tampil sampai seluruh rantai pengalihan keluar selesai (laporan owner: layar diam tanpa umpan balik).
 * Kiriman kedua dicegah. Bila halaman dipulihkan dari back-forward cache (tombol Kembali), status dikembalikan.
 */
export function FormKeluar({ csrfToken }: { csrfToken: string }) {
  const [keluar, setKeluar] = useState(false);
  useEffect(() => {
    const pulih = (e: PageTransitionEvent): void => {
      if (e.persisted) {
        setKeluar(false);
      }
    };
    window.addEventListener("pageshow", pulih);
    return () => {
      window.removeEventListener("pageshow", pulih);
    };
  }, []);
  return (
    <form
      method="post"
      action="/auth/logout"
      onSubmit={(e) => {
        if (keluar) {
          e.preventDefault();
          return;
        }
        hapusNiat(penyimpananSesi());
        setKeluar(true);
      }}
    >
      <input type="hidden" name="csrf_token" value={csrfToken} />
      <Button type="submit" variant="text" loading={keluar} loadingLabel="Sedang keluar...">
        Keluar
      </Button>
    </form>
  );
}
