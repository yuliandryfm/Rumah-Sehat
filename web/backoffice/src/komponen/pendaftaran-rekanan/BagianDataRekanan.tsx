"use client";

import { Checkbox, RadioCard, RadioCardGroup, TextField } from "@rs/ui";
import {
  BATAS,
  JENIS_REKANAN,
  SUMBER_SISTEM,
  ZONA_WAKTU,
  type GalatIsianForm,
  type IsianDataRekanan,
  type KolomTeks,
} from "../../lib/pendaftaran-rekanan/model.ts";

export interface BagianDataRekananProps {
  readonly isian: IsianDataRekanan;
  readonly galat: GalatIsianForm;
  readonly ubah: <K extends keyof IsianDataRekanan>(k: K, v: IsianDataRekanan[K]) => void;
  /** Awalan ID judul bagian (unik per halaman). */
  readonly idAwalan: string;
}

/**
 * Tiga bagian data rekanan (identitas dan jenis, alamat dan zona waktu, sumber sistem) yang sama di formulir daftar
 * (US-205 AC1) dan ubah data pendaftaran (TD-656), supaya label, urutan, dan aturan tampil tidak berbeda.
 */
export function BagianDataRekanan({ isian, galat: gi, ubah, idAwalan }: BagianDataRekananProps) {
  const teks = (k: KolomTeks, label: string, hint?: string) => (
    <TextField
      label={label}
      name={k}
      autoComplete="off"
      maxLength={BATAS[k]}
      value={isian[k]}
      onChange={(e) => { ubah(k, e.target.value); }}
      {...(hint === undefined ? {} : { hint })}
      {...(gi[k] === undefined ? {} : { error: gi[k] })}
    />
  );
  return (
    <>
      <section className="bo-bagian" aria-labelledby={`${idAwalan}-identitas`}>
        <h2 id={`${idAwalan}-identitas`}>Identitas rekanan</h2>
        <div className="bo-grid-2">
          {teks("legal_name", "Nama badan usaha", "Sesuai dokumen izin usaha.")}
          {teks("display_name", "Nama tampil", "Nama yang dilihat pasien dan HR perusahaan.")}
        </div>
        <RadioCardGroup legend="Jenis rekanan" {...(gi["partner_type"] === undefined ? {} : { error: gi["partner_type"] })}>
          {JENIS_REKANAN.map((j) => (
            <RadioCard
              key={j.nilai}
              name="partner_type"
              value={j.nilai}
              title={j.label}
              description={j.ket}
              checked={isian.partner_type === j.nilai}
              onChange={() => {
                ubah("partner_type", j.nilai);
                if (j.nilai !== "clinic") ubah("also_outlet", false);
              }}
            />
          ))}
        </RadioCardGroup>
        {isian.partner_type === "clinic" ? (
          <Checkbox
            label="Klinik ini juga menjual obat bebas atau produk kesehatan (sekaligus outlet)"
            checked={isian.also_outlet}
            onChange={(e) => { ubah("also_outlet", e.target.checked); }}
            {...(gi["also_outlet"] === undefined ? {} : { error: gi["also_outlet"] })}
          />
        ) : null}
      </section>

      <section className="bo-bagian" aria-labelledby={`${idAwalan}-alamat`}>
        <h2 id={`${idAwalan}-alamat`}>Alamat dan zona waktu</h2>
        {teks("address_line", "Alamat usaha")}
        <div className="bo-grid-2">
          {teks("province_name", "Provinsi")}
          {teks("city_name", "Kota/kabupaten")}
        </div>
        <div className="bo-grid-2">{teks("postal_code", "Kode pos (opsional)")}</div>
        <RadioCardGroup legend="Zona waktu usaha" className="bo-pilihan-3" {...(gi["time_zone"] === undefined ? {} : { error: gi["time_zone"] })}>
          {ZONA_WAKTU.map((z) => (
            <RadioCard
              key={z.nilai}
              name="time_zone"
              value={z.nilai}
              title={z.label}
              description={z.ket}
              checked={isian.time_zone === z.nilai}
              onChange={() => { ubah("time_zone", z.nilai); }}
            />
          ))}
        </RadioCardGroup>
      </section>

      <section className="bo-bagian" aria-labelledby={`${idAwalan}-sumber`}>
        <h2 id={`${idAwalan}-sumber`}>Sumber sistem</h2>
        <RadioCardGroup legend="Data layanan rekanan berasal dari" {...(gi["system_source"] === undefined ? {} : { error: gi["system_source"] })}>
          {SUMBER_SISTEM.map((s) => (
            <RadioCard
              key={s.nilai}
              name="system_source"
              value={s.nilai}
              title={s.label}
              description={s.ket}
              checked={isian.system_source === s.nilai}
              onChange={() => { ubah("system_source", s.nilai); }}
            />
          ))}
        </RadioCardGroup>
      </section>
    </>
  );
}
