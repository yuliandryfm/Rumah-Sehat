import type { ReactNode } from "react";

export interface ButirRingkas {
  readonly label: string;
  readonly nilai: ReactNode;
  /** Butir mengambil satu baris penuh (nilai panjang: alamat, objek, email). */
  readonly penuh?: boolean;
}

/**
 * Isi kolom sekunder tabel di ponsel (pola tabel ringkas `@rs/ui/tabel-ringkas.css`, KEPUTUSAN-2220, TD-1501):
 * `dl` berlabel di bawah sel utama. Tersembunyi di desktop; di ponsel kolom aslinya yang disembunyikan (kelas
 * `rs-kol-lebar`), jadi pembaca layar membaca setiap nilai sekali.
 */
export function RingkasPonsel({ butir }: { readonly butir: readonly ButirRingkas[] }) {
  return (
    <dl className="rs-ringkas-ponsel">
      {butir.map((b) => (
        <div key={b.label} className={b.penuh === true ? "rs-ringkas-ponsel__penuh" : undefined}>
          <dt>{b.label}</dt>
          <dd>{b.nilai}</dd>
        </div>
      ))}
    </dl>
  );
}
