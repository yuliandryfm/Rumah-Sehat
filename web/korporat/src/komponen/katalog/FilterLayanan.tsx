"use client";

import { Button } from "@rs/ui";
import { useId } from "react";
import type { ButirKatalog } from "../../lib/katalog/klien.ts";
import { SARINGAN_KOSONG, daftarJenis, daftarProvider, type SaringanLayanan } from "../../lib/katalog/model.ts";

/**
 * Saring layanan per provider dan per jenis layanan (CR-056, permintaan pemilik 2026-12-08). Dua kontrol dalam satu grup
 * berlabel; keduanya bisa dikombinasikan. Jumlah hasil diumumkan lewat `role="status"` (aria-live sopan). Penyaringan
 * dilakukan di klien: endpoint katalog tidak berpaginasi, jadi seluruh butir sudah ada.
 */
export function FilterLayanan({
  semua,
  nilai,
  ubah,
  jumlahHasil,
}: {
  readonly semua: readonly ButirKatalog[];
  readonly nilai: SaringanLayanan;
  readonly ubah: (s: SaringanLayanan) => void;
  readonly jumlahHasil: number;
}) {
  const id = useId();
  const provider = daftarProvider(semua);
  const jenis = daftarJenis(semua);
  const aktif = nilai.provider !== "" || nilai.jenis !== "";
  return (
    <div className="kp-filter-layanan" role="group" aria-label="Saring layanan">
      <div className="kp-filter-layanan__baris">
        <div className="kp-filter-layanan__kolom" role="group" aria-labelledby={`${id}-jenis`}>
          <span id={`${id}-jenis`} className="kp-filter-layanan__label">
            Jenis layanan
          </span>
          <div className="kp-filter-layanan__chip">
            {[{ kunci: "" as const, label: "Semua" }, ...jenis].map((j) => (
              <button
                key={j.kunci}
                type="button"
                className="kp-filter-layanan__tombol"
                aria-pressed={nilai.jenis === j.kunci}
                onClick={() => {
                  ubah({ ...nilai, jenis: j.kunci });
                }}
              >
                {j.label}
              </button>
            ))}
          </div>
        </div>
        <div className="kp-filter-layanan__kolom">
          <label htmlFor={`${id}-provider`} className="kp-filter-layanan__label">
            Provider
          </label>
          <select
            id={`${id}-provider`}
            className="rs-field__input kp-filter-layanan__pilih"
            value={nilai.provider}
            onChange={(e) => {
              ubah({ ...nilai, provider: e.target.value });
            }}
          >
            <option value="">Semua provider</option>
            {provider.map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </select>
        </div>
      </div>
      <p role="status" className="kp-filter-layanan__hasil">
        {jumlahHasil === 0 ? "Tidak ada layanan yang cocok." : `Menampilkan ${String(jumlahHasil)} dari ${String(semua.length)} layanan.`}
        {aktif && jumlahHasil > 0 ? (
          <>
            {" "}
            <Button
              variant="text"
              onClick={() => {
                ubah(SARINGAN_KOSONG);
              }}
            >
              Atur ulang filter
            </Button>
          </>
        ) : null}
      </p>
    </div>
  );
}
