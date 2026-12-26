"use client";

import { useEffect, useRef, useState } from "react";
import type { ButirKatalog, KlienKatalog } from "./klien.ts";

/**
 * URL objek (`blob:`) gambar paket per `image_url` butir katalog (KEPUTUSAN-1471). Gambar berlaku per jenis layanan,
 * jadi beberapa kartu berbagi satu gambar dan setiap gambar hanya dibaca sekali. Gambar yang gagal dibaca dilewati:
 * kartu tetap memakai ilustrasi bawaan (gambar dekoratif, bukan informasi). URL objek dilepas saat tidak dipakai lagi
 * dan saat komponen dilepas.
 */
export function useGambarKatalog(api: KlienKatalog, butir: readonly ButirKatalog[] | null): ReadonlyMap<string, string> {
  const [peta, setPeta] = useState<ReadonlyMap<string, string>>(new Map());
  const simpanan = useRef(new Map<string, string>());
  useEffect(() => {
    const status = { batal: false };
    const perlu = new Set<string>();
    for (const b of butir ?? []) {
      if (typeof b.image_url === "string" && b.image_url !== "") perlu.add(b.image_url);
    }
    for (const [jalur, url] of simpanan.current) {
      if (!perlu.has(jalur)) {
        URL.revokeObjectURL(url);
        simpanan.current.delete(jalur);
      }
    }
    void (async () => {
      for (const jalur of perlu) {
        if (simpanan.current.has(jalur)) continue;
        const h = await api.gambar(jalur);
        if (status.batal) return;
        if (!h.ok) continue;
        simpanan.current.set(jalur, URL.createObjectURL(h.data));
        setPeta(new Map(simpanan.current));
      }
    })();
    return () => {
      status.batal = true;
    };
  }, [api, butir]);
  useEffect(() => {
    const s = simpanan.current;
    return () => {
      for (const url of s.values()) URL.revokeObjectURL(url);
      s.clear();
    };
  }, []);
  return peta;
}

/** URL gambar untuk satu butir, atau `undefined` (kartu memakai pengganti). */
export function gambarButir(peta: ReadonlyMap<string, string>, b: ButirKatalog): string | undefined {
  return typeof b.image_url === "string" ? peta.get(b.image_url) : undefined;
}
