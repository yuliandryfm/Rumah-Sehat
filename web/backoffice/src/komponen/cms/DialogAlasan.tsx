"use client";

import { Alert, Button } from "@rs/ui";
import { useEffect, useId, useRef, useState } from "react";
import type { Gagal } from "../../lib/cms/klien.ts";
import type { GalatTampil } from "../../lib/sesi.ts";
import { PesanGalat } from "../PesanGalat.tsx";

/** Galat pengiriman hapus yang ditampilkan di dalam dialog: galat server umum atau galat isian alasan. */
export interface GalatHapus {
  readonly umum: GalatTampil | null;
  readonly isian: string | null;
}

export const TANPA_GALAT_HAPUS: GalatHapus = { umum: null, isian: null };

/**
 * Pisahkan galat hapus (bo35): 422 dengan isian `delete_reason` = galat isian di bawah alasan; selain itu galat server
 * utuh (status, kode, pesan) untuk `PesanGalat`.
 */
export function pisahGalatHapus(h: Gagal): GalatHapus {
  const isian = h.status === 422 ? h.isian.find((e) => e.field === "delete_reason")?.message : undefined;
  return isian === undefined ? { umum: h, isian: null } : { umum: null, isian };
}

export interface DialogAlasanProps {
  readonly judul: string;
  readonly penjelasan: string;
  readonly labelAksi: string;
  readonly sibuk: boolean;
  /** Galat server pengiriman (bukan galat isian); lewat `PesanGalat` supaya 401 menampilkan "Masuk lagi" (bo35). */
  readonly galat?: GalatTampil | null;
  /** Judul Alert galat server di dalam dialog. */
  readonly judulGalat?: string;
  /** Galat isian alasan dari server (422 `delete_reason`), tampil di bawah isian alasan. */
  readonly galatIsian?: string | null;
  readonly onBatal: () => void;
  readonly onKirim: (alasan: string) => void;
}

/**
 * Dialog hapus dengan alasan wajib (`delete_reason`, ADR-003; wireframe C14). Alasan kosong ditolak di
 * sini dengan pesan; validasi sebenarnya (1-500 karakter) tetap di API. Galat server tampil di dalam dialog supaya
 * alasan yang sudah ditulis tidak hilang (bo35).
 */
export function DialogAlasan({ judul, penjelasan, labelAksi, sibuk, galat: galatServer = null, judulGalat = "Tindakan tidak tersimpan", galatIsian = null, onBatal, onKirim }: DialogAlasanProps) {
  const id = useId();
  const [alasan, setAlasan] = useState("");
  const [galatLokal, setGalatLokal] = useState<string | null>(null);
  // Galat isian server disembunyikan begitu alasan diubah, dan tampil lagi bila server mengirim galat isian baru.
  const [isianServerAktif, setIsianServerAktif] = useState(true);
  const ref = useRef<HTMLTextAreaElement>(null);
  useEffect(() => ref.current?.focus(), []);
  useEffect(() => {
    setIsianServerAktif(true);
  }, [galatIsian]);
  const galat = galatLokal ?? (isianServerAktif ? galatIsian : null);
  return (
    <div
      role="alertdialog"
      aria-modal="true"
      aria-labelledby={`${id}-j`}
      aria-describedby={`${id}-p`}
      className="bo-dialog"
      onKeyDown={(e) => {
        if (e.key === "Escape") onBatal();
      }}
    >
      <h2 id={`${id}-j`}>{judul}</h2>
      <p id={`${id}-p`}>{penjelasan}</p>
      {galatServer === null ? null : (
        <Alert variant="danger" title={judulGalat}>
          <PesanGalat galat={galatServer} />
        </Alert>
      )}
      <label htmlFor={`${id}-a`} className="rs-field__label">
        Alasan (wajib)
      </label>
      <textarea
        id={`${id}-a`}
        ref={ref}
        className="rs-field__input bo-textarea"
        rows={3}
        maxLength={500}
        value={alasan}
        aria-invalid={galat === null ? undefined : true}
        aria-describedby={galat === null ? undefined : `${id}-e`}
        onChange={(e) => {
          setAlasan(e.target.value);
          setGalatLokal(null);
          setIsianServerAktif(false);
        }}
      />
      {galat === null ? null : (
        <p id={`${id}-e`} className="rs-field__error">
          <span aria-hidden="true" className="rs-field__error-icon">
            !
          </span>
          <span>{galat}</span>
        </p>
      )}
      <div className="bo-aksi">
        <Button variant="secondary" onClick={onBatal}>
          Batal
        </Button>
        <Button
          variant="destructive"
          loading={sibuk}
          onClick={() => {
            const a = alasan.trim();
            if (a === "") {
              setGalatLokal("Alasan wajib diisi. Tulis alasan singkat, misalnya \"konten usang\".");
              return;
            }
            setGalatLokal(null);
            onKirim(a);
          }}
        >
          {labelAksi}
        </Button>
      </div>
    </div>
  );
}
