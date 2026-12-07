"use client";

import { Alert, Badge, Button, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienPesanan, type Gagal, type KlienPesanan, type RingkasanPesanan } from "../../lib/pesanan/klien.ts";
import { labelLokasi, labelStatusPesanan, rutePesanan, teksJumlahPeserta } from "../../lib/pesanan/model.ts";

export interface DaftarPesananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Daftar pesanan perusahaan (brief web korporat KR-25, CR-047 Paket 2): paket, rekanan, lokasi, jumlah peserta,
 * dan status pesanan (UP-80), terbaru dulu, dengan halaman berikutnya lewat "Muat lebih banyak". Kolom nomor pesanan,
 * tanggal pelaksanaan, status invoice, filter status, dan pencarian belum ada karena datanya belum ada (TD-351).
 * Perusahaan yang belum Aktif dijawab server 403 dan ditampilkan sebagai layar akses. Isolasi data perusahaan
 * ditegakkan API Rust (ADR-028), bukan layar ini.
 */
export function DaftarPesanan({ csrfToken, klien, arahkan }: DaftarPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [butir, setButir] = useState<readonly RingkasanPesanan[] | null>(null);
  const [lanjut, setLanjut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatLanjut, setGalatLanjut] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);

  useEffect(() => {
    void (async () => {
      const h = await api.daftar();
      if (h.ok) {
        setButir(h.data.items);
        setLanjut(h.data.hasMore ? h.data.nextCursor : null);
      } else setGalat(h);
    })();
  }, [api]);

  const muatLagi = async (): Promise<void> => {
    if (lanjut === null) return;
    setMemuat(true);
    setGalatLanjut(null);
    const h = await api.daftar(lanjut);
    setMemuat(false);
    if (h.ok) {
      setButir((lama) => [...(lama ?? []), ...h.data.items]);
      setLanjut(h.data.hasMore ? h.data.nextCursor : null);
    } else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatLanjut(h);
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  return (
    <>
      <div className="kp-baris">
        <h1>Pesanan</h1>
        <Link className="rs-btn rs-btn--primary" href="/katalog">
          Buat pesanan
        </Link>
      </div>
      {galat === null ? null : <Alert variant="danger" title="Daftar pesanan tidak dapat dimuat">{galat.pesan}</Alert>}
      {butir === null && galat === null ? <Skeleton lines={4} /> : null}
      {butir !== null && butir.length === 0 ? (
        <section aria-labelledby="judul-pesanan-kosong" className="kp-bagian">
          <h2 id="judul-pesanan-kosong">Belum ada pesanan</h2>
          <p>Pesanan layanan untuk karyawan Anda akan tampil di sini beserta statusnya.</p>
          <p>
            <Link href="/katalog">
              Lihat katalog
            </Link>
          </p>
        </section>
      ) : null}
      {butir !== null && butir.length > 0 ? (
        <div className="kp-tabel-bungkus">
          <table className="kp-tabel">
            <caption>Pesanan perusahaan Anda, terbaru di atas</caption>
            <thead>
              <tr>
                <th scope="col">Paket</th>
                <th scope="col">Rekanan</th>
                <th scope="col">Lokasi</th>
                <th scope="col">Jumlah peserta</th>
                <th scope="col">Status pesanan</th>
              </tr>
            </thead>
            <tbody>
              {butir.map((p) => {
                const s = labelStatusPesanan(p.status);
                return (
                  <tr key={p.corporate_order_id}>
                    <td>
                      <Link href={rutePesanan(p.corporate_order_id)}>{p.service_name}</Link>
                    </td>
                    <td>{p.partner_name}</td>
                    <td>{labelLokasi(p.location_kind)}</td>
                    <td>{teksJumlahPeserta(p.participant_count)}</td>
                    <td>
                      <Badge tone={s.tone}>{s.label}</Badge>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : null}
      {galatLanjut === null ? null : (
        <Alert variant="danger" title="Pesanan berikutnya tidak dapat dimuat">{galatLanjut.pesan}</Alert>
      )}
      {lanjut === null ? null : (
        <p className="kp-baris-aksi">
          <Button variant="secondary" onClick={() => void muatLagi()} disabled={memuat}>
            Muat lebih banyak
          </Button>
        </p>
      )}
    </>
  );
}
