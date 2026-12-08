"use client";

import { Badge, type BadgeTone } from "@rs/ui";
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { buatKlienBeranda, type KlienSaya, type Saya } from "../lib/beranda/klien.ts";
import { identitasHr, kartuPerusahaan } from "../lib/beranda/dasbor.ts";
import { inisial } from "../lib/inisial.ts";

/**
 * Data kerangka member area HR (TD-500): nama dan status perusahaan untuk kartu di navigasi samping dan nama HR untuk
 * kepala, dimuat SEKALI per halaman lewat BFF (`GET /v1/corporate/me`). Galat apa pun (termasuk 401: halaman sendiri
 * yang menampilkan layar sesinya) = kartu dan identitas tidak tampil; tidak pernah ada nama karangan. Data ini hanya
 * tampilan: otorisasi tetap di API Rust (ADR-012).
 */
export type KeadaanSaya = { readonly jenis: "memuat" } | { readonly jenis: "ada"; readonly saya: Saya } | { readonly jenis: "gagal" };

const KonteksSaya = createContext<KeadaanSaya>({ jenis: "gagal" });

export function PenyediaSaya({ csrfToken, klien, children }: { readonly csrfToken: string; readonly klien?: KlienSaya; readonly children: ReactNode }) {
  const api = useMemo(() => klien ?? buatKlienBeranda(csrfToken), [klien, csrfToken]);
  const [keadaan, setKeadaan] = useState<KeadaanSaya>({ jenis: "memuat" });
  useEffect(() => {
    let aktif = true;
    void api.saya().then((h) => {
      if (!aktif) return;
      setKeadaan(h.ok ? { jenis: "ada", saya: h.data } : { jenis: "gagal" });
    });
    return () => {
      aktif = false;
    };
  }, [api]);
  return <KonteksSaya.Provider value={keadaan}>{children}</KonteksSaya.Provider>;
}

/** Keadaan data kerangka; di luar penyedia = `gagal` (tidak ada data). */
export function useSaya(): KeadaanSaya {
  return useContext(KonteksSaya);
}

export interface IdentitasHr {
  readonly nama: string;
  /** Email sudah termasking dari server bila ditampilkan. */
  readonly email?: string;
}

export interface KartuPerusahaanData {
  readonly nama: string;
  readonly status: { readonly label: string; readonly tone: BadgeTone };
}

/** Identitas HR di kepala: dari prop (test) atau data kerangka; tanpa nama = tidak tampil. */
export function IdentitasKepala({ identitas }: { readonly identitas?: IdentitasHr }) {
  const k = useSaya();
  const isi: IdentitasHr | undefined = identitas ?? (k.jenis === "ada" ? identitasHr(k.saya) : undefined);
  if (isi === undefined) return null;
  return (
    <div className="kp-pengguna">
      <span className="kp-avatar" aria-hidden="true">
        {inisial(isi.nama)}
      </span>
      <span className="kp-pengguna__teks">
        <span className="kp-pengguna__nama">{isi.nama}</span>
        {isi.email === undefined ? null : <span className="kp-pengguna__email">{isi.email}</span>}
      </span>
      <span className="kp-pemisah" aria-hidden="true" />
    </div>
  );
}

/** Kartu perusahaan di navigasi samping: dari prop (test) atau data kerangka; tanpa data = tidak tampil. */
export function KartuPerusahaanSamping({ perusahaan }: { readonly perusahaan?: KartuPerusahaanData }) {
  const k = useSaya();
  const isi = perusahaan ?? (k.jenis === "ada" ? kartuPerusahaan(k.saya) : undefined);
  if (isi === undefined) return null;
  return (
    <div className="kp-perusahaan">
      <p className="kp-perusahaan__nama">{isi.nama}</p>
      <Badge tone={isi.status.tone}>{isi.status.label}</Badge>
    </div>
  );
}
