import { useId, type InputHTMLAttributes, type ReactNode } from "react";
import { cx } from "./cx.ts";

export interface RadioCardProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "id" | "title"> {
  /** Nama pilihan; menjadi nama aksesibel radio. */
  title: string;
  /** Keterangan; dibacakan sebagai deskripsi, bukan bagian nama. */
  description?: string;
}

/**
 * Pilihan radio berbentuk kartu (audit desain korporat #11): judul + keterangan, batas `border.control` (N1); terpilih
 * batas 2 px `primary` + titik, sehingga keadaan terpilih tidak hanya dibedakan warna (A1).
 */
export function RadioCard({ title, description, className, ...sisa }: RadioCardProps) {
  const id = useId();
  const adaKet = description !== undefined && description.length > 0;
  return (
    <label className={cx("rs-radio-card", className)} htmlFor={`${id}-r`}>
      <input
        {...sisa}
        id={`${id}-r`}
        type="radio"
        className="rs-radio-card__input"
        aria-labelledby={`${id}-j`}
        aria-describedby={adaKet ? `${id}-k` : undefined}
      />
      <span className="rs-radio-card__teks">
        <span id={`${id}-j`} className="rs-radio-card__judul">
          {title}
        </span>
        {adaKet ? (
          <span id={`${id}-k`} className="rs-radio-card__ket">
            {description}
          </span>
        ) : null}
      </span>
    </label>
  );
}

export interface RadioCardGroupProps {
  /** Judul grup (DG §4: grup radio diberi judul). */
  legend: string;
  /** Pesan galat untuk grup. */
  error?: string;
  children: ReactNode;
  className?: string;
}

/** Grup kartu radio dalam `fieldset` berjudul; galat tampil di bawah grup dengan ikon "!" dan teks. */
export function RadioCardGroup({ legend, error, children, className }: RadioCardGroupProps) {
  const id = useId();
  const adaGalat = error !== undefined && error.length > 0;
  return (
    <fieldset className={cx("rs-radio-group", className)} aria-describedby={adaGalat ? `${id}-g` : undefined}>
      <legend className="rs-radio-group__legend">{legend}</legend>
      <div className="rs-radio-group__pilihan">{children}</div>
      {adaGalat ? (
        <p id={`${id}-g`} className="rs-field__error" role="alert">
          <span aria-hidden="true" className="rs-field__error-icon">
            !
          </span>
          <span>{error}</span>
        </p>
      ) : null}
    </fieldset>
  );
}
