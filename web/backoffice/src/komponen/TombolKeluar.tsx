"use client";

import { Icon } from "@rs/ui";
import { useEffect, useState } from "react";

/**
 * Keluar = formulir POST biasa dengan `csrf_token` (tanpa JavaScript tetap berfungsi). TD-585: halaman lama tetap
 * tampil sampai rantai pengalihan keluar selesai, jadi begitu dikirim tombol berganti spinner, terkunci
 * (`aria-disabled`, fokus tidak hilang), dan kiriman kedua dicegah. Bila halaman dipulihkan dari back-forward cache
 * (tombol Kembali), status dikembalikan. Sama dengan `FormKeluar` web korporat.
 */
export function TombolKeluar({ csrfToken }: { csrfToken: string }) {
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
  const label = keluar ? "Sedang keluar..." : "Keluar";
  return (
    <form
      method="post"
      action="/auth/logout"
      className="bo-keluar-form"
      onSubmit={(e) => {
        if (keluar) {
          e.preventDefault();
          return;
        }
        setKeluar(true);
      }}
    >
      <input type="hidden" name="csrf_token" value={csrfToken} />
      <button
        type="submit"
        className="bo-keluar"
        aria-label={label}
        title={label}
        aria-busy={keluar ? true : undefined}
        aria-disabled={keluar ? true : undefined}
        data-loading={keluar ? "true" : undefined}
        onClick={(e) => {
          if (keluar) {
            e.preventDefault();
          }
        }}
      >
        {keluar ? <span className="rs-spinner" aria-hidden="true" /> : <Icon name="logout" size={18} />}
      </button>
    </form>
  );
}
