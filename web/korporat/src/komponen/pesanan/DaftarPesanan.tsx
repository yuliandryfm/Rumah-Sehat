"use client";

import { Alert, Button, ChevronCell, ChevronHeader, ClickableRow, DataTable, EmptyState, Icon, PageHeader, Skeleton, StatusBadge, TwoLineCell } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienPesanan, type Gagal, type KlienPesanan, type RingkasanPesanan } from "../../lib/pesanan/klien.ts";
import { RUTE_BUAT_PESANAN, labelLokasi, labelStatusPesanan, nomorPesanan, rutePesanan, teksJumlahPeserta } from "../../lib/pesanan/model.ts";
import { KepalaHero } from "../KepalaHero.tsx";
import { SelPelaksanaan } from "./SelPelaksanaan.tsx";

export interface DaftarPesananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Daftar pesanan perusahaan (brief web korporat KR-25, CR-047 Paket 2): nomor pesanan `PK-YYMMDD-XXXXXX` (TD-573,
 * KEPUTUSAN-1883; tautan baris seperti mockup pesanan), paket, rekanan, pelaksanaan (jadwal berlaku di zona lokasi,
 * TD-351), lokasi, jumlah peserta, dan status pesanan (UP-80), terbaru dulu, dengan halaman berikutnya lewat "Muat lebih
 * banyak". Status invoice, filter status, dan pencarian belum ada (TD-351, TD-501). Ponsel (<600 px, TD-853): kolom selain
 * layanan disembunyikan; nomor, pelaksanaan, status, peserta, dan lokasi tampil di bawah nama layanan tanpa gulir samping.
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
    <section aria-labelledby="judul-pesanan" className="kp-halaman">
      <KepalaHero ilustrasi="pesanan">
        <PageHeader
          title="Pesanan"
          titleId="judul-pesanan"
          description="Pantau pesanan layanan kesehatan untuk karyawan, mulai dari pembayaran sampai pelaksanaan."
          actions={
            <Link className="rs-btn rs-btn--primary" href={RUTE_BUAT_PESANAN} prefetch={false}>
              <Icon name="add" />
              Buat pesanan
            </Link>
          }
        />
      </KepalaHero>
      {galat === null ? null : <Alert variant="danger" title="Daftar pesanan tidak dapat dimuat">{galat.pesan}</Alert>}
      {butir === null && galat === null ? <Skeleton lines={4} /> : null}
      {butir !== null && butir.length === 0 ? (
        <div className="kp-panel">
          <EmptyState
            title="Belum ada pesanan"
            titleId="judul-pesanan-kosong"
            icon="receipt_long"
            description="Pesanan layanan untuk karyawan Anda akan tampil di sini beserta statusnya."
            action={
              <Link className="rs-btn rs-btn--secondary" href="/katalog" prefetch={false}>
                Lihat katalog
              </Link>
            }
          />
        </div>
      ) : null}
      {butir !== null && butir.length > 0 ? (
        <DataTable caption="Pesanan perusahaan Anda, terbaru di atas" className="kp-daftar-pesanan">
          <thead>
            <tr>
              <th scope="col" className="kp-kol-lebar">
                Nomor pesanan
              </th>
              <th scope="col">Layanan dan rekanan</th>
              <th scope="col" className="kp-kol-lebar">
                Pelaksanaan
              </th>
              <th scope="col" className="kp-kol-lebar">
                Lokasi
              </th>
              <th scope="col" className="rs-dt__num kp-kol-lebar">
                Jumlah peserta
              </th>
              <th scope="col" className="kp-kol-status kp-kol-lebar">
                Status pesanan
              </th>
              <ChevronHeader />
            </tr>
          </thead>
          <tbody>
            {butir.map((p) => {
              const s = labelStatusPesanan(p.status);
              const nomor = nomorPesanan(p);
              const tautan = (isi: string) => (
                <Link className="kp-tautan-tabel" href={rutePesanan(p.corporate_order_id)} prefetch={false} data-row-link="">
                  {isi}
                </Link>
              );
              return (
                <ClickableRow key={p.corporate_order_id}>
                  {/* Tautan baris di nomor (mockup pesanan); pesanan lama tanpa nomor: tautan di nama layanan. */}
                  <td className="kp-nomor kp-kol-lebar">{nomor === null ? "-" : tautan(nomor)}</td>
                  <td>
                    <TwoLineCell
                      primary={
                        nomor === null ? (
                          tautan(p.service_name)
                        ) : (
                          <>
                            <span className="kp-lebar-saja">{p.service_name}</span>
                            {/* Ponsel: kolom nomor disembunyikan, jadi tautan tersembunyinya tidak dapat difokus; tautan ke
                                detail pindah ke nama layanan (hanya satu dari keduanya tampil pada satu lebar layar). */}
                            <Link className="kp-tautan-tabel kp-ponsel-saja" href={rutePesanan(p.corporate_order_id)} prefetch={false}>
                              {p.service_name}
                            </Link>
                          </>
                        )
                      }
                      secondary={p.partner_name}
                    />
                    {/* TD-853 ponsel (<600 px): nomor, pelaksanaan, status, peserta, dan lokasi di bawah nama layanan, bukan
                        kolom yang hanya tampil setelah gulir menyamping (pola Beranda, KEPUTUSAN-1882). */}
                    <span className="kp-pesanan-ponsel">
                      {nomor === null ? null : <span className="kp-nomor kp-pesanan-ponsel__nomor">{nomor}</span>}
                      <SelPelaksanaan status={p.status} mulai={p.schedule_starts_at} zona={p.schedule_time_zone} />
                      <StatusBadge tone={s.tone} label={s.label} />
                      <span className="kp-pesanan-ponsel__fakta">
                        {teksJumlahPeserta(p.participant_count)} · {labelLokasi(p.location_kind)}
                      </span>
                    </span>
                  </td>
                  <td className="kp-kol-lebar">
                    <SelPelaksanaan status={p.status} mulai={p.schedule_starts_at} zona={p.schedule_time_zone} />
                  </td>
                  <td className="kp-kol-lebar">
                    <span className="kp-sel-ikon">
                      <Icon name={p.location_kind === "onsite" ? "domain" : "location_on"} size={16} />
                      <span>{labelLokasi(p.location_kind)}</span>
                    </span>
                  </td>
                  <td className="rs-dt__num kp-kol-lebar">{teksJumlahPeserta(p.participant_count)}</td>
                  <td className="kp-kol-lebar">
                    <StatusBadge tone={s.tone} label={s.label} />
                  </td>
                  <ChevronCell />
                </ClickableRow>
              );
            })}
          </tbody>
        </DataTable>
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
    </section>
  );
}
