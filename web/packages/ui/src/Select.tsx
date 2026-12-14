"use client";

import { useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { cx } from "./cx.ts";
import { Icon } from "./Icon.tsx";

export interface SelectOption {
  value: string;
  label: string;
}

export interface SelectProps {
  /** id tombol; hubungkan ke `<label htmlFor>` atau pakai `aria-label`. */
  id?: string;
  options: readonly SelectOption[];
  value: string;
  onChange: (value: string) => void;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  /** Tandai tidak valid (aria-invalid); pesan galatnya dirujuk lewat `aria-describedby`. */
  "aria-invalid"?: boolean;
  /** Menandai isian wajib (aria-required); validasi tetap tanggung jawab formulir. */
  required?: boolean;
  /** Bila diisi, nilai terpilih ikut dikirim formulir lewat `<input type="hidden">`. */
  name?: string;
  disabled?: boolean;
  className?: string;
}

/**
 * Pilihan tunggal bergaya aplikasi (pola select-only combobox WAI-ARIA APG): tombol `role="combobox"` + daftar
 * `role="listbox"`. Fokus tetap di tombol, opsi aktif lewat `aria-activedescendant`. Papan ketik: panah, Home/End,
 * Enter/Spasi memilih, Esc dan Tab menutup, ketik huruf melompat ke opsi. Sentuh: tiap opsi setinggi 44 px.
 */
export function Select({ id, options, value, onChange, disabled, className, name, required, ...aria }: SelectProps) {
  const auto = useId();
  const listId = `${auto}-list`;
  const [terbuka, setTerbuka] = useState(false);
  const [aktif, setAktif] = useState(0);
  const akar = useRef<HTMLDivElement>(null);
  const ketik = useRef({ teks: "", waktu: 0 });
  const terpilih = Math.max(
    0,
    options.findIndex((o) => o.value === value),
  );

  useEffect(() => {
    if (!terbuka) return;
    const luar = (e: PointerEvent) => {
      if (akar.current !== null && !akar.current.contains(e.target as Node)) setTerbuka(false);
    };
    document.addEventListener("pointerdown", luar);
    return () => {
      document.removeEventListener("pointerdown", luar);
    };
  }, [terbuka]);

  useEffect(() => {
    if (terbuka) {
      const el = document.getElementById(`${auto}-o${String(aktif)}`);
      if (el !== null && typeof el.scrollIntoView === "function") el.scrollIntoView({ block: "nearest" });
    }
  }, [terbuka, aktif, auto]);

  const buka = () => {
    setAktif(terpilih);
    setTerbuka(true);
  };
  const pilih = (i: number) => {
    const o = options[i];
    if (o !== undefined) onChange(o.value);
    setTerbuka(false);
  };
  const ke = (i: number) => {
    setAktif(Math.min(options.length - 1, Math.max(0, i)));
  };

  const tekan = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    switch (e.key) {
      case "ArrowDown":
      case "ArrowUp":
        e.preventDefault();
        if (!terbuka) buka();
        else ke(aktif + (e.key === "ArrowDown" ? 1 : -1));
        return;
      case "Home":
      case "End":
        if (!terbuka) return;
        e.preventDefault();
        ke(e.key === "Home" ? 0 : options.length - 1);
        return;
      case "Enter":
      case " ":
        e.preventDefault();
        if (terbuka) pilih(aktif);
        else buka();
        return;
      case "Escape":
        if (terbuka) {
          e.preventDefault();
          setTerbuka(false);
        }
        return;
      case "Tab":
        setTerbuka(false);
        return;
      default:
    }
    if (e.key.length === 1) {
      const sekarang = Date.now();
      const k = ketik.current;
      k.teks = (sekarang - k.waktu > 600 ? "" : k.teks) + e.key.toLowerCase();
      k.waktu = sekarang;
      const mulai = terbuka ? aktif : terpilih;
      const geser = k.teks.length === 1 ? 1 : 0;
      const cocok = options.map((_, n) => (n + mulai + geser) % options.length).find((n) => options[n]?.label.toLowerCase().startsWith(k.teks));
      if (cocok !== undefined) {
        if (terbuka) setAktif(cocok);
        else onChange(options[cocok]?.value ?? value);
      }
    }
  };

  return (
    <div ref={akar} className={cx("rs-select", className)}>
      {name === undefined ? null : <input type="hidden" name={name} value={value} disabled={disabled} />}
      <button
        type="button"
        id={id}
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={terbuka}
        aria-controls={listId}
        aria-activedescendant={terbuka ? `${auto}-o${String(aktif)}` : undefined}
        aria-label={aria["aria-label"]}
        aria-labelledby={aria["aria-labelledby"]}
        aria-describedby={aria["aria-describedby"]}
        aria-invalid={aria["aria-invalid"] === true ? true : undefined}
        aria-required={required === true ? true : undefined}
        disabled={disabled}
        className="rs-field__input rs-select__tombol"
        onClick={() => {
          if (terbuka) setTerbuka(false);
          else buka();
        }}
        onKeyDown={tekan}
        onBlur={() => {
          setTerbuka(false);
        }}
      >
        <span className="rs-select__teks">{options[terpilih]?.label ?? ""}</span>
        <span className="rs-select__panah" aria-hidden="true" data-terbuka={terbuka ? "ya" : "tidak"}>
          <Icon name="chevron_right" size={20} />
        </span>
      </button>
      {terbuka ? (
        <ul
          id={listId}
          role="listbox"
          className="rs-select__daftar"
          aria-label={aria["aria-label"]}
          aria-labelledby={aria["aria-labelledby"]}
          onMouseDown={(e) => {
            e.preventDefault(); // pertahankan fokus di tombol
          }}
        >
          {options.map((o, i) => (
            <li
              key={o.value}
              id={`${auto}-o${String(i)}`}
              role="option"
              aria-selected={o.value === value}
              data-aktif={i === aktif ? "ya" : undefined}
              className="rs-select__opsi"
              onMouseMove={() => {
                if (i !== aktif) setAktif(i);
              }}
              onClick={() => {
                pilih(i);
              }}
            >
              <span>{o.label}</span>
              {o.value === value ? <Icon name="check" size={20} /> : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
