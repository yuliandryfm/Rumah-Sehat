"use client";

import { useCallback, useEffect, useState } from "react";
import type { Gagal, Grup, KlienGrup } from "../../lib/grup/klien.ts";

/** Halaman grup yang dimuat paling banyak untuk pemilih (100 per halaman): pemilih bukan tempat menelusuri ribuan grup. */
const HALAMAN_MAKS = 5;
/** Jumlah grup paling banyak yang ditampilkan di panel, saringan, dan pemilih (KEPUTUSAN-1515). */
export const GRUP_TAMPIL_MAKS = HALAMAN_MAKS * 100;

export interface SemuaGrup {
  /** `null` = masih dimuat atau gagal dimuat (lihat `gagal`). */
  readonly grup: readonly Grup[] | null;
  /** Pemuatan gagal: bedakan dari "belum ada grup" (daftar kosong). */
  readonly gagal: Gagal | null;
  /** Masih ada grup di luar {@link GRUP_TAMPIL_MAKS}: layar menampilkan catatan singkat. */
  readonly terpotong: boolean;
  readonly muatUlang: () => void;
}

/**
 * Semua grup perusahaan (urut nama) untuk panel, saringan, dan pemilih grup. Gagal dimuat tidak dianggap kosong:
 * layar menampilkan galat dengan "Coba lagi", bukan "Belum ada grup". Galat akses perusahaan ditangani layar utama dari
 * panggilannya sendiri.
 */
export function useSemuaGrup(api: KlienGrup): SemuaGrup {
  const [grup, setGrup] = useState<readonly Grup[] | null>(null);
  const [gagal, setGagal] = useState<Gagal | null>(null);
  const [terpotong, setTerpotong] = useState(false);
  const [versi, setVersi] = useState(0);
  useEffect(() => {
    const batal = { nilai: false };
    void (async () => {
      const semua: Grup[] = [];
      let cursor: string | undefined;
      let sisa = false;
      for (let i = 0; i < HALAMAN_MAKS; i += 1) {
        const h = await api.daftar({ limit: 100, ...(cursor === undefined ? {} : { cursor }) });
        if (batal.nilai) return;
        if (!h.ok) {
          setGrup(null);
          setGagal(h);
          return;
        }
        semua.push(...h.data.items);
        if (!h.data.hasMore || h.data.nextCursor === null) break;
        cursor = h.data.nextCursor;
        sisa = i === HALAMAN_MAKS - 1;
      }
      setGagal(null);
      setTerpotong(sisa);
      setGrup(semua);
    })();
    return () => {
      batal.nilai = true;
    };
  }, [api, versi]);
  const muatUlang = useCallback(() => {
    setGrup(null);
    setGagal(null);
    setVersi((v) => v + 1);
  }, []);
  return { grup, gagal, terpotong, muatUlang };
}
