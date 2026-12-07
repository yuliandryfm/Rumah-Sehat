import { useId, type ReactNode } from "react";
import { cx } from "./cx.ts";
import { Icon, type IconName } from "./Icon.tsx";

export interface EmptyStateProps {
  title: string;
  /** Satu kalimat penjelasan. */
  description?: ReactNode;
  /** Satu aksi berikutnya (tombol atau tautan). */
  action?: ReactNode;
  icon?: IconName;
  /** Tingkat judul; bawaan 2 (di bawah `<h1>` kepala halaman). */
  headingLevel?: 2 | 3;
  titleId?: string;
  className?: string;
}

/** Keadaan kosong DG §5.2: lingkaran mint + ikon + judul + satu kalimat + satu aksi, di tengah wadahnya. */
export function EmptyState({ title, description, action, icon = "inbox", headingLevel = 2, titleId, className }: EmptyStateProps) {
  const idBawaan = useId();
  const id = titleId ?? `${idBawaan}-judul`;
  const Judul = headingLevel === 2 ? "h2" : "h3";
  return (
    <section aria-labelledby={id} className={cx("rs-empty", className)}>
      <span className="rs-empty__ikon">
        <Icon name={icon} size={28} />
      </span>
      <Judul id={id} className="rs-empty__judul">
        {title}
      </Judul>
      {description === undefined ? null : <p className="rs-empty__teks">{description}</p>}
      {action === undefined ? null : <div className="rs-empty__aksi">{action}</div>}
    </section>
  );
}
