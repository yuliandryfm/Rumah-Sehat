import type { ReactNode } from "react";
import { cx } from "./cx.ts";

export interface ButirRingkas {
  readonly label: string;
  readonly nilai: ReactNode;
  /** Butir mengambil satu baris penuh (nilai panjang: alamat, objek, email). */
  readonly penuh?: boolean;
  /** Kelas tambahan pada pembungkus butir (mis. gaya daftar keterangan milik aplikasi). */
  readonly kelas?: string;
  /** Kelas tambahan pada `dd` (mis. angka tabular milik aplikasi). */
  readonly kelasNilai?: string;
}

export interface RingkasPonselProps {
  /** Label menjadi kunci React, jadi harus unik dalam satu ringkasan. */
  readonly butir: readonly ButirRingkas[];
}

/**
 * Isi kolom sekunder tabel di ponsel (pola tabel ringkas `@rs/ui/tabel-ringkas.css`, KEPUTUSAN-2220, TD-1501; dinaikkan
 * dari Back Office ke `@rs/ui` oleh TD-1541 dan dipakai juga web korporat): `dl` berlabel di bawah sel utama. Tersembunyi
 * di desktop; di ponsel kolom aslinya yang disembunyikan (kelas `rs-kol-lebar`), jadi pembaca layar membaca setiap nilai
 * sekali.
 */
export function RingkasPonsel({ butir }: RingkasPonselProps) {
  return (
    <dl className="rs-ringkas-ponsel">
      {butir.map((b) => {
        const kelas = cx(b.penuh === true && "rs-ringkas-ponsel__penuh", b.kelas);
        const kelasNilai = cx(b.kelasNilai);
        return (
          <div key={b.label} className={kelas === "" ? undefined : kelas}>
            <dt>{b.label}</dt>
            <dd className={kelasNilai === "" ? undefined : kelasNilai}>{b.nilai}</dd>
          </div>
        );
      })}
    </dl>
  );
}
