"use client";

import { Button } from "@rs/ui";
import { useEffect, useRef, useState } from "react";
import type { Gagal, KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import type { DokumenUrl } from "../../lib/pemulihan/model.ts";

export interface TautanBuktiProps {
  readonly api: KlienPemulihan;
  readonly requestId: string;
  /** Bukti berhasil dibuka di tampilan ini (server mencatat pembukaan sebagai syarat persetujuan J3). */
  readonly onDibuka: () => void;
  readonly onGagal: (g: Gagal) => void;
}

/**
 * "Buka bukti kewenangan" untuk persetujuan J3 (rancangan §3.4, K-15; ADR-018 butir 3; W9). URL unduh berumur pendek
 * diminta eksplisit (E-05 tercatat di server sebelum URL terbit) dan hanya disimpan di state lokal komponen ini:
 * tidak diteruskan ke induk, tidak ditulis ke penyimpanan peramban, tidak dicatat, dilepas saat kedaluwarsa atau
 * saat panel ditutup. Tautan membuka tab baru dengan `noopener noreferrer nofollow` dan `referrerPolicy="no-referrer"`
 * (pola `PanelPerusahaan`).
 */
export function TautanBukti({ api, requestId, onDibuka, onGagal }: TautanBuktiProps) {
  const [dok, setDok] = useState<DokumenUrl | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const aktif = useRef(true);

  useEffect(() => {
    aktif.current = true;
    return () => {
      aktif.current = false;
    };
  }, []);

  useEffect(() => {
    if (dok === null) return;
    const sisa = new Date(dok.expires_at).getTime() - Date.now();
    if (Number.isNaN(sisa) || sisa <= 0) {
      setDok(null);
      return;
    }
    const t = setTimeout(() => { setDok(null); }, Math.min(sisa, 2_147_483_647));
    return () => { clearTimeout(t); };
  }, [dok]);

  const buka = async () => {
    setSibuk(true);
    const h = await api.buktiUrl(requestId);
    if (!aktif.current) return;
    setSibuk(false);
    if (!h.ok) {
      onGagal(h);
      return;
    }
    setDok(h.data);
    onDibuka();
  };

  return (
    <div className="bo-aksi">
      <Button variant="secondary" loading={sibuk} onClick={() => void buka()}>
        Buka bukti kewenangan
      </Button>
      {dok === null ? null : (
        <a href={dok.url} target="_blank" rel="noopener noreferrer nofollow" referrerPolicy="no-referrer">
          Lihat bukti kewenangan di tab baru
        </a>
      )}
    </div>
  );
}
