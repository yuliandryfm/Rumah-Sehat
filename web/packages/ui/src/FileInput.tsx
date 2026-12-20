"use client";

import { useId, useRef } from "react";
import type { InputHTMLAttributes } from "react";
import { cx } from "./cx.ts";
import { Icon } from "./Icon.tsx";

export interface FileInputProps extends Omit<
  InputHTMLAttributes<HTMLInputElement>,
  "type" | "value" | "defaultValue" | "onChange" | "multiple" | "children" | "id" | "aria-invalid"
> {
  /** `id` input; dipakai `<label htmlFor>` milik pemanggil, jadi nama aksesibel tetap label isian. */
  id: string;
  /** Berkas yang sedang terpilih (dikendalikan pemanggil). `null` = belum ada berkas. */
  file: File | null;
  /** Dipanggil dengan berkas yang dipilih, atau `null` saat tombol Hapus ditekan. */
  onFileChange: (file: File | null) => void;
  /** Isian galat: batas merah 2 px dan `aria-invalid` (pesannya tetap ditulis pemanggil). */
  invalid?: boolean;
  /** Tampilkan tombol "Hapus" saat ada berkas terpilih. Bawaan `true`. */
  clearable?: boolean;
}

/** Ukuran berkas yang mudah dibaca (B, KB, MB; basis 1024 seperti batas NFR-SEC-08 "5 MB"/"10 MB"). */
export function formatUkuranBerkas(byte: number): string {
  if (byte < 1024) return `${String(byte)} B`;
  if (byte < 1024 * 1024) return `${String(Math.max(1, Math.round(byte / 1024)))} KB`;
  return `${(byte / (1024 * 1024)).toFixed(1).replace(".", ",")} MB`;
}

/**
 * Isian unggah berkas bergaya design system (DG §4 "Unggah berkas": tombol + nama berkas; TD-821), pengganti input
 * file bawaan peramban yang tombolnya "Choose File" berbahasa Inggris dan tidak bergaya.
 *
 * Input asli tetap ada, tersembunyi secara visual tetapi dapat difokus dan dibuka dengan Enter/Spasi, sehingga
 * `<label htmlFor>`, `aria-describedby`, dan pengujian `getByLabel(...).setInputFiles` pemanggil tetap berlaku. Tombol
 * yang terlihat hanya tiruan visual (`aria-hidden`) yang meneruskan klik ke input; cincin fokus input tampil di tombol
 * itu. Nama dan ukuran berkas terpilih dihubungkan ke input lewat `aria-describedby`. Isi berkas tidak dibaca di sini;
 * validasi jenis dan ukuran tetap milik pemanggil.
 */
export function FileInput({
  id,
  file,
  onFileChange,
  invalid = false,
  clearable = true,
  disabled,
  className,
  "aria-describedby": describedByLuar,
  ...sisa
}: FileInputProps) {
  const input = useRef<HTMLInputElement>(null);
  const statusId = `${useId()}-berkas`;
  const nonaktif = disabled === true;
  const describedBy = [describedByLuar, statusId].filter((x) => x !== undefined && x.length > 0).join(" ");
  return (
    <div
      className={cx("rs-file", className)}
      data-galat={invalid ? "ya" : undefined}
      data-nonaktif={nonaktif ? "ya" : undefined}
      data-terisi={file === null ? undefined : "ya"}
    >
      <input
        {...sisa}
        ref={input}
        id={id}
        type="file"
        className="rs-file__input"
        disabled={nonaktif}
        aria-invalid={invalid ? true : undefined}
        aria-describedby={describedBy}
        onChange={(e) => {
          onFileChange(e.target.files?.[0] ?? null);
          // Dikosongkan supaya memilih ulang berkas yang sama tetap memicu perubahan; berkasnya disimpan pemanggil.
          e.target.value = "";
        }}
      />
      <span
        className="rs-btn rs-btn--secondary rs-file__tombol"
        aria-hidden="true"
        onClick={() => {
          if (!nonaktif) input.current?.click();
        }}
      >
        {file === null ? "Pilih berkas" : "Ganti berkas"}
      </span>
      {/* Nama berkas dan tombol hapus satu kelompok: di layar sempit keduanya turun bersama ke bawah tombol pilih. */}
      <span className="rs-file__isi">
        <span id={statusId} className="rs-file__status">
          {file === null ? (
            <span className="rs-file__kosong">Belum ada berkas dipilih</span>
          ) : (
            <>
              <Icon name="description" size={20} className="rs-file__ikon" />
              <span className="rs-file__nama" title={file.name}>
                {file.name}
              </span>
              <span className="rs-file__ukuran">{formatUkuranBerkas(file.size)}</span>
            </>
          )}
        </span>
        {clearable && file !== null && !nonaktif ? (
          // Tombol ikon (40 x 40 px) supaya tetap satu baris dengan nama berkas di ponsel dan tidak tertukar dengan tombol
          // "Hapus" dokumen milik pemanggil (mis. kartu dokumen izin rekanan); nama aksesibel dan tooltip menyebut berkasnya.
          <button
            type="button"
            className="rs-btn rs-btn--text rs-file__hapus"
            aria-label={`Hapus berkas ${file.name}`}
            title="Hapus berkas terpilih"
            onClick={() => {
              onFileChange(null);
              input.current?.focus();
            }}
          >
            <Icon name="close" size={20} />
          </button>
        ) : null}
      </span>
    </div>
  );
}
