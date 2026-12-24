"use client";

import { Alert, Button, ChevronCell, ChevronHeader, ClickableRow, DataTable, EmptyState, PageHeader, Skeleton, StatusBadge, TwoLineCell } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { formatTanggal, labelStatusInvoice } from "../../lib/pesanan/model.ts";
import { buatKlienTagihan, type Gagal, type KlienTagihan, type RingkasanInvoice } from "../../lib/tagihan/klien.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { KepalaHero } from "../KepalaHero.tsx";

export interface DaftarTagihanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTagihan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Daftar invoice perusahaan (brief web korporat KR-27, US-1909): nomor invoice, paket, tanggal terbit, jatuh tempo,
 * total, dan status UP-80 (Terbit, Lunas, Lewat jatuh tempo, Dibatalkan), terbaru dulu, dengan "Muat lebih banyak".
 * Invoice pengganti menampilkan nomor invoice yang digantikan. Filter status dan pencarian belum ada (TD-474). Isolasi
 * data perusahaan ditegakkan API Rust (ADR-028), bukan layar ini.
 */
export function DaftarTagihan({ csrfToken, klien, arahkan }: DaftarTagihanProps) {
  const api = useMemo(() => klien ?? buatKlienTagihan(csrfToken), [klien, csrfToken]);
  const [butir, setButir] = useState<readonly RingkasanInvoice[] | null>(null);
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
    <section aria-labelledby="judul-tagihan" className="kp-halaman">
      <KepalaHero ilustrasi="tagihan">
        <PageHeader title="Tagihan" titleId="judul-tagihan" description="Invoice perusahaan dan status pembayarannya." />
      </KepalaHero>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar invoice tidak dapat dimuat">
          {galat.pesan}
        </Alert>
      )}
      {butir === null && galat === null ? <Skeleton lines={4} /> : null}
      {butir !== null && butir.length === 0 ? (
        <div className="kp-panel">
          <EmptyState
            title="Belum ada invoice"
            titleId="judul-tagihan-kosong"
            icon="request_quote"
            description="Invoice terbit saat Anda mengonfirmasi pesanan dan akan tampil di sini beserta statusnya."
            action={
              <Link className="rs-btn rs-btn--secondary" href="/pesanan" prefetch={false}>
                Lihat pesanan
              </Link>
            }
          />
        </div>
      ) : null}
      {butir !== null && butir.length > 0 ? (
        // Ponsel (<600 px, KEPUTUSAN-1882): hanya Nomor invoice dan panah; paket, jatuh tempo, total, dan status berlabel di
        // bawah nomor, tanpa gulir menyamping yang menyembunyikan Total dan Status.
        <DataTable caption="Invoice perusahaan Anda, terbaru di atas" className="rs-tabel-ringkas kp-tabel-ringkas">
          <thead>
            <tr>
              <th scope="col">Nomor invoice</th>
              <th scope="col" className="rs-kol-lebar">
                Paket
              </th>
              <th scope="col" className="rs-kol-lebar">
                Tanggal terbit
              </th>
              <th scope="col" className="rs-kol-lebar">
                Jatuh tempo
              </th>
              <th scope="col" className="rs-dt__num rs-kol-lebar">
                Total
              </th>
              <th scope="col" className="kp-kol-status rs-kol-lebar">
                Status
              </th>
              <ChevronHeader />
            </tr>
          </thead>
          <tbody>
            {butir.map((i) => {
              const s = labelStatusInvoice(i.status);
              return (
                <ClickableRow key={i.b2b_invoice_id}>
                  <td>
                    <TwoLineCell
                      primary={
                        <Link className="kp-tautan-tabel" href={ruteInvoice(i.b2b_invoice_id)} prefetch={false} data-row-link="">
                          {i.invoice_number}
                        </Link>
                      }
                      secondary={
                        i.replaces_invoice_number === null || i.replaces_invoice_number === undefined
                          ? undefined
                          : `Pengganti ${i.replaces_invoice_number}`
                      }
                    />
                    <dl className="rs-ringkas-ponsel">
                      <div className="rs-ringkas-ponsel__penuh">
                        <dt>Paket</dt>
                        <dd>{i.service_name}</dd>
                      </div>
                      <div className="rs-ringkas-ponsel__penuh">
                        <dt>Jatuh tempo</dt>
                        <dd>{formatTanggal(i.due_date)}</dd>
                      </div>
                      <div>
                        <dt>Total</dt>
                        <dd className="kp-angka">{formatRupiah(i.total_idr)}</dd>
                      </div>
                      <div>
                        <dt>Status</dt>
                        <dd>
                          <StatusBadge tone={s.tone} label={s.label} />
                        </dd>
                      </div>
                    </dl>
                  </td>
                  <td className="rs-kol-lebar">{i.service_name}</td>
                  <td className="rs-kol-lebar">{formatTanggal(i.issue_date)}</td>
                  <td className="rs-kol-lebar">{formatTanggal(i.due_date)}</td>
                  <td className="rs-dt__num rs-kol-lebar">{formatRupiah(i.total_idr)}</td>
                  <td className="rs-kol-lebar">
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
        <Alert variant="danger" title="Invoice berikutnya tidak dapat dimuat">
          {galatLanjut.pesan}
        </Alert>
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
