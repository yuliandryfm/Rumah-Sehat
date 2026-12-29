"use client";

import { Alert, Button, TextField } from "@rs/ui";
import { useEffect, useId, useRef, useState } from "react";
import type { Gagal, KlienPemulihan } from "../../lib/pemulihan/klien.ts";
import {
  ALASAN_PEMULIHAN,
  BATAS_NAMA,
  ISIAN_CATAT_KOSONG,
  KANAL_PETUGAS,
  TEKS,
  URUTAN_ISIAN_CATAT,
  badanCatat,
  periksaCatat,
  type GalatCatat,
  type IsianCatat,
  type NamaIsianCatat,
} from "../../lib/pemulihan/model.ts";
import { GrupPilihan } from "./GrupPilihan.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface FormCatatPermintaanProps {
  readonly api: KlienPemulihan;
  readonly onBatal: () => void;
  /** Jawaban 202 seragam (tanpa membedakan akun, KEPUTUSAN-953). */
  readonly onDiterima: () => void;
}

const JUDUL = "Catat permintaan dari telepon/email";

/**
 * Formulir Layanan Pelanggan untuk permintaan pemulihan yang masuk lewat telepon atau email resmi (rancangan §3.4;
 * ADR-032 7.3). Nama penelepon belum diverifikasi. **Tanpa** isian kode, OTP, password, atau kode pemulihan, dan
 * pengingat larangan tampil tetap (W8). Isian hanya di memori komponen, tetap ada saat galat, dan tidak dicatat.
 */
export function FormCatatPermintaan({ api, onBatal, onDiterima }: FormCatatPermintaanProps) {
  const id = useId();
  const [isian, setIsian] = useState<IsianCatat>(ISIAN_CATAT_KOSONG);
  const [galat, setGalat] = useState<GalatCatat>({});
  const [galatUmum, setGalatUmum] = useState<Pick<Gagal, "status" | "pesan"> | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const judulRef = useRef<HTMLHeadingElement>(null);
  const formulir = useRef<HTMLFormElement>(null);

  useEffect(() => {
    judulRef.current?.focus();
  }, []);

  const ubah = <K extends NamaIsianCatat>(k: K, v: IsianCatat[K]) => {
    setIsian((l) => ({ ...l, [k]: v }));
  };

  const fokusGalat = (g: GalatCatat) => {
    const pertama = URUTAN_ISIAN_CATAT.find((k) => g[k] !== undefined);
    if (pertama !== undefined) formulir.current?.querySelector<HTMLElement>(`[data-isian="${pertama}"]:not(:disabled)`)?.focus();
  };

  const kirim = async () => {
    const g = periksaCatat(isian);
    setGalat(g);
    setGalatUmum(null);
    if (Object.keys(g).length > 0) {
      fokusGalat(g);
      return;
    }
    setSibuk(true);
    const h = await api.catat(badanCatat(isian));
    setSibuk(false);
    if (h.ok) {
      onDiterima();
      return;
    }
    const perIsian: GalatCatat = {};
    for (const k of URUTAN_ISIAN_CATAT) {
      const pesan = h.isian[k];
      if (pesan !== undefined) perIsian[k] = pesan;
    }
    setGalat(perIsian);
    setGalatUmum(h);
    fokusGalat(perIsian);
  };

  const idCatatan = `${id}-catatan`;
  const terangkanCatatan = [`${idCatatan}-hint`, galat.note === undefined ? null : `${idCatatan}-galat`].filter((x) => x !== null).join(" ");

  return (
    <section aria-labelledby={`${id}-judul`} className="bo-form">
      <h2 id={`${id}-judul`} ref={judulRef} tabIndex={-1}>
        {JUDUL}
      </h2>
      <Alert variant="warning" title={TEKS.larangan} />
      <form
        ref={formulir}
        noValidate
        className="bo-form"
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        <GrupPilihan
          legenda="Kanal"
          nama="channel"
          opsi={KANAL_PETUGAS}
          nilai={isian.channel}
          onUbah={(k) => { ubah("channel", k); }}
          galat={galat.channel}
        />
        <TextField
          data-isian="email"
          label="Email akun HR"
          type="email"
          autoComplete="off"
          maxLength={254}
          value={isian.email}
          error={galat.email ?? ""}
          onChange={(e) => { ubah("email", e.target.value); }}
        />
        <TextField
          data-isian="requester_name"
          label="Nama penelepon atau pengirim (belum diverifikasi)"
          autoComplete="off"
          maxLength={BATAS_NAMA}
          value={isian.requester_name}
          error={galat.requester_name ?? ""}
          onChange={(e) => { ubah("requester_name", e.target.value); }}
        />
        <GrupPilihan
          legenda="Alasan"
          nama="reason_code"
          opsi={ALASAN_PEMULIHAN}
          nilai={isian.reason_code}
          onUbah={(k) => { ubah("reason_code", k); }}
          galat={galat.reason_code}
        />
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idCatatan}>
            Catatan (opsional)
          </label>
          <textarea
            id={idCatatan}
            data-isian="note"
            className="rs-field__input bo-textarea"
            rows={3}
            value={isian.note}
            aria-invalid={galat.note === undefined ? undefined : true}
            aria-describedby={terangkanCatatan}
            onChange={(e) => { ubah("note", e.target.value); }}
          />
          <p id={`${idCatatan}-hint`} className="rs-field__hint">
            {TEKS.petunjukCatatan}
          </p>
          {galat.note === undefined ? null : (
            <p id={`${idCatatan}-galat`} className="rs-field__error">
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{galat.note}</span>
            </p>
          )}
        </div>
        {galatUmum === null ? null : (
          <Alert variant="danger" title="Permintaan belum tercatat">
            <PesanGalat galat={galatUmum} />
          </Alert>
        )}
        <div className="bo-aksi">
          <Button variant="secondary" onClick={onBatal}>
            Batal
          </Button>
          <Button type="submit" variant="primary" loading={sibuk}>
            Catat permintaan
          </Button>
        </div>
      </form>
    </section>
  );
}
