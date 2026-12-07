import type { ReactNode, Ref } from "react";
import { cx } from "./cx.ts";

export interface PageHeaderProps {
  /** Judul halaman: satu-satunya `<h1>` di halaman. */
  title: ReactNode;
  /** Satu kalimat penjelas (`text.secondary`). */
  description?: ReactNode;
  /** Aksi di kanan, sejajar blok judul. Paling banyak satu tombol utama per layar (DG §4). */
  actions?: ReactNode;
  /** Badge status sebaris dengan judul (halaman detail). */
  badge?: ReactNode;
  titleId?: string;
  titleRef?: Ref<HTMLHeadingElement>;
  /** Judul dapat menerima fokus terprogram (mis. setelah pindah langkah). */
  titleFocusable?: boolean;
  className?: string;
}

/**
 * Kepala halaman (audit desain korporat #5): judul `titleLg`, kalimat penjelas, badge opsional, dan aksi di kanan.
 * Dirancang untuk dipakai ulang oleh dasbor Beranda yang akan datang (judul + tombol utama).
 */
export function PageHeader({ title, description, actions, badge, titleId, titleRef, titleFocusable = false, className }: PageHeaderProps) {
  return (
    <div className={cx("rs-page-header", className)}>
      <div className="rs-page-header__teks">
        <div className="rs-page-header__judul-baris">
          <h1 id={titleId} ref={titleRef} tabIndex={titleFocusable ? -1 : undefined} className="rs-page-header__judul">
            {title}
          </h1>
          {badge}
        </div>
        {description === undefined ? null : <p className="rs-page-header__deskripsi">{description}</p>}
      </div>
      {actions === undefined ? null : <div className="rs-page-header__aksi">{actions}</div>}
    </div>
  );
}
