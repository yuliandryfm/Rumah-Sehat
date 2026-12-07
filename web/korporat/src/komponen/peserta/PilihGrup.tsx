"use client";

import { Alert, Button, Icon } from "@rs/ui";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { GRUP_MAKS_PER_PESERTA } from "../../lib/grup/klien.ts";
import { GRUP_TAMPIL_MAKS, type SemuaGrup } from "./useSemuaGrup.ts";

export interface PilihGrupProps {
  readonly semua: SemuaGrup;
  readonly dipilih: readonly string[];
  readonly ubah: (ids: readonly string[]) => void;
  readonly nonaktif?: boolean;
}

/**
 * Pemilih grup pada formulir peserta (CR-051 P3, US-1919; tinjauan visual P3): satu wadah berbentuk isian berisi butir
 * grup terpilih dan pemicu "Pilih grup"; daftar terbuka sebagai popover tepat di bawah wadah dengan pencarian dan jumlah
 * anggota di kanan. Escape menutup dan mengembalikan fokus ke pemicu; pemicu membawa `aria-expanded` dan `aria-controls`.
 * Satu peserta boleh masuk beberapa grup, paling banyak 50 (batas server). Gagal memuat grup tampil sebagai galat dengan
 * "Coba lagi", bukan sebagai "belum ada grup". Pemilihan hanya di memori formulir.
 */
export function PilihGrup({ semua, dipilih, ubah, nonaktif = false }: PilihGrupProps) {
  const { grup, gagal, terpotong, muatUlang } = semua;
  const [terbuka, setTerbuka] = useState(false);
  const [cari, setCari] = useState("");
  const idDaftar = useId();
  const idCari = useId();
  const pemicu = useRef<HTMLButtonElement>(null);
  const wadah = useRef<HTMLDivElement>(null);
  const penuh = dipilih.length >= GRUP_MAKS_PER_PESERTA;
  const namaDari = (id: string): string => grup?.find((g) => g.corporate_participant_group_id === id)?.name ?? "Grup";
  const alih = (id: string, centang: boolean) => {
    ubah(centang ? [...dipilih, id] : dipilih.filter((x) => x !== id));
  };
  const tampil = useMemo(() => {
    const k = cari.trim().toLowerCase();
    return (grup ?? []).filter((g) => k === "" || g.name.toLowerCase().includes(k));
  }, [grup, cari]);

  useEffect(() => {
    if (!terbuka) return undefined;
    const luar = (e: MouseEvent) => {
      if (wadah.current !== null && e.target instanceof Node && !wadah.current.contains(e.target)) setTerbuka(false);
    };
    document.addEventListener("mousedown", luar);
    return () => {
      document.removeEventListener("mousedown", luar);
    };
  }, [terbuka]);

  const tutup = () => {
    setTerbuka(false);
    setCari("");
    pemicu.current?.focus();
  };

  if (gagal !== null) {
    return (
      <div className="kp-pilih-grup">
        <p className="rs-field__label">Grup (opsional)</p>
        <Alert variant="danger" title="Daftar grup tidak dapat dimuat">
          {gagal.pesan}
          <span className="kp-alert-aksi">
            <Button variant="secondary" onClick={muatUlang}>
              Coba lagi
            </Button>
          </span>
        </Alert>
      </div>
    );
  }

  const kosong = grup !== null && grup.length === 0;
  return (
    <div
      className="kp-pilih-grup"
      ref={wadah}
      onKeyDown={(e) => {
        if (e.key === "Escape" && terbuka) {
          e.stopPropagation();
          tutup();
        }
      }}
    >
      <p className="rs-field__label" id={`${idDaftar}-label`}>
        Grup (opsional)
      </p>
      <div className="kp-pilih-grup__kotak">
        <div className="kp-pilih-grup__medan" role="group" aria-labelledby={`${idDaftar}-label`}>
          {dipilih.length === 0 ? null : (
            <ul className="kp-butir-daftar">
              {dipilih.map((id) => (
                <li key={id} className="kp-butir">
                  {namaDari(id)}
                  <button
                    type="button"
                    className="kp-butir__lepas"
                    aria-label={`Lepas grup ${namaDari(id)}`}
                    disabled={nonaktif}
                    onClick={() => {
                      alih(id, false);
                    }}
                  >
                    <Icon name="close" size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <button
            ref={pemicu}
            type="button"
            className="kp-pilih-grup__pemicu"
            aria-expanded={terbuka}
            aria-controls={idDaftar}
            disabled={nonaktif || grup === null || kosong}
            onClick={() => {
              setTerbuka((t) => !t);
            }}
          >
            <Icon name="add" size={16} />
            Pilih grup
          </button>
        </div>
        {terbuka && grup !== null ? (
          <div id={idDaftar} className="kp-popover" role="group" aria-label="Pilihan grup">
            <div className="kp-cari kp-cari--penuh kp-popover__cari">
              <Icon name="search" className="kp-cari__ikon" />
              <label htmlFor={idCari} className="rs-sr-only">
                Cari grup
              </label>
              <input
                id={idCari}
                type="search"
                className="rs-field__input kp-cari__isian"
                placeholder="Cari grup"
                autoComplete="off"
                autoFocus
                value={cari}
                onChange={(e) => {
                  setCari(e.target.value);
                }}
              />
            </div>
            <ul className="kp-popover__daftar">
              {tampil.map((g) => {
                const centang = dipilih.includes(g.corporate_participant_group_id);
                return (
                  <li key={g.corporate_participant_group_id}>
                    <label className="rs-check__row kp-popover__baris">
                      <input
                        type="checkbox"
                        className="rs-check__input"
                        checked={centang}
                        disabled={nonaktif || (penuh && !centang)}
                        onChange={(e) => {
                          alih(g.corporate_participant_group_id, e.target.checked);
                        }}
                      />
                      <span className="rs-check__label kp-item-grup__nama">{g.name}</span>
                      <span className="kp-item-grup__jumlah">{g.member_count} anggota</span>
                    </label>
                  </li>
                );
              })}
              {tampil.length === 0 ? <li className="kp-popover__kosong kp-tanpa-nilai">Tidak ada grup yang cocok.</li> : null}
            </ul>
          </div>
        ) : null}
      </div>
      <p className="kp-kecil kp-tanpa-nilai">
        {kosong
          ? "Belum ada grup. Buat grup lebih dulu di tab Grup."
          : `Karyawan boleh masuk beberapa grup, paling banyak ${String(GRUP_MAKS_PER_PESERTA)}.`}
        {terpotong ? ` Hanya ${String(GRUP_TAMPIL_MAKS)} grup pertama yang ditampilkan.` : ""}
      </p>
    </div>
  );
}
