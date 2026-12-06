"use client";

import { Alert, Badge, Skeleton } from "@rs/ui";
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
 * "Langkah berikutnya", dan tab invoice/peserta/jadwal/rekap belum ada karena data dan halamannya belum ada (TD-351).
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
    <p>
      <Link href="/pesanan">Kembali ke daftar pesanan</Link>
    </p>
  );

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-bagian">
        <h1 id="judul-tidak-ditemukan">Data tidak ditemukan</h1>
        <p>Halaman atau data ini tidak tersedia untuk akun Anda.</p>
        {kembali}
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-detail-pesanan" className="kp-bagian kp-lebar">
        <h1 id="judul-detail-pesanan">Detail pesanan</h1>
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
  return (
    <section aria-labelledby="judul-detail-pesanan" className="kp-bagian kp-lebar">
      <h1 id="judul-detail-pesanan">{data.service_name}</h1>
      <p className="kp-baris-status">
        <span>Status pesanan:</span>
        <Badge tone={status.tone}>{status.label}</Badge>
      </p>
      <h2>Ringkasan</h2>
      <dl className="kp-profil">
        <dt>Paket</dt>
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
        <dt>Dipesan</dt>
        <dd>{formatWib(data.created_at)}</dd>
      </dl>
      {data.price === null || data.price === undefined ? null : (
        <>
          <h2>Rincian harga</h2>
          <table className="kp-tabel">
            <caption>Harga terkunci saat konfirmasi ({formatWib(data.price.priced_at)})</caption>
            <tbody>
              <tr>
                <th scope="row">Harga per peserta</th>
                <td>{formatRupiah(data.price.unit_price_idr)}</td>
              </tr>
              <tr>
                <th scope="row">Jumlah ditagih</th>
                <td>{teksJumlahPeserta(data.price.billed_participants)}</td>
              </tr>
              <tr>
                <th scope="row">Subtotal</th>
                <td>{formatRupiah(data.price.subtotal_idr)}</td>
              </tr>
              <tr>
                <th scope="row">{labelBarisPajak(data.price.tax_treatment, data.price.tax_rate_bp)}</th>
                <td>{formatRupiah(data.price.tax_idr)}</td>
              </tr>
              <tr>
                <th scope="row">Total</th>
                <td>
                  <strong>{formatRupiah(data.price.total_idr)}</strong>
                </td>
              </tr>
            </tbody>
          </table>
        </>
      )}
      {data.invoice === null || data.invoice === undefined ? null : (
        <>
          <h2>Invoice</h2>
          <dl className="kp-profil">
            <dt>Nomor invoice</dt>
            <dd>{data.invoice.invoice_number}</dd>
            <dt>Status invoice</dt>
            <dd>
              <Badge tone={labelStatusInvoice(data.invoice.status).tone}>
                {labelStatusInvoice(data.invoice.status).label}
              </Badge>
            </dd>
            <dt>Tanggal terbit</dt>
            <dd>{formatTanggal(data.invoice.issue_date)}</dd>
            <dt>Jatuh tempo</dt>
            <dd>{formatTanggal(data.invoice.due_date)}</dd>
            <dt>Total tagihan</dt>
            <dd>{formatRupiah(data.invoice.total_idr)}</dd>
          </dl>
          <p>
            <Link href={ruteInvoice(data.invoice.b2b_invoice_id)}>Lihat invoice</Link>
          </p>
        </>
      )}
      <h2>Riwayat status</h2>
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
      {kembali}
    </section>
  );
}
