"use client";

import { Alert, Badge, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienPesanan, type DetailPesanan, type Gagal, type KlienPesanan } from "../../lib/pesanan/klien.ts";
import { formatTanggal, labelStatusInvoice, labelStatusPesanan, nomorPesanan, rutePesanan, rutePesertaPesanan } from "../../lib/pesanan/model.ts";
import { TEKS_PESANAN_DIBUAT, ruteInvoice } from "../../lib/tagihan/model.ts";

export interface PesananDibuatProps {
  readonly csrfToken: string;
  /** ID pesanan dari URL (tidak dipercaya; pesanan perusahaan lain atau tidak ada tampil "Data tidak ditemukan"). */
  readonly id: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPesanan;
  readonly arahkan?: (url: string) => void;
}

/**
 * Layar KR-24 "Pesanan dibuat dan invoice terbit" (brief web korporat; US-1906 AC2, US-1909 AC1, AC7; TD-382): tampil
 * setelah konfirmasi sukses. Isi dari server (detail pesanan beserta invoice yang berlaku): status pesanan, nomor dan
 * status invoice, jatuh tempo, total; langkah berikutnya dan tombol "Lihat invoice", "Lihat peserta pesanan", "Pesan lagi".
 * Teks langkah masih DRAF (TD-471). Peserta sudah dipilih di wizard dan dibekukan saat konfirmasi, jadi "Unggah peserta"
 * diganti "Lihat peserta pesanan" ke tab Peserta detail pesanan (CR-051 §6.3, K-5). Nomor pesanan belum ada (TD-351).
 */
export function PesananDibuat({ csrfToken, id, klien, arahkan }: PesananDibuatProps) {
  const api = useMemo(() => klien ?? buatKlienPesanan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<DetailPesanan | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      const h = await api.detail(id);
      if (h.ok) setData(h.data);
      else setGalat(h);
    })();
  }, [api, id]);

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        <p className="kp-tautan-kembali">
          <Link href="/pesanan" prefetch={false}>
            Kembali ke daftar pesanan
          </Link>
        </p>
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-pesanan-dibuat" className="kp-halaman">
        <PageHeader title={TEKS_PESANAN_DIBUAT.judul} titleId="judul-pesanan-dibuat" />
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Pesanan tidak dapat dimuat">
            {galat.pesan}
          </Alert>
        )}
        <p className="kp-tautan-kembali">
          <Link href={rutePesanan(id)} prefetch={false}>
            Lihat detail pesanan
          </Link>
        </p>
      </section>
    );
  }

  const status = labelStatusPesanan(data.status);
  const invoice = data.invoice ?? null;
  return (
    <section aria-labelledby="judul-pesanan-dibuat" className="kp-halaman kp-form-kolom">
      <PageHeader title={TEKS_PESANAN_DIBUAT.judul} titleId="judul-pesanan-dibuat" />
      <Alert variant="success" title="Konfirmasi berhasil">
        {TEKS_PESANAN_DIBUAT.pengantar}
      </Alert>
      <div className="kp-panel">
        <dl className="kp-profil">
          <dt>Nomor pesanan</dt>
          <dd className="kp-nomor">{nomorPesanan(data) ?? "-"}</dd>
          <dt>Layanan</dt>
          <dd>{data.service_name}</dd>
          <dt>Status pesanan</dt>
          <dd>
            <Badge tone={status.tone}>{status.label}</Badge>
          </dd>
          {invoice === null ? null : (
            <>
              <dt>Nomor invoice</dt>
              <dd>{invoice.invoice_number}</dd>
              <dt>Status invoice</dt>
              <dd>
                <Badge tone={labelStatusInvoice(invoice.status).tone}>{labelStatusInvoice(invoice.status).label}</Badge>
              </dd>
              <dt>Jatuh tempo</dt>
              <dd>{formatTanggal(invoice.due_date)}</dd>
              <dt>Total tagihan</dt>
              <dd>{formatRupiah(invoice.total_idr)}</dd>
            </>
          )}
        </dl>
      </div>
      <section aria-labelledby="judul-langkah-berikutnya" className="kp-panel">
        <h2 id="judul-langkah-berikutnya">Langkah berikutnya</h2>
        <ol className="kp-linimasa">
          {TEKS_PESANAN_DIBUAT.langkah.map((l) => (
            <li key={l}>{l}</li>
          ))}
        </ol>
        <p className="kp-baris-aksi kp-kiri">
          {invoice === null ? null : (
            <Link className="rs-btn rs-btn--primary" href={ruteInvoice(invoice.b2b_invoice_id)} prefetch={false}>
              Lihat invoice
            </Link>
          )}
          <Link className="rs-btn rs-btn--secondary" href={rutePesertaPesanan(data.corporate_order_id)} prefetch={false}>
            Lihat peserta pesanan
          </Link>
          <Link className="rs-btn rs-btn--secondary" href="/katalog" prefetch={false}>
            Pesan lagi
          </Link>
        </p>
      </section>
      <p className="kp-tautan-kembali">
        <Link href={rutePesanan(data.corporate_order_id)} prefetch={false}>
          Lihat detail pesanan
        </Link>
      </p>
    </section>
  );
}
