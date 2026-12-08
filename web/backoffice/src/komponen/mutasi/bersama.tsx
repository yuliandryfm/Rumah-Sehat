"use client";

import { Badge } from "@rs/ui";
import { useId } from "react";
import type { Mutasi } from "../../lib/mutasi/klien.ts";
import { labelAlokasiMutasi, labelStatusCatatan, type Label } from "../../lib/mutasi/model.ts";

/** Deret badge status (warna + simbol + teks, bukan warna saja). */
export function Penanda({ label }: { readonly label: readonly (Label | null)[] }) {
  return (
    <div className="bo-penanda">
      {label.map((l) =>
        l === null ? null : (
          <Badge key={l.label} tone={l.tone}>
            {l.label}
          </Badge>
        ),
      )}
    </div>
  );
}

/** Status mutasi dan, bila Berlaku, penanda alokasinya. */
export function PenandaMutasi({ m }: { readonly m: Mutasi }) {
  return <Penanda label={[labelStatusCatatan(m.status), m.status === "effective" ? labelAlokasiMutasi(m.allocation_state) : null]} />;
}

export interface PilihAlasanProps<K extends string> {
  readonly label: string;
  readonly nilai: K | "";
  readonly pilihan: readonly { readonly kode: K; readonly label: string }[];
  readonly galat: string | null;
  readonly onUbah: (k: K | "") => void;
}

/** Pilihan kode alasan (label DRAF, TD-561) dengan galat terhubung lewat `aria-describedby`. */
export function PilihAlasan<K extends string>({ label, nilai, pilihan, galat, onUbah }: PilihAlasanProps<K>) {
  const id = useId();
  return (
    <div className="rs-field">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <select
        id={id}
        className="rs-field__input"
        value={nilai}
        aria-invalid={galat === null ? undefined : true}
        {...(galat === null ? {} : { "aria-describedby": `${id}-galat` })}
        onChange={(e) => { onUbah(e.target.value as K | ""); }}
      >
        <option value="">Pilih alasan</option>
        {pilihan.map((a) => (
          <option key={a.kode} value={a.kode}>
            {a.label}
          </option>
        ))}
      </select>
      <p className="rs-field__hint">Label alasan DRAF, menunggu tinjauan Keuangan.</p>
      {galat === null ? null : (
        <p className="rs-field__error" id={`${id}-galat`}>
          <span aria-hidden="true" className="rs-field__error-icon">
            !
          </span>
          <span>{galat}</span>
        </p>
      )}
    </div>
  );
}

/** Rekening disamarkan: hanya 4 digit terakhir (nomor lengkap tidak pernah dikirim ke browser). */
export function rekening(bank: string, last4: string): string {
  return `${bank} •••• ${last4}`;
}
