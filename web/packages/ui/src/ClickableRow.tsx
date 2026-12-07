"use client";

import type { ComponentPropsWithoutRef, MouseEvent } from "react";
import { cx } from "./cx.ts";
import { Icon } from "./Icon.tsx";

/** Atribut penanda tautan utama baris; klik di bagian lain baris meneruskan klik ke tautan ini. */
export const ATRIBUT_TAUTAN_BARIS = "data-row-link";

const INTERAKTIF = "a[href], button, input, select, textarea, label, summary, [role='button'], [role='link'], [contenteditable='true']";

/**
 * Menentukan apakah klik pada baris boleh diteruskan ke tautan utamanya. Klik tidak diteruskan bila: bukan tombol kiri
 * tanpa tombol pengubah (Ctrl/Cmd/Shift/Alt tetap memakai tautan aslinya, mis. buka di tab baru), sudah ditangani,
 * mengenai elemen interaktif lain di baris (tautan bersarang, tombol), atau pengguna sedang memilih teks di baris itu.
 */
export function bolehTeruskanKlikBaris(e: MouseEvent<HTMLTableRowElement>): boolean {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return false;
  const target = e.target;
  if (target instanceof Element && target.closest(INTERAKTIF) !== null) return false;
  const pilihan = typeof window === "undefined" ? null : window.getSelection();
  if (pilihan !== null && !pilihan.isCollapsed && pilihan.toString().trim() !== "" && pilihan.anchorNode !== null && e.currentTarget.contains(pilihan.anchorNode)) {
    return false;
  }
  return true;
}

export type ClickableRowProps = ComponentPropsWithoutRef<"tr">;

/**
 * Baris tabel yang seluruhnya dapat diklik ke halaman detail (permintaan user 2026-12-07 02:06 UTC). Peningkatan
 * progresif: tautan asli tetap ada di salah satu sel dan diberi atribut {@link ATRIBUT_TAUTAN_BARIS}; itulah jalur
 * keyboard dan pembaca layar. Baris sendiri tidak dapat difokus dan tidak berperan sebagai tautan (tidak ada tautan
 * ganda di pohon aksesibilitas). Klik di area kosong baris meneruskan `click()` ke tautan itu sehingga navigasi klien
 * (Next.js `Link`) tetap berjalan; lihat {@link bolehTeruskanKlikBaris} untuk klik yang tidak diteruskan.
 */
export function ClickableRow({ className, onClick, children, ...rest }: ClickableRowProps) {
  return (
    <tr
      {...rest}
      className={cx("rs-dt__baris-klik", className)}
      onClick={(e) => {
        onClick?.(e);
        if (!bolehTeruskanKlikBaris(e)) return;
        e.currentTarget.querySelector<HTMLAnchorElement>(`a[${ATRIBUT_TAUTAN_BARIS}]`)?.click();
      }}
    >
      {children}
    </tr>
  );
}

/** Sel penutup baris yang dapat diklik: chevron dekoratif. Pasangkan dengan {@link ChevronHeader} di `thead`. */
export function ChevronCell() {
  return (
    <td className="rs-dt__chevron">
      <Icon name="chevron_right" />
    </td>
  );
}

/** Kepala kolom chevron; teksnya hanya untuk pembaca layar supaya kepala kolom tidak kosong. */
export function ChevronHeader() {
  return (
    <th scope="col" className="rs-dt__chevron">
      <span className="rs-sr-only">Buka detail</span>
    </th>
  );
}
