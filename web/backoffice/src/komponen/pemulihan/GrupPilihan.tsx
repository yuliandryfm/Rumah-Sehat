"use client";

import { useId } from "react";

export interface OpsiPilihan<K extends string> {
  readonly kode: K;
  readonly label: string;
  /** Alasan tertulis bila opsi tidak tersedia (DG §4; K-14). Ada nilai = opsi nonaktif. */
  readonly alasanNonaktif?: string | null;
}

export interface GrupPilihanProps<K extends string> {
  readonly legenda: string;
  /** Nama isian (juga `data-isian`, dipakai untuk memindahkan fokus ke galat pertama, DG §5.3). */
  readonly nama: string;
  readonly opsi: readonly OpsiPilihan<K>[];
  readonly nilai: K | "";
  readonly onUbah: (k: K) => void;
  readonly galat?: string | undefined;
}

/**
 * Grup radio dengan `fieldset`/`legend` (DG §7.2). Galat dan alasan nonaktif berupa teks yang dihubungkan ke radio
 * lewat `aria-describedby` (tidak hanya warna, A1).
 */
export function GrupPilihan<K extends string>({ legenda, nama, opsi, nilai, onUbah, galat }: GrupPilihanProps<K>) {
  const id = useId();
  const idGalat = `${id}-galat`;
  return (
    <fieldset className="bo-fieldset">
      <legend>{legenda}</legend>
      {opsi.map((o) => {
        const nonaktif = typeof o.alasanNonaktif === "string";
        const idAlasan = `${id}-alasan-${o.kode}`;
        const terangkan = [nonaktif ? idAlasan : null, galat === undefined ? null : idGalat].filter((x) => x !== null).join(" ");
        return (
          <div key={o.kode}>
            <label className="bo-pilihan__baris">
              <input
                type="radio"
                name={`${id}-${nama}`}
                data-isian={nama}
                value={o.kode}
                checked={nilai === o.kode}
                disabled={nonaktif}
                aria-invalid={galat === undefined ? undefined : true}
                aria-describedby={terangkan === "" ? undefined : terangkan}
                onChange={() => { onUbah(o.kode); }}
              />
              <span>{o.label}</span>
            </label>
            {nonaktif ? (
              <p id={idAlasan} className="rs-field__hint">
                {o.alasanNonaktif}
              </p>
            ) : null}
          </div>
        );
      })}
      {galat === undefined ? null : (
        <p id={idGalat} className="rs-field__error">
          <span aria-hidden="true" className="rs-field__error-icon">
            !
          </span>
          <span>{galat}</span>
        </p>
      )}
    </fieldset>
  );
}
