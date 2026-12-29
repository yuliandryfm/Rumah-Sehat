"use client";

import { Alert, Card, Icon, StatTile, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import type { KlienFaktur } from "../../lib/invoice/faktur.ts";
import { labelStatusInvoice } from "../../lib/invoice/model.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienMutasi, type DetailInvoice, type Gagal, type KlienMutasi } from "../../lib/mutasi/klien.ts";
import { labelProgresBayar, labelStatusCatatan, labelStatusPesanan } from "../../lib/mutasi/model.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { Penanda } from "../mutasi/bersama.tsx";
import { Halaman } from "../Halaman.tsx";
import { FakturPajakInvoice } from "./FakturPajakInvoice.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailInvoiceKorporatProps {
  readonly csrfToken: string;
  readonly invoiceId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienMutasi;
  /** Hanya untuk test. */
  readonly klienFaktur?: KlienFaktur;
}

/**
 * Detail invoice B2B untuk Keuangan (US-1910 AC4): total, dibayar (alokasi Berlaku), menunggu persetujuan, sisa
 * tagihan, penanda Dibayar sebagian, daftar pembayaran per mutasi, dan status pesanan. Invoice Lunas hanya bila total
 * alokasi Berlaku sama dengan total invoice (diputuskan server). Nomor faktur pajak klinik dicatat dan dikoreksi di panel
 * "Faktur pajak klinik" (US-1926 AC4-AC5).
 */
export function DetailInvoiceKorporat({ csrfToken, invoiceId, klien, klienFaktur }: DetailInvoiceKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienMutasi(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<DetailInvoice | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  const muat = useCallback(() => {
    void api.invoice(invoiceId).then((h) => {
      if (h.ok) setD(h.data);
      else setGalat(h);
    });
  }, [api, invoiceId]);

  useEffect(() => {
    muat();
  }, [muat]);

  if (galat !== null) {
    return galat.status === 404 ? (
      <Halaman judul="Invoice tidak ditemukan">
        <p>Invoice ini tidak ada atau tidak tersedia untuk akun Anda.</p>
        <Link className="rs-btn rs-btn--primary" href="/invoice-korporat" prefetch={false}>
          Kembali ke daftar invoice
        </Link>
      </Halaman>
    ) : (
      <Alert variant="danger" title="Invoice gagal dimuat">
        <PesanGalat galat={galat} />
      </Alert>
    );
  }
  if (d === null) return <Card loading aria-label="Memuat invoice" />;
  const jumlahBerlaku = d.allocations.filter((a) => a.status === "effective" || a.status === "reversal_pending").length;
  const jumlahTunggu = d.allocations.filter((a) => a.status === "pending_approval").length;
  const progres = labelProgresBayar(d.payment_progress);
  return (
    <Halaman
      judul={d.invoice_number}
      remah={
        <>
          <Link href="/invoice-korporat" prefetch={false}>
            Invoice korporat
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>{d.invoice_number}</span>
        </>
      }
      {...(d.status === "issued" || d.status === "overdue"
        ? {
            samping: (
              <Link className="rs-btn rs-btn--primary" href="/mutasi-bank" prefetch={false}>
                Alokasikan dari mutasi
              </Link>
            ),
          }
        : {})}
      bantu={
        <>
          {d.company_legal_name} · {d.service_name} · terbit {formatTanggal(d.issue_date)} · jatuh tempo {formatTanggal(d.due_date)}
        </>
      }
    >
      <Penanda label={[labelStatusInvoice(d.status), progres]} />
      <div className="bo-ringkas bo-ringkas--4">
        <StatTile label="Total invoice" value={formatRupiah(d.total_idr)} />
        <StatTile label="Dibayar (berlaku)" value={formatRupiah(d.paid_idr)} detail={`${String(jumlahBerlaku)} alokasi`} />
        <StatTile label="Menunggu persetujuan" value={formatRupiah(d.pending_idr)} detail={`${String(jumlahTunggu)} alokasi`} />
        <StatTile label="Sisa tagihan" value={formatRupiah(d.outstanding_idr)} />
      </div>
      {d.payment_progress === "partially_paid" ? (
        <Alert variant="warning" title="Dibayar sebagian">
          Invoice belum Lunas. Status Lunas tercapai otomatis begitu total alokasi berlaku sama dengan total invoice. Penanganan sisa yang tidak dibayar belum
          diputuskan (PT-63).
        </Alert>
      ) : null}
      <div className="bo-dua">
        <div className="bo-panel">
          <h2>Pembayaran</h2>
          {d.allocations.length === 0 ? (
            <p className="bo-sub">Belum ada pembayaran yang dialokasikan ke invoice ini.</p>
          ) : (
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas">
                <caption className="bo-sr">Pembayaran invoice</caption>
                <thead>
                  <tr>
                    <th scope="col">Mutasi</th>
                    <th scope="col" className="bo-kanan rs-kol-lebar">
                      Nominal
                    </th>
                    <th scope="col">Status</th>
                  </tr>
                </thead>
                <tbody>
                  {d.allocations.map((a) => (
                    <tr key={a.b2b_payment_allocation_id}>
                      <th scope="row" className="rs-sel-utama">
                        <Link href={`/mutasi-bank/${a.bank_statement_entry_id}`} prefetch={false}>
                          {a.bank_reference}
                        </Link>
                        <span className="bo-sub">
                          {a.payer_name} · valuta {formatTanggal(a.value_date)}
                        </span>
                        <RingkasPonsel butir={[{ label: "Nominal", nilai: <span className="bo-angka">{formatRupiah(a.amount_idr)}</span> }]} />
                      </th>
                      <td className="bo-kanan bo-angka rs-kol-lebar">{formatRupiah(a.amount_idr)}</td>
                      <td className="rs-sel-status">
                        <Penanda label={[labelStatusCatatan(a.status)]} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
        <div className="bo-panel">
          <h2>Pesanan</h2>
          <dl className="bo-dl">
            <dt>Status pesanan</dt>
            <dd>{d.order_status === null || d.order_status === undefined ? "-" : <Penanda label={[labelStatusPesanan(d.order_status)]} />}</dd>
            {d.issuer_legal_name === null || d.issuer_legal_name === undefined ? null : (
              <>
                <dt>Penerbit</dt>
                <dd>{d.issuer_legal_name}</dd>
              </>
            )}
            {d.destination_bank_name === null || d.destination_bank_name === undefined ? null : (
              <>
                <dt>Rekening tujuan (invoice lama)</dt>
                <dd>
                  {d.destination_bank_name}
                  {d.destination_account_last4 === null || d.destination_account_last4 === undefined ? null : ` •••• ${d.destination_account_last4}`}
                </dd>
                <dt>Berita transfer</dt>
                <dd>{d.invoice_number}</dd>
              </>
            )}
          </dl>
          <p className="rs-field__hint">HR melihat status pesanan ini di Web Korporat.</p>
        </div>
      </div>
      <FakturPajakInvoice
        csrfToken={csrfToken}
        invoiceId={d.b2b_invoice_id}
        statusInvoice={d.status}
        faktur={d.tax_invoice_refs}
        onBerubah={muat}
        {...(klienFaktur === undefined ? {} : { klien: klienFaktur })}
      />
    </Halaman>
  );
}
