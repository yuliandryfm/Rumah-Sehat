"use client";

import { Alert, Button, TextField } from "@rs/ui";
import { useState } from "react";
import { periksaKartu, rapikanMasaBerlaku, rapikanNomorKartu, type GalatKartu, type IsianKartu } from "../../lib/tagihan/simulasi.ts";
import { RingkasNominal } from "./PanelMetodeSimulasi.tsx";

const KOSONG: IsianKartu = { nomor: "", nama: "", masaBerlaku: "", cvv: "" };

/**
 * Atribut setiap isian kartu SIMULASI: tanpa `name` (formulir tanpa `action` dan tanpa `name` tidak pernah
 * menyerialkan nilainya), isi-otomatis peramban dan pengelola kata sandi dimatikan supaya kartu asli tidak terisi.
 */
const ATRIBUT_ISIAN = {
  autoComplete: "off",
  autoCorrect: "off",
  autoCapitalize: "off",
  spellCheck: false,
  "data-1p-ignore": "true",
  "data-lpignore": "true",
  "data-form-type": "other",
} as const;

export interface KartuSimulasiProps {
  /** Nama metode seperti di daftar metode HR (nama tampilan tarif terkunci, TD-1820). */
  readonly namaMetode: string;
  readonly jumlahIdr: number;
  readonly batas: string;
  /** Dipanggil tanpa data kartu setelah format kartu sah; halaman lalu menampilkan pilihan hasil. */
  readonly onDiterima: () => void;
  /** Hanya untuk test: waktu acuan masa berlaku. */
  readonly sekarang?: () => Date;
}

/**
 * Formulir kartu kredit SIMULASI (T1, PCI). Di production data kartu HANYA diisi di halaman DOKU, tidak pernah di
 * aplikasi ini. Di sini: data kartu hanya ada di state komponen ini, diperiksa formatnya di peramban (Luhn, masa
 * berlaku, CVV), tidak dikirim ke BFF/backend, tidak disimpan (tanpa localStorage/sessionStorage), dan tidak dicatat.
 * Setelah sah, state dikosongkan dan halaman lanjut ke pilihan hasil pembayaran yang sudah ada.
 */
export function KartuSimulasi({ namaMetode, jumlahIdr, batas, onDiterima, sekarang = () => new Date() }: KartuSimulasiProps) {
  const [isian, setIsian] = useState<IsianKartu>(KOSONG);
  const [galat, setGalat] = useState<GalatKartu>({});

  const ubah = (kolom: keyof IsianKartu, nilai: string): void => {
    setIsian((s) => ({ ...s, [kolom]: nilai }));
  };

  const kirim = (): void => {
    const g = periksaKartu(isian, sekarang());
    if (Object.keys(g).length > 0) {
      setGalat(g);
      return;
    }
    setIsian(KOSONG);
    setGalat({});
    onDiterima();
  };

  return (
    <section aria-labelledby="judul-metode-simulasi" className="kp-panel kp-sim-metode">
      <h2 id="judul-metode-simulasi">Bayar dengan {namaMetode}</h2>
      <RingkasNominal jumlahIdr={jumlahIdr} batas={batas} />
      <Alert variant="danger" title="Simulasi: jangan masukkan kartu asli">
        Data kartu hanya diperiksa formatnya di peramban ini, tidak dikirim ke server, dan tidak disimpan. Pakai nomor contoh berformat sah 4111 1111 1111 1111,
        masa berlaku di masa depan, dan CVV 3 digit apa saja.
      </Alert>
      <form
        className="kp-sim-kartu"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          kirim();
        }}
        aria-label="Data kartu kredit simulasi"
      >
        <TextField
          {...ATRIBUT_ISIAN}
          label="Nomor kartu"
          inputMode="numeric"
          placeholder="0000 0000 0000 0000"
          maxLength={23}
          value={isian.nomor}
          onChange={(e) => {
            ubah("nomor", rapikanNomorKartu(e.target.value));
          }}
          {...(galat.nomor === undefined ? {} : { error: galat.nomor })}
        />
        <TextField
          {...ATRIBUT_ISIAN}
          label="Nama pada kartu"
          maxLength={60}
          value={isian.nama}
          onChange={(e) => {
            ubah("nama", e.target.value);
          }}
          {...(galat.nama === undefined ? {} : { error: galat.nama })}
        />
        <div className="kp-sim-kartu__baris">
          <TextField
            {...ATRIBUT_ISIAN}
            label="Masa berlaku (BB/TT)"
            inputMode="numeric"
            placeholder="BB/TT"
            maxLength={5}
            value={isian.masaBerlaku}
            onChange={(e) => {
              ubah("masaBerlaku", rapikanMasaBerlaku(e.target.value));
            }}
            {...(galat.masaBerlaku === undefined ? {} : { error: galat.masaBerlaku })}
          />
          <TextField
            {...ATRIBUT_ISIAN}
            label="CVV"
            inputMode="numeric"
            maxLength={4}
            value={isian.cvv}
            onChange={(e) => {
              ubah("cvv", e.target.value.replace(/\D/g, "").slice(0, 4));
            }}
            {...(galat.cvv === undefined ? {} : { error: galat.cvv })}
          />
        </div>
        <div className="kp-baris-aksi kp-sim-hasil">
          <Button type="submit">Lanjutkan (SIMULASI)</Button>
        </div>
      </form>
    </section>
  );
}
