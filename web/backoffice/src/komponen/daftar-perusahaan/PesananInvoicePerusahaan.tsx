"use client";

import { Alert, Badge, Button, Card } from "@rs/ui";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Gagal, HalamanPanel, Hasil, KlienDaftarPerusahaan } from "../../lib/daftar-perusahaan/klien.ts";
import { labelJumlahPeserta, teksPelaksanaan, type InvoicePerusahaan, type PesananPerusahaan } from "../../lib/daftar-perusahaan/model.ts";
import { labelStatusInvoice } from "../../lib/invoice/model.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { formatJadwal, labelStatusPesanan } from "../../lib/pesanan-korporat/model.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PesananInvoicePerusahaanProps {
  readonly api: KlienDaftarPerusahaan;
  readonly idPerusahaan: string;
  readonly namaPerusahaan: string;
}

interface Daftar<T> {
  readonly items: readonly T[] | null;
  readonly berikut: string | null;
  readonly galat: Gagal | null;
  readonly memuat: boolean;
}

const AWAL = { items: null, berikut: null, galat: null, memuat: true } as const;

/**
 * Satu daftar berhalaman di panel: muatan pertama saat komponen dipasang (panel memberi `key` per perusahaan, jadi
 * perusahaan lain = komponen baru), "Muat lebih banyak" menambah halaman berikutnya. Jawaban yang datang sesudah panel
 * ditutup diabaikan.
 */
function useDaftar<T>(ambil: (cursor?: string) => Promise<Hasil<HalamanPanel<T>>>) {
  const [d, setD] = useState<Daftar<T>>(AWAL);
  const hidup = useRef(true);

  const muat = useCallback(
    async (cursor?: string) => {
      const h = await ambil(cursor);
      if (!hidup.current) return;
      if (!h.ok) {
        setD((l) => ({ ...l, memuat: false, galat: h }));
        return;
      }
      setD((l) => ({
        items: cursor === undefined || l.items === null ? h.data.items : [...l.items, ...h.data.items],
        berikut: h.data.hasMore ? h.data.nextCursor : null,
        galat: null,
        memuat: false,
      }));
    },
    [ambil],
  );

  useEffect(() => {
    hidup.current = true;
    void muat();
    return () => {
      hidup.current = false;
    };
  }, [muat]);

  const muatLagi = () => {
    if (d.berikut === null || d.memuat) return;
    setD((l) => ({ ...l, memuat: true, galat: null }));
    void muat(d.berikut);
  };
  return { ...d, muatLagi };
}

/**
 * Pesanan dan invoice perusahaan di panel Daftar perusahaan (US-1916 AC1 "setelah pemesanan tersedia", TD-643). Hanya
 * baca: paket, klinik, jumlah peserta, pelaksanaan, dan status pesanan; nomor, total, jatuh tempo, dan status invoice.
 * Tanpa harga per peserta, data peserta, ringkasan, atau hasil (AC1). Tindak lanjut tetap di menu pemiliknya: jadwal oleh
 * Layanan Pelanggan, invoice oleh Keuangan.
 */
