"use client";

import { Badge, Checkbox, RadioCard, RadioCardGroup, TextField } from "@rs/ui";
import type { ReactNode } from "react";
import {
  BATAS,
  JENIS_REKANAN,
  labelJenis,
  labelSumber,
  SUMBER_SISTEM,
  ZONA_WAKTU,
  type GalatIsianForm,
  type IsianDataRekanan,
  type KolomTeks,
  type KolomTerkunci,
} from "../../lib/pendaftaran-rekanan/model.ts";

export interface BagianDataRekananProps {
  readonly isian: IsianDataRekanan;
  readonly galat: GalatIsianForm;
  readonly ubah: <K extends keyof IsianDataRekanan>(k: K, v: IsianDataRekanan[K]) => void;
  /** Awalan ID judul bagian (unik per halaman). */
  readonly idAwalan: string;
  /** Data yang tidak dapat diubah (sumber sistem rekanan yang pernah Aktif, KEPUTUSAN-1823/1832): ditampilkan sebagai nilai, bukan isian. */
  readonly terkunci?: ReadonlySet<KolomTerkunci>;
  /** Keterangan di bawah bagian identitas (mis. akibat perubahan nama badan pada dokumen izin). */
  readonly catatanIdentitas?: ReactNode;
  /** Keterangan di bawah pilihan zona waktu (mis. akibat perubahan zona pada jadwal). */
  readonly catatanZona?: ReactNode;
}

const KOSONG: ReadonlySet<KolomTerkunci> = new Set();

/** Nilai data yang terkunci: label, nilai, dan tanda "Terkunci" bertulisan (bukan hanya warna atau ikon). */
function NilaiTerkunci({ id, label, nilai, galat }: { readonly id: string; readonly label: string; readonly nilai: string; readonly galat?: string | undefined }) {
  return (
    <div className="bo-terkunci" role="group" aria-labelledby={`${id}-label`} aria-describedby={`${id}-ket`}>
      <div className="bo-terkunci__kepala">
        <span className="bo-terkunci__label" id={`${id}-label`}>
          {label}
        </span>
        <Badge tone="neutral">Terkunci</Badge>
      </div>
      <p className="bo-terkunci__nilai">{nilai}</p>
      <p className="bo-sub" id={`${id}-ket`}>
        Tidak dapat diubah setelah rekanan pernah Aktif.
      </p>
      {galat === undefined ? null : (
        <p className="rs-field__error">
          <span aria-hidden="true" className="rs-field__error-icon">
            !
          </span>
          <span>{galat}</span>
        </p>
      )}
    </div>
  );
}

/**
 * Tiga bagian data rekanan (identitas dan jenis, alamat dan zona waktu, sumber sistem) yang sama di formulir daftar
 * (US-205 AC1) dan ubah data (TD-656, KEPUTUSAN-1823), supaya label, urutan, dan aturan tampil tidak berbeda. Kolom
 * terkunci tampil sebagai nilai bertanda "Terkunci" di tempat yang sama, sehingga Verifikator tetap melihat data utuh.
 */
export function BagianDataRekanan({ isian, galat: gi, ubah, idAwalan, terkunci = KOSONG, catatanIdentitas, catatanZona }: BagianDataRekananProps) {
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
  const jenisTampil =
    isian.partner_type === "" ? "-" : isian.partner_type === "clinic" && isian.also_outlet ? `${labelJenis(isian.partner_type)} + outlet` : labelJenis(isian.partner_type);
  return (
    <>
      <section className="bo-bagian" aria-labelledby={`${idAwalan}-identitas`}>
        <h2 id={`${idAwalan}-identitas`}>Identitas rekanan</h2>
        <div className="bo-grid-2">
          {terkunci.has("legal_name") ? (
            <NilaiTerkunci id={`${idAwalan}-badan`} label="Nama badan usaha" nilai={isian.legal_name} galat={gi["legal_name"]} />
          ) : (
            teks("legal_name", "Nama badan usaha", "Sesuai dokumen izin usaha.")
          )}
          {teks("display_name", "Nama tampil", "Nama yang dilihat pasien dan HR perusahaan.")}
        </div>
        {terkunci.has("partner_type") ? (
          <NilaiTerkunci id={`${idAwalan}-jenis`} label="Jenis rekanan" nilai={jenisTampil} galat={gi["partner_type"] ?? gi["also_outlet"]} />
        ) : (
          <>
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
          </>
        )}
        {catatanIdentitas}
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
        {catatanZona}
      </section>

      <section className="bo-bagian" aria-labelledby={`${idAwalan}-sumber`}>
        <h2 id={`${idAwalan}-sumber`}>Sumber sistem</h2>
        {terkunci.has("system_source") ? (
          <NilaiTerkunci id={`${idAwalan}-sumber-nilai`} label="Data layanan rekanan berasal dari" nilai={labelSumber(isian.system_source)} galat={gi["system_source"]} />
        ) : (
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
        )}
      </section>
    </>
  );
}
