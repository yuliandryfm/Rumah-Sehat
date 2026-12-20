"use client";

import { FileInput } from "@rs/ui";
import { useId } from "react";
import { BATAS_TEKS, sisaKarakter } from "../../lib/penyelesaian/model.ts";

export const JENIS_BUKTI = "application/pdf,image/jpeg,image/png";

export interface IsianTeksProps {
  readonly label: string;
  readonly nilai: string;
  readonly bantu: string;
  readonly galat: string | undefined;
  readonly onUbah: (v: string) => void;
}

/**
 * Teks bebas (ringkasan atau alasan) 1–1.000 karakter dengan penghitung sisa. Isinya disimpan terenkripsi di server
 * dan tidak pernah masuk log atau audit trail (US-1925 AC1, AC5).
 */
export function IsianTeks({ label, nilai, bantu, galat, onUbah }: IsianTeksProps) {
  const id = useId();
  const sisa = sisaKarakter(nilai);
  return (
    <div className="rs-field">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <textarea
        id={id}
        className="rs-field__input bo-textarea"
        rows={5}
        maxLength={BATAS_TEKS + 50}
        value={nilai}
        aria-invalid={galat === undefined ? undefined : true}
        aria-describedby={`${id}-bantu${galat === undefined ? "" : ` ${id}-galat`}`}
        onChange={(e) => { onUbah(e.target.value); }}
      />
      <p className="rs-field__hint" id={`${id}-bantu`}>
        {bantu} Sisa {sisa < 0 ? 0 : sisa} karakter.
      </p>
      {galat === undefined ? null : (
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

export interface IsianBuktiProps {
  readonly label: string;
  readonly galat: string | undefined;
  /** Berkas terpilih (ditampilkan nama dan ukurannya). */
  readonly berkas: File | null;
  readonly onPilih: (f: File | null) => void;
}

/** Berkas bukti penyelesaian (PDF/JPG/PNG), diunggah lewat slot bertanda tangan (ADR-018). */
export function IsianBukti({ label, galat, berkas, onPilih }: IsianBuktiProps) {
  const id = useId();
  return (
    <div className="rs-field">
      <label className="rs-field__label" htmlFor={id}>
        {label}
      </label>
      <FileInput
        id={id}
        file={berkas}
        accept={JENIS_BUKTI}
        invalid={galat !== undefined}
        aria-describedby={`${id}-hint${galat === undefined ? "" : ` ${id}-galat`}`}
        onFileChange={onPilih}
      />
      <p className="rs-field__hint" id={`${id}-hint`}>
        PDF, JPG, atau PNG, misalnya bukti transfer balik atau berita acara. Hanya Keuangan yang dapat membuka.
      </p>
      {galat === undefined ? null : (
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