export function PesananInvoicePerusahaan({ api, idPerusahaan, namaPerusahaan }: PesananInvoicePerusahaanProps) {
  const ambilPesanan = useCallback((cursor?: string) => api.pesanan(idPerusahaan, cursor), [api, idPerusahaan]);
  const ambilInvoice = useCallback((cursor?: string) => api.invoice(idPerusahaan, cursor), [api, idPerusahaan]);
  const pesanan = useDaftar<PesananPerusahaan>(ambilPesanan);
  const invoice = useDaftar<InvoicePerusahaan>(ambilInvoice);

  return (
    <>
      <h3 className="bo-subjudul">Pesanan</h3>
      {pesanan.galat === null ? null : (
        <Alert variant="danger" title="Pesanan gagal dimuat">
          <PesanGalat galat={pesanan.galat} />
        </Alert>
      )}
      {pesanan.items === null ? (
        pesanan.memuat ? (
          <Card loading aria-label="Memuat pesanan" />
        ) : null
      ) : pesanan.items.length === 0 ? (
        <p className="bo-bantu">Perusahaan ini belum pernah memesan layanan.</p>
      ) : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel bo-tabel--panel">
            <caption className="bo-sr">Pesanan {namaPerusahaan}, terbaru lebih dulu</caption>
            <thead>
              <tr>
                <th scope="col">Paket dan klinik</th>
                <th scope="col" className="bo-dp-opsional">
                  Pelaksanaan
                </th>
                <th scope="col">Status</th>
              </tr>
            </thead>
            <tbody>
              {pesanan.items.map((p) => {
                const s = labelStatusPesanan(p.status);
                return (
                  <tr key={p.corporate_order_id}>
                    <th scope="row">
                      {p.service_name}
                      <span className="bo-sub">
                        {p.partner_name} · {labelJumlahPeserta(p.participant_count)}
                      </span>
                      {/* Ponsel: kolom Pelaksanaan disembunyikan, isinya pindah ke bawah nama paket. */}
                      <span className="bo-sub bo-dp-ponsel">Pelaksanaan: {teksPelaksanaan(p, formatJadwal)}</span>
                    </th>
                    <td className="bo-dp-opsional">{teksPelaksanaan(p, formatJadwal)}</td>
                    <td>
                      <Badge tone={s.tone}>{s.label}</Badge>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {pesanan.berikut === null ? null : (
            <Button variant="secondary" loading={pesanan.memuat} onClick={pesanan.muatLagi}>
              Muat pesanan lainnya
            </Button>
          )}
        </div>
      )}

      <h3 className="bo-subjudul">Invoice</h3>
      {invoice.galat === null ? null : (
        <Alert variant="danger" title="Invoice gagal dimuat">
          <PesanGalat galat={invoice.galat} />
        </Alert>
      )}
      {invoice.items === null ? (
        invoice.memuat ? (
          <Card loading aria-label="Memuat invoice" />
        ) : null
      ) : invoice.items.length === 0 ? (
        <p className="bo-bantu">Belum ada invoice untuk perusahaan ini.</p>
      ) : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel bo-tabel--panel">
            <caption className="bo-sr">Invoice {namaPerusahaan}, terbaru lebih dulu</caption>
            <thead>
              <tr>
                <th scope="col">Nomor invoice</th>
                <th scope="col" className="bo-kanan">
                  Total
                </th>
                <th scope="col" className="bo-dp-opsional">
                  Status
                </th>
              </tr>
            </thead>
            <tbody>
              {invoice.items.map((i) => {
                const s = labelStatusInvoice(i.status);
                return (
                  <tr key={i.b2b_invoice_id}>
                    <th scope="row">
                      <span className="bo-dp-utuh">{i.invoice_number}</span>
                      <span className="bo-sub">
                        {i.service_name} · jatuh tempo {formatTanggal(i.due_date)}
                      </span>
                      {i.replaces_invoice_number === null || i.replaces_invoice_number === undefined ? null : (
                        <span className="bo-sub">Pengganti {i.replaces_invoice_number}</span>
                      )}
                      {/* Ponsel: kolom Status disembunyikan supaya tabel tidak terpotong; lencana pindah ke bawah nomor. */}
                      <span className="bo-dp-ponsel bo-dp-lencana">
                        <Badge tone={s.tone}>{s.label}</Badge>
                      </span>
                    </th>
                    <td className="bo-kanan bo-angka">{formatRupiah(i.total_idr)}</td>
                    <td className="bo-dp-opsional">
                      <Badge tone={s.tone}>{s.label}</Badge>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {invoice.berikut === null ? null : (
            <Button variant="secondary" loading={invoice.memuat} onClick={invoice.muatLagi}>
              Muat invoice lainnya
            </Button>
          )}
        </div>
      )}
    </>
  );
}
