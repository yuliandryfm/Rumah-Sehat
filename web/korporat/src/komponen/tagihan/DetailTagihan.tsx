"use client";

import { Alert, Badge, Button, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { formatTanggal, labelBarisPajak, labelStatusInvoice, rutePesanan } from "../../lib/pesanan/model.ts";
import { buatKlienTagihan, type BerkasInvoice, type DetailInvoice, type Gagal, type KlienTagihan } from "../../lib/tagihan/klien.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { RekeningTujuan } from "./RekeningTujuan.tsx";

export interface DetailTagihanProps {
  readonly csrfToken: string;
  /** ID atau nomor invoice dari URL (sudah diperiksa bentuknya; server tetap menjawab 404 untuk yang bukan miliknya). */
  readonly rujukan: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTagihan;
  readonly arahkan?: (url: string) => void;
  readonly simpan?: (berkas: BerkasInvoice) => void;
}

/** Menyimpan berkas lewat tautan sementara (`blob:`); URL dilepas ±1 detik kemudian supaya peramban sempat memulai unduhan. */
function simpanBawaan(berkas: BerkasInvoice): void {
  const url = URL.createObjectURL(berkas.isi);
  const a = document.createElement("a");
  a.href = url;
  a.download = berkas.namaBerkas;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => {
    URL.revokeObjectURL(url);
  }, 1_000);
}

/**
 * Detail invoice dan unduh (brief web korporat KR-28, US-1909 AC1-AC6): nomor, status UP-80 (Terbit yang melewati jatuh
 * tempo tampil "Lewat jatuh tempo" tanpa sanksi yang dikarang, PT-63), tanggal terbit, jatuh tempo, data perusahaan,
 * baris paket tanpa peserta (AB-87), pajak, total, rekening tujuan, dan rujukan invoice pengganti. Unduh = PDF dari
 * server yang berisi data sama. Invoice perusahaan lain tampil sama persis dengan yang tidak ada (KR-14, US-1909 AC4).
 */
export function DetailTagihan({ csrfToken, rujukan, klien, arahkan, simpan }: DetailTagihanProps) {
  const api = useMemo(() => klien ?? buatKlienTagihan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<DetailInvoice | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [mengunduh, setMengunduh] = useState(false);
  const [galatUnduh, setGalatUnduh] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      setData(null);
      setGalat(null);
      const h = await api.detail(rujukan);
      if (h.ok) setData(h.data);
      else setGalat(h);
    })();
  }, [api, rujukan]);

  const unduh = async (): Promise<void> => {
    if (data === null) return;
    setMengunduh(true);
    setGalatUnduh(null);
    const h = await api.unduh(data.b2b_invoice_id);
    setMengunduh(false);
    if (h.ok) (simpan ?? simpanBawaan)(h.data);
    else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatUnduh(h);
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembali = (
    <p>
      <Link href="/tagihan">Kembali ke daftar tagihan</Link>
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
      <section aria-labelledby="judul-detail-invoice" className="kp-bagian kp-lebar">
        <h1 id="judul-detail-invoice">Detail invoice</h1>
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Invoice tidak dapat dimuat">
            {galat.pesan}
          </Alert>
        )}
        {kembali}
      </section>
    );
  }

  const status = labelStatusInvoice(data.status);
  return (
    <section aria-labelledby="judul-detail-invoice" className="kp-bagian kp-lebar">
      <div className="kp-baris">
        <h1 id="judul-detail-invoice">Invoice {data.invoice_number}</h1>
        <Button variant="primary" onClick={() => void unduh()} loading={mengunduh} loadingLabel="Menyiapkan berkas...">
          Unduh invoice (PDF)
        </Button>
      </div>
      <p className="kp-baris-status">
        <span>Status invoice:</span>
        <Badge tone={status.tone}>{status.label}</Badge>
      </p>
      {galatUnduh === null ? null : (
        <Alert variant="danger" title="Invoice tidak dapat diunduh">
          {galatUnduh.pesan}
        </Alert>
      )}
      {data.status === "cancelled" && data.replaced_by !== null && data.replaced_by !== undefined ? (
        <Alert variant="info" title="Invoice ini sudah dibatalkan">
          Invoice ini digantikan oleh <Link href={ruteInvoice(data.replaced_by.b2b_invoice_id)}>{data.replaced_by.invoice_number}</Link>.
        </Alert>
      ) : null}
      <dl className="kp-profil">
        <dt>Nomor invoice</dt>
        <dd>{data.invoice_number}</dd>
        <dt>Tanggal terbit</dt>
        <dd>{formatTanggal(data.issue_date)}</dd>
        <dt>Jatuh tempo</dt>
        <dd>
          {formatTanggal(data.due_date)} ({String(data.payment_term_days)} hari kalender)
        </dd>
        {data.replaces === null || data.replaces === undefined ? null : (
          <>
            <dt>Menggantikan invoice</dt>
            <dd>
              <Link href={ruteInvoice(data.replaces.b2b_invoice_id)}>{data.replaces.invoice_number}</Link>
            </dd>
          </>
        )}
        <dt>Pesanan</dt>
        <dd>
          <Link href={rutePesanan(data.corporate_order_id)}>Lihat pesanan</Link>
        </dd>
        <dt>Diterbitkan</dt>
        <dd>{formatWib(data.issued_at)}</dd>
      </dl>
      <h2>Ditagihkan kepada</h2>
      <dl className="kp-profil">
        <dt>Nama perusahaan</dt>
        <dd>{data.company.legal_name}</dd>
        <dt>NPWP</dt>
        <dd>{data.company.npwp}</dd>
        <dt>Alamat kantor</dt>
        <dd>{data.company.office_address}</dd>
      </dl>
      <h2>Rincian tagihan</h2>
      <div className="kp-tabel-bungkus">
        <table className="kp-tabel">
          <caption>Baris invoice (paket, jumlah, dan harga)</caption>
          <thead>
            <tr>
              <th scope="col">Paket</th>
              <th scope="col">Jumlah</th>
              <th scope="col">Harga per peserta</th>
              <th scope="col">Jumlah harga</th>
            </tr>
          </thead>
          <tbody>
            {data.lines.map((b) => (
              <tr key={b.line_no}>
                <td>{b.description}</td>
                <td>{String(b.quantity)}</td>
                <td>{formatRupiah(b.unit_price_idr)}</td>
                <td>{formatRupiah(b.amount_idr)}</td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr>
              <th scope="row" colSpan={3}>
                Subtotal
              </th>
              <td>{formatRupiah(data.subtotal_idr)}</td>
            </tr>
            <tr>
              <th scope="row" colSpan={3}>
                {labelBarisPajak(data.tax_treatment, data.tax_rate_bp)}
              </th>
              <td>{formatRupiah(data.tax_idr)}</td>
            </tr>
            <tr>
              <th scope="row" colSpan={3}>
                Total
              </th>
              <td>
                <strong>{formatRupiah(data.total_idr)}</strong>
              </td>
            </tr>
          </tfoot>
        </table>
      </div>
      <RekeningTujuan rekening={data.bank_account} />
      {kembali}
    </section>
  );
}
