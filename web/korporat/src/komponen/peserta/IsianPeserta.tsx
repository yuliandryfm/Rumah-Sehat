"use client";

import { useId } from "react";
import { Select, TextField } from "@rs/ui";
import { NAMA_BULAN, type GalatIsian, type IsianFormPeserta, type NamaIsian } from "../../lib/peserta/model.ts";

export interface IsianPesertaProps {
  readonly isian: IsianFormPeserta;
  readonly galat: GalatIsian;
  readonly ubah: (nama: NamaIsian, nilai: string) => void;
}

const galatDari = (g: GalatIsian, n: keyof GalatIsian) => (g[n] === undefined ? {} : { error: g[n] });

function PesanGalat({ id, pesan }: { readonly id: string; readonly pesan: string }) {
  return (
    <p id={id} className="rs-field__error">
      <span aria-hidden="true" className="rs-field__error-icon">
        !
      </span>
      <span>{pesan}</span>
    </p>
  );
}

/**
 * Isian satu peserta untuk tambah dan ubah (US-1918 AC3-AC4, KR-33): nama lengkap, email dan/atau nomor HP, tanggal
 * lahir, nomor induk karyawan opsional. NIK tidak tersedia sampai PT-66 (AC6, KEPUTUSAN-1428). Data orang lain, jadi
 * `autoComplete="off"`: peramban tidak menyarankan data HR sendiri. Label selalu tampil (DG §4); galat per isian
 * berasal dari pemeriksaan layar atau `errors[]` server dan tidak pernah menggemakan isi.
 *
 * Galat "isi email atau nomor HP" menandai kedua isian dan tampil sekali di bawah keduanya, menggantikan hint email.
 * Tanggal lahir berupa satu kelompok (`fieldset`): tanggal, bulan (pilihan nama bulan), tahun 4 angka, dengan satu
 * pesan galat untuk kelompok (KEPUTUSAN-1487). Ketiganya juga `autoComplete="off"`, bukan `bday-*`: `bday-*` akan
 * menyarankan tanggal lahir HR sendiri ke data karyawan lain.
 */
export function IsianPeserta({ isian, galat, ubah }: IsianPesertaProps) {
  const dasar = useId();
  const idKontak = `${dasar}-kontak`;
  const idTanggal = `${dasar}-tanggal`;
  const idPetunjukTanggal = `${dasar}-tanggal-petunjuk`;
  const kontak = galat.kontak;
  const tanggal = galat.birth_date;
  const tandaKontak = kontak === undefined ? {} : { invalid: true, "aria-describedby": idKontak };
  // Tanpa galat, tiga bagian tanggal merujuk petunjuk usia minimum (KEPUTUSAN-1786) supaya HR tahu sebelum menyimpan.
  const tandaTanggal =
    tanggal === undefined
      ? { "aria-describedby": idPetunjukTanggal }
      : { "aria-invalid": true as const, "aria-describedby": idTanggal };
  return (
    <>
      <TextField
        label="Nama lengkap"
        name="full_name"
        autoComplete="off"
        required
        value={isian.full_name}
        onChange={(e) => {
          ubah("full_name", e.target.value);
        }}
        {...galatDari(galat, "full_name")}
      />
      <div className="kp-kelompok-kontak">
        <TextField
          label="Email"
          name="email"
          type="email"
          inputMode="email"
          autoComplete="off"
          {...(kontak === undefined ? { hint: "Isi email, nomor HP, atau keduanya." } : {})}
          value={isian.email}
          onChange={(e) => {
            ubah("email", e.target.value);
          }}
          {...tandaKontak}
          {...galatDari(galat, "email")}
        />
        <TextField
          label="Nomor HP"
          name="phone"
          type="tel"
          inputMode="tel"
          autoComplete="off"
          hint="Diawali +62 atau 0, misalnya 081234567788."
          value={isian.phone}
          onChange={(e) => {
            ubah("phone", e.target.value);
          }}
          {...tandaKontak}
          {...galatDari(galat, "phone")}
        />
        {kontak === undefined ? null : <PesanGalat id={idKontak} pesan={kontak} />}
      </div>
      <fieldset className="kp-tanggal">
        <legend className="rs-field__label">Tanggal lahir</legend>
        <div className="kp-tanggal__bagian">
          <div className="kp-tanggal__isi kp-tanggal__isi--hari">
            <label className="kp-tanggal__label" htmlFor={`${dasar}-hari`}>
              Tanggal
            </label>
            <input
              id={`${dasar}-hari`}
              className="rs-field__input kp-angka"
              name="birth_day"
              inputMode="numeric"
              pattern="[0-9]*"
              maxLength={2}
              autoComplete="off"
              required
              value={isian.birth_day}
              onChange={(e) => {
                ubah("birth_day", e.target.value);
              }}
              {...tandaTanggal}
            />
          </div>
          <div className="kp-tanggal__isi kp-tanggal__isi--bulan">
            <label className="kp-tanggal__label" htmlFor={`${dasar}-bulan`}>
              Bulan
            </label>
            <Select
              id={`${dasar}-bulan`}
              className="kp-tanggal__bulan"
              name="birth_month"
              required
              value={isian.birth_month}
              options={[{ value: "", label: "Pilih bulan" }, ...NAMA_BULAN.map((nama, i) => ({ value: String(i + 1), label: nama }))]}
              onChange={(v) => {
                ubah("birth_month", v);
              }}
              {...tandaTanggal}
            />
          </div>
          <div className="kp-tanggal__isi kp-tanggal__isi--tahun">
            <label className="kp-tanggal__label" htmlFor={`${dasar}-tahun`}>
              Tahun
            </label>
            <input
              id={`${dasar}-tahun`}
              className="rs-field__input kp-angka"
              name="birth_year"
              inputMode="numeric"
              pattern="[0-9]*"
              maxLength={4}
              autoComplete="off"
              required
              value={isian.birth_year}
              onChange={(e) => {
                ubah("birth_year", e.target.value);
              }}
              {...tandaTanggal}
            />
          </div>
        </div>
        {tanggal === undefined ? (
          <p id={idPetunjukTanggal} className="rs-field__hint">
            Peserta harus berusia 18 tahun atau lebih.
          </p>
        ) : (
          <PesanGalat id={idTanggal} pesan={tanggal} />
        )}
      </fieldset>
      <TextField
        label="Nomor induk karyawan (opsional)"
        name="employee_number"
        autoComplete="off"
        hint="Huruf, angka, tanda hubung, titik, garis miring, atau garis bawah; paling banyak 50 karakter."
        value={isian.employee_number}
        onChange={(e) => {
          ubah("employee_number", e.target.value);
        }}
        {...galatDari(galat, "employee_number")}
      />
    </>
  );
}
