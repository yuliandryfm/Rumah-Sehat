"use client";

import { Alert, EmptyState, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienKatalog, type ButirKatalog, type Gagal, type KlienKatalog } from "../../lib/katalog/klien.ts";
import { gambarButir, useGambarKatalog } from "../../lib/katalog/gambar.ts";
import { kelompokkan } from "../../lib/katalog/model.ts";
import { ruteBuatPesanan } from "../../lib/pesanan/model.ts";
import { KartuPaket } from "./KartuPaket.tsx";
import { KepalaHero } from "../KepalaHero.tsx";

export interface KatalogKorporatProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKatalog;
  readonly arahkan?: (url: string) => void;
}

/**
 * Katalog layanan korporat (US-1905, wireframe K01): paket per jenis sebagai kartu gaya OTA ({@link KartuPaket}, permintaan
 * user 2026-12-07) dengan rekanan pelaksana dengan isi paket,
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

  const petaGambar = useGambarKatalog(api, butir);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kelompok = butir === null ? [] : kelompokkan(butir);
  return (
    <section aria-labelledby="judul-katalog" className="kp-halaman">
      <KepalaHero ilustrasi="pesanan">
        <PageHeader
          title="Katalog layanan"
          titleId="judul-katalog"
          description="Harga per peserta dalam Rupiah. Pesanan dengan peserta kurang dari minimum ditagih sebanyak peserta minimum. Pajak ditampilkan terpisah di ringkasan pesanan."
        />
      </KepalaHero>
      {galat === null ? null : <Alert variant="danger" title="Katalog tidak dapat dimuat">{galat.pesan}</Alert>}
      {butir === null && galat === null ? <Skeleton lines={4} /> : null}
      {butir !== null && galat === null && kelompok.length === 0 ? (
        <div className="kp-panel">
          <EmptyState
            title="Belum ada layanan yang tersedia"
            icon="storefront"
            description="Layanan akan tampil di sini setelah layanan dan harganya siap."
          />
        </div>
      ) : null}
      {kelompok.map((k) => (
        <section key={k.kunci} aria-labelledby={`jenis-${k.kunci}`} className="kp-kelompok">
          <h2 id={`jenis-${k.kunci}`}>{k.label}</h2>
          <ul className="kp-grid-paket">
            {k.butir.map((b) => (
              <li key={b.catalog_item_id}>
                <KartuPaket
                  butir={b}
                  imageUrl={gambarButir(petaGambar, b)}
                  aksi={
                    <Link
                      className="rs-btn rs-btn--primary kp-kartu-paket__aksi"
                      href={ruteBuatPesanan(b.catalog_item_id)}
                      prefetch={false}
                      aria-label={`Pilih layanan ${b.service_name} di ${b.partner_name}`}
                    >
                      Pilih layanan
                    </Link>
                  }
                />
              </li>
            ))}
          </ul>
        </section>
      ))}
    </section>
  );
}
