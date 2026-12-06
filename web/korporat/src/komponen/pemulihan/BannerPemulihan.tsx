"use client";

import { Alert } from "@rs/ui";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { useCallback, useEffect, useMemo, useState } from "react";
import type { Gagal } from "../../lib/hr/klien.ts";
import { buatKlienPemulihan, type DaftarPemulihan, type KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import { JALUR_PEMULIHAN, TEKS, teksBannerRekan } from "../../lib/pemulihan/model.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { PermintaanSaya } from "./PermintaanSaya.tsx";

export interface BannerPemulihanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPemulihan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Banner pemulihan akses di semua halaman member area (rancangan K-02, §3.3, wireframe K02-3): banner pemilik bila
 * ada permintaan atas akun pemanggil (batal lewat panel sebaris, tanpa login ulang) dan banner rekan bila ada
 * permintaan menunggu jawabannya. Data diambil ulang saat path berubah, tanpa polling. Galat apa pun saat memuat
 * (403 perusahaan belum Aktif, 401 termasuk `2007`, jaringan): banner tidak tampil. Di halaman pemulihan sendiri
 * banner tidak dirender karena halaman itu memuat isi yang sama (KEPUTUSAN-1081).
 */
export function BannerPemulihan({ csrfToken, klien, arahkan }: BannerPemulihanProps) {
  const jalur = usePathname();
  const api = useMemo(() => klien ?? buatKlienPemulihan(csrfToken), [klien, csrfToken]);
  const [daftar, setDaftar] = useState<DaftarPemulihan | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  const muat = useCallback(async (): Promise<DaftarPemulihan | null> => {
    const h = await api.daftar();
    return h.ok ? h.data : null;
  }, [api]);

  useEffect(() => {
    // Pesan hasil pembatalan hanya untuk halaman tempat aksi dilakukan.
    setInfo(null);
    setGalat(null);
    if (jalur === JALUR_PEMULIHAN) return undefined;
    let aktif = true;
    void muat().then((d) => {
      if (aktif) setDaftar(d);
    });
    return () => {
      aktif = false;
    };
  }, [muat, jalur]);

  if (jalur === JALUR_PEMULIHAN) return null;
  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const selesai = async (h: { readonly ok: true; readonly pesan: string } | Gagal) => {
    if (h.ok) {
      setInfo(h.pesan);
      setGalat(null);
    } else {
      setInfo(null);
      setGalat(h);
    }
    setDaftar(await muat());
  };

  const milik = daftar?.my_open_requests ?? [];
  const menunggu = daftar?.awaiting_my_response.length ?? 0;
  if (milik.length === 0 && menunggu === 0 && info === null && galat === null) return null;

  return (
    <div className="kp-pemberitahuan">
      {info === null ? null : <Alert variant="success" title={info} />}
      {galat === null ? null : <Alert variant="danger" title="Permintaan tidak dapat dibatalkan">{galat.pesan}</Alert>}
      {milik.map((p) => (
        <PermintaanSaya key={p.request_id} permintaan={p} api={api} onSelesai={(h) => void selesai(h)} />
      ))}
      {menunggu === 0 ? null : (
        <Alert variant="info" title={teksBannerRekan(menunggu)}>
          <Link href={JALUR_PEMULIHAN} prefetch={false}>
            {TEKS.lihatPermintaan}
          </Link>
        </Alert>
      )}
    </div>
  );
}
