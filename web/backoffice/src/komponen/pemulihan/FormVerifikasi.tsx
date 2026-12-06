"use client";

import { Alert, Button, Checkbox, TextField } from "@rs/ui";
import { useEffect, useId, useReducer, useRef, useState } from "react";
import {
  BATAS_NAMA,
  ISIAN_VERIFIKASI_KOSONG,
  TEKS,
  URUTAN_ISIAN_VERIFIKASI,
  alasanNonaktifJ1,
  alasanNonaktifJ3,
  badanVerifikasi,
  jawabanKonfirmasi,
  periksaVerifikasi,
  type BadanVerifikasi,
  type DetailPemulihan,
  type GalatVerifikasi,
  type IsianVerifikasi,
  type NamaIsianVerifikasi,
} from "../../lib/pemulihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { GrupPilihan } from "./GrupPilihan.tsx";

export interface FormVerifikasiProps {
  readonly detail: DetailPemulihan;
  readonly jam: () => number;
  readonly sibuk: boolean;
  readonly onBatal: () => void;
  readonly onKirim: (badan: BadanVerifikasi) => void;
}

/** Batas `setTimeout` (2^31 - 1 ms); waktu J3 yang lebih jauh tidak dijadwalkan (halaman dimuat ulang lebih dulu). */
const BATAS_TIMER_MS = 2_147_483_647;

const HASIL = [
  { kode: "confirmed", label: "Berhasil" },
  { kode: "failed", label: "Gagal (tidak terjawab atau tidak cocok)" },
] as const;

/**
 * Formulir "Catat verifikasi" Layanan Pelanggan (rancangan §3.4, wireframe C15-2; ADR-032 7.3 J1, J2, J3). J1 memakai
 * satu jawaban Konfirmasi rekan; J3 telepon balik ke nomor kantor dari berkas (bukan nomor dari penelepon). Opsi
 * yang belum tersedia nonaktif dengan alasan tertulis (K-14); server tetap menegakkan `3117`–`3120`. **Tanpa** isian
 * kode, OTP, password, atau kode pemulihan; pengingat larangan tampil tetap (W8). Kotak tidak tercentang otomatis.
 */
