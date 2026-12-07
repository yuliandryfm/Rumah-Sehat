import type { ReactNode, TableHTMLAttributes } from "react";
import { cx } from "./cx.ts";

export interface DataTableProps extends Omit<TableHTMLAttributes<HTMLTableElement>, "children"> {
  /** Nama tabel untuk pembaca layar. Bawaan tersembunyi (`rs-sr-only`); tampil bila `captionVisible`. */
  caption?: ReactNode;
  captionVisible?: boolean;
  /** Wadah berpanel (latar putih, `elevation.1`). Bawaan ya; `false` untuk tabel di dalam panel lain. */
  framed?: boolean;
  wrapperClassName?: string;
  children: ReactNode;
}

/**
 * Tabel data web (DG §4 "Tabel (web)", audit desain korporat #8): kepala `bg.neutral` + `bodySm` 600 `text.secondary`
 * (K2), baris hover `bg.neutral`, gulir horizontal untuk tabel lebar (DG §8). Kolom angka dan uang memakai kelas
 * `rs-dt__num` (rata kanan, angka tabular) di `th` dan `td`; sel dua baris memakai {@link TwoLineCell}.
 */
export function DataTable({ caption, captionVisible = false, framed = true, wrapperClassName, className, children, ...sisa }: DataTableProps) {
  return (
    <div className={cx("rs-dt-wrap", framed && "rs-dt-wrap--panel", wrapperClassName)}>
      <table {...sisa} className={cx("rs-dt", className)}>
        {caption === undefined ? null : <caption className={captionVisible ? "rs-dt__caption" : "rs-sr-only"}>{caption}</caption>}
        {children}
      </table>
    </div>
  );
}

export interface TwoLineCellProps {
  /** Baris utama (judul, tebal). */
  primary: ReactNode;
  /** Keterangan 13 px `text.secondary` (K2). */
  secondary?: ReactNode;
}

/** Isi sel dua baris: judul + keterangan (mis. paket + rekanan). */
export function TwoLineCell({ primary, secondary }: TwoLineCellProps) {
  return (
    <>
      <span className="rs-dt__utama">{primary}</span>
      {secondary === undefined || secondary === null ? null : <span className="rs-dt__sub">{secondary}</span>}
    </>
  );
}
