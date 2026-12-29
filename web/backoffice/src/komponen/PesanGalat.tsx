import type { ReactNode } from "react";
import { perluMasukLagi, tautanMasukLagi, type GalatTampil } from "../lib/sesi.ts";

/**
 * Isi Alert galat Back Office (TD-322, diseragamkan TD-2814): pesan dari kode, ditambah tautan "Masuk lagi" ke alur
 * login BFF bila sesi berakhir (401 atau `RC.belumLogin`). Navigasi penuh (bukan `Link`): rute BFF. Tidak ada pengalihan
 * otomatis (lihat `/sesi-berakhir`). `children` = keterangan tambahan sesudah pesan (sebelum tautan).
 */
export function PesanGalat({
  galat,
  children,
}: {
  readonly galat: GalatTampil;
  readonly children?: ReactNode;
}) {
  return (
    <>
      {galat.pesan}
      {children}
      {perluMasukLagi(galat) ? (
        <div className="bo-aksi bo-aksi--peringatan">
          <a className="rs-btn rs-btn--primary" href={tautanMasukLagi()}>
            Masuk lagi
          </a>
        </div>
      ) : null}
    </>
  );
}