export function FormVerifikasi({ detail: d, jam, sibuk, onBatal, onKirim }: FormVerifikasiProps) {
  const id = useId();
  const [isian, setIsian] = useState<IsianVerifikasi>(ISIAN_VERIFIKASI_KOSONG);
  const [galat, setGalat] = useState<GalatVerifikasi>({});
  const [, segarkan] = useReducer((n: number) => n + 1, 0);
  const judulRef = useRef<HTMLHeadingElement>(null);
  const formulir = useRef<HTMLFormElement>(null);
  const sekarang = jam();
  const alasanJ1 = alasanNonaktifJ1(d);
  const alasanJ3 = alasanNonaktifJ3(d, sekarang);
  const konfirmasi = jawabanKonfirmasi(d);

  useEffect(() => {
    judulRef.current?.focus();
  }, []);

  // J3 menjadi tersedia tepat pada `j3_available_at` tanpa memuat ulang detail (tanpa polling ke server).
  useEffect(() => {
    const sisa = Date.parse(d.j3_available_at) - jam();
    if (Number.isNaN(sisa) || sisa <= 0 || sisa > BATAS_TIMER_MS) return;
    const t = setTimeout(segarkan, sisa);
    return () => { clearTimeout(t); };
  }, [d.j3_available_at, jam]);

  const ubah = <K extends NamaIsianVerifikasi>(k: K, v: IsianVerifikasi[K]) => {
    setIsian((l) => ({ ...l, [k]: v }));
  };

  const kirim = () => {
    const g = periksaVerifikasi(isian, d, jam());
    setGalat(g);
    const pertama = URUTAN_ISIAN_VERIFIKASI.find((k) => g[k] !== undefined);
    if (pertama !== undefined) {
      formulir.current?.querySelector<HTMLElement>(`[data-isian="${pertama}"]:not(:disabled)`)?.focus();
      return;
    }
    onKirim(badanVerifikasi(isian));
  };

  const idCatatan = `${id}-catatan`;
  const terangkanCatatan = [`${idCatatan}-hint`, galat.catatan === undefined ? null : `${idCatatan}-galat`].filter((x) => x !== null).join(" ");
  const nomorKantor = typeof d.office_phone === "string" && d.office_phone !== "" ? d.office_phone : "-";

  return (
    <section aria-labelledby={`${id}-judul`} className="bo-form">
      <h3 id={`${id}-judul`} ref={judulRef} tabIndex={-1}>
        Catat verifikasi
      </h3>
      <form
        ref={formulir}
        noValidate
        className="bo-form"
        onSubmit={(e) => {
          e.preventDefault();
          kirim();
        }}
      >
        <GrupPilihan
          legenda="Jalur"
          nama="jalur"
          opsi={[
            { kode: "j1", label: "J1 Konfirmasi HR rekan", alasanNonaktif: alasanJ1 },
            { kode: "j3", label: "J3 Telepon balik ke nomor kantor", alasanNonaktif: alasanJ3 },
          ]}
          nilai={isian.jalur}
          onUbah={(k) => { ubah("jalur", k); }}
          galat={galat.jalur}
        />
        {isian.jalur === "j1" ? (
          <GrupPilihan
            legenda="Jawaban rekan"
            nama="peerResponseId"
            opsi={konfirmasi.map((p) => ({ kode: p.peer_response_id, label: `Konfirmasi · ${formatWib(p.created_at)} · ID ${p.peer_response_id}` }))}
            nilai={isian.peerResponseId}
            onUbah={(k) => { ubah("peerResponseId", k); }}
            galat={galat.peerResponseId}
          />
        ) : null}
        {isian.jalur === "j3" ? (
          <fieldset className="bo-fieldset">
            <legend>Telepon balik (J3)</legend>
            <dl className="bo-dl">
              <dt>Nomor kantor dari berkas (J3)</dt>
              <dd>{nomorKantor}</dd>
            </dl>
            <p className="rs-field__hint">Telepon nomor ini dari berkas perusahaan, bukan nomor yang diberikan penelepon.</p>
            <Checkbox
              data-isian="nomorDitelepon"
              label="Nomor kantor dari berkas perusahaan sudah ditelepon"
              checked={isian.nomorDitelepon}
              error={galat.nomorDitelepon ?? ""}
              onChange={(e) => { ubah("nomorDitelepon", e.target.checked); }}
            />
            <Checkbox
              data-isian="penerimaMembenarkan"
              label="Penerima telepon membenarkan permintaan (pemohon sendiri, atau menyambungkan Anda ke pemohon yang menyatakan sendiri mengajukannya)"
              checked={isian.penerimaMembenarkan}
              error={galat.penerimaMembenarkan ?? ""}
              onChange={(e) => { ubah("penerimaMembenarkan", e.target.checked); }}
            />
            <TextField
              data-isian="namaPenerima"
              label="Nama penerima telepon"
              autoComplete="off"
              maxLength={BATAS_NAMA}
              value={isian.namaPenerima}
              error={galat.namaPenerima ?? ""}
              onChange={(e) => { ubah("namaPenerima", e.target.value); }}
            />
          </fieldset>
        ) : null}
        <GrupPilihan legenda="Hasil" nama="hasil" opsi={HASIL} nilai={isian.hasil} onUbah={(k) => { ubah("hasil", k); }} galat={galat.hasil} />
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idCatatan}>
            Catatan (opsional)
          </label>
          <textarea
            id={idCatatan}
            data-isian="catatan"
            className="rs-field__input bo-textarea"
            rows={3}
            value={isian.catatan}
            aria-invalid={galat.catatan === undefined ? undefined : true}
            aria-describedby={terangkanCatatan}
            onChange={(e) => { ubah("catatan", e.target.value); }}
          />
          <p id={`${idCatatan}-hint`} className="rs-field__hint">
            {TEKS.petunjukCatatan}
          </p>
          {galat.catatan === undefined ? null : (
            <p id={`${idCatatan}-galat`} className="rs-field__error">
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{galat.catatan}</span>
            </p>
          )}
        </div>
        <Alert variant="warning" title={TEKS.larangan} />
        <div className="bo-aksi">
          <Button variant="secondary" onClick={onBatal}>
            Batal
          </Button>
          <Button type="submit" variant="primary" loading={sibuk}>
            Simpan verifikasi
          </Button>
        </div>
      </form>
    </section>
  );
}
