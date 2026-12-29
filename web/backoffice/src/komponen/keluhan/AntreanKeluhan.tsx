"use client";

import { Alert, Badge, Button, Card, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { buatKlienKeluhan, type Gagal, type KlienKeluhan } from "../../lib/keluhan/klien.ts";
import {
  LABEL_KATEGORI,
  LABEL_STATUS,
  NADA_STATUS,
  URUTAN_STATUS,
  formatWib,
  type ItemKeluhan,
  type StatusTiket,
} from "../../lib/keluhan/model.ts";
import { LayarTanpaAksesKeluhan } from "./LayarTanpaAksesKeluhan.tsx";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface AntreanKeluhanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKeluhan;
}

/** Antrean keluhan pasien (US-1104 AC1): terlama dulu; bawaan semua yang belum Selesai. */
export function AntreanKeluhan({ csrfToken, klien }: AntreanKeluhanProps) {
  const api = useMemo(() => klien ?? buatKlienKeluhan(csrfToken), [klien, csrfToken]);
  const [status, setStatus] = useState<StatusTiket | "">("");
  const [item, setItem] = useState<readonly ItemKeluhan[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const idStatus = useId();
  /** Nomor permintaan terakhir: jawaban yang datang terlambat (filter sudah berganti) dibuang, bukan menimpa daftar. */
  const urutan = useRef(0);

  const muat = useCallback(
    async (filter: StatusTiket | "", cursor?: string) => {
      // Permintaan tanpa cursor (filter baru) membuka urutan baru; "muat lebih banyak" memakai urutan yang sedang berjalan.
      const nomor = cursor === undefined ? ++urutan.current : urutan.current;
      const h = await api.antrean(filter === "" ? undefined : filter, cursor);
      if (nomor !== urutan.current) return;
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) setItem(null);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  useEffect(() => {
    setItem(null);
    void muat(status);
  }, [muat, status]);

  if (galat?.status === 403) return <LayarTanpaAksesKeluhan />;

  return (
    <Halaman
      judul="Keluhan pasien"
      bantu={
        <>
          Urut dari yang paling lama berada di statusnya. Isi keluhan hanya terlihat di halaman tiket. Semua waktu dalam WIB.
        </>
      }
    >
      <div className="bo-filter-baris">
        <div className="rs-field bo-filter">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select
            id={idStatus}
            className="rs-field__input"
            value={status}
            onChange={(e) => { setStatus(e.target.value as StatusTiket | ""); }}
          >
            <option value="">Belum selesai</option>
            {URUTAN_STATUS.map((s) => (
              <option key={s} value={s}>
                {LABEL_STATUS[s]}
              </option>
            ))}
          </select>
        </div>
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat antrean" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Antrean kosong</h2>
          <p>Tidak ada tiket dengan status ini.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Antrean keluhan pasien</caption>
            <thead>
              <tr>
                <th scope="col">Nomor tiket</th>
                <th scope="col" className="rs-kol-lebar">
                  Kategori
                </th>
                <th scope="col">Status</th>
                <th scope="col" className="rs-kol-lebar">
                  Di status ini sejak (WIB)
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Dibuat (WIB)
                </th>
                <th scope="col">Aksi</th>
              </tr>
            </thead>
            <tbody>
              {item.map((t) => (
                <tr key={t.ticket_id}>
                  <th scope="row" className="rs-sel-utama">
                    <span>{t.ticket_number}</span>
                    <RingkasPonsel
                      butir={[
                        { label: "Kategori", nilai: LABEL_KATEGORI[t.category] ?? t.category, penuh: true },
                        { label: "Di status ini sejak", nilai: formatWib(t.status_changed_at), penuh: true },
                        { label: "Dibuat", nilai: formatWib(t.created_at), penuh: true },
                      ]}
                    />
                  </th>
                  <td className="rs-kol-lebar">{LABEL_KATEGORI[t.category] ?? t.category}</td>
                  <td>
                    <Badge tone={NADA_STATUS[t.status]}>{LABEL_STATUS[t.status]}</Badge>
                  </td>
                  <td className="rs-kol-lebar">{formatWib(t.status_changed_at)}</td>
                  <td className="rs-kol-lebar">{formatWib(t.created_at)}</td>
                  <td>
                    <Link href={`/keluhan/${t.ticket_id}`} className="rs-btn rs-btn--secondary">
                      Buka
                      <span className="bo-sr"> tiket {t.ticket_number}</span>
                    </Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {berikut === null ? null : (
            <Button variant="secondary" onClick={() => void muat(status, berikut)}>
              Muat lebih banyak
            </Button>
          )}
        </div>
      )}
    </Halaman>
  );
}
