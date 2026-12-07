"use client";

import { Alert, Badge, Button, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { LABEL_SEGERA_HADIR } from "../../lib/navigasi.ts";
import { buatKlienPesanan, type DetailPesanan, type Gagal, type KlienPesanan } from "../../lib/pesanan/klien.ts";
import { formatTanggal, labelStatusInvoice, labelStatusPesanan, rutePesanan } from "../../lib/pesanan/model.ts";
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
 * status invoice, jatuh tempo, total; langkah berikutnya dan tombol "Lihat invoice", "Unggah peserta", "Pesan lagi".
 * Teks langkah masih DRAF (TD-471). "Unggah peserta" belum punya halaman (US-1907), jadi tampil nonaktif bertuliskan
 * "segera hadir", bukan tautan. Nomor pesanan belum ada (TD-351).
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
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-bagian">
        <h1 id="judul-tidak-ditemukan">Data tidak ditemukan</h1>
        <p>Halaman atau data ini tidak tersedia untuk akun Anda.</p>
        <p>
          <Link href="/pesanan">Kembali ke daftar pesanan</Link>
        </p>
      </section>
    );
  }

  if (data === null) {
    return (
      <section aria-labelledby="judul-pesanan-dibuat" className="kp-bagian kp-lebar">
        <h1 id="judul-pesanan-dibuat">{TEKS_PESANAN_DIBUAT.judul}</h1>
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Pesanan tidak dapat dimuat">
            {galat.pesan}
          </Alert>
        )}
        <p>
          <Link href={rutePesanan(id)}>Lihat detail pesanan</Link>
        </p>
      </section>
    );
  }

  const status = labelStatusPesanan(data.status);
  const invoice = data.invoice ?? null;
  return (
    <section aria-labelledby="judul-pesanan-dibuat" className="kp-bagian kp-lebar">
      <h1 id="judul-pesanan-dibuat">{TEKS_PESANAN_DIBUAT.judul}</h1>
      <Alert variant="success" title="Konfirmasi berhasil">
        {TEKS_PESANAN_DIBUAT.pengantar}
      </Alert>
      <dl className="kp-profil">
        <dt>Paket</dt>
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
      <h2>Langkah berikutnya</h2>
      <ol>
        {TEKS_PESANAN_DIBUAT.langkah.map((l) => (
          <li key={l}>{l}</li>
        ))}
      </ol>
      <p className="kp-baris-aksi">
        {invoice === null ? null : (
          <Link className="rs-btn rs-btn--primary" href={ruteInvoice(invoice.b2b_invoice_id)}>
            Lihat invoice
          </Link>
        )}
        <Button variant="secondary" disabled aria-describedby="unggah-peserta-segera">
          Unggah peserta
        </Button>
        <span className="kp-kecil" id="unggah-peserta-segera">
          ({LABEL_SEGERA_HADIR})
        </span>
        <Link className="rs-btn rs-btn--secondary" href="/katalog">
          Pesan lagi
        </Link>
      </p>
      <p>
        <Link href={rutePesanan(data.corporate_order_id)}>Lihat detail pesanan</Link>
      </p>
    </section>
  );
}
