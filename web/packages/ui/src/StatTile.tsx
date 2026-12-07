import type { ReactNode } from "react";
import { cx } from "./cx.ts";
import { Icon, type IconName } from "./Icon.tsx";

export interface StatTileProps {
  /** Nama angka, mis. "Menunggu pembayaran". */
  label: string;
  /** Nilai utama (angka tabular). Hanya angka dari server; jangan dihitung dari satu halaman daftar. */
  value: ReactNode;
  /** Keterangan di bawah nilai. */
  detail?: ReactNode;
  /** Tautan atau aksi di kaki ubin. */
  footer?: ReactNode;
  icon?: IconName;
  className?: string;
}

/** Ubin angka untuk dasbor web (Beranda korporat yang akan datang): label, nilai besar, keterangan, aksi. */
export function StatTile({ label, value, detail, footer, icon, className }: StatTileProps) {
  return (
    <div className={cx("rs-stat", className)}>
      <p className="rs-stat__label">
        {icon === undefined ? null : <Icon name={icon} size={20} />}
        <span>{label}</span>
      </p>
      <p className="rs-stat__nilai">{value}</p>
      {detail === undefined ? null : <p className="rs-stat__detail">{detail}</p>}
      {footer === undefined ? null : <div className="rs-stat__kaki">{footer}</div>}
    </div>
  );
}
