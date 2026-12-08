"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { InvoiceLewatJatuhTempo, KeputusanTujuhHari, RingkasAntrean } from "../lib/beranda/ringkas.ts";
import { buatKlienMutasi, type ItemPersetujuan, type Ringkasan } from "../lib/mutasi/klien.ts";
import { buatKlienPemulihan } from "../lib/pemulihan/klien.ts";
import { TAB_ANTREAN, tabBawaan, type ItemPemulihan, type Saringan } from "../lib/pemulihan/model.ts";
import { buatKlienPerusahaan } from "../lib/perusahaan/klien.ts";
import type { ItemAntreanPerusahaan } from "../lib/perusahaan/model.ts";
import { buatKlienVerifikasi } from "../lib/verifikasi/klien.ts";
import type { ItemAntrean } from "../lib/verifikasi/model.ts";

type HasilSingkat<T> = { readonly ok: true; readonly data: T } | { readonly ok: false };

/**
 * Sumber angka Beranda dan tab (CR-055). Hanya endpoint yang SUDAH ada (halaman pertama antrean `limit` 20, daftar
 * Persetujuan Keuangan, ringkasan mutasi); tidak ada endpoint baru dipanggil. Total pasti dan dua kartu yang menunggu
 * API (opsi B) disambungkan kelak lewat metode opsional di sini, tanpa mengubah tampilan.
 */
export interface KlienBeranda {
  identitas(): Promise<HasilSingkat<RingkasAntrean<ItemAntrean>>>;
  perusahaan(): Promise<HasilSingkat<RingkasAntrean<ItemAntreanPerusahaan>>>;
  pemulihan(saringan: Saringan): Promise<HasilSingkat<RingkasAntrean<ItemPemulihan>>>;
  persetujuan(): Promise<HasilSingkat<readonly ItemPersetujuan[]>>;
  ringkasanMutasi(): Promise<HasilSingkat<Ringkasan>>;
}

export function buatKlienBeranda(csrfToken: string): KlienBeranda {
  const v = buatKlienVerifikasi(csrfToken);
  const p = buatKlienPerusahaan(csrfToken);
  const r = buatKlienPemulihan(csrfToken);
  const m = buatKlienMutasi(csrfToken);
  return {
    identitas: () => v.antrean(),
    perusahaan: () => p.antrean(),
    pemulihan: (s) => r.antrean(s),
    persetujuan: () => m.persetujuan(),
    ringkasanMutasi: () => m.ringkasan(),
  };
}

/** `undefined` = tidak berlaku untuk sub-peran ini; `null` = gagal dimuat (kartu menampilkan pesan, tanpa angka). */
export interface DataAntrean {
  readonly identitas?: RingkasAntrean<ItemAntrean> | null;
  readonly perusahaan?: RingkasAntrean<ItemAntreanPerusahaan> | null;
  readonly pemulihan?: RingkasAntrean<ItemPemulihan> | null;
  /** Label tab pemulihan yang dihitung (tab bawaan sub-peran, K-13). */
  readonly pemulihanTab?: string;
  readonly persetujuan?: readonly ItemPersetujuan[] | null;
  readonly mutasi?: Ringkasan | null;
  /** Menunggu API (opsi B): kartu tersembunyi selama tidak ada data. */
  readonly invoiceLewat?: InvoiceLewatJatuhTempo;
  readonly keputusan?: KeputusanTujuhHari;
  /** Waktu data terakhir dimuat (ms epoch, jam peramban). */
  readonly dimuatPada: number | null;
}

export interface NilaiAntrean {
  readonly data: DataAntrean;
  readonly memuat: boolean;
  readonly subPeran: readonly string[];
  /** Email staf (profil `/me`); `null` bila profil gagal dimuat. */
  readonly email: string | null;
  readonly muatUlang: () => void;
}

const KOSONG: NilaiAntrean = { data: { dimuatPada: null }, memuat: false, subPeran: [], email: null, muatUlang: () => undefined };
const Konteks = createContext<NilaiAntrean>(KOSONG);

export function useAntrean(): NilaiAntrean {
  return useContext(Konteks);
}

const punya = (sub: readonly string[], ...peran: string[]) => peran.some((p) => sub.includes(p));

/** Muat semua ringkasan yang berlaku untuk sub-peran (paralel). Galat per antrean menjadi `null`, bukan angka. */
export async function muatData(klien: KlienBeranda, sub: readonly string[], sekarang: () => number = Date.now): Promise<DataAntrean> {
  const jadi = <T,>(h: HasilSingkat<T>): T | null => (h.ok ? h.data : null);
  const verifikator = punya(sub, "Verifikator");
  const pemulihan = punya(sub, "Layanan Pelanggan", "Verifikator");
  const keuangan = punya(sub, "Keuangan");
  const persetujuan = punya(sub, "Keuangan", "Super Admin");
  const tab = TAB_ANTREAN.find((t) => t.kunci === tabBawaan(sub)) ?? TAB_ANTREAN[TAB_ANTREAN.length - 1];
  const [a, b, c, d, e] = await Promise.all([
    verifikator ? klien.identitas().then(jadi) : undefined,
    verifikator ? klien.perusahaan().then(jadi) : undefined,
    pemulihan && tab !== undefined ? klien.pemulihan(tab.saringan).then(jadi) : undefined,
    persetujuan ? klien.persetujuan().then(jadi) : undefined,
    keuangan ? klien.ringkasanMutasi().then(jadi) : undefined,
  ]);
  return {
    ...(a === undefined ? {} : { identitas: a }),
    ...(b === undefined ? {} : { perusahaan: b }),
    ...(c === undefined ? {} : { pemulihan: c, pemulihanTab: tab?.label ?? "" }),
    ...(d === undefined ? {} : { persetujuan: d }),
    ...(e === undefined ? {} : { mutasi: e }),
    dimuatPada: sekarang(),
  };
}

export interface PenyediaAntreanProps {
  readonly csrfToken: string;
  readonly subPeran: readonly string[];
  readonly email?: string | null;
  /** Hanya untuk test. */
  readonly klien?: KlienBeranda;
  readonly children: ReactNode;
}

/**
 * Dimuat sekali saat kerangka dipasang (kerangka tetap terpasang selama navigasi di dalam aplikasi), dan dimuat ulang
 * oleh Beranda saat dibuka lagi. Tanpa sub-peran yang punya antrean, tidak ada permintaan sama sekali.
 */
export function PenyediaAntrean({ csrfToken, subPeran, email = null, klien, children }: PenyediaAntreanProps) {
  const api = useMemo(() => klien ?? buatKlienBeranda(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<DataAntrean>({ dimuatPada: null });
  const [memuat, setMemuat] = useState(false);
  const kunciPeran = subPeran.join("|");
  const aktif = useRef(true);
  const relevan = punya(subPeran, "Verifikator", "Layanan Pelanggan", "Keuangan", "Super Admin");

  const muatUlang = useCallback(() => {
    if (!relevan) return;
    setMemuat(true);
    void muatData(api, kunciPeran.split("|")).then((d) => {
      if (!aktif.current) return;
      setData(d);
      setMemuat(false);
    });
  }, [api, kunciPeran, relevan]);

  useEffect(() => {
    aktif.current = true;
    muatUlang();
    return () => {
      aktif.current = false;
    };
  }, [muatUlang]);

  const nilai = useMemo(() => ({ data, memuat, subPeran, email, muatUlang }), [data, memuat, subPeran, email, muatUlang]);
  return <Konteks.Provider value={nilai}>{children}</Konteks.Provider>;
}
