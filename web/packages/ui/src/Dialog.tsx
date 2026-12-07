"use client";

import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { cx } from "./cx.ts";

export interface DialogProps {
  /** Dialog tampil. `false` = tidak dirender. */
  open: boolean;
  title: string;
  /** Teks penjelas (dihubungkan lewat `aria-describedby`). */
  description?: ReactNode;
  children?: ReactNode;
  /** Tombol di kaki dialog (kanan). Aksi destruktif memakai tombol destruktif berlabel aksinya (DG §4). */
  actions: ReactNode;
  /** Dipanggil saat pengguna menutup dengan Escape (bila `dismissible`). */
  onClose: () => void;
  /** `alertdialog` untuk konfirmasi yang menuntut jawaban (mis. destruktif). Bawaan `dialog`. */
  role?: "dialog" | "alertdialog";
  /** Escape menutup dialog. Matikan selama permintaan berjalan. Bawaan ya. */
  dismissible?: boolean;
  /** Elemen yang menerima fokus saat dibuka. Bawaan: panel dialog sendiri. */
  initialFocusRef?: RefObject<HTMLElement | null>;
  className?: string;
}

const BISA_FOKUS =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * Dialog web (DG §4 "Dialog": `elevation.3`, fokus berpindah ke dialog dan kembali ke pemicu saat ditutup; audit desain
 * korporat #13). Modal: latar redup 48% seperti dialog sesi (KEPUTUSAN-170), Tab berputar di dalam dialog, Escape
 * menutup bila `dismissible`. Klik di luar dialog tidak menutup (mencegah pembatalan tak sengaja).
 * Dirender lewat portal ke `document.body` (KEPUTUSAN-1486): latar redup selalu menutupi seluruh layar, termasuk kepala
 * dan navigasi, walau pemanggil berada di dalam konteks tumpukan (`z-index`) sendiri. Selama terbuka, semua anak
 * `body` lain diberi `inert` sehingga tidak dapat diklik atau difokus; dikembalikan saat ditutup.
 */
export function Dialog({ open, title, description, children, actions, onClose, role = "dialog", dismissible = true, initialFocusRef, className }: DialogProps) {
  const id = useId();
  const panel = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return undefined;
    const sebelumnya = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const lapisan = panel.current?.parentElement ?? null;
    const dibekukan: Element[] = [];
    for (const anak of Array.from(document.body.children)) {
      if (anak === lapisan || anak.hasAttribute("inert")) continue;
      anak.setAttribute("inert", "");
      dibekukan.push(anak);
    }
    (initialFocusRef?.current ?? panel.current)?.focus();
    return () => {
      for (const anak of dibekukan) anak.removeAttribute("inert");
      // Kembalikan fokus ke pemicu bila masih ada di halaman dan fokus tidak sudah dipindah pemanggil ke tempat lain.
      const aktif = document.activeElement;
      const fokusHilang = aktif === null || aktif === document.body || panel.current?.contains(aktif) === true;
      if (sebelumnya?.isConnected === true && fokusHilang) sebelumnya.focus();
    };
  }, [open, initialFocusRef]);

  if (!open || typeof document === "undefined") return null;

  const tekanTombol = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      if (dismissible) {
        e.stopPropagation();
        onClose();
      }
      return;
    }
    if (e.key !== "Tab" || panel.current === null) return;
    const daftar = Array.from(panel.current.querySelectorAll<HTMLElement>(BISA_FOKUS));
    const pertama = daftar[0];
    const terakhir = daftar[daftar.length - 1];
    if (pertama === undefined || terakhir === undefined) {
      e.preventDefault();
      return;
    }
    const aktif = document.activeElement;
    if (e.shiftKey && (aktif === pertama || aktif === panel.current)) {
      e.preventDefault();
      terakhir.focus();
    } else if (!e.shiftKey && aktif === terakhir) {
      e.preventDefault();
      pertama.focus();
    }
  };

  return createPortal(
    <div className="rs-dialog__scrim" role="presentation">
      <div
        ref={panel}
        role={role}
        aria-modal="true"
        aria-labelledby={`${id}-judul`}
        aria-describedby={description === undefined ? undefined : `${id}-isi`}
        tabIndex={-1}
        className={cx("rs-dialog", className)}
        onKeyDown={tekanTombol}
      >
        <h2 id={`${id}-judul`} className="rs-dialog__judul">
          {title}
        </h2>
        {description === undefined ? null : (
          <div id={`${id}-isi`} className="rs-dialog__isi">
            {description}
          </div>
        )}
        {children}
        <div className="rs-dialog__aksi">{actions}</div>
      </div>
    </div>,
    document.body,
  );
}
