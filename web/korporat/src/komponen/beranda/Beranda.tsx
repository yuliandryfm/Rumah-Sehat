"use client";

import { Alert, Badge, Button, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import { isiBeranda } from "../../lib/beranda/model.ts";
import { KODE_CSRF_DITOLAK, type Gagal } from "../../lib/hr/klien.ts";
import { buatKlienVerifikasi, type KlienVerifikasi, type Muatan } from "../../lib/verifikasi/klien.ts";
import { GalatAkses } from "../hr/GalatAkses.tsx";
import { Ilustrasi } from "../Ilustrasi.tsx";

const PESAN_BERANDA_UMUM = "Status perusahaan belum bisa ditampilkan. Muat ulang halaman atau coba lagi nanti.";

/** Pesan Beranda bahasa biasa; 403 (selain penolakan CSRF) dan 409 memakai pesan Beranda, bukan pesan halaman lain. */
function pesanGalat(g: Gagal): string {
  if ((g.status === 403 && g.kode !== KODE_CSRF_DITOLAK) || g.status === 409) return PESAN_BERANDA_UMUM;
  return g.pesan;
}

export interface BerandaProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienVerifikasi;
  readonly arahkan?: (url: string) => void;
}

/**
 * Beranda HR (CR-039, Q32): satu hal, yaitu status perusahaan dan satu tombol langkah berikutnya (bukan dasbor
 * angka). Sumber data satu-satunya `GET /v1/corporate/documents` (status, kelengkapan dokumen; 409 `3112` =
 * Aktif). Rincian status, dokumen, dan koreksi data tetap di `/verifikasi`, dicapai dari tombol ini. Tidak pernah
 * menampilkan data kesehatan peserta (BR-143). Otorisasi tetap di API (ADR-012).
 */
export function Beranda({ csrfToken, klien, arahkan }: BerandaProps) {
  const api = useMemo(() => klien ?? buatKlienVerifikasi(csrfToken), [klien, csrfToken]);
  const [muatan, setMuatan] = useState<Muatan | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);

  const muat = useCallback(async () => {
    setMemuat(true);
    const h = await api.muat();
    setMemuat(false);
    if (h.ok) {
      setMuatan(h.data);
      setGalat(null);
    } else {
      setGalat(h);
    }
  }, [api]);

  useEffect(() => {
    void muat();
  }, [muat]);

  // Hanya sesi berakhir/akun nonaktif (401) yang punya layar sendiri. 403 dan 409 dari endpoint ini tidak memakai
  // pesan halaman lain ("menu belum dapat dipakai", "dokumen tidak dapat diubah"): tampil sebagai galat Beranda.
  if (galat?.status === 401) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const isi = muatan === null ? null : isiBeranda(muatan);
  return (
    <section aria-labelledby="judul-beranda" className="kp-halaman">
      <PageHeader title="Beranda" titleId="judul-beranda" />
      {galat === null ? null : (
        <Alert variant="danger" title="Beranda belum bisa dimuat">
          <p>{pesanGalat(galat)}</p>
          <Button variant="secondary" loading={memuat} loadingLabel="Memuat..." onClick={() => void muat()}>
            Coba lagi
          </Button>
        </Alert>
      )}
      {muatan === null && galat === null ? <Skeleton lines={3} /> : null}
      {isi === null ? null : (
        // Arah B: status dan satu langkah berikutnya tampil sebagai pita hero dengan ilustrasi dekoratif (isi tetap).
        <div className="kp-hero kp-hero--beranda" data-ilustrasi="beranda">
          <div className="kp-beranda" data-status={isi.kunci}>
            <p className="kp-baris-status">
              <span className="kp-kecil">Status perusahaan</span>
              <Badge tone={isi.status.tone}>{isi.status.label}</Badge>
            </p>
            <h2>{isi.judul}</h2>
            {isi.kalimat.map((k) => (
              <p key={k}>{k}</p>
            ))}
            <p>
              <Link href={isi.tindakan.href} prefetch={false} className="rs-btn rs-btn--primary kp-aksi-utama">
                {isi.tindakan.label}
              </Link>
            </p>
          </div>
          <Ilustrasi jenis="beranda" />
        </div>
      )}
    </section>
  );
}
