"use client";

import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { buatKlienPemulihan, type KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import { JALUR_PEMULIHAN, TEKS } from "../../lib/pemulihan/model.ts";

/**
 * Tautan sekunder dari halaman Tim HR ke "Permintaan pemulihan rekan" (rancangan K-01), hanya bila ada permintaan
 * terbuka di salah satu daftar (termasuk yang sudah dikonfirmasi pemanggil, yang tidak disebut banner). Galat apa
 * pun: tautan tidak tampil.
 */
export function TautanPemulihan({ csrfToken, klien }: { csrfToken: string; klien?: KlienPemulihan }) {
  const api = useMemo(() => klien ?? buatKlienPemulihan(csrfToken), [klien, csrfToken]);
  const [ada, setAda] = useState(false);
  useEffect(() => {
    let aktif = true;
    void api.daftar().then((h) => {
      if (!aktif) return;
      setAda(h.ok && (h.data.awaiting_my_response.length > 0 || h.data.confirmed_by_me.length > 0 || h.data.my_open_requests.length > 0));
    });
    return () => {
      aktif = false;
    };
  }, [api]);
  if (!ada) return null;
  return (
    <p>
      <Link href={JALUR_PEMULIHAN} prefetch={false}>
        {TEKS.judulHalaman}
      </Link>
    </p>
  );
}
