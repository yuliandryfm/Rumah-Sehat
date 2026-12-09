"use client";

import { Alert, Badge, DataTable, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { buatKlienPesanan, type DetailPesanan as Detail, type Gagal, type KlienPesanan } from "../../lib/pesanan/klien.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import {
  formatTanggal,
  labelBarisPajak,
  labelLokasi,
  labelStatusInvoice,
  labelStatusPesanan,
  teksJumlahPeserta,
} from "../../lib/pesanan/model.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { teksPilihanPeserta } from "./PesertaPesanan.tsx";
import { TabPesanan } from "./TabPesanan.tsx";

export interface DetailPesananProps {
  readonly csrfToken: string;
  /** ID pesanan dari URL (tidak dipercaya; server menjawab 404 untuk ID tidak sah, tidak ada, atau milik perusahaan lain). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Detail pesanan (brief web korporat KR-26, CR-047 Paket 2): status, ringkasan (paket, rekanan, lokasi, jumlah
 * peserta), rincian harga terkunci (CR-047 Paket 3, AB-81), ringkasan invoice yang berlaku (nomor, status UP-80,
 * tanggal terbit, jatuh tempo, total, tautan "Lihat invoice" ke KR-28; CR-047 Paket 5a/5b, US-1909), dan linimasa status. Pesanan perusahaan lain, termasuk dengan mengganti ID di URL, tampil sama persis
 * dengan pesanan yang tidak ada: "Data tidak ditemukan" (KR-14, US-1904 AC3, KU-03). Nomor pesanan, panel
 * "Langkah berikutnya", dan tab invoice/jadwal/rekap belum ada karena data dan halamannya belum ada (TD-351). Tab Peserta
 * (CR-051 P4) menampilkan peserta yang dibekukan saat konfirmasi.
 */
export function DetailPesanan({ csrfToken, id, klien, arahkan }: DetailPesananProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const h = await api.detail(id);
      if (h.ok) setData(h.data);
      else setGalat(h);
    })();
  }, [api, id]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p className="kp-tautan-kembali">
      <Link href="/pesanan" prefetch={false}>
        Kembali ke daftar pesanan
      </Link>
    </p>
  );

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembali}
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-detail-pesanan" className="kp-halaman">
        <PageHeader title="Detail pesanan" titleId="judul-detail-pesanan" />
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Detail pesanan tidak dapat dimuat">{galat.pesan}</Alert>
        )}
        {kembali}
      </section>
    );
  }

  const status = labelStatusPesanan(data.status);
  const pilihanPeserta = teksPilihanPeserta(data);
  return (
    <section aria-labelledby="judul-detail-pesanan" className="kp-halaman">
      <PageHeader
        title={data.service_name}
        titleId="judul-detail-pesanan"
        badge={
          <p className="kp-baris-status">
            <span className="rs-sr-only">Status pesanan:</span>
            <Badge tone={status.tone}>{status.label}</Badge>
          </p>
        }
      />
      <TabPesanan id={data.corporate_order_id} aktif="ringkasan" />
      <div className="kp-dua-kolom">
        <div className="kp-kolom">
          <section aria-labelledby="judul-ringkasan-pesanan" className="kp-panel">
            <h2 id="judul-ringkasan-pesanan">Ringkasan</h2>
            <dl className="kp-profil">
              <dt>Layanan</dt>
              <dd>{data.service_name}</dd>
              <dt>Rekanan</dt>
              <dd>{data.partner_name}</dd>
              <dt>Lokasi</dt>
              <dd>{labelLokasi(data.location_kind)}</dd>
              {data.location_kind === "onsite" && data.onsite_address !== null && data.onsite_address !== undefined ? (
                <>
                  <dt>Alamat pelaksanaan</dt>
                  <dd>{data.onsite_address}</dd>
                </>
              ) : null}
              <dt>Jumlah peserta</dt>
              <dd>{teksJumlahPeserta(data.participant_count)}</dd>
              {pilihanPeserta === null ? null : (
                <>
                  <dt>Pilihan peserta</dt>
                  <dd>{pilihanPeserta}</dd>
                </>
              )}
              <dt>Dipesan</dt>
              <dd>{formatWib(data.created_at)}</dd>
            </dl>
          </section>
          <section aria-labelledby="judul-riwayat-pesanan" className="kp-panel">
            <h2 id="judul-riwayat-pesanan">Riwayat status</h2>
            <ol className="kp-linimasa" aria-label="Riwayat status pesanan">
              {data.status_history.map((r, i) => {
                const s = labelStatusPesanan(r.status);
                const terakhir = i === data.status_history.length - 1;
                return (
                  <li key={`${String(i)}-${r.status}`} {...(terakhir ? { "aria-current": "step" as const } : { "data-selesai": "true" })}>
                    {s.label} <span className="kp-kecil">({formatWib(r.changed_at)})</span>
                  </li>
                );
              })}
            </ol>
          </section>
        </div>
        {(data.price === null || data.price === undefined) && (data.invoice === null || data.invoice === undefined) ? null : (
          <div className="kp-kolom">
            {data.price === null || data.price === undefined ? null : (
              <section aria-labelledby="judul-rincian-harga" className="kp-panel">
                <h2 id="judul-rincian-harga">Rincian harga</h2>
                <DataTable framed={false} className="kp-rincian" caption={`Harga terkunci saat konfirmasi (${formatWib(data.price.priced_at)})`} captionVisible>
                  <tbody>
                    <tr>
                      <th scope="row">Harga per peserta</th>
                      <td className="rs-dt__num">{formatRupiah(data.price.unit_price_idr)}</td>
                    </tr>
                    <tr>
                      <th scope="row">Jumlah ditagih</th>
                      <td className="rs-dt__num">{teksJumlahPeserta(data.price.billed_participants)}</td>
                    </tr>
                    <tr>
                      <th scope="row">Subtotal</th>
                      <td className="rs-dt__num">{formatRupiah(data.price.subtotal_idr)}</td>
                    </tr>
                    <tr>
                      <th scope="row">{labelBarisPajak(data.price.tax_treatment, data.price.tax_rate_bp)}</th>
                      <td className="rs-dt__num">{formatRupiah(data.price.tax_idr)}</td>
                    </tr>
                    <tr className="rs-dt__total">
                      <th scope="row">Total</th>
                      <td className="rs-dt__num">
                        {formatRupiah(data.price.total_idr)}
                      </td>
                    </tr>
                  </tbody>
                </DataTable>
              </section>
            )}
            {data.invoice === null || data.invoice === undefined ? null : (
              <section aria-labelledby="judul-invoice-pesanan" className="kp-panel">
                <h2 id="judul-invoice-pesanan">Invoice</h2>
                <dl className="kp-profil">
                  <dt>Nomor invoice</dt>
                  <dd>{data.invoice.invoice_number}</dd>
                  <dt>Status invoice</dt>
                  <dd>
                    <Badge tone={labelStatusInvoice(data.invoice.status).tone}>{labelStatusInvoice(data.invoice.status).label}</Badge>
                  </dd>
                  <dt>Tanggal terbit</dt>
                  <dd>{formatTanggal(data.invoice.issue_date)}</dd>
                  <dt>Jatuh tempo</dt>
                  <dd>{formatTanggal(data.invoice.due_date)}</dd>
                  <dt>Total tagihan</dt>
                  <dd>{formatRupiah(data.invoice.total_idr)}</dd>
                </dl>
                <p>
                  <Link className="rs-btn rs-btn--secondary" href={ruteInvoice(data.invoice.b2b_invoice_id)} prefetch={false}>
                    Lihat invoice
                  </Link>
                </p>
              </section>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
