"use client";

import { RC } from "@rs/api-client";
import { Alert, Button } from "@rs/ui";
import { useRef, useState } from "react";
import type { Gagal, Hasil, KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import { bolehBatalkan, type DetailPemulihan } from "../../lib/pemulihan/model.ts";
import { AksiLayananPelanggan } from "./AksiLayananPelanggan.tsx";
import { AksiVerifikator } from "./AksiVerifikator.tsx";
import { KonfirmasiAksi } from "./KonfirmasiAksi.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface AksiPemulihanProps {
  readonly detail: DetailPemulihan;
  readonly subPeran: readonly string[];
  readonly api: KlienPemulihan;
  readonly jam: () => number;
  /** Aksi berhasil: panel ditutup dan antrean dimuat ulang (detail tidak diambil ulang otomatis, K-13). */
  readonly onSelesai: (pesan: string) => void;
  /** "Muat ulang detail" sesudah `3005`: pengambilan detail atas tindakan staf. */
  readonly onMuatUlang: () => void;
}

/**
 * Aksi per sub-peran dan status (K-14) di panel detail. Menu dan tombol hanya kemudahan tampilan: otorisasi,
 * status, dan pemisahan tugas tetap di API Rust (ADR-012), dan setiap kode galat ditangani dengan pesan dari kode
 * (rancangan §3.4). "Batalkan" tersedia untuk kedua sub-peran pada status terbuka, termasuk Disetujui.
 */
export function AksiPemulihan({ detail: d, subPeran, api, jam, onSelesai, onMuatUlang }: AksiPemulihanProps) {
  const lp = subPeran.includes("Layanan Pelanggan");
  const verifikator = subPeran.includes("Verifikator");
  const [sibuk, setSibuk] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [konfirmasiBatal, setKonfirmasiBatal] = useState(false);
  /** Pembungkus tombol pemicu "Batalkan" (fokus kembali ke pemicu saat panel konfirmasi ditutup). */
  const pemicuBatal = useRef<HTMLDivElement>(null);

  const jalankan = async (aksi: () => Promise<Hasil<null>>, pesanSukses: string) => {
    setSibuk(true);
    setGalat(null);
    const h = await aksi();
    setSibuk(false);
    if (h.ok) {
      onSelesai(pesanSukses);
      return;
    }
    setGalat(h);
  };

  if (!lp && !verifikator) return null;

  return (
    <div className="bo-form">
      {lp ? <AksiLayananPelanggan detail={d} api={api} jam={jam} sibuk={sibuk} jalankan={jalankan} /> : null}
      {verifikator ? <AksiVerifikator detail={d} api={api} sibuk={sibuk} jalankan={jalankan} onGagal={setGalat} /> : null}
      {bolehBatalkan(d.status) ? (
        <div className="bo-aksi" ref={pemicuBatal}>
          <Button
            variant="destructive"
            onClick={() => {
              setGalat(null);
              setKonfirmasiBatal(true);
            }}
          >
            Batalkan
          </Button>
        </div>
      ) : null}
      {konfirmasiBatal ? (
        <KonfirmasiAksi
          judul="Batalkan permintaan ini?"
          labelAksi="Ya, batalkan"
          sibuk={sibuk}
          onBatal={() => {
            pemicuBatal.current?.querySelector("button")?.focus();
            setKonfirmasiBatal(false);
          }}
          onKirim={() => void jalankan(() => api.batalkan(d.request_id), "Dibatalkan.")}
        />
      ) : null}
      {galat === null ? null : (
        <Alert variant="danger" title="Tindakan gagal">
          <PesanGalat galat={galat} />
          {galat.kode === RC.konflikStatus ? (
            <div className="bo-aksi">
              <Button variant="secondary" onClick={onMuatUlang}>
                Muat ulang detail
              </Button>
            </div>
          ) : null}
        </Alert>
      )}
    </div>
  );
}
