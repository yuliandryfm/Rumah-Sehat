import { cx } from "./cx.ts";
import { Icon } from "./Icon.tsx";

export interface StepperProps {
  /** Nama langkah berurutan (unik). */
  steps: readonly string[];
  /** Indeks langkah sekarang (mulai 0); di luar rentang dibatasi ke langkah pertama/terakhir. */
  current: number;
  /** Nama daftar untuk pembaca layar. Bawaan "Langkah". */
  label?: string;
  className?: string;
}

export type StatusLangkah = "selesai" | "sekarang" | "berikutnya";

/** Status tiap langkah terhadap langkah sekarang (indeks dibatasi ke rentang yang ada). */
export function statusLangkah(jumlah: number, current: number): StatusLangkah[] {
  if (jumlah <= 0) return [];
  const sekarang = Math.min(Math.max(Math.trunc(Number.isFinite(current) ? current : 0), 0), jumlah - 1);
  return Array.from({ length: jumlah }, (_, i) => (i < sekarang ? "selesai" : i === sekarang ? "sekarang" : "berikutnya"));
}

const TEKS_STATUS: Record<StatusLangkah, string> = { selesai: "selesai", sekarang: "langkah sekarang", berikutnya: "belum" };

/**
 * Penanda langkah wizard (audit desain korporat #11, brief KR-22): nomor atau centang + nama langkah. Status dibedakan
 * juga oleh teks (A1): langkah sekarang `aria-current="step"`, dan setiap langkah membawa teks tersembunyi statusnya.
 */
export function Stepper({ steps, current, label = "Langkah", className }: StepperProps) {
  const status = statusLangkah(steps.length, current);
  return (
    <ol className={cx("rs-stepper", className)} aria-label={label}>
      {steps.map((s, i) => {
        const st = status[i] ?? "berikutnya";
        return (
          <li key={s} className="rs-stepper__langkah" data-status={st} aria-current={st === "sekarang" ? "step" : undefined}>
            <span className="rs-stepper__penanda" aria-hidden="true">
              {st === "selesai" ? <Icon name="check" size={16} /> : String(i + 1)}
            </span>
            <span className="rs-stepper__nama">{s}</span>
            <span className="rs-sr-only">{`, langkah ${String(i + 1)} dari ${String(steps.length)}, ${TEKS_STATUS[st]}`}</span>
          </li>
        );
      })}
    </ol>
  );
}
