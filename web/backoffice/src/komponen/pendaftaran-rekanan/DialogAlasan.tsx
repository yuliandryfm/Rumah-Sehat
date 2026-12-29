"use client";

import { Alert, Button, Dialog } from "@rs/ui";
import { useEffect, useId, useState } from "react";
import { BATAS } from "../../lib/pendaftaran-rekanan/model.ts";
import type { GalatTampil } from "../../lib/sesi.ts";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DialogAlasanProps {
  readonly open: boolean;
  readonly judul: string;
  readonly keterangan: string;
  readonly labelAlasan: string;
  readonly labelAksi: string;
  readonly labelSibuk: string;
  readonly sibuk: boolean;
  /** Galat umum dari server (bukan galat isian); lewat `PesanGalat` supaya 401 menampilkan "Masuk lagi" (bo34). */
  readonly galat: GalatTampil | null;
  /** Galat isian alasan dari server. */
  readonly galatIsian: string | null;
  readonly onBatal: () => void;
  readonly onKirim: (alasan: string) => void;
}

/**
 * Dialog penolakan beralasan (US-205 AC2): alasan wajib 1-500 karakter, diperiksa di layar lalu di server. Tombol aksi
 * destruktif berlabel aksinya (DG §4); Escape tidak menutup selama permintaan berjalan.
 */
export function DialogAlasan({
  open,
  judul,
  keterangan,
  labelAlasan,
  labelAksi,
  labelSibuk,
  sibuk,
  galat,
  galatIsian,
  onBatal,
  onKirim,
}: DialogAlasanProps) {
  const id = useId();
  const [alasan, setAlasan] = useState("");
  const [galatLokal, setGalatLokal] = useState<string | null>(null);
  useEffect(() => {
    if (open) {
      setAlasan("");
      setGalatLokal(null);
    }
  }, [open]);
  const pesan = galatLokal ?? galatIsian;
  const kirim = () => {
    const a = alasan.trim();
    if (a === "") {
      setGalatLokal("Tulis alasan penolakan.");
      return;
    }
    onKirim(a);
  };
  return (
    <Dialog
      open={open}
      role="alertdialog"
      title={judul}
      description={keterangan}
      dismissible={!sibuk}
      onClose={onBatal}
      actions={
        <>
          <Button variant="secondary" type="button" disabled={sibuk} onClick={onBatal}>
            Batal
          </Button>
          <Button variant="destructive" type="button" loading={sibuk} loadingLabel={labelSibuk} onClick={kirim}>
            {labelAksi}
          </Button>
        </>
      }
    >
      {galat === null ? null : (
        <Alert variant="danger" title="Keputusan tidak tersimpan">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <div className="rs-field">
        <label className="rs-field__label" htmlFor={id}>
          {labelAlasan}
        </label>
        <textarea
          id={id}
          className="rs-field__input bo-textarea"
          maxLength={BATAS.decision_reason}
          rows={3}
          value={alasan}
          aria-invalid={pesan === null ? undefined : true}
          aria-describedby={pesan === null ? `${id}-bantu` : `${id}-galat`}
          onChange={(e) => {
            setAlasan(e.target.value);
            setGalatLokal(null);
          }}
        />
        {pesan === null ? (
          <p className="bo-bantu" id={`${id}-bantu`}>
            Paling banyak {BATAS.decision_reason} karakter.
          </p>
        ) : (
          <p className="rs-field__error" id={`${id}-galat`}>
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{pesan}</span>
          </p>
        )}
      </div>
    </Dialog>
  );
}
