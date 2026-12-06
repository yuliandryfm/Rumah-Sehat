"use client";

import { Button } from "@rs/ui";
import { useId, useState } from "react";
import type { Hasil, KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import { aksiLayananPelanggan, alasanNonaktifCatatVerifikasi, type DetailPemulihan } from "../../lib/pemulihan/model.ts";
import { FormVerifikasi } from "./FormVerifikasi.tsx";

/** Menjalankan aksi dengan status sibuk, galat, dan pesan sukses bersama (lihat `AksiPemulihan`). */
export type Jalankan = (aksi: () => Promise<Hasil<null>>, pesanSukses: string) => Promise<void>;

export interface AksiLayananPelangganProps {
  readonly detail: DetailPemulihan;
  readonly api: KlienPemulihan;
  readonly jam: () => number;
  readonly sibuk: boolean;
  readonly jalankan: Jalankan;
}

/**
 * Aksi Layanan Pelanggan (rancangan §3.4; ADR-032 7.3 tabel peran): "Ambil" untuk Baru, "Catat verifikasi" untuk
 * Menunggu verifikasi. Pemisahan tugas di UI (T1, K-14): pencatat permintaan (`recorded_by_me`) melihat tombol
 * nonaktif dengan alasan tertulis; server tetap menolak dengan `3117`. Pesan sukses = deskripsi respons 200 di
 * `openapi/backoffice.json`.
 */
export function AksiLayananPelanggan({ detail: d, api, jam, sibuk, jalankan }: AksiLayananPelangganProps) {
  const id = useId();
  const [formBuka, setFormBuka] = useState(false);
  const aksi = aksiLayananPelanggan(d.status);
  const alasan = alasanNonaktifCatatVerifikasi(d);
  return (
    <>
      {aksi.ambil ? (
        <div className="bo-aksi">
          <Button variant="primary" loading={sibuk} onClick={() => void jalankan(() => api.ambil(d.request_id), "Permintaan menunggu verifikasi.")}>
            Ambil
          </Button>
        </div>
      ) : null}
      {aksi.catatVerifikasi && !formBuka ? (
        <div>
          <Button
            variant="primary"
            disabled={alasan !== null}
            aria-describedby={alasan === null ? undefined : `${id}-alasan`}
            onClick={() => { setFormBuka(true); }}
          >
            Catat verifikasi
          </Button>
          {alasan === null ? null : (
            <p id={`${id}-alasan`} className="rs-field__hint">
              {alasan}
            </p>
          )}
        </div>
      ) : null}
      {aksi.catatVerifikasi && formBuka && alasan === null ? (
        <FormVerifikasi
          detail={d}
          jam={jam}
          sibuk={sibuk}
          onBatal={() => { setFormBuka(false); }}
          onKirim={(badan) => void jalankan(() => api.verifikasi(d.request_id, badan), "Verifikasi tercatat.")}
        />
      ) : null}
    </>
  );
}
