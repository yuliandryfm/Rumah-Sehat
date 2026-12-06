"use client";

import { Alert, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienKatalog, type ButirKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import { formatRupiah, kelompokkan, teksLokasi, teksPeserta } from "../../lib/katalog/model.ts";
import { ruteBuatPesanan } from "../../lib/pesanan/model.ts";

export interface KatalogKorporatProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKatalog;
  readonly arahkan?: (url: string) => void;
}

/**
 * Katalog layanan korporat (US-1905, wireframe K01): paket per jenis dan rekanan pelaksana dengan isi paket,
 * lokasi, dan harga satu angka per peserta (KEPUTUSAN-736, mengganti KEPUTUSAN-575). Harga dihitung server (AB-80) dan tidak pernah dihitung ulang di
 * layar; margin dan harga rekanan tidak ada di data (AB-13). Pajak tampil terpisah di ringkasan pesanan
 * (US-1906), bukan di sini. Paket yang dihapus dan rekanan yang tidak aktif tidak dikirim server, jadi tidak
 * ada di layar (AC3). Perusahaan yang belum Aktif dijawab server 403 dan ditampilkan sebagai layar akses.
 */
export function KatalogKorporat({ csrfToken, klien, arahkan }: KatalogKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienKatalog(csrfToken), [klien, csrfToken]);
  const [butir, setButir] = useState<readonly ButirKatalog[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const h = await api.daftar();
      if (h.ok) setButir(h.data);
      else setGalat(h);
    })();
  }, [api]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kelompok = butir === null ? [] : kelompokkan(butir);
  return (
    <>
      <div className="kp-baris">
        <h1>Katalog layanan</h1>
      </div>
      <p className="kp-kecil">
        Harga per peserta dalam Rupiah. Pesanan dengan peserta kurang dari minimum ditagih sebanyak peserta minimum. Pajak
        ditampilkan terpisah di ringkasan pesanan.
      </p>
      {galat === null ? null : <Alert variant="danger" title="Katalog tidak dapat dimuat">{galat.pesan}</Alert>}
      {butir === null && galat === null ? <Skeleton lines={4} /> : null}
      {butir !== null && kelompok.length === 0 ? (
        <Alert variant="info" title="Belum ada paket yang tersedia">
          Paket akan tampil di sini setelah layanan dan harganya siap.
        </Alert>
      ) : null}
      {kelompok.map((k) => (
        <section key={k.kunci} aria-labelledby={`jenis-${k.kunci}`} className="kp-tabel-bungkus">
          <table className="kp-tabel">
            <caption id={`jenis-${k.kunci}`}>{k.label}</caption>
            <thead>
              <tr>
                <th scope="col">Paket</th>
                <th scope="col">Isi paket</th>
                <th scope="col">Rekanan dan lokasi</th>
                <th scope="col">Harga per peserta</th>
                <th scope="col">Kapasitas</th>
                <th scope="col">Aksi</th>
              </tr>
            </thead>
            <tbody>
              {k.butir.map((b) => (
                <tr key={b.catalog_item_id}>
                  <td>{b.service_name}</td>
                  <td>{b.service_description ?? "-"}</td>
                  <td>{teksLokasi(b)}</td>
                  <td>{formatRupiah(b.unit_price_idr)}</td>
                  <td>{teksPeserta(b)}</td>
                  <td>
                    <Link href={ruteBuatPesanan(b.catalog_item_id)} aria-label={`Pesan ${b.service_name} di ${b.partner_name}`}>
                      Pesan
                    </Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      ))}
    </>
  );
}
