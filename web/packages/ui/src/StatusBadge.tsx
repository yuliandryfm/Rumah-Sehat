import type { ReactNode } from "react";
import { Badge, type BadgeTone } from "./Badge.tsx";
import { cx } from "./cx.ts";

export interface StatusBadgeProps {
  tone: BadgeTone;
  /** Nama status persis (P3); selalu tampil sebagai teks bersama simbol nada (DG §5.6, A1). */
  label: string;
  /** Keterangan di bawah badge, mis. tanggal jatuh tempo (13 px, `text.secondary`). */
  detail?: ReactNode;
  className?: string;
}

/** Badge status dengan simbol + teks, opsional keterangan baris kedua (sel tabel dua baris). */
export function StatusBadge({ tone, label, detail, className }: StatusBadgeProps) {
  if (detail === undefined || detail === null) {
    return (
      <Badge tone={tone} className={className}>
        {label}
      </Badge>
    );
  }
  return (
    <span className={cx("rs-status", className)}>
      <Badge tone={tone}>{label}</Badge>
      <span className="rs-status__detail">{detail}</span>
    </span>
  );
}
